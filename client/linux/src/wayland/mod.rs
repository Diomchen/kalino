//! Wayland display and input backend using XDG Desktop Portal (`ScreenCast` + `RemoteDesktop`)
//! and PipeWire frame capture.
//!
//! Startup is strictly non-blocking: `WaylandBackend::new()` returns immediately so `/health`
//! comes up well within `UP_WITHIN = 30s`, while Portal authorization and PipeWire stream setup
//! proceed asynchronously in a background thread.

pub mod input;
pub mod pipewire;
pub mod portal;
pub mod shell_ext;
pub mod shortcuts;
pub mod token;

use crate::backend::{Backend, BackendHealth};
use kalino_agent_core::{
    action::Action,
    agent::Agent,
    frame::{shrink, Frame},
    rest::Redraws,
    window::Layout,
    wire::{monotonic, unable, Error},
};
use pipewire::{FrameCache, PipeWireCapture};
use portal::{DbusPortalInput, PortalError, PortalInput};
use serde_json::Value;
use shell_ext::{ShellExtBridge, ShellExtStopHandle, ShellWindow};
use shortcuts::GlobalShortcutsHandle;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex,
};
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};
use zbus::blocking::Connection;
use zbus::zvariant::OwnedObjectPath;

/// Brief wait for the first PipeWire frame when the stream is already active.
const FIRST_FRAME_WAIT: Duration = Duration::from_millis(500);

/// Cooldown after the user explicitly cancels the GNOME Portal authorization dialog so the
/// next `grab()`/`perform()` does not immediately re-pop the dialog.
pub(crate) const CANCELLED_COOLDOWN: Duration = Duration::from_secs(30);

/// Initial exponential backoff delay after a Portal/PipeWire authorization failure.
pub(crate) const FAILED_BACKOFF_INITIAL: Duration = Duration::from_secs(2);

/// Upper bound on exponential backoff after repeated authorization failures.
pub(crate) const FAILED_BACKOFF_MAX: Duration = Duration::from_secs(60);

/// Grace window after a single `Esc` press so a second `Esc` within `Hand::TWICE` (0.5 s)
/// is still captured even if the core transitions out of `Acting` immediately on the first `Esc`.
pub(crate) const DOUBLE_ESC_GRACE: Duration = Duration::from_millis(550);

/// Brief settle delay after a self-injected `Escape` keystroke so Mutter processes the
/// virtual key event before dynamic bare-`Esc` capture is re-enabled.
const SELF_ESC_SETTLE: Duration = Duration::from_millis(30);

/// Maximum duration to poll `org.heykalino.Shell.ListWindows` for Kalino's own window
/// after a `show` command (matching `X11Backend::watch_own_window`).
const OWN_WINDOW_WATCH_TIMEOUT: Duration = Duration::from_secs(3);

/// Poll interval while waiting for Kalino's own window to appear in Mutter.
const OWN_WINDOW_POLL_INTERVAL: Duration = Duration::from_millis(50);

fn is_kalino_wm_class(wm_class: &str) -> bool {
    let c = wm_class.trim();
    c.eq_ignore_ascii_case("kalino")
        || c.eq_ignore_ascii_case("kalino-agent")
        || c.eq_ignore_ascii_case("org.heykalino.kalino")
}

fn window_area(w: &ShellWindow) -> i64 {
    i64::from(w.width.max(0)) * i64::from(w.height.max(0))
}

/// Locate Kalino's own floating window from `org.heykalino.Shell.ListWindows` output.
///
/// Matches primarily by `own_pid` (since `libkalino_window.so` runs in-process with
/// `kalino-agent`), preferring exact title `"Kalino"` and breaking ties by largest area
/// (ignoring small popups/tooltips). When no window matches `own_pid`, falls back only
/// to windows with unknown PID (`pid == 0`) that carry Kalino's `wm_class` or empty
/// `wm_class` with title `"Kalino"` — never matching another process's non-zero PID.
pub(crate) fn find_own_window(windows: &[ShellWindow], own_pid: u32) -> Option<&ShellWindow> {
    if own_pid != 0 {
        let by_pid = windows
            .iter()
            .filter(|w| w.pid == own_pid)
            .max_by_key(|w| (w.title.eq_ignore_ascii_case("kalino"), window_area(w)));
        if by_pid.is_some() {
            return by_pid;
        }
    }

    windows
        .iter()
        .filter(|w| {
            w.pid == 0
                && (is_kalino_wm_class(&w.wm_class)
                    || (w.wm_class.is_empty() && w.title.eq_ignore_ascii_case("kalino")))
        })
        .max_by_key(|w| (w.title.eq_ignore_ascii_case("kalino"), window_area(w)))
}

/// Compute global logical `(x, y)` coordinates for Kalino's own window in `layout`
/// inside the monitor `work_area = (ax, ay, aw, ah)`, matching `window::placed` while
/// clamping cleanly to the work area bounds.
pub(crate) fn compute_window_position(
    layout: Layout,
    (ax, ay, aw, ah): (i32, i32, i32, i32),
    (win_w, win_h): (i32, i32),
) -> (i32, i32) {
    let (_, py, pw, ph) = kalino_agent_core::window::placed(
        layout,
        (f64::from(ax), f64::from(ay), f64::from(aw), f64::from(ah)),
    );
    let w = if win_w > 0 { win_w } else { pw.round() as i32 };
    let h = if win_h > 0 { win_h } else { ph.round() as i32 };
    match layout {
        Layout::Panel => {
            let target_x = ax
                .saturating_add(aw)
                .saturating_sub(w)
                .saturating_sub(16)
                .max(ax);
            let max_y = ay.saturating_add(ah.saturating_sub(h).max(0));
            let target_y = (py.round() as i32).clamp(ay, max_y);
            (target_x, target_y)
        }
        Layout::Window => {
            let target_x = ax.saturating_add((aw.saturating_sub(w) / 2).max(0));
            let target_y = ay.saturating_add((ah.saturating_sub(h) / 2).max(0));
            (target_x, target_y)
        }
    }
}

struct OwnWindowWatchState {
    in_flight: bool,
    epoch: u64,
    desired_layout: Layout,
    deadline: Instant,
    last_positioned: Option<(u32, Layout)>,
    stopped: bool,
}

/// Deduplicated background watcher that waits for Kalino's own window to appear in
/// GNOME Shell after `show`, then applies always-on-top (`SetAbove`) and panel/window
/// placement (`GetWorkArea` + `MoveWindow`) via `org.heykalino.Shell`.
struct OwnWindowWatcher {
    state: Mutex<OwnWindowWatchState>,
    shell_ext: Arc<ShellExtBridge>,
    cache: Arc<FrameCache>,
    own_pid: u32,
    watch_timeout: Duration,
    poll_interval: Duration,
    #[cfg(test)]
    spawns: AtomicUsize,
}

impl OwnWindowWatcher {
    fn new(
        shell_ext: Arc<ShellExtBridge>,
        cache: Arc<FrameCache>,
        own_pid: u32,
        watch_timeout: Duration,
        poll_interval: Duration,
    ) -> Self {
        Self {
            state: Mutex::new(OwnWindowWatchState {
                in_flight: false,
                epoch: 0,
                desired_layout: Layout::Panel,
                deadline: Instant::now(),
                last_positioned: None,
                stopped: false,
            }),
            shell_ext,
            cache,
            own_pid,
            watch_timeout,
            poll_interval,
            #[cfg(test)]
            spawns: AtomicUsize::new(0),
        }
    }

    fn request(self: &Arc<Self>, layout: Layout) {
        let should_spawn = {
            let mut s = self.state.lock().unwrap();
            if s.stopped {
                return;
            }
            s.desired_layout = layout;
            s.deadline = Instant::now() + self.watch_timeout;
            s.epoch = s.epoch.wrapping_add(1);
            if s.in_flight {
                false
            } else {
                s.in_flight = true;
                true
            }
        };

        if !should_spawn {
            return;
        }

        #[cfg(test)]
        self.spawns.fetch_add(1, Ordering::SeqCst);

        let me = self.clone();
        if std::thread::Builder::new()
            .name("kalino-own-window".into())
            .spawn(move || me.run_loop())
            .is_err()
        {
            let mut s = self.state.lock().unwrap();
            s.in_flight = false;
        }
    }

    fn stop(&self) {
        let mut s = self.state.lock().unwrap();
        s.stopped = true;
        s.epoch = s.epoch.wrapping_add(1);
    }

    fn run_loop(&self) {
        loop {
            let (epoch, layout, last_positioned) = {
                let mut s = self.state.lock().unwrap();
                if s.stopped || Instant::now() >= s.deadline {
                    s.in_flight = false;
                    return;
                }
                (s.epoch, s.desired_layout, s.last_positioned)
            };

            if !self.shell_ext.is_available() {
                let mut s = self.state.lock().unwrap();
                if s.epoch == epoch || s.stopped {
                    s.in_flight = false;
                    return;
                }
                continue;
            }

            if let Some(windows) = self.shell_ext.list_windows_parsed() {
                if let Some(win) = find_own_window(&windows, self.own_pid) {
                    let want_above = layout == Layout::Panel;
                    let needs_reposition = last_positioned != Some((win.id, layout));

                    if win.above != want_above || needs_reposition {
                        let _ = self.shell_ext.set_above(win.id, want_above);
                    }

                    if needs_reposition {
                        let work_area = self.shell_ext.get_work_area(win.id).or_else(|| {
                            let (sw, sh, _) = self.cache.screen_size();
                            if sw > 0.0 && sh > 0.0 {
                                let (ox, oy) = self.cache.screen_origin();
                                Some((ox, oy, sw.round() as i32, sh.round() as i32))
                            } else {
                                None
                            }
                        });
                        if let Some(area) = work_area {
                            let (tx, ty) =
                                compute_window_position(layout, area, (win.width, win.height));
                            let _ = self.shell_ext.move_window(win.id, tx, ty);
                        }
                    }

                    let mut s = self.state.lock().unwrap();
                    s.last_positioned = Some((win.id, layout));
                    if s.epoch == epoch || s.stopped {
                        s.in_flight = false;
                        return;
                    }
                    continue;
                }
            }

            std::thread::sleep(self.poll_interval);
        }
    }
}

struct EscCaptureState {
    run_active: bool,
    ext_active: bool,
    self_esc_depth: usize,
    pending_esc_at: Option<Instant>,
    release_epoch: u64,
}

/// Coordinates dynamic single-key `Esc` capture with `org.heykalino.Shell::SetActive`,
/// preserving double-`Esc` within `Hand::TWICE`, guarding self-injected `Escape` actions,
/// and guaranteeing immediate release on idle or `Drop`.
struct EscCapture {
    state: Mutex<EscCaptureState>,
    shell_ext: Arc<ShellExtBridge>,
    release_grace: Duration,
    self_esc_settle: Duration,
}

impl EscCapture {
    fn new(
        shell_ext: Arc<ShellExtBridge>,
        release_grace: Duration,
        self_esc_settle: Duration,
    ) -> Self {
        Self {
            state: Mutex::new(EscCaptureState {
                run_active: false,
                ext_active: false,
                self_esc_depth: 0,
                pending_esc_at: None,
                release_epoch: 0,
            }),
            shell_ext,
            release_grace,
            self_esc_settle,
        }
    }

    fn set_run_active(self: &Arc<Self>, active: bool) {
        if active {
            let should_enable = {
                let mut s = self.state.lock().unwrap();
                s.run_active = true;
                s.release_epoch = s.release_epoch.wrapping_add(1);
                if !s.ext_active && s.self_esc_depth == 0 {
                    s.ext_active = true;
                    true
                } else {
                    false
                }
            };
            if should_enable {
                let _ = self.shell_ext.set_active(true);
            }
            return;
        }

        enum Action {
            None,
            ReleaseNow,
            Defer(u64, Duration),
        }

        let action = {
            let mut s = self.state.lock().unwrap();
            s.run_active = false;
            s.release_epoch = s.release_epoch.wrapping_add(1);
            if !s.ext_active {
                s.pending_esc_at = None;
                Action::None
            } else if let Some(delay) = s
                .pending_esc_at
                .and_then(|t| self.release_grace.checked_sub(t.elapsed()))
                .filter(|d| !d.is_zero())
            {
                Action::Defer(s.release_epoch, delay)
            } else {
                s.ext_active = false;
                s.pending_esc_at = None;
                Action::ReleaseNow
            }
        };

        match action {
            Action::None => {}
            Action::ReleaseNow => {
                let _ = self.shell_ext.set_active(false);
            }
            Action::Defer(epoch, delay) => {
                let me = self.clone();
                let _ = std::thread::Builder::new()
                    .name("kalino-esc-release".into())
                    .spawn(move || {
                        std::thread::sleep(delay);
                        let should_release = {
                            let mut s = me.state.lock().unwrap();
                            if s.release_epoch == epoch && !s.run_active && s.ext_active {
                                s.ext_active = false;
                                s.pending_esc_at = None;
                                true
                            } else {
                                false
                            }
                        };
                        if should_release {
                            let _ = me.shell_ext.set_active(false);
                        }
                    });
            }
        }
    }

    fn on_esc_pressed(&self) {
        let now = Instant::now();
        let should_release = {
            let mut s = self.state.lock().unwrap();
            let completes_pair = s
                .pending_esc_at
                .is_some_and(|t| now.saturating_duration_since(t) < self.release_grace);
            if completes_pair {
                s.pending_esc_at = None;
                s.release_epoch = s.release_epoch.wrapping_add(1);
                if !s.run_active && s.ext_active {
                    s.ext_active = false;
                    true
                } else {
                    false
                }
            } else {
                s.pending_esc_at = Some(now);
                false
            }
        };
        if should_release {
            let _ = self.shell_ext.set_active(false);
        }
    }

    fn suspend_for_self_escape(self: &Arc<Self>) -> Option<SelfEscapeGuard> {
        let should_disable = {
            let mut s = self.state.lock().unwrap();
            if !s.ext_active && s.self_esc_depth == 0 {
                return None;
            }
            s.self_esc_depth += 1;
            if s.self_esc_depth == 1 && s.ext_active {
                s.ext_active = false;
                true
            } else {
                false
            }
        };
        if should_disable {
            let _ = self.shell_ext.set_active(false);
        }
        Some(SelfEscapeGuard {
            capture: self.clone(),
        })
    }

    fn release_immediate(&self) {
        let was_active = {
            let mut s = self.state.lock().unwrap();
            s.run_active = false;
            s.pending_esc_at = None;
            s.release_epoch = s.release_epoch.wrapping_add(1);
            std::mem::replace(&mut s.ext_active, false)
        };
        if was_active {
            let _ = self.shell_ext.set_active(false);
        }
    }
}

struct SelfEscapeGuard {
    capture: Arc<EscCapture>,
}

impl Drop for SelfEscapeGuard {
    fn drop(&mut self) {
        if !self.capture.self_esc_settle.is_zero() {
            std::thread::sleep(self.capture.self_esc_settle);
        }
        let should_enable = {
            let mut s = self.capture.state.lock().unwrap();
            s.self_esc_depth = s.self_esc_depth.saturating_sub(1);
            if s.self_esc_depth == 0 && s.run_active && !s.ext_active {
                s.ext_active = true;
                true
            } else {
                false
            }
        };
        if should_enable {
            let _ = self.capture.shell_ext.set_active(true);
        }
    }
}

/// Retry cooldown and exponential backoff state for background Portal authorization.
#[derive(Debug, Default)]
pub(crate) struct AuthBackoff {
    next_attempt_at: Option<Instant>,
    consecutive_failures: u32,
}

impl AuthBackoff {
    pub(crate) fn can_attempt(&self, now: Instant) -> bool {
        self.next_attempt_at.is_none_or(|at| now >= at)
    }

    pub(crate) fn record_cancelled(&mut self, now: Instant) -> Duration {
        self.next_attempt_at = Some(now + CANCELLED_COOLDOWN);
        CANCELLED_COOLDOWN
    }

    pub(crate) fn record_failed(&mut self, now: Instant) -> Duration {
        let factor = 1u32.checked_shl(self.consecutive_failures).unwrap_or(u32::MAX);
        let delay = FAILED_BACKOFF_INITIAL
            .saturating_mul(factor)
            .min(FAILED_BACKOFF_MAX);
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.next_attempt_at = Some(now + delay);
        delay
    }

    pub(crate) fn record_success(&mut self) {
        self.next_attempt_at = None;
        self.consecutive_failures = 0;
    }
}

struct SessionState {
    auth_in_flight: bool,
    screen_ready: bool,
    input_ready: bool,
    epoch: u64,
    active_input: Option<Arc<dyn PortalInput>>,
    active_session: Option<(Connection, OwnedObjectPath)>,
    active_closed_flag: Option<Arc<AtomicBool>>,
    capture: Option<PipeWireCapture>,
    last_error: Option<String>,
    backoff: AuthBackoff,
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
            active_closed_flag: None,
            capture: None,
            last_error: None,
            backoff: AuthBackoff::default(),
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
    observed: AtomicU64,
    agent: Mutex<Option<Arc<Agent>>>,
    token_path: Option<PathBuf>,
    esc_capture: Arc<EscCapture>,
}

impl Shared {
    fn new(token_path: Option<PathBuf>, esc_capture: Arc<EscCapture>) -> Self {
        Self {
            state: Mutex::new(SessionState::new()),
            cache: Arc::new(FrameCache::new()),
            generation: AtomicU64::new(0),
            observed: AtomicU64::new(0),
            agent: Mutex::new(None),
            token_path,
            esc_capture,
        }
    }

    fn set_agent(&self, agent: Arc<Agent>) {
        *self.agent.lock().unwrap() = Some(agent);
    }

    fn watched_agent(&self) -> Option<Arc<Agent>> {
        self.agent.lock().unwrap().clone()
    }

    fn check_observed(&self) -> Result<(), Error> {
        if self.generation.load(Ordering::SeqCst) != self.observed.load(Ordering::SeqCst) {
            return unable("user took over; observe again");
        }
        Ok(())
    }

    /// Invalidate the active session (e.g., on `Session::Closed` or PipeWire stream error)
    /// when `epoch` matches the currently active session.
    ///
    /// When `clear_token` is true (user/compositor revoked the session via `Session::Closed`),
    /// removes the persisted `restore_token` so the next authorization starts fresh.
    fn invalidate_epoch(&self, epoch: u64, reason: &str, clear_token: bool) {
        let (capture, session, closed_flag) = {
            let mut s = self.state.lock().unwrap();
            if s.epoch != epoch {
                return;
            }
            s.epoch = s.epoch.wrapping_add(1);
            s.screen_ready = false;
            s.input_ready = false;
            s.active_input = None;
            s.last_error = Some(reason.to_string());
            (
                s.capture.take(),
                s.active_session.take(),
                s.active_closed_flag.take(),
            )
        };
        if let Some(flag) = closed_flag {
            flag.store(true, Ordering::SeqCst);
        }
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.cache.clear();
        if clear_token {
            let res = match self.token_path.as_deref() {
                Some(path) => token::clear_at(path),
                None => token::clear(),
            };
            if let Err(e) = res {
                eprintln!("kalino-agent: failed to clear revoked Wayland restore_token: {e}");
            }
        }
        if let Some(agent) = self.watched_agent() {
            agent.hand.moved(true);
        }
        drop(capture);
        if let Some((conn, handle)) = session {
            portal::close_session(&conn, &handle);
        }
    }

    /// Handle a global stop/interrupt activation (from `GlobalShortcuts` Portal on GNOME 48+ or
    /// `org.heykalino.Shell::StopRequested` from the GNOME Shell companion extension on GNOME 45–48):
    /// bump `generation` and notify the watched `Agent` without tearing down the
    /// ScreenCast/RemoteDesktop Portal session.
    fn on_shortcut_activated(&self) {
        self.esc_capture.on_esc_pressed();
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Some(agent) = self.watched_agent() {
            agent.hand.escaped(monotonic());
        }
    }
}

/// Wayland display & input backend backed by XDG Desktop Portal + PipeWire.
pub struct WaylandBackend {
    shared: Arc<Shared>,
    pointer: Mutex<(f64, f64)>,
    shortcuts: Mutex<Option<GlobalShortcutsHandle>>,
    shell_ext_stop: Mutex<Option<ShellExtStopHandle>>,
    shell_ext: Arc<ShellExtBridge>,
    own_window: Arc<OwnWindowWatcher>,
    auto_auth: bool,
}

impl WaylandBackend {
    /// Construct the Wayland backend immediately (non-blocking) and kick off Portal
    /// authorization + PipeWire capture asynchronously in the background.
    pub fn new() -> Self {
        let shell_ext = Arc::new(ShellExtBridge::new());
        let esc_capture = Arc::new(EscCapture::new(
            shell_ext.clone(),
            DOUBLE_ESC_GRACE,
            SELF_ESC_SETTLE,
        ));
        let shared = Arc::new(Shared::new(None, esc_capture));
        let own_window = Arc::new(OwnWindowWatcher::new(
            shell_ext.clone(),
            shared.cache.clone(),
            std::process::id(),
            OWN_WINDOW_WATCH_TIMEOUT,
            OWN_WINDOW_POLL_INTERVAL,
        ));
        let backend = Self {
            shared,
            pointer: Mutex::new((0.0, 0.0)),
            shortcuts: Mutex::new(None),
            shell_ext_stop: Mutex::new(None),
            shell_ext,
            own_window,
            auto_auth: true,
        };
        backend.trigger_auth();
        backend
    }

    /// Construct a detached backend for headless unit tests without connecting to D-Bus.
    #[cfg(test)]
    pub(crate) fn new_detached() -> Self {
        let shell_ext = Arc::new(ShellExtBridge::unavailable());
        let esc_capture = Arc::new(EscCapture::new(
            shell_ext.clone(),
            Duration::from_millis(80),
            Duration::ZERO,
        ));
        let shared = Arc::new(Shared::new(None, esc_capture));
        let own_window = Arc::new(OwnWindowWatcher::new(
            shell_ext.clone(),
            shared.cache.clone(),
            std::process::id(),
            Duration::from_millis(300),
            Duration::from_millis(5),
        ));
        Self {
            shared,
            pointer: Mutex::new((0.0, 0.0)),
            shortcuts: Mutex::new(None),
            shell_ext_stop: Mutex::new(None),
            shell_ext,
            own_window,
            auto_auth: false,
        }
    }

    /// Construct a detached backend with an isolated `restore_token` path for headless unit tests.
    #[cfg(test)]
    pub(crate) fn new_detached_with_token_path(token_path: PathBuf) -> Self {
        let shell_ext = Arc::new(ShellExtBridge::unavailable());
        let esc_capture = Arc::new(EscCapture::new(
            shell_ext.clone(),
            Duration::from_millis(80),
            Duration::ZERO,
        ));
        let shared = Arc::new(Shared::new(Some(token_path), esc_capture));
        let own_window = Arc::new(OwnWindowWatcher::new(
            shell_ext.clone(),
            shared.cache.clone(),
            std::process::id(),
            Duration::from_millis(300),
            Duration::from_millis(5),
        ));
        Self {
            shared,
            pointer: Mutex::new((0.0, 0.0)),
            shortcuts: Mutex::new(None),
            shell_ext_stop: Mutex::new(None),
            shell_ext,
            own_window,
            auto_auth: false,
        }
    }

    /// Construct a detached backend with a custom `ShellExtBridge` for headless unit tests.
    #[cfg(test)]
    pub(crate) fn new_detached_with_shell_ext(shell_ext: Arc<ShellExtBridge>) -> Self {
        Self::new_detached_with_shell_ext_and_pid(shell_ext, std::process::id())
    }

    /// Construct a detached backend with a custom `ShellExtBridge` and synthetic PID for tests.
    #[cfg(test)]
    pub(crate) fn new_detached_with_shell_ext_and_pid(
        shell_ext: Arc<ShellExtBridge>,
        own_pid: u32,
    ) -> Self {
        let esc_capture = Arc::new(EscCapture::new(
            shell_ext.clone(),
            Duration::from_millis(80),
            Duration::ZERO,
        ));
        let shared = Arc::new(Shared::new(None, esc_capture));
        let own_window = Arc::new(OwnWindowWatcher::new(
            shell_ext.clone(),
            shared.cache.clone(),
            own_pid,
            Duration::from_millis(500),
            Duration::from_millis(5),
        ));
        Self {
            shared,
            pointer: Mutex::new((0.0, 0.0)),
            shortcuts: Mutex::new(None),
            shell_ext_stop: Mutex::new(None),
            shell_ext,
            own_window,
            auto_auth: false,
        }
    }

    /// Attempt to reserve a new authorization epoch at `now`, respecting in-flight state,
    /// readiness, and retry cooldown/backoff.
    fn try_reserve_auth_epoch(&self, now: Instant) -> Option<u64> {
        let mut s = self.shared.state.lock().unwrap();
        if s.auth_in_flight || (s.screen_ready && s.input_ready) {
            return None;
        }
        if !s.backoff.can_attempt(now) {
            return None;
        }
        s.auth_in_flight = true;
        s.epoch = s.epoch.wrapping_add(1);
        Some(s.epoch)
    }

    /// Start background Portal authorization if not already in flight, ready, or in cooldown.
    pub fn trigger_auth(&self) {
        if !self.auto_auth {
            return;
        }
        let Some(epoch) = self.try_reserve_auth_epoch(Instant::now()) else {
            return;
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
        on_closed_shared.invalidate_epoch(
            epoch,
            "Portal session closed by user or compositor",
            true,
        );
    });

    match portal::open_session_with_token_path(shared.token_path.as_deref(), on_closed) {
        Ok((session, closed_flag)) => {
            shared.cache.set_logical_size(session.logical_size);
            shared.cache.set_position(session.position);

            let input_impl: Arc<dyn PortalInput> = Arc::new(DbusPortalInput::new(
                session.conn.clone(),
                session.session_handle.clone(),
                session.stream_node_id,
                closed_flag.clone(),
            ));

            // Mark input ready immediately once RemoteDesktop.Start succeeded.
            {
                let mut s = shared.state.lock().unwrap();
                if s.epoch != epoch {
                    s.auth_in_flight = false;
                    closed_flag.store(true, Ordering::SeqCst);
                    portal::close_session(&session.conn, &session.session_handle);
                    return;
                }
                s.input_ready = session.has_input;
                s.active_input = session.has_input.then_some(input_impl);
                s.active_session = Some((session.conn.clone(), session.session_handle.clone()));
                s.active_closed_flag = Some(closed_flag.clone());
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
                err_shared.invalidate_epoch(epoch, "PipeWire stream disconnected", false);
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
                        s.backoff.record_success();
                    } else {
                        s.auth_in_flight = false;
                        drop(capture);
                    }
                }
                Err(e) => {
                    eprintln!("kalino-agent: failed to start PipeWire capture: {e}");
                    let session_to_close = {
                        let mut s = shared.state.lock().unwrap();
                        s.auth_in_flight = false;
                        s.backoff.record_failed(Instant::now());
                        if s.epoch == epoch {
                            s.screen_ready = false;
                            s.input_ready = false;
                            s.active_input = None;
                            s.last_error = Some(e);
                            if let Some(flag) = s.active_closed_flag.take() {
                                flag.store(true, Ordering::SeqCst);
                            }
                            s.active_session.take()
                        } else {
                            None
                        }
                    };
                    if let Some((conn, handle)) = session_to_close {
                        portal::close_session(&conn, &handle);
                    }
                }
            }
        }
        Err(PortalError::Cancelled) => {
            eprintln!("kalino-agent: Wayland Portal authorization cancelled by user");
            let mut s = shared.state.lock().unwrap();
            s.auth_in_flight = false;
            s.backoff.record_cancelled(Instant::now());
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
            s.backoff.record_failed(Instant::now());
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

    fn observed(&self, generation: u64) {
        self.shared.observed.store(generation, Ordering::SeqCst);
    }

    fn check_input(&self, generation: u64) -> Result<(), Error> {
        if self.generation() != generation {
            return unable("Wayland Portal session interrupted; observe again");
        }
        self.shared.check_observed()
    }

    fn watch(&self, agent: Arc<Agent>) {
        agent.hand.hearing();
        self.shared.set_agent(agent);
        if self.auto_auth {
            let mut slot = self.shortcuts.lock().unwrap();
            if slot.is_none() {
                let shared = self.shared.clone();
                *slot = Some(GlobalShortcutsHandle::start(Arc::new(move || {
                    shared.on_shortcut_activated();
                })));
            }
            drop(slot);

            let mut ext_slot = self.shell_ext_stop.lock().unwrap();
            if ext_slot.is_none() {
                let shared = self.shared.clone();
                *ext_slot = Some(ShellExtStopHandle::start(Arc::new(move || {
                    shared.on_shortcut_activated();
                })));
            }
        }
    }

    fn set_active(&self, active: bool) {
        self.shared.esc_capture.set_run_active(active);
    }

    fn watch_own_window(&self) {
        self.own_window.request(Layout::Panel);
    }

    fn watch_own_window_for_layout(&self, layout: Layout) {
        self.own_window.request(layout);
    }

    fn redraws(&self) -> Option<Arc<Redraws>> {
        Some(self.shared.cache.redraws.clone())
    }

    fn screen_size(&self) -> (f64, f64, f64) {
        self.shared.cache.screen_size()
    }

    fn screen_origin(&self) -> (i32, i32) {
        self.shared.cache.screen_origin()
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
        self.shared.check_observed()?;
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
        let _esc_guard = if input::action_injects_escape(action) {
            self.shared.esc_capture.suspend_for_self_escape()
        } else {
            None
        };
        input::perform(action, portal.as_ref(), &self.pointer, (w, h))?;
        if action.kind == "click" {
            if let Some((x, y)) = action.point() {
                let (ox, oy) = self.screen_origin();
                let gx = (x.round() as i32).saturating_add(ox);
                let gy = (y.round() as i32).saturating_add(oy);
                let _ = self.shell_ext.show_click_ring(gx, gy);
            }
        }
        Ok(())
    }

    fn has_window_geometry(&self) -> bool {
        self.shell_ext.is_available()
    }

    fn windows(&self) -> Vec<Value> {
        self.shell_ext.windows(self.screen_origin())
    }

    fn focus(&self) -> (String, String) {
        self.shell_ext.focus()
    }

    fn activate(&self, target: &str) -> Result<(), Error> {
        self.shell_ext.activate(target)
    }

    fn health(&self) -> BackendHealth {
        self.shared.state.lock().unwrap().health()
    }
}

impl Drop for WaylandBackend {
    fn drop(&mut self) {
        self.own_window.stop();
        self.shared.esc_capture.release_immediate();
        if let Some(shortcuts) = self.shortcuts.lock().unwrap().take() {
            shortcuts.close();
        }
        if let Some(shell_ext_stop) = self.shell_ext_stop.lock().unwrap().take() {
            shell_ext_stop.close();
        }
        let (capture, session, closed_flag) = {
            let mut s = self.shared.state.lock().unwrap();
            // Advance epoch so any late Session::Closed signal cannot clear restore_token.
            s.epoch = s.epoch.wrapping_add(1);
            (
                s.capture.take(),
                s.active_session.take(),
                s.active_closed_flag.take(),
            )
        };
        if let Some(flag) = closed_flag {
            flag.store(true, Ordering::SeqCst);
        }
        drop(capture);
        if let Some((conn, handle)) = session {
            portal::close_session(&conn, &handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::Linux;
    use kalino_agent_core::wire::Json;
    use serde_json::json;
    use std::time::{SystemTime, UNIX_EPOCH};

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

    fn unique_token_path(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir()
            .join(format!("kalino-wayland-mod-{tag}-{}-{nanos}", std::process::id()))
            .join(token::RESTORE_TOKEN_FILE)
    }

    fn make_ready_backend(token_path: PathBuf) -> (Arc<WaylandBackend>, u64) {
        let backend = Arc::new(WaylandBackend::new_detached_with_token_path(token_path));
        let epoch = {
            let mut s = backend.shared.state.lock().unwrap();
            s.epoch = 1;
            s.screen_ready = true;
            s.input_ready = true;
            s.active_input = Some(Arc::new(NoopPortal));
            s.epoch
        };
        backend.shared.cache.set_logical_size(Some((1920, 1080)));
        let frame = Frame::new(4, 2, vec![128u8; 4 * 2 * 4]).unwrap();
        backend.shared.cache.update_frame(frame);
        (backend, epoch)
    }

    #[test]
    fn health_transitions_from_pending_to_ready_and_revoked_on_session_close() {
        let token_path = unique_token_path("health");
        let backend = WaylandBackend::new_detached_with_token_path(token_path.clone());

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
        backend.shared.invalidate_epoch(epoch, "Closed by user", true);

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
        backend.shared.invalidate_epoch(epoch, "stale close", true);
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

    #[test]
    fn auth_backoff_applies_cancelled_cooldown_exponential_failure_and_resets_on_success() {
        let mut backoff = AuthBackoff::default();
        let t0 = Instant::now();
        assert!(backoff.can_attempt(t0));

        // Cancelled applies CANCELLED_COOLDOWN.
        let cd = backoff.record_cancelled(t0);
        assert_eq!(cd, CANCELLED_COOLDOWN);
        assert!(!backoff.can_attempt(t0 + Duration::from_secs(1)));
        assert!(!backoff.can_attempt(t0 + CANCELLED_COOLDOWN - Duration::from_millis(1)));
        assert!(backoff.can_attempt(t0 + CANCELLED_COOLDOWN));

        // Failed applies exponential backoff capped at FAILED_BACKOFF_MAX.
        let t1 = t0 + CANCELLED_COOLDOWN;
        let d1 = backoff.record_failed(t1);
        assert_eq!(d1, Duration::from_secs(2));
        assert!(!backoff.can_attempt(t1 + Duration::from_secs(1)));
        assert!(backoff.can_attempt(t1 + Duration::from_secs(2)));

        let t2 = t1 + d1;
        let d2 = backoff.record_failed(t2);
        assert_eq!(d2, Duration::from_secs(4));

        let t3 = t2 + d2;
        let d3 = backoff.record_failed(t3);
        assert_eq!(d3, Duration::from_secs(8));

        let t4 = t3 + d3;
        let d4 = backoff.record_failed(t4);
        assert_eq!(d4, Duration::from_secs(16));

        let t5 = t4 + d4;
        let d5 = backoff.record_failed(t5);
        assert_eq!(d5, Duration::from_secs(32));

        let t6 = t5 + d5;
        let d6 = backoff.record_failed(t6);
        assert_eq!(d6, FAILED_BACKOFF_MAX);

        let t7 = t6 + d6;
        let d7 = backoff.record_failed(t7);
        assert_eq!(d7, FAILED_BACKOFF_MAX);

        // Success resets cooldown and consecutive failure exponent.
        backoff.record_success();
        assert!(backoff.can_attempt(t7));
        let d_after_reset = backoff.record_failed(t7);
        assert_eq!(d_after_reset, FAILED_BACKOFF_INITIAL);

        // Verify try_reserve_auth_epoch respects backoff window.
        let backend = WaylandBackend::new_detached();
        {
            let mut s = backend.shared.state.lock().unwrap();
            s.backoff.record_cancelled(t0);
        }
        assert!(backend.try_reserve_auth_epoch(t0 + Duration::from_secs(5)).is_none());
        let reserved = backend.try_reserve_auth_epoch(t0 + CANCELLED_COOLDOWN);
        assert!(reserved.is_some());
        // Cannot reserve again while in flight.
        assert!(backend.try_reserve_auth_epoch(t0 + CANCELLED_COOLDOWN).is_none());
    }

    #[test]
    fn session_closed_revocation_clears_restore_token_while_drop_preserves_it() {
        let token_path = unique_token_path("revocation");
        token::save_to(&token_path, "persisted-token-xyz").unwrap();

        // Normal Drop must NOT delete the saved restore_token.
        {
            let (backend, _epoch) = make_ready_backend(token_path.clone());
            drop(backend);
        }
        assert_eq!(
            token::load_from(&token_path).as_deref(),
            Some("persisted-token-xyz")
        );

        // User-revoked Session::Closed MUST delete the saved restore_token.
        let (backend, epoch) = make_ready_backend(token_path.clone());
        backend
            .shared
            .invalidate_epoch(epoch, "Portal session closed by user", true);
        assert_eq!(token::load_from(&token_path), None);

        if let Some(dir) = token_path.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn watch_notifies_agent_on_session_closed_pipewire_error_and_global_shortcut() {
        let token_path = unique_token_path("takeover");
        token::save_to(&token_path, "valid-token").unwrap();

        let (backend, epoch) = make_ready_backend(token_path.clone());
        let linux = Arc::new(Linux::new(backend.clone()));
        let agent = Agent::new(linux);
        backend.watch(agent.clone());

        // watch() enables /esc hearing immediately.
        let esc0 = agent.hand.wait_escapes(0, 0.0);
        assert_eq!(esc0["escapes"], json!(0));
        let user0 = agent.hand.wait(0, 0.0);
        assert_eq!(user0["moves"], json!(0));
        assert_eq!(user0["presses"], json!(0));

        let g0 = backend.generation();
        backend.observed(g0);
        assert!(backend.check_input(g0).is_ok());

        // 1. GlobalShortcuts activation bumps generation and notifies Agent via hand.escaped
        //    WITHOUT tearing down the ScreenCast/RemoteDesktop Portal session or token.
        backend.shared.on_shortcut_activated();
        let g1 = backend.generation();
        assert_eq!(g1, g0 + 1);

        // Both stale generation and unobserved new generation must fail check_input and perform.
        assert!(backend.check_input(g0).is_err());
        assert!(backend.check_input(g1).is_err());
        let move_action =
            Action::new("move", "", Json::from_iter([("x".into(), json!(20)), ("y".into(), json!(30))]));
        assert!(backend.perform(&move_action).is_err());

        // Agent's /esc counter incremented immediately.
        let esc1 = agent.hand.wait_escapes(0, 0.0);
        assert_eq!(esc1["escapes"], json!(1));

        // Portal screen/input session and restore_token remain completely intact.
        let h_after_shortcut = backend.health();
        assert!(h_after_shortcut.screen);
        assert!(h_after_shortcut.input_ready);
        assert!(h_after_shortcut.missing.is_empty());
        assert!(backend.grab().is_ok());
        assert_eq!(token::load_from(&token_path).as_deref(), Some("valid-token"));

        // After a fresh observation, check_input and perform succeed again on the same session.
        backend.observed(g1);
        assert!(backend.check_input(g1).is_ok());
        assert!(backend.perform(&move_action).is_ok());

        // 2. Session::Closed bumps generation, marks permissions missing, clears token,
        //    and notifies Agent via hand.moved(true).
        backend
            .shared
            .invalidate_epoch(epoch, "Portal session closed by user", true);
        let g2 = backend.generation();
        assert_eq!(g2, g1 + 1);
        assert!(backend.check_input(g1).is_err());
        assert!(backend.check_input(g2).is_err());

        let user1 = agent.hand.wait(0, 0.0);
        assert_eq!(user1["moves"], json!(1));
        assert_eq!(user1["presses"], json!(1));

        let h_after_close = backend.health();
        assert!(!h_after_close.screen);
        assert!(!h_after_close.input_ready);
        assert_eq!(h_after_close.missing, vec!["screen", "input"]);
        assert_eq!(token::load_from(&token_path), None);

        // 3. PipeWire disconnect also notifies Agent via hand.moved(true) and invalidates session.
        let epoch2 = {
            let mut s = backend.shared.state.lock().unwrap();
            s.screen_ready = true;
            s.input_ready = true;
            s.active_input = Some(Arc::new(NoopPortal));
            s.epoch
        };
        backend
            .shared
            .invalidate_epoch(epoch2, "PipeWire stream disconnected", false);
        let user2 = agent.hand.wait(1, 0.0);
        assert_eq!(user2["moves"], json!(2));
        assert_eq!(user2["presses"], json!(2));
        assert!(!backend.health().screen);

        if let Some(dir) = token_path.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    struct MockExt {
        fail_ring: AtomicBool,
        focused: Mutex<Vec<u32>>,
        rings: Mutex<Vec<(i32, i32)>>,
        active_calls: Mutex<Vec<bool>>,
    }

    impl shell_ext::ShellExtClient for MockExt {
        fn name_has_owner(&self) -> Result<bool, String> {
            Ok(true)
        }
        fn list_windows(&self) -> Result<String, String> {
            Ok(r#"[
                {"id": 7, "title": "Editor", "wm_class": "Code", "pid": 111, "x": 2020, "y": 50, "width": 900, "height": 700, "focused": true, "minimized": false, "above": false},
                {"id": 8, "title": "Browser", "wm_class": "firefox", "pid": 222, "x": 1920, "y": 0, "width": 1920, "height": 1080, "focused": false, "minimized": false, "above": false}
            ]"#.to_string())
        }
        fn focus_window(&self, id: u32) -> Result<bool, String> {
            self.focused.lock().unwrap().push(id);
            Ok(true)
        }
        fn set_above(&self, _id: u32, _above: bool) -> Result<bool, String> {
            Ok(true)
        }
        fn get_work_area(&self, _id: u32) -> Result<(i32, i32, i32, i32), String> {
            Ok((0, 32, 1920, 1048))
        }
        fn move_window(&self, _id: u32, _x: i32, _y: i32) -> Result<bool, String> {
            Ok(true)
        }
        fn show_click_ring(&self, x: i32, y: i32) -> Result<bool, String> {
            if self.fail_ring.load(Ordering::SeqCst) {
                return Err("ring error".to_string());
            }
            self.rings.lock().unwrap().push((x, y));
            Ok(true)
        }
        fn set_active(&self, active: bool) -> Result<bool, String> {
            self.active_calls.lock().unwrap().push(active);
            Ok(true)
        }
    }

    #[test]
    fn wayland_backend_bridges_shell_extension_geometry_focus_activate_and_click_ring() {
        let mock = Arc::new(MockExt {
            fail_ring: AtomicBool::new(false),
            focused: Mutex::new(Vec::new()),
            rings: Mutex::new(Vec::new()),
            active_calls: Mutex::new(Vec::new()),
        });
        let bridge = Arc::new(ShellExtBridge::with_client(
            mock.clone(),
            Duration::from_secs(5),
            Duration::from_secs(2),
            true,
        ));
        let backend = WaylandBackend::new_detached_with_shell_ext(bridge);
        {
            let mut s = backend.shared.state.lock().unwrap();
            s.screen_ready = true;
            s.input_ready = true;
            s.active_input = Some(Arc::new(NoopPortal));
        }
        backend.shared.cache.set_logical_size(Some((1920, 1080)));
        backend.shared.cache.set_position((1920, 0));

        assert!(backend.has_window_geometry());

        // windows() subtracts screen_origin() (1920, 0) from global extension rects.
        let wins = backend.windows();
        assert_eq!(wins.len(), 2);
        assert_eq!(wins[0]["id"], "0x00000007");
        assert_eq!(wins[0]["x"], 100);
        assert_eq!(wins[0]["y"], 50);
        assert_eq!(wins[1]["id"], "0x00000008");
        assert_eq!(wins[1]["x"], 0);

        // focus() and activate() delegate to the extension.
        assert_eq!(backend.focus(), ("0x00000007".to_string(), "Code".to_string()));
        backend.activate("firefox").unwrap();
        assert_eq!(*mock.focused.lock().unwrap(), vec![8]);

        // perform(click) sends ShowClickRing in global coordinates (point + screen_origin).
        let click = Action::new(
            "click",
            "",
            Json::from_iter([("x".into(), json!(150)), ("y".into(), json!(220))]),
        );
        backend.perform(&click).unwrap();
        assert_eq!(*mock.rings.lock().unwrap(), vec![(2070, 220)]);

        // A failure in ShowClickRing must never cause perform(click) to fail.
        mock.fail_ring.store(true, Ordering::SeqCst);
        assert!(backend.perform(&click).is_ok());
    }

    #[test]
    fn wayland_backend_without_extension_degrades_cleanly_to_portal_mode() {
        let backend = WaylandBackend::new_detached();
        assert!(!backend.has_window_geometry());
        assert!(backend.windows().is_empty());
        assert_eq!(backend.focus(), (String::new(), String::new()));
        assert!(backend.activate("firefox").is_err());
    }

    #[test]
    fn dynamic_esc_capture_tracks_agent_active_state_self_escape_double_esc_and_drop() {
        use kalino_agent_core::http::Request;
        use std::collections::HashMap;

        let mock = Arc::new(MockExt {
            fail_ring: AtomicBool::new(false),
            focused: Mutex::new(Vec::new()),
            rings: Mutex::new(Vec::new()),
            active_calls: Mutex::new(Vec::new()),
        });
        let bridge = Arc::new(ShellExtBridge::with_client(
            mock.clone(),
            Duration::from_secs(5),
            Duration::from_secs(2),
            true,
        ));
        let backend = Arc::new(WaylandBackend::new_detached_with_shell_ext(bridge));
        {
            let mut s = backend.shared.state.lock().unwrap();
            s.screen_ready = true;
            s.input_ready = true;
            s.active_input = Some(Arc::new(NoopPortal));
        }
        backend.shared.cache.set_logical_size(Some((1920, 1080)));
        let linux = Arc::new(Linux::new(backend.clone()));
        let agent = Agent::new(linux);
        backend.watch(agent.clone());

        let post_show = |body: serde_json::Value| {
            agent.handle(Request {
                method: "POST".into(),
                path: "/show".into(),
                query: HashMap::new(),
                body: body.to_string().into_bytes(),
                headers: HashMap::new(),
            });
        };

        // Initially idle: no SetActive calls yet.
        assert!(mock.active_calls.lock().unwrap().is_empty());

        // 1. Acting turns dynamic Esc capture ON; repeated Acting is deduplicated.
        post_show(json!({"state": "Acting", "status": "Acting", "label": "Click Save"}));
        post_show(json!({"state": "Acting", "status": "Acting", "label": "Click OK"}));
        assert_eq!(*mock.active_calls.lock().unwrap(), vec![true]);

        // 2. Self-injected Escape suspends capture during perform and restores it afterwards.
        let esc_action = Action::new("keys", "", Json::from_iter([("combo".into(), json!("esc"))]));
        backend.perform(&esc_action).unwrap();
        assert_eq!(*mock.active_calls.lock().unwrap(), vec![true, false, true]);

        // 3. Normal transition to Done releases capture immediately (no recent user Esc).
        post_show(json!({"state": "Done", "status": "Done"}));
        assert_eq!(*mock.active_calls.lock().unwrap(), vec![true, false, true, false]);

        // 4. Double-Esc within Hand::TWICE: first Esc + immediate Stopped keeps capture armed
        //    during the grace window, and second Esc increments `twice` and releases capture.
        mock.active_calls.lock().unwrap().clear();
        post_show(json!({"state": "Acting", "status": "Acting"}));
        assert_eq!(*mock.active_calls.lock().unwrap(), vec![true]);

        backend.shared.on_shortcut_activated();
        post_show(json!({"state": "Stopped", "status": "Stopped"}));
        // Still armed during grace window so the second Esc is captured.
        assert_eq!(*mock.active_calls.lock().unwrap(), vec![true]);

        backend.shared.on_shortcut_activated();
        // Second Esc completes the pair and releases capture immediately.
        assert_eq!(*mock.active_calls.lock().unwrap(), vec![true, false]);
        let esc = agent.hand.wait_escapes(0, 0.0);
        assert_eq!(esc["escapes"], json!(2));
        assert_eq!(esc["twice"], json!(1));

        // 5. Single Esc + Stopped releases automatically after the grace window expires.
        mock.active_calls.lock().unwrap().clear();
        post_show(json!({"state": "Choose", "status": "Choose"}));
        assert_eq!(*mock.active_calls.lock().unwrap(), vec![true]);
        backend.shared.on_shortcut_activated();
        post_show(json!({"state": "Paused", "status": "Paused"}));
        assert_eq!(*mock.active_calls.lock().unwrap(), vec![true]);
        let deadline = Instant::now() + Duration::from_secs(1);
        while mock.active_calls.lock().unwrap().len() < 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(*mock.active_calls.lock().unwrap(), vec![true, false]);

        // 6. Dropping Agent while active releases capture immediately via Drop.
        mock.active_calls.lock().unwrap().clear();
        post_show(json!({"state": "Acting", "status": "Acting"}));
        assert_eq!(*mock.active_calls.lock().unwrap(), vec![true]);
        // Clear backend's strong ref to agent so dropping `agent` triggers Agent::drop.
        *backend.shared.agent.lock().unwrap() = None;
        drop(agent);
        assert_eq!(*mock.active_calls.lock().unwrap(), vec![true, false]);

        // 7. Dropping WaylandBackend directly while active also releases immediately.
        mock.active_calls.lock().unwrap().clear();
        backend.set_active(true);
        assert_eq!(*mock.active_calls.lock().unwrap(), vec![true]);
        drop(backend);
        assert_eq!(*mock.active_calls.lock().unwrap(), vec![true, false]);
    }

    fn make_shell_window(
        id: u32,
        title: &str,
        wm_class: &str,
        pid: u32,
        width: i32,
        height: i32,
        above: bool,
    ) -> ShellWindow {
        ShellWindow {
            id,
            title: title.to_string(),
            wm_class: wm_class.to_string(),
            pid,
            x: 0,
            y: 0,
            width,
            height,
            focused: false,
            minimized: false,
            above,
        }
    }

    #[test]
    fn find_own_window_matches_pid_prefers_title_and_area_and_handles_pid_zero_fallback() {
        // 1. Primary PID match prefers "Kalino" title and largest area, ignoring other PIDs.
        let wins = vec![
            make_shell_window(1, "Kalino", "firefox", 9999, 1920, 1080, false),
            make_shell_window(2, "Tooltip", "kalino-agent", 4242, 120, 40, false),
            make_shell_window(3, "Kalino", "kalino-agent", 4242, 360, 700, false),
            make_shell_window(4, "Kalino", "kalino-agent", 4242, 200, 100, false),
        ];
        let found = find_own_window(&wins, 4242).expect("should find own PID window");
        assert_eq!(found.id, 3);

        // 2. When no window has own_pid, never match another process's non-zero PID even if titled "Kalino".
        let other_only = vec![
            make_shell_window(10, "Kalino", "firefox", 9999, 1920, 1080, false),
            make_shell_window(11, "Kalino", "kalino-agent", 8888, 360, 700, false),
        ];
        assert!(find_own_window(&other_only, 4242).is_none());

        // 3. Fallback when compositor reports pid == 0: matches Kalino wm_class or empty wm_class + "Kalino" title.
        let pid_zero = vec![
            make_shell_window(20, "Kalino", "firefox", 0, 1920, 1080, false),
            make_shell_window(21, "Kalino", "kalino-agent", 0, 360, 700, false),
        ];
        assert_eq!(find_own_window(&pid_zero, 4242).map(|w| w.id), Some(21));

        let empty_class = vec![make_shell_window(22, "Kalino", "", 0, 360, 700, false)];
        assert_eq!(find_own_window(&empty_class, 4242).map(|w| w.id), Some(22));
    }

    #[test]
    fn compute_window_position_docks_panel_and_centers_window_across_monitors() {
        // Primary monitor with 32px GNOME top bar.
        assert_eq!(
            compute_window_position(Layout::Panel, (0, 32, 1920, 1048), (360, 734)),
            (1544, 137)
        );
        assert_eq!(
            compute_window_position(Layout::Window, (0, 32, 1920, 1048), (820, 720)),
            (550, 196)
        );

        // Secondary monitor to the right (positive origin).
        assert_eq!(
            compute_window_position(Layout::Panel, (1920, 0, 1920, 1080), (360, 756)),
            (3464, 108)
        );

        // Left-of-primary monitor (negative origin).
        assert_eq!(
            compute_window_position(Layout::Panel, (-1920, 0, 1920, 1080), (360, 756)),
            (-376, 108)
        );

        // Tiny monitor clamps cleanly to work area origin.
        assert_eq!(
            compute_window_position(Layout::Panel, (0, 24, 320, 480), (360, 500)),
            (0, 24)
        );
    }

    struct DynamicOwnWindowExt {
        owned: AtomicBool,
        windows_json: Mutex<String>,
        work_area: Mutex<Result<(i32, i32, i32, i32), String>>,
        above_calls: Mutex<Vec<(u32, bool)>>,
        move_calls: Mutex<Vec<(u32, i32, i32)>>,
        list_calls: AtomicUsize,
    }

    impl DynamicOwnWindowExt {
        fn new(windows_json: &str) -> Self {
            Self {
                owned: AtomicBool::new(true),
                windows_json: Mutex::new(windows_json.to_string()),
                work_area: Mutex::new(Ok((0, 32, 1920, 1048))),
                above_calls: Mutex::new(Vec::new()),
                move_calls: Mutex::new(Vec::new()),
                list_calls: AtomicUsize::new(0),
            }
        }
    }

    impl shell_ext::ShellExtClient for DynamicOwnWindowExt {
        fn name_has_owner(&self) -> Result<bool, String> {
            Ok(self.owned.load(Ordering::SeqCst))
        }
        fn list_windows(&self) -> Result<String, String> {
            self.list_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.windows_json.lock().unwrap().clone())
        }
        fn focus_window(&self, _id: u32) -> Result<bool, String> {
            Ok(true)
        }
        fn set_above(&self, id: u32, above: bool) -> Result<bool, String> {
            self.above_calls.lock().unwrap().push((id, above));
            Ok(true)
        }
        fn get_work_area(&self, _id: u32) -> Result<(i32, i32, i32, i32), String> {
            self.work_area.lock().unwrap().clone()
        }
        fn move_window(&self, id: u32, x: i32, y: i32) -> Result<bool, String> {
            self.move_calls.lock().unwrap().push((id, x, y));
            Ok(true)
        }
        fn show_click_ring(&self, _x: i32, _y: i32) -> Result<bool, String> {
            Ok(true)
        }
        fn set_active(&self, _active: bool) -> Result<bool, String> {
            Ok(true)
        }
    }

    #[test]
    fn watch_own_window_deduplicates_threads_sets_above_and_positions_across_layouts() {
        let mock = Arc::new(DynamicOwnWindowExt::new("[]"));
        let bridge = Arc::new(ShellExtBridge::with_client(
            mock.clone(),
            Duration::from_secs(5),
            Duration::from_secs(2),
            true,
        ));
        let backend = WaylandBackend::new_detached_with_shell_ext_and_pid(bridge, 4242);

        // Burst of repeated show calls while the window has not yet appeared must spawn only 1 thread.
        for _ in 0..10 {
            backend.watch_own_window();
        }
        assert_eq!(backend.own_window.spawns.load(Ordering::SeqCst), 1);

        // Window appears after a brief delay.
        std::thread::sleep(Duration::from_millis(20));
        *mock.windows_json.lock().unwrap() = r#"[
            {"id": 99, "title": "Kalino", "wm_class": "kalino-agent", "pid": 4242, "x": 100, "y": 100, "width": 360, "height": 734, "focused": true, "minimized": false, "above": false}
        ]"#
        .to_string();

        let deadline = Instant::now() + Duration::from_secs(1);
        while mock.move_calls.lock().unwrap().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(*mock.above_calls.lock().unwrap(), vec![(99, true)]);
        assert_eq!(*mock.move_calls.lock().unwrap(), vec![(99, 1544, 137)]);

        // Wait for the watcher thread to finish cleanly.
        let deadline = Instant::now() + Duration::from_secs(1);
        while backend.own_window.state.lock().unwrap().in_flight && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }

        // Repeated show for the same visible (id=99, Panel) with above=true must NOT yank its position.
        *mock.windows_json.lock().unwrap() = r#"[
            {"id": 99, "title": "Kalino", "wm_class": "kalino-agent", "pid": 4242, "x": 400, "y": 200, "width": 360, "height": 734, "focused": true, "minimized": false, "above": true}
        ]"#
        .to_string();
        backend.watch_own_window_for_layout(Layout::Panel);
        let deadline = Instant::now() + Duration::from_secs(1);
        while backend.own_window.state.lock().unwrap().in_flight && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(mock.above_calls.lock().unwrap().len(), 1);
        assert_eq!(mock.move_calls.lock().unwrap().len(), 1);

        // Switching to Layout::Window clears always-on-top and centers the window.
        *mock.windows_json.lock().unwrap() = r#"[
            {"id": 99, "title": "Kalino", "wm_class": "kalino-agent", "pid": 4242, "x": 400, "y": 200, "width": 820, "height": 720, "focused": true, "minimized": false, "above": true}
        ]"#
        .to_string();
        backend.watch_own_window_for_layout(Layout::Window);
        let deadline = Instant::now() + Duration::from_secs(1);
        while mock.move_calls.lock().unwrap().len() < 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(*mock.above_calls.lock().unwrap(), vec![(99, true), (99, false)]);
        assert_eq!(
            *mock.move_calls.lock().unwrap(),
            vec![(99, 1544, 137), (99, 550, 196)]
        );
    }

    #[test]
    fn watch_own_window_degrades_gracefully_without_extension_and_falls_back_to_screen_size() {
        // 1. Absent extension exits immediately without polling ListWindows.
        let absent = Arc::new(DynamicOwnWindowExt::new("[]"));
        absent.owned.store(false, Ordering::SeqCst);
        let absent_bridge = Arc::new(ShellExtBridge::with_client(
            absent.clone(),
            Duration::from_secs(5),
            Duration::from_secs(2),
            true,
        ));
        let backend_absent =
            WaylandBackend::new_detached_with_shell_ext_and_pid(absent_bridge, 4242);
        backend_absent.watch_own_window();
        let deadline = Instant::now() + Duration::from_secs(1);
        while backend_absent.own_window.state.lock().unwrap().in_flight
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!backend_absent.own_window.state.lock().unwrap().in_flight);
        assert_eq!(absent.list_calls.load(Ordering::SeqCst), 0);

        // 2. Older extension lacking GetWorkArea falls back to FrameCache screen_origin + screen_size.
        let older = Arc::new(DynamicOwnWindowExt::new(
            r#"[{"id": 55, "title": "Kalino", "wm_class": "kalino-agent", "pid": 4242, "x": 0, "y": 0, "width": 360, "height": 756, "focused": true, "minimized": false, "above": false}]"#,
        ));
        *older.work_area.lock().unwrap() =
            Err("org.freedesktop.DBus.Error.UnknownMethod: No such method 'GetWorkArea'".into());
        let older_bridge = Arc::new(ShellExtBridge::with_client(
            older.clone(),
            Duration::from_secs(5),
            Duration::from_secs(2),
            true,
        ));
        let backend_older =
            WaylandBackend::new_detached_with_shell_ext_and_pid(older_bridge, 4242);
        backend_older.shared.cache.set_logical_size(Some((1920, 1080)));
        backend_older.shared.cache.set_position((1920, 0));

        backend_older.watch_own_window();
        let deadline = Instant::now() + Duration::from_secs(1);
        while older.move_calls.lock().unwrap().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(*older.above_calls.lock().unwrap(), vec![(55, true)]);
        assert_eq!(*older.move_calls.lock().unwrap(), vec![(55, 3464, 108)]);
    }
}
