//! Display and input backend boundary for the Linux agent.
//!
//! Implementations provide screen capture, input injection, optional global window geometry/stacking,
//! and readiness/permission reporting so X11 and Wayland backends share the same `Desktop` shell,
//! AT-SPI2 accessibility layer, and application launcher.

use kalino_agent_core::{
    action::Action,
    agent::Agent,
    frame::Frame,
    rest::Redraws,
    window::Layout,
    wire::{unable, Error},
};
use serde_json::Value;
use std::sync::Arc;

/// The graphical session kind detected from the environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Session {
    X11,
    Wayland,
}

impl Session {
    /// Detect the active Linux graphical session from standard environment variables.
    pub fn detect() -> Self {
        Self::from_env(
            std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
            std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
            std::env::var("DISPLAY").ok().as_deref(),
        )
    }

    /// Determine session kind from `XDG_SESSION_TYPE`, `WAYLAND_DISPLAY`, and `DISPLAY`.
    pub fn from_env(
        xdg_session_type: Option<&str>,
        wayland_display: Option<&str>,
        display: Option<&str>,
    ) -> Self {
        if xdg_session_type.is_some_and(|v| v.eq_ignore_ascii_case("wayland")) {
            return Self::Wayland;
        }
        if xdg_session_type.is_some_and(|v| v.eq_ignore_ascii_case("x11")) {
            return Self::X11;
        }
        let has_wayland = wayland_display.is_some_and(|v| !v.is_empty());
        let has_x11 = display.is_some_and(|v| !v.is_empty());
        if has_wayland && !has_x11 {
            Self::Wayland
        } else {
            Self::X11
        }
    }
}

/// Backend readiness and permission state reported via `/health`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendHealth {
    /// Name of the input mechanism (e.g. `"xtest"` on X11, `"portal"` on Wayland).
    pub input: &'static str,
    /// Whether screen capture is ready/permitted.
    pub screen: bool,
    /// Whether input injection is ready/permitted.
    pub input_ready: bool,
    /// Names of missing permissions or capabilities, if any.
    pub missing: Vec<String>,
}

/// Abstraction over a Linux display/input backend (X11 now, Wayland in Phase 2).
///
/// Default implementations reflect Wayland MVP constraints where global window stacking,
/// click-through/click-ring overlays, and own-window pointer tracking may not be available.
pub trait Backend: Send + Sync {
    /// Input takeover generation counter.
    fn generation(&self) -> u64 {
        0
    }

    /// Record the generation observed by the latest screenshot.
    fn observed(&self, _generation: u64) {}

    /// Verify that user takeover has not invalidated actions since `generation`.
    fn check_input(&self, _generation: u64) -> Result<(), Error> {
        Ok(())
    }

    /// Start background input takeover / signal monitoring for the agent.
    fn watch(&self, _agent: Arc<Agent>) {}

    /// Register a callback invoked when a global show/hide window toggle shortcut triggers.
    /// The argument is `Some(true)` when the backend knows the window is not visible on the
    /// active workspace (e.g. minimized externally) and must be shown, or `None` for normal toggle.
    /// No-op on backends without a global window toggle shortcut.
    fn on_toggle_window(&self, _callback: Arc<dyn Fn(Option<bool>) + Send + Sync>) {}

    /// Notify the backend when an agent run becomes active (acting/choosing) or returns to idle.
    /// No-op on backends that do not dynamically toggle global single-key Esc capture.
    fn set_active(&self, _active: bool) {}

    /// Track the agent's own floating window once shown so pointer activity over it does not
    /// trigger user takeover. No-op on backends without global window tracking.
    fn watch_own_window(&self) {}

    /// Track the agent's own window once shown in a specific layout (`Panel` or `Window`).
    /// Defaults to calling `watch_own_window()`.
    fn watch_own_window_for_layout(&self, _layout: Layout) {
        self.watch_own_window();
    }

    /// Damage/redraw notification stream, if supported by the backend.
    fn redraws(&self) -> Option<Arc<Redraws>> {
        None
    }

    /// Screen dimensions in logical units `(width, height, scale)`.
    fn screen_size(&self) -> (f64, f64, f64);

    /// Top-left origin offset `(x, y)` of this display in global logical desktop coordinates.
    /// Defaults to `(0, 0)` for single-monitor setups and X11.
    fn screen_origin(&self) -> (i32, i32) {
        (0, 0)
    }

    /// Capture the current screen frame.
    fn grab(&self) -> Result<Frame, Error>;

    /// Compose the frame for transmission (e.g. cursor overlay if applicable, and resizing to `width`).
    fn compose(&self, frame: &Frame, width: usize) -> Result<Frame, Error>;

    /// Execute a low-level input action (pointer, keyboard, scroll, etc.).
    /// Backend-specific mechanics (click-through shapes, keymap lending, click ring, pointer
    /// queries, and active-window checks) remain encapsulated inside the backend implementation.
    fn perform(&self, action: &Action) -> Result<(), Error>;

    /// Whether this backend provides global window stacking and geometry via `windows()`/`focus()`/`activate()`.
    fn has_window_geometry(&self) -> bool {
        false
    }

    /// Global top-level windows ordered front to back, when supported (`has_window_geometry() == true`).
    fn windows(&self) -> Vec<Value> {
        Vec::new()
    }

    /// Currently focused window `(id, app)` when supported.
    fn focus(&self) -> (String, String) {
        Default::default()
    }

    /// Activate an existing window by app class, title, or id when supported.
    fn activate(&self, _target: &str) -> Result<(), Error> {
        unable("window activation is not supported on this backend")
    }

    /// Report backend readiness and permissions for `/health`.
    fn health(&self) -> BackendHealth;
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MinimalBackend;

    impl Backend for MinimalBackend {
        fn screen_size(&self) -> (f64, f64, f64) {
            (1920.0, 1080.0, 1.0)
        }
        fn grab(&self) -> Result<Frame, Error> {
            Frame::new(1, 1, vec![0, 0, 0, 255]).map_err(Error::Unable)
        }
        fn compose(&self, frame: &Frame, _width: usize) -> Result<Frame, Error> {
            Ok(frame.clone())
        }
        fn perform(&self, _action: &Action) -> Result<(), Error> {
            Ok(())
        }
        fn health(&self) -> BackendHealth {
            BackendHealth {
                input: "portal",
                screen: false,
                input_ready: false,
                missing: vec!["screen".into(), "input".into()],
            }
        }
    }

    #[test]
    fn session_detection_respects_xdg_session_type_first() {
        assert_eq!(Session::from_env(Some("wayland"), None, Some(":0")), Session::Wayland);
        assert_eq!(Session::from_env(Some("Wayland"), Some("wayland-0"), Some(":0")), Session::Wayland);
        assert_eq!(Session::from_env(Some("x11"), Some("wayland-0"), Some(":0")), Session::X11);
        assert_eq!(Session::from_env(Some("X11"), None, Some(":0")), Session::X11);
    }

    #[test]
    fn session_detection_falls_back_to_display_vars() {
        assert_eq!(Session::from_env(None, Some("wayland-0"), None), Session::Wayland);
        assert_eq!(Session::from_env(None, Some("wayland-0"), Some("")), Session::Wayland);
        assert_eq!(Session::from_env(None, Some("wayland-0"), Some(":0")), Session::X11);
        assert_eq!(Session::from_env(None, None, Some(":0")), Session::X11);
        assert_eq!(Session::from_env(None, None, None), Session::X11);
    }

    #[test]
    fn minimal_backend_defaults_accommodate_wayland_constraints() {
        let backend = MinimalBackend;
        assert_eq!(backend.generation(), 0);
        assert_eq!(backend.screen_origin(), (0, 0));
        assert!(backend.check_input(0).is_ok());
        assert!(backend.redraws().is_none());
        assert!(!backend.has_window_geometry());
        assert!(backend.windows().is_empty());
        assert_eq!(backend.focus(), (String::new(), String::new()));
        assert!(backend.activate("firefox").is_err());
        let health = backend.health();
        assert_eq!(health.input, "portal");
        assert!(!health.screen);
        assert!(!health.input_ready);
        assert_eq!(health.missing, vec!["screen", "input"]);
    }
}
