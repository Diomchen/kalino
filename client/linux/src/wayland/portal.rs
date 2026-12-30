//! XDG Desktop Portal combined `RemoteDesktop` + `ScreenCast` session client over session D-Bus.
//!
//! Uses `zbus::blocking` (no GNOME Shell extension) to:
//! 1. Create a combined RemoteDesktop + ScreenCast session.
//! 2. Request keyboard + pointer devices with `persist_mode = 2` and saved `restore_token`.
//! 3. Request monitor ScreenCast with `cursor_mode = 1` (Hidden).
//! 4. Start the session, persist the returned `restore_token`, and open the PipeWire remote FD.
//! 5. Monitor `org.freedesktop.portal.Session::Closed` so revocations invalidate state cleanly.
//! 6. Inject pointer/scroll/keyboard events via `org.freedesktop.portal.RemoteDesktop`.

use super::token;
use kalino_agent_core::wire::{unable, Error};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use zbus::blocking::{Connection, Proxy};
use zbus::proxy::CacheProperties;
use zbus::zvariant::{OwnedFd, OwnedObjectPath, OwnedValue, Value};

const PORTAL_BUS: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const REMOTE_DESKTOP_IFACE: &str = "org.freedesktop.portal.RemoteDesktop";
const SCREEN_CAST_IFACE: &str = "org.freedesktop.portal.ScreenCast";
const REQUEST_IFACE: &str = "org.freedesktop.portal.Request";
const SESSION_IFACE: &str = "org.freedesktop.portal.Session";

/// `RemoteDesktop` device bitmask: keyboard (1) | pointer (2).
pub const DEVICE_KEYBOARD: u32 = 1;
pub const DEVICE_POINTER: u32 = 2;

/// `ScreenCast` source type: monitor (1).
pub const SOURCE_MONITOR: u32 = 1;

/// `ScreenCast` cursor mode: hidden (1) so cursor overlays do not interfere with screenshots.
pub const CURSOR_MODE_HIDDEN: u32 = 1;

/// `persist_mode = 2`: persist authorization until explicitly revoked.
pub const PERSIST_MODE_REVOKED: u32 = 2;

/// Pointer axis constants for `NotifyPointerAxisDiscrete`.
pub const AXIS_VERTICAL: u32 = 0;
pub const AXIS_HORIZONTAL: u32 = 1;

static TOKEN_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_token(prefix: &str) -> String {
    let n = TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("kalino_{prefix}_{}_{n}", std::process::id())
}

/// Predict the XDG Portal request object path for `handle_token` on `conn`.
fn request_path(conn: &Connection, handle_token: &str) -> Result<String, String> {
    let unique = conn
        .unique_name()
        .ok_or_else(|| "D-Bus session connection has no unique name".to_string())?;
    let sender = unique.as_str().trim_start_matches(':').replace('.', "_");
    Ok(format!("/org/freedesktop/portal/desktop/request/{sender}/{handle_token}"))
}

/// Outcome of a Portal Request `Response` signal.
#[derive(Debug)]
pub enum PortalError {
    /// User explicitly cancelled the Portal authorization dialog (`response == 1`).
    Cancelled,
    /// D-Bus or Portal protocol failure.
    Failed(String),
}

impl std::fmt::Display for PortalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PortalError::Cancelled => write!(f, "Portal authorization cancelled by user"),
            PortalError::Failed(msg) => write!(f, "{msg}"),
        }
    }
}

/// Details of an established combined RemoteDesktop + ScreenCast Portal session.
pub struct PortalSession {
    pub conn: Connection,
    pub session_handle: OwnedObjectPath,
    pub stream_node_id: u32,
    pub logical_size: Option<(u32, u32)>,
    pub pipewire_fd: OwnedFd,
    pub has_input: bool,
}

/// Abstraction over `org.freedesktop.portal.RemoteDesktop` input injection methods so
/// `wayland::input` can be unit tested headlessly with a mock.
pub trait PortalInput: Send + Sync {
    fn pointer_motion_absolute(&self, x: f64, y: f64) -> Result<(), Error>;
    fn pointer_button(&self, button: i32, pressed: bool) -> Result<(), Error>;
    fn pointer_axis_discrete(&self, axis: u32, steps: i32) -> Result<(), Error>;
    fn keyboard_keysym(&self, keysym: i32, pressed: bool) -> Result<(), Error>;
}

/// Live D-Bus implementation of `PortalInput` backed by `org.freedesktop.portal.RemoteDesktop`.
pub struct DbusPortalInput {
    conn: Connection,
    session_handle: OwnedObjectPath,
    stream_node_id: u32,
    closed: Arc<AtomicBool>,
}

impl DbusPortalInput {
    pub fn new(
        conn: Connection,
        session_handle: OwnedObjectPath,
        stream_node_id: u32,
        closed: Arc<AtomicBool>,
    ) -> Self {
        Self { conn, session_handle, stream_node_id, closed }
    }

    fn proxy(&self) -> Result<Proxy<'_>, Error> {
        if self.closed.load(Ordering::SeqCst) {
            return unable("Wayland Portal session closed; re-authorization required");
        }
        Proxy::new(&self.conn, PORTAL_BUS, PORTAL_PATH, REMOTE_DESKTOP_IFACE)
            .map_err(|e| Error::Unable(format!("RemoteDesktop proxy: {e}")))
    }

    fn empty_options() -> HashMap<&'static str, Value<'static>> {
        HashMap::new()
    }
}

impl PortalInput for DbusPortalInput {
    fn pointer_motion_absolute(&self, x: f64, y: f64) -> Result<(), Error> {
        let proxy = self.proxy()?;
        let opts = Self::empty_options();
        proxy
            .call_method(
                "NotifyPointerMotionAbsolute",
                &(&self.session_handle, &opts, self.stream_node_id, x, y),
            )
            .map(|_| ())
            .map_err(|e| Error::Unable(format!("NotifyPointerMotionAbsolute: {e}")))
    }

    fn pointer_button(&self, button: i32, pressed: bool) -> Result<(), Error> {
        let proxy = self.proxy()?;
        let opts = Self::empty_options();
        let state: u32 = if pressed { 1 } else { 0 };
        proxy
            .call_method("NotifyPointerButton", &(&self.session_handle, &opts, button, state))
            .map(|_| ())
            .map_err(|e| Error::Unable(format!("NotifyPointerButton: {e}")))
    }

    fn pointer_axis_discrete(&self, axis: u32, steps: i32) -> Result<(), Error> {
        let proxy = self.proxy()?;
        let opts = Self::empty_options();
        match proxy.call_method(
            "NotifyPointerAxisDiscrete",
            &(&self.session_handle, &opts, axis, steps),
        ) {
            Ok(_) => Ok(()),
            Err(e) if is_unknown_method(&e) => {
                // Fallback for portals that only expose smooth NotifyPointerAxis.
                let (dx, dy) = if axis == AXIS_HORIZONTAL {
                    (steps as f64 * 15.0, 0.0)
                } else {
                    (0.0, steps as f64 * 15.0)
                };
                let mut finish_opts: HashMap<&str, Value<'_>> = HashMap::new();
                finish_opts.insert("finish", Value::Bool(true));
                proxy
                    .call_method("NotifyPointerAxis", &(&self.session_handle, &opts, dx, dy))
                    .map_err(|err| Error::Unable(format!("NotifyPointerAxis: {err}")))?;
                proxy
                    .call_method("NotifyPointerAxis", &(&self.session_handle, &finish_opts, 0.0f64, 0.0f64))
                    .map(|_| ())
                    .map_err(|err| Error::Unable(format!("NotifyPointerAxis finish: {err}")))
            }
            Err(e) => Err(Error::Unable(format!("NotifyPointerAxisDiscrete: {e}"))),
        }
    }

    fn keyboard_keysym(&self, keysym: i32, pressed: bool) -> Result<(), Error> {
        let proxy = self.proxy()?;
        let opts = Self::empty_options();
        let state: u32 = if pressed { 1 } else { 0 };
        proxy
            .call_method("NotifyKeyboardKeysym", &(&self.session_handle, &opts, keysym, state))
            .map(|_| ())
            .map_err(|e| Error::Unable(format!("NotifyKeyboardKeysym: {e}")))
    }
}

fn is_unknown_method(e: &zbus::Error) -> bool {
    let msg = e.to_string();
    msg.contains("UnknownMethod") || msg.contains("No such method")
}

/// Call a Portal request method, subscribing to `Request::Response` before sending the call to avoid races.
fn portal_request<F>(
    conn: &Connection,
    handle_token: &str,
    invoke: F,
) -> Result<HashMap<String, OwnedValue>, PortalError>
where
    F: FnOnce() -> zbus::Result<OwnedObjectPath>,
{
    let predicted = request_path(conn, handle_token).map_err(PortalError::Failed)?;
    let req_proxy = Proxy::new_owned(
        conn.clone(),
        PORTAL_BUS,
        predicted.clone(),
        REQUEST_IFACE,
    )
    .map_err(|e| PortalError::Failed(format!("Portal Request proxy: {e}")))?;
    let mut signals = req_proxy
        .receive_signal("Response")
        .map_err(|e| PortalError::Failed(format!("subscribe Request::Response: {e}")))?;

    let actual = invoke().map_err(|e| PortalError::Failed(format!("Portal method call: {e}")))?;
    if actual.as_str() != predicted {
        let actual_proxy = Proxy::new_owned(
            conn.clone(),
            PORTAL_BUS,
            actual.to_string(),
            REQUEST_IFACE,
        )
        .map_err(|e| PortalError::Failed(format!("Portal actual Request proxy: {e}")))?;
        signals = actual_proxy
            .receive_signal("Response")
            .map_err(|e| PortalError::Failed(format!("subscribe actual Request::Response: {e}")))?;
    }

    let msg = signals
        .next()
        .ok_or_else(|| PortalError::Failed("Portal Request::Response stream ended unexpectedly".into()))?;
    let (code, results): (u32, HashMap<String, OwnedValue>) = msg
        .body()
        .deserialize()
        .map_err(|e| PortalError::Failed(format!("decode Request::Response: {e}")))?;

    match code {
        0 => Ok(results),
        1 => Err(PortalError::Cancelled),
        other => Err(PortalError::Failed(format!(
            "Portal request failed with response code {other}"
        ))),
    }
}

/// Start a combined `RemoteDesktop` + `ScreenCast` Portal session on the session D-Bus.
///
/// Calls `on_session_closed` from a background watcher thread if the compositor/user closes
/// or revokes the Portal session (e.g. via GNOME's top bar sharing indicator).
pub fn open_session(
    on_session_closed: Arc<dyn Fn() + Send + Sync>,
) -> Result<(PortalSession, Arc<AtomicBool>), PortalError> {
    let conn = Connection::session()
        .map_err(|e| PortalError::Failed(format!("connect session D-Bus: {e}")))?;

    let rd_proxy = zbus::blocking::proxy::Builder::<Proxy<'_>>::new(&conn)
        .destination(PORTAL_BUS)
        .and_then(|b| b.path(PORTAL_PATH))
        .and_then(|b| b.interface(REMOTE_DESKTOP_IFACE))
        .map(|b| b.cache_properties(CacheProperties::No))
        .and_then(|b| b.build())
        .map_err(|e| PortalError::Failed(format!("RemoteDesktop proxy: {e}")))?;

    let sc_proxy = zbus::blocking::proxy::Builder::<Proxy<'_>>::new(&conn)
        .destination(PORTAL_BUS)
        .and_then(|b| b.path(PORTAL_PATH))
        .and_then(|b| b.interface(SCREEN_CAST_IFACE))
        .map(|b| b.cache_properties(CacheProperties::No))
        .and_then(|b| b.build())
        .map_err(|e| PortalError::Failed(format!("ScreenCast proxy: {e}")))?;

    // 1. RemoteDesktop.CreateSession
    let create_token = next_token("create");
    let session_token = next_token("session");
    let create_results = portal_request(&conn, &create_token, || {
        let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
        opts.insert("handle_token", Value::from(create_token.as_str()));
        opts.insert("session_handle_token", Value::from(session_token.as_str()));
        rd_proxy.call("CreateSession", &(opts,))
    })?;

    let session_str: String = create_results
        .get("session_handle")
        .and_then(|v| v.downcast_ref::<String>().ok())
        .ok_or_else(|| PortalError::Failed("CreateSession returned no session_handle".into()))?;
    let session_handle = OwnedObjectPath::try_from(session_str)
        .map_err(|e| PortalError::Failed(format!("invalid session_handle: {e}")))?;

    // Subscribe to org.freedesktop.portal.Session::Closed immediately so revocations are never missed.
    let closed_flag = Arc::new(AtomicBool::new(false));
    spawn_closed_watcher(conn.clone(), session_handle.clone(), closed_flag.clone(), on_session_closed)?;

    // 2. RemoteDesktop.SelectDevices (persist_mode = 2 + restore_token when available)
    let saved_token = token::load();
    let devices_token = next_token("devices");
    portal_request(&conn, &devices_token, || {
        let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
        opts.insert("handle_token", Value::from(devices_token.as_str()));
        opts.insert("types", Value::U32(DEVICE_KEYBOARD | DEVICE_POINTER));
        opts.insert("persist_mode", Value::U32(PERSIST_MODE_REVOKED));
        if let Some(ref rt) = saved_token {
            opts.insert("restore_token", Value::from(rt.as_str()));
        }
        rd_proxy.call("SelectDevices", &(&session_handle, opts))
    })?;

    // 3. ScreenCast.SelectSources (monitor, single source, cursor_mode = Hidden)
    // Note: in a combined RemoteDesktop+ScreenCast session, persist_mode/restore_token belong
    // on RemoteDesktop.SelectDevices; passing them here causes xdg-desktop-portal to reject with InvalidArgs.
    let sources_token = next_token("sources");
    portal_request(&conn, &sources_token, || {
        let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
        opts.insert("handle_token", Value::from(sources_token.as_str()));
        opts.insert("types", Value::U32(SOURCE_MONITOR));
        opts.insert("multiple", Value::Bool(false));
        opts.insert("cursor_mode", Value::U32(CURSOR_MODE_HIDDEN));
        sc_proxy.call("SelectSources", &(&session_handle, opts))
    })?;

    // 4. RemoteDesktop.Start (may show GNOME permission dialog if restore_token absent/expired)
    let start_token = next_token("start");
    let start_results = portal_request(&conn, &start_token, || {
        let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
        opts.insert("handle_token", Value::from(start_token.as_str()));
        rd_proxy.call("Start", &(&session_handle, "", opts))
    })?;

    // Persist any returned restore_token under ~/.kalino/ with 0600 permissions.
    if let Some(new_token) = start_results
        .get("restore_token")
        .and_then(|v| v.downcast_ref::<String>().ok())
    {
        if let Err(e) = token::save(&new_token) {
            eprintln!("kalino-agent: failed to save Wayland restore_token: {e}");
        }
    }

    let devices: u32 = start_results
        .get("devices")
        .and_then(|v| v.downcast_ref::<u32>().ok())
        .unwrap_or(0);
    let has_input = (devices & (DEVICE_KEYBOARD | DEVICE_POINTER)) != 0;

    let (stream_node_id, logical_size) = extract_first_stream(&start_results)?;

    // 5. ScreenCast.OpenPipeWireRemote
    let empty_opts: HashMap<&str, Value<'_>> = HashMap::new();
    let pipewire_fd: OwnedFd = sc_proxy
        .call("OpenPipeWireRemote", &(&session_handle, empty_opts))
        .map_err(|e| PortalError::Failed(format!("OpenPipeWireRemote: {e}")))?;

    Ok((
        PortalSession {
            conn,
            session_handle,
            stream_node_id,
            logical_size,
            pipewire_fd,
            has_input,
        },
        closed_flag,
    ))
}

/// Extract the first `(node_id, optional (width, height))` from `RemoteDesktop.Start` `streams`.
fn extract_first_stream(
    results: &HashMap<String, OwnedValue>,
) -> Result<(u32, Option<(u32, u32)>), PortalError> {
    let streams_val = results
        .get("streams")
        .ok_or_else(|| PortalError::Failed("Portal Start returned no ScreenCast streams".into()))?;
    let streams: Vec<(u32, HashMap<String, OwnedValue>)> = streams_val
        .try_clone()
        .map_err(|e| PortalError::Failed(format!("clone streams: {e}")))?
        .try_into()
        .map_err(|e| PortalError::Failed(format!("decode streams: {e}")))?;
    let (node_id, props) = streams
        .into_iter()
        .next()
        .ok_or_else(|| PortalError::Failed("Portal Start returned an empty stream list".into()))?;
    let logical_size = props.get("size").and_then(|v| {
        let (w, h): (i32, i32) = v.try_clone().ok()?.try_into().ok()?;
        if w > 0 && h > 0 {
            Some((w as u32, h as u32))
        } else {
            None
        }
    });
    Ok((node_id, logical_size))
}

/// Spawn a background thread listening for `org.freedesktop.portal.Session::Closed`.
fn spawn_closed_watcher(
    conn: Connection,
    session_handle: OwnedObjectPath,
    closed_flag: Arc<AtomicBool>,
    on_closed: Arc<dyn Fn() + Send + Sync>,
) -> Result<(), PortalError> {
    let proxy = Proxy::new_owned(
        conn,
        PORTAL_BUS,
        session_handle.to_string(),
        SESSION_IFACE,
    )
    .map_err(|e| PortalError::Failed(format!("Session proxy: {e}")))?;
    let mut signals = proxy
        .receive_signal("Closed")
        .map_err(|e| PortalError::Failed(format!("subscribe Session::Closed: {e}")))?;

    std::thread::Builder::new()
        .name("kalino-portal-closed".into())
        .spawn(move || {
            if signals.next().is_some() && !closed_flag.swap(true, Ordering::SeqCst) {
                on_closed();
            }
        })
        .map_err(|e| PortalError::Failed(format!("spawn portal Closed watcher: {e}")))?;
    Ok(())
}

/// Best-effort close of a Portal session when tearing down.
pub fn close_session(conn: &Connection, session_handle: &OwnedObjectPath) {
    if let Ok(proxy) = Proxy::new(conn, PORTAL_BUS, session_handle.as_str(), SESSION_IFACE) {
        let _ = proxy.call_method("Close", &());
    }
}
