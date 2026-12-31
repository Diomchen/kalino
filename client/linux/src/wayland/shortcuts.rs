//! Optional `org.freedesktop.portal.GlobalShortcuts` integration for GNOME 48+.
//!
//! Dynamically probes `org.freedesktop.portal.GlobalShortcuts` on the session D-Bus in a
//! non-blocking background thread. On GNOME < 48 or older `xdg-desktop-portal` releases where the
//! interface is absent or unsupported, degrades gracefully with zero errors while keeping all
//! other Wayland functionality unaffected.

use super::portal::{self, PortalError, PORTAL_BUS, PORTAL_PATH};
use std::collections::HashMap;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use zbus::blocking::{Connection, Proxy};
use zbus::proxy::CacheProperties;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const GLOBAL_SHORTCUTS_IFACE: &str = "org.freedesktop.portal.GlobalShortcuts";

/// Shortcut identifier registered with `org.freedesktop.portal.GlobalShortcuts`.
pub const SHORTCUT_ID: &str = "kalino-stop";

/// Human-readable description shown in GNOME Settings / GlobalShortcuts binding dialog.
pub const SHORTCUT_DESCRIPTION: &str = "Stop Kalino";

/// Preferred global trigger matching Kalino's takeover/stop semantics.
pub const PREFERRED_TRIGGER: &str = "<Super>Escape";

/// Shortcut identifier for toggling Kalino's floating window on GNOME 48+ GlobalShortcuts Portal.
pub const TOGGLE_SHORTCUT_ID: &str = "kalino-toggle";

/// Human-readable description for the toggle shortcut in GNOME Settings / GlobalShortcuts.
pub const TOGGLE_SHORTCUT_DESCRIPTION: &str = "Toggle Kalino window";

/// Preferred global trigger for toggling Kalino's floating window.
pub const TOGGLE_PREFERRED_TRIGGER: &str = "<Super>k";

/// Parsed `org.freedesktop.portal.GlobalShortcuts::Activated` signal payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivatedEvent {
    pub session_handle: String,
    pub shortcut_id: String,
    pub timestamp: u64,
}

/// Build the `a(sa{sv})` shortcuts list payload for `GlobalShortcuts.BindShortcuts`.
#[allow(dead_code)]
pub fn build_bind_shortcuts_payload() -> Vec<(&'static str, HashMap<&'static str, Value<'static>>)> {
    build_bind_shortcuts_payload_with_toggle(false)
}

/// Build the `a(sa{sv})` shortcuts list payload, optionally including `kalino-toggle`.
pub fn build_bind_shortcuts_payload_with_toggle(
    include_toggle: bool,
) -> Vec<(&'static str, HashMap<&'static str, Value<'static>>)> {
    let mut stop_opts: HashMap<&'static str, Value<'static>> = HashMap::new();
    stop_opts.insert("description", Value::from(SHORTCUT_DESCRIPTION));
    stop_opts.insert("preferred_trigger", Value::from(PREFERRED_TRIGGER));
    let mut shortcuts = vec![(SHORTCUT_ID, stop_opts)];
    if include_toggle {
        let mut toggle_opts: HashMap<&'static str, Value<'static>> = HashMap::new();
        toggle_opts.insert("description", Value::from(TOGGLE_SHORTCUT_DESCRIPTION));
        toggle_opts.insert("preferred_trigger", Value::from(TOGGLE_PREFERRED_TRIGGER));
        shortcuts.push((TOGGLE_SHORTCUT_ID, toggle_opts));
    }
    shortcuts
}

/// Parse the deserialized body of `org.freedesktop.portal.GlobalShortcuts::Activated`.
pub fn parse_activated_signal(
    body: (OwnedObjectPath, String, u64, HashMap<String, OwnedValue>),
) -> ActivatedEvent {
    let (session_handle, shortcut_id, timestamp, _options) = body;
    ActivatedEvent {
        session_handle: session_handle.as_str().to_string(),
        shortcut_id,
        timestamp,
    }
}

/// Check whether an `Activated` event belongs to `expected_session` and matches `expected_id`.
pub fn matches_shortcut(
    event: &ActivatedEvent,
    expected_session: &str,
    expected_id: &str,
) -> bool {
    event.session_handle == expected_session && event.shortcut_id == expected_id
}

/// Return `true` when a D-Bus error string indicates `GlobalShortcuts` is unavailable
/// (e.g., GNOME < 48, older `xdg-desktop-portal`, or missing session D-Bus).
pub fn is_unavailable_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("unknowninterface")
        || lower.contains("unknownobject")
        || lower.contains("unknownmethod")
        || lower.contains("unknownproperty")
        || lower.contains("notsupported")
        || lower.contains("not supported")
        || lower.contains("serviceunknown")
        || lower.contains("namehasnoowner")
        || lower.contains("no such interface")
        || lower.contains("no such object")
        || lower.contains("no such property")
}

/// Handle to the optional background `GlobalShortcuts` portal session.
///
/// Dropping the handle marks the listener stopped and closes the portal session cleanly.
pub struct GlobalShortcutsHandle {
    stopped: Arc<AtomicBool>,
    session: Arc<Mutex<Option<(Connection, OwnedObjectPath)>>>,
}

impl GlobalShortcutsHandle {
    /// Start probing and binding `org.freedesktop.portal.GlobalShortcuts` asynchronously in a
    /// non-blocking background thread. Returns immediately.
    #[allow(dead_code)]
    pub fn start(on_activated: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self::start_inner(on_activated, None)
    }

    /// Start probing and binding both `kalino-stop` and `kalino-toggle` asynchronously in a
    /// non-blocking background thread. Returns immediately.
    pub fn start_with_toggle(
        on_stop: Arc<dyn Fn() + Send + Sync>,
        on_toggle: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self::start_inner(on_stop, Some(on_toggle))
    }

    fn start_inner(
        on_stop: Arc<dyn Fn() + Send + Sync>,
        on_toggle: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        let stopped = Arc::new(AtomicBool::new(false));
        let session = Arc::new(Mutex::new(None));

        let thread_stopped = stopped.clone();
        let thread_session = session.clone();
        let _ = std::thread::Builder::new()
            .name("kalino-portal-shortcuts".into())
            .spawn(move || {
                run_global_shortcuts(thread_stopped, thread_session, on_stop, on_toggle);
            });

        Self { stopped, session }
    }

    /// Stop listening and close the `GlobalShortcuts` portal session if active.
    pub fn close(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        let active = self.session.lock().unwrap().take();
        if let Some((conn, handle)) = active {
            portal::close_session(&conn, &handle);
        }
    }
}

impl Drop for GlobalShortcutsHandle {
    fn drop(&mut self) {
        self.close();
    }
}

fn run_global_shortcuts(
    stopped: Arc<AtomicBool>,
    session_slot: Arc<Mutex<Option<(Connection, OwnedObjectPath)>>>,
    on_stop: Arc<dyn Fn() + Send + Sync>,
    on_toggle: Option<Arc<dyn Fn() + Send + Sync>>,
) {
    if stopped.load(Ordering::SeqCst) {
        return;
    }

    let Ok(conn) = Connection::session() else {
        return;
    };

    let Ok(gs_proxy) = zbus::blocking::proxy::Builder::<Proxy<'_>>::new(&conn)
        .destination(PORTAL_BUS)
        .and_then(|b| b.path(PORTAL_PATH))
        .and_then(|b| b.interface(GLOBAL_SHORTCUTS_IFACE))
        .map(|b| b.cache_properties(CacheProperties::No))
        .and_then(|b| b.build())
    else {
        return;
    };

    // Dynamically probe GlobalShortcuts interface availability via its D-Bus `version` property.
    match gs_proxy.get_property::<u32>("version") {
        Ok(version) if version >= 1 => {}
        Ok(_) => return,
        Err(e) => {
            let msg = e.to_string();
            if !is_unavailable_error(&msg) {
                eprintln!("kalino-agent: GlobalShortcuts probe skipped: {msg}");
            }
            return;
        }
    }

    if stopped.load(Ordering::SeqCst) {
        return;
    }

    // 1. GlobalShortcuts.CreateSession
    let create_token = portal::next_token("gs_create");
    let session_token = portal::next_token("gs_session");
    let create_results = match portal::portal_request(&conn, &create_token, || {
        let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
        opts.insert("handle_token", Value::from(create_token.as_str()));
        opts.insert("session_handle_token", Value::from(session_token.as_str()));
        gs_proxy.call("CreateSession", &(opts,))
    }) {
        Ok(res) => res,
        Err(PortalError::Cancelled) => return,
        Err(PortalError::Failed(msg)) => {
            if !is_unavailable_error(&msg) {
                eprintln!("kalino-agent: GlobalShortcuts CreateSession unavailable: {msg}");
            }
            return;
        }
    };

    let Some(session_str) = create_results
        .get("session_handle")
        .and_then(|v| v.downcast_ref::<String>().ok())
    else {
        return;
    };
    let Ok(session_handle) = OwnedObjectPath::try_from(session_str) else {
        return;
    };

    // Store session handle or close immediately if the backend was dropped during CreateSession.
    {
        let mut slot = session_slot.lock().unwrap();
        if stopped.load(Ordering::SeqCst) {
            drop(slot);
            portal::close_session(&conn, &session_handle);
            return;
        }
        *slot = Some((conn.clone(), session_handle.clone()));
    }

    // Subscribe to Activated before binding so early activations are never missed.
    let Ok(signals) = gs_proxy.receive_signal("Activated") else {
        cleanup_session(&session_slot);
        return;
    };

    // 2. GlobalShortcuts.BindShortcuts
    let include_toggle = on_toggle.is_some();
    let bind_token = portal::next_token("gs_bind");
    let bind_result = portal::portal_request(&conn, &bind_token, || {
        let shortcuts = build_bind_shortcuts_payload_with_toggle(include_toggle);
        let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
        opts.insert("handle_token", Value::from(bind_token.as_str()));
        gs_proxy.call("BindShortcuts", &(&session_handle, shortcuts, "", opts))
    });

    if let Err(err) = bind_result {
        if let PortalError::Failed(msg) = err {
            if !is_unavailable_error(&msg) {
                eprintln!("kalino-agent: GlobalShortcuts BindShortcuts failed: {msg}");
            }
        }
        cleanup_session(&session_slot);
        return;
    }

    let expected_session = session_handle.as_str().to_string();

    // 3. Listen for Activated signals until stopped or D-Bus stream closes.
    for msg in signals {
        if stopped.load(Ordering::SeqCst) {
            break;
        }
        if let Ok(body) = msg
            .body()
            .deserialize::<(OwnedObjectPath, String, u64, HashMap<String, OwnedValue>)>()
        {
            let event = parse_activated_signal(body);
            if matches_shortcut(&event, &expected_session, SHORTCUT_ID) {
                on_stop();
            } else if matches_shortcut(&event, &expected_session, TOGGLE_SHORTCUT_ID) {
                if let Some(ref cb) = on_toggle {
                    cb();
                }
            }
        }
    }

    cleanup_session(&session_slot);
}

fn cleanup_session(session_slot: &Arc<Mutex<Option<(Connection, OwnedObjectPath)>>>) {
    let active = session_slot.lock().unwrap().take();
    if let Some((conn, handle)) = active {
        portal::close_session(&conn, &handle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn bind_shortcuts_payload_has_stop_id_description_and_preferred_trigger() {
        let payload = build_bind_shortcuts_payload();
        assert_eq!(payload.len(), 1);
        let (id, opts) = &payload[0];
        assert_eq!(*id, SHORTCUT_ID);
        assert_eq!(
            opts.get("description").and_then(|v| v.downcast_ref::<String>().ok()).as_deref(),
            Some(SHORTCUT_DESCRIPTION)
        );
        assert_eq!(
            opts.get("preferred_trigger")
                .and_then(|v| v.downcast_ref::<String>().ok())
                .as_deref(),
            Some(PREFERRED_TRIGGER)
        );
    }

    #[test]
    fn activated_signal_parsing_and_filtering_matches_session_and_id() {
        let session = OwnedObjectPath::try_from("/org/freedesktop/portal/desktop/session/1_2/gs1")
            .unwrap();
        let event = parse_activated_signal((
            session.clone(),
            SHORTCUT_ID.to_string(),
            123456789,
            HashMap::new(),
        ));
        assert_eq!(event.session_handle, "/org/freedesktop/portal/desktop/session/1_2/gs1");
        assert_eq!(event.shortcut_id, SHORTCUT_ID);
        assert_eq!(event.timestamp, 123456789);

        assert!(matches_shortcut(&event, session.as_str(), SHORTCUT_ID));
        assert!(!matches_shortcut(
            &event,
            "/org/freedesktop/portal/desktop/session/1_2/other",
            SHORTCUT_ID
        ));
        assert!(!matches_shortcut(&event, session.as_str(), "other-shortcut"));
    }

    #[test]
    fn unavailable_error_detection_handles_gnome_pre_48_and_missing_portal() {
        assert!(is_unavailable_error(
            "org.freedesktop.DBus.Error.UnknownInterface: No such interface"
        ));
        assert!(is_unavailable_error(
            "org.freedesktop.DBus.Error.UnknownObject: No such object"
        ));
        assert!(is_unavailable_error(
            "org.freedesktop.DBus.Error.NotSupported: GlobalShortcuts not supported"
        ));
        assert!(is_unavailable_error(
            "org.freedesktop.DBus.Error.ServiceUnknown: org.freedesktop.portal.Desktop"
        ));
        assert!(is_unavailable_error(
            "org.freedesktop.DBus.Error.NameHasNoOwner"
        ));
        assert!(!is_unavailable_error("unexpected timeout during request"));
    }

    #[test]
    fn graceful_fallback_when_dbus_or_global_shortcuts_unavailable() {
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_cb = hits.clone();
        // Must return immediately without panicking or blocking even when no D-Bus session exists.
        let handle = GlobalShortcutsHandle::start(Arc::new(move || {
            hits_cb.fetch_add(1, Ordering::SeqCst);
        }));
        handle.close();
        drop(handle);
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn bind_shortcuts_payload_with_toggle_includes_both_stop_and_toggle() {
        let payload = build_bind_shortcuts_payload_with_toggle(true);
        assert_eq!(payload.len(), 2);
        assert_eq!(payload[0].0, SHORTCUT_ID);
        assert_eq!(payload[1].0, TOGGLE_SHORTCUT_ID);
        assert_eq!(
            payload[1]
                .1
                .get("description")
                .and_then(|v| v.downcast_ref::<String>().ok())
                .as_deref(),
            Some(TOGGLE_SHORTCUT_DESCRIPTION)
        );
        assert_eq!(
            payload[1]
                .1
                .get("preferred_trigger")
                .and_then(|v| v.downcast_ref::<String>().ok())
                .as_deref(),
            Some(TOGGLE_PREFERRED_TRIGGER)
        );
    }
}
