//! Wayland display and input backend using XDG Desktop Portal (`ScreenCast` + `RemoteDesktop`)
//! and PipeWire frame capture.
//!
//! Startup is strictly non-blocking: `WaylandBackend::new()` returns immediately so `/health`
//! comes up well within `UP_WITHIN = 30s`, while Portal authorization and PipeWire stream setup
//! proceed asynchronously in a background thread.

pub mod input;
pub mod pipewire;
pub mod portal;
pub mod token;

use crate::backend::{Backend, BackendHealth};
use kalino_agent_core::{
    action::Action,
    frame::{shrink, Frame},
    rest::Redraws,
    wire::{unable, Error},
};
use pipewire::{FrameCache, PipeWireCapture};
use portal::{DbusPortalInput, PortalError, PortalInput};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex,
};
use std::time::Duration;
use zbus::blocking::Connection;
use zbus::zvariant::OwnedObjectPath;

/// Brief wait for the first PipeWire frame when the stream is already active.
const FIRST_FRAME_WAIT: Duration = Duration::from_millis(500);

struct SessionState {
    auth_in_flight: bool,
    screen_ready: bool,
    input_ready: bool,
    epoch: u64,
    active_input: Option<Arc<dyn PortalInput>>,
    active_session: Option<(Connection, OwnedObjectPath)>,
    capture: Option<PipeWireCapture>,
    last_error: Option<String>,
}

impl SessionState {
    fn new() -> Self {
        Self {
            auth_in_flight: false,
            screen_ready: false,
            input_ready: false,
            epoch: 0,
            active_input: None,
            active_session: None,
            capture: None,
            last_error: None,
        }
    }

    fn health(&self) -> BackendHealth {
        let mut missing = Vec::new();
        if !self.screen_ready {
            missing.push("screen".to_string());
        }
        if !self.input_ready {
            missing.push("input".to_string());
        }
        BackendHealth {
            input: "portal",
            screen: self.screen_ready,
            input_ready: self.input_ready,
            missing,
        }
    }
}

struct Shared {
    state: Mutex<SessionState>,
    cache: Arc<FrameCache>,
    generation: AtomicU64,
}

impl Shared {
    fn new() -> Self {
        Self {
            state: Mutex::new(SessionState::new()),
            cache: Arc::new(FrameCache::new()),
            generation: AtomicU64::new(0),
        }
    }

    /// Invalidate the active session (e.g., on `Session::Closed` or PipeWire stream error)
    /// when `epoch` matches the currently active session.
    fn invalidate_epoch(&self, epoch: u64, reason: &str) {
        let (capture, session) = {
            let mut s = self.state.lock().unwrap();
            if s.epoch != epoch {
                return;
            }
            s.epoch = s.epoch.wrapping_add(1);
            s.screen_ready = false;
            s.input_ready = false;
            s.active_input = None;
            s.last_error = Some(reason.to_string());
            (s.capture.take(), s.active_session.take())
        };
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.cache.clear();
        drop(capture);
        if let Some((conn, handle)) = session {
            portal::close_session(&conn, &handle);
        }
    }
}

/// Wayland display & input backend backed by XDG Desktop Portal + PipeWire.
pub struct WaylandBackend {
    shared: Arc<Shared>,
    pointer: Mutex<(f64, f64)>,
    auto_auth: bool,
}

impl WaylandBackend {
    /// Construct the Wayland backend immediately (non-blocking) and kick off Portal
    /// authorization + PipeWire capture asynchronously in the background.
    pub fn new() -> Self {
        let backend = Self {
            shared: Arc::new(Shared::new()),
            pointer: Mutex::new((0.0, 0.0)),
            auto_auth: true,
        };
        backend.trigger_auth();
        backend
    }

    /// Construct a detached backend for headless unit tests without connecting to D-Bus.
    #[cfg(test)]
    pub(crate) fn new_detached() -> Self {
        Self {
            shared: Arc::new(Shared::new()),
            pointer: Mutex::new((0.0, 0.0)),
            auto_auth: false,
        }
    }

    /// Start background Portal authorization if not already in flight or ready.
    pub fn trigger_auth(&self) {
        if !self.auto_auth {
            return;
        }
        let epoch = {
            let mut s = self.shared.state.lock().unwrap();
            if s.auth_in_flight || (s.screen_ready && s.input_ready) {
                return;
            }
            s.auth_in_flight = true;
            s.epoch = s.epoch.wrapping_add(1);
            s.epoch
        };

        let shared = self.shared.clone();
        let _ = std::thread::Builder::new()
            .name("kalino-portal-auth".into())
            .spawn(move || {
                run_authorization(shared, epoch);
            });
    }
}

fn run_authorization(shared: Arc<Shared>, epoch: u64) {
    let on_closed_shared = shared.clone();
    let on_closed: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        eprintln!("kalino-agent: Wayland Portal session closed; marking permissions missing");
        on_closed_shared.invalidate_epoch(epoch, "Portal session closed by user or compositor");
    });

    match portal::open_session(on_closed) {
        Ok((session, closed_flag)) => {
            shared.cache.set_logical_size(session.logical_size);

            let input_impl: Arc<dyn PortalInput> = Arc::new(DbusPortalInput::new(
                session.conn.clone(),
                session.session_handle.clone(),
                session.stream_node_id,
                closed_flag,
            ));

            // Mark input ready immediately once RemoteDesktop.Start succeeded.
            {
                let mut s = shared.state.lock().unwrap();
                if s.epoch != epoch {
                    s.auth_in_flight = false;
                    portal::close_session(&session.conn, &session.session_handle);
                    return;
                }
                s.input_ready = session.has_input;
                s.active_input = session.has_input.then_some(input_impl);
                s.active_session = Some((session.conn.clone(), session.session_handle.clone()));
                s.last_error = None;
            }

            let ready_shared = shared.clone();
            let on_ready: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                let mut s = ready_shared.state.lock().unwrap();
                if s.epoch == epoch {
                    s.screen_ready = true;
                }
            });

            let err_shared = shared.clone();
            let on_error: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                err_shared.invalidate_epoch(epoch, "PipeWire stream disconnected");
            });

            match PipeWireCapture::start(
                session.pipewire_fd,
                session.stream_node_id,
                shared.cache.clone(),
                on_ready,
                on_error,
            ) {
                Ok(capture) => {
                    let mut s = shared.state.lock().unwrap();
                    if s.epoch == epoch {
                        s.capture = Some(capture);
                        s.auth_in_flight = false;
                    } else {
                        s.auth_in_flight = false;
                        drop(capture);
                    }
                }
                Err(e) => {
                    eprintln!("kalino-agent: failed to start PipeWire capture: {e}");
                    let mut s = shared.state.lock().unwrap();
                    s.auth_in_flight = false;
                    if s.epoch == epoch {
                        s.screen_ready = false;
                        s.last_error = Some(e);
                    }
                }
            }
        }
        Err(PortalError::Cancelled) => {
            eprintln!("kalino-agent: Wayland Portal authorization cancelled by user");
            let mut s = shared.state.lock().unwrap();
            s.auth_in_flight = false;
            if s.epoch == epoch {
                s.screen_ready = false;
                s.input_ready = false;
                s.active_input = None;
                s.last_error = Some("Wayland Portal authorization cancelled".to_string());
            }
        }
        Err(PortalError::Failed(msg)) => {
            eprintln!("kalino-agent: Wayland Portal authorization failed: {msg}");
            let mut s = shared.state.lock().unwrap();
            s.auth_in_flight = false;
            if s.epoch == epoch {
                s.screen_ready = false;
                s.input_ready = false;
                s.active_input = None;
                s.last_error = Some(msg);
            }
        }
    }
}

impl Backend for WaylandBackend {
    fn generation(&self) -> u64 {
        self.shared.generation.load(Ordering::SeqCst)
    }

    fn check_input(&self, generation: u64) -> Result<(), Error> {
        if self.generation() != generation {
            return unable("Wayland Portal session interrupted; observe again");
        }
        Ok(())
    }

    fn redraws(&self) -> Option<Arc<Redraws>> {
        Some(self.shared.cache.redraws.clone())
    }

    fn screen_size(&self) -> (f64, f64, f64) {
        self.shared.cache.screen_size()
    }

    fn grab(&self) -> Result<Frame, Error> {
        if let Some(frame) = self.shared.cache.latest(FIRST_FRAME_WAIT) {
            return Ok(frame);
        }
        let reason = {
            let s = self.shared.state.lock().unwrap();
            s.last_error.clone()
        };
        self.trigger_auth();
        match reason {
            Some(why) => unable(format!("Wayland screen capture unavailable: {why}")),
            None => unable("Wayland screen capture pending Portal authorization"),
        }
    }

    fn compose(&self, frame: &Frame, width: usize) -> Result<Frame, Error> {
        if width > 0 && width < frame.width {
            Ok(shrink(frame, width))
        } else {
            Ok(frame.clone())
        }
    }

    fn perform(&self, action: &Action) -> Result<(), Error> {
        let (portal, reason) = {
            let s = self.shared.state.lock().unwrap();
            (s.active_input.clone(), s.last_error.clone())
        };
        let Some(portal) = portal else {
            self.trigger_auth();
            return match reason {
                Some(why) => unable(format!("Wayland input unavailable: {why}")),
                None => unable("Wayland input pending Portal authorization"),
            };
        };
        let (w, h, _) = self.screen_size();
        input::perform(action, portal.as_ref(), &self.pointer, (w, h))
    }

    fn health(&self) -> BackendHealth {
        self.shared.state.lock().unwrap().health()
    }
}

impl Drop for WaylandBackend {
    fn drop(&mut self) {
        let (capture, session) = {
            let mut s = self.shared.state.lock().unwrap();
            (s.capture.take(), s.active_session.take())
        };
        drop(capture);
        if let Some((conn, handle)) = session {
            portal::close_session(&conn, &handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kalino_agent_core::wire::Json;
    use serde_json::json;

    struct NoopPortal;
    impl PortalInput for NoopPortal {
        fn pointer_motion_absolute(&self, _x: f64, _y: f64) -> Result<(), Error> {
            Ok(())
        }
        fn pointer_button(&self, _button: i32, _pressed: bool) -> Result<(), Error> {
            Ok(())
        }
        fn pointer_axis_discrete(&self, _axis: u32, _steps: i32) -> Result<(), Error> {
            Ok(())
        }
        fn keyboard_keysym(&self, _keysym: i32, _pressed: bool) -> Result<(), Error> {
            Ok(())
        }
    }

    #[test]
    fn health_transitions_from_pending_to_ready_and_revoked_on_session_close() {
        let backend = WaylandBackend::new_detached();

        // Initially pending: both screen and input are missing, input mechanism is "portal".
        let h0 = backend.health();
        assert_eq!(h0.input, "portal");
        assert!(!h0.screen);
        assert!(!h0.input_ready);
        assert_eq!(h0.missing, vec!["screen", "input"]);
        assert!(!backend.has_window_geometry());
        assert!(backend.redraws().is_some());

        // RemoteDesktop.Start grants input first.
        let epoch = {
            let mut s = backend.shared.state.lock().unwrap();
            s.epoch = 1;
            s.input_ready = true;
            s.active_input = Some(Arc::new(NoopPortal));
            s.epoch
        };
        let h1 = backend.health();
        assert!(!h1.screen);
        assert!(h1.input_ready);
        assert_eq!(h1.missing, vec!["screen"]);

        // PipeWire stream becomes ready and delivers a frame.
        {
            let mut s = backend.shared.state.lock().unwrap();
            s.screen_ready = true;
        }
        backend.shared.cache.set_logical_size(Some((1920, 1080)));
        let frame = Frame::new(4, 2, vec![128u8; 4 * 2 * 4]).unwrap();
        backend.shared.cache.update_frame(frame);

        let h2 = backend.health();
        assert!(h2.screen);
        assert!(h2.input_ready);
        assert!(h2.missing.is_empty());
        assert!(backend.grab().is_ok());

        let gen_before = backend.generation();
        assert!(backend.check_input(gen_before).is_ok());

        // Simulate org.freedesktop.portal.Session::Closed signal from GNOME top bar.
        backend.shared.invalidate_epoch(epoch, "Closed by user");

        let h3 = backend.health();
        assert_eq!(h3.input, "portal");
        assert!(!h3.screen);
        assert!(!h3.input_ready);
        assert_eq!(h3.missing, vec!["screen", "input"]);
        assert_ne!(backend.generation(), gen_before);
        assert!(backend.check_input(gen_before).is_err());
        assert!(backend.grab().is_err());
        assert!(backend
            .perform(&Action::new("move", "", Json::from_iter([("x".into(), json!(10)), ("y".into(), json!(10))])))
            .is_err());

        // A stale close callback from an older epoch must not invalidate a newer session.
        {
            let mut s = backend.shared.state.lock().unwrap();
            s.screen_ready = true;
            s.input_ready = true;
        }
        backend.shared.invalidate_epoch(epoch, "stale close");
        let h4 = backend.health();
        assert!(h4.screen && h4.input_ready && h4.missing.is_empty());
    }

    #[test]
    fn compose_resizes_only_when_narrower_than_frame() {
        let backend = WaylandBackend::new_detached();
        let frame = Frame::new(8, 4, vec![255u8; 8 * 4 * 4]).unwrap();

        let same = backend.compose(&frame, 0).unwrap();
        assert_eq!((same.width, same.height), (8, 4));

        let same_wide = backend.compose(&frame, 16).unwrap();
        assert_eq!((same_wide.width, same_wide.height), (8, 4));

        let shrunk = backend.compose(&frame, 4).unwrap();
        assert_eq!((shrunk.width, shrunk.height), (4, 2));
    }
}
