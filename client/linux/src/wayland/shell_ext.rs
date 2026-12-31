//! Optional client-side session D-Bus bridge for the Kalino GNOME Shell companion extension
//! (`org.heykalino.Shell` at `/org/heykalino/Shell`).
//!
//! Design goals:
//! - **Zero startup blocking**: `ShellExtBridge::new()` performs no D-Bus I/O so `WaylandBackend::new()`
//!   and `/health` remain strictly non-blocking.
//! - **Graceful degradation**: when the extension is not installed, disabled, or errors, callers fall
//!   back silently to the pure Portal + AT-SPI2 path (`is_available() == false`).
//! - **Low overhead**: `NameHasOwner` results are TTL-cached (5 s when absent, 2 s when present) and
//!   any RPC failure immediately invalidates the cache so we never spam failing D-Bus calls per frame.

use kalino_agent_core::wire::{unable, Error};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};
use zbus::blocking::{connection::Builder, proxy, Connection, MessageIterator, Proxy};
use zbus::proxy::CacheProperties;
use zbus::MatchRule;

/// Session D-Bus well-known name exported by the optional GNOME Shell companion extension.
pub const SHELL_EXT_BUS: &str = "org.heykalino.Shell";
/// Object path exported by the companion extension.
pub const SHELL_EXT_PATH: &str = "/org/heykalino/Shell";
/// Interface name exported by the companion extension.
pub const SHELL_EXT_IFACE: &str = "org.heykalino.Shell";
/// Session D-Bus signal emitted by the companion extension when the global stop shortcut triggers.
pub const STOP_REQUESTED_SIGNAL: &str = "StopRequested";
/// Session D-Bus signal emitted by the companion extension when the global window toggle shortcut triggers.
pub const TOGGLE_REQUESTED_SIGNAL: &str = "ToggleRequested";

const DBUS_SERVICE: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";
const DBUS_IFACE: &str = "org.freedesktop.DBus";

/// Bounded D-Bus method timeout so a stalled shell or bus never blocks the agent.
const DBUS_TIMEOUT: Duration = Duration::from_millis(250);
/// Negative cache TTL when the companion extension is not owned on the session bus.
pub(crate) const ABSENT_TTL: Duration = Duration::from_secs(5);
/// Positive cache TTL before re-verifying `NameHasOwner`.
pub(crate) const PRESENT_TTL: Duration = Duration::from_secs(2);

/// Parsed window entry returned by `org.heykalino.Shell.ListWindows`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellWindow {
    pub id: u32,
    pub title: String,
    pub wm_class: String,
    pub pid: u32,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub focused: bool,
    pub minimized: bool,
    pub above: bool,
}

impl ShellWindow {
    /// Format `id` in the same `0x00000000` hex form used by the X11 backend.
    pub fn hex_id(&self) -> String {
        format!("0x{:08x}", self.id)
    }

    /// Convert into the Kalino protocol window JSON object, translating global logical
    /// coordinates into stream-local coordinates by subtracting `origin`.
    pub fn to_protocol_value(&self, origin: (i32, i32)) -> Value {
        json!({
            "id": self.hex_id(),
            "app": self.wm_class,
            "title": self.title,
            "x": self.x.saturating_sub(origin.0),
            "y": self.y.saturating_sub(origin.1),
            "w": self.width,
            "h": self.height,
            "pid": self.pid,
        })
    }

    /// Whether `target` matches this window by app (`wm_class`), title, hex ID, or decimal ID.
    fn matches_target(&self, target: &str) -> bool {
        if target.is_empty() {
            return false;
        }
        self.wm_class.eq_ignore_ascii_case(target)
            || self.title.eq_ignore_ascii_case(target)
            || self.hex_id().eq_ignore_ascii_case(target)
            || target.parse::<u32>().ok() == Some(self.id)
    }
}

/// Parse the JSON payload returned by `org.heykalino.Shell.ListWindows`, preserving
/// front-to-back stacking order and filtering out minimized, non-normal, or zero-sized windows.
pub fn parse_windows_json(raw: &str) -> Result<Vec<ShellWindow>, String> {
    let parsed: Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid ListWindows JSON: {e}"))?;
    let arr = parsed
        .as_array()
        .ok_or_else(|| "ListWindows JSON payload is not an array".to_string())?;

    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        let Some(obj) = entry.as_object() else {
            continue;
        };

        // Filter out non-normal windows if the optional `window_type` field is provided.
        if let Some(wtype) = obj.get("window_type") {
            let is_normal = match wtype {
                Value::String(s) => s.eq_ignore_ascii_case("normal"),
                Value::Number(n) => n.as_i64() == Some(0), // Meta.WindowType.NORMAL == 0
                Value::Null => true,
                _ => false,
            };
            if !is_normal {
                continue;
            }
        }

        let minimized = obj
            .get("minimized")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if minimized {
            continue;
        }

        let Some(id) = obj
            .get("id")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
        else {
            continue;
        };

        let Some(x) = json_i32(obj.get("x")) else {
            continue;
        };
        let Some(y) = json_i32(obj.get("y")) else {
            continue;
        };
        let Some(width) = json_i32(obj.get("width")) else {
            continue;
        };
        let Some(height) = json_i32(obj.get("height")) else {
            continue;
        };
        if width <= 0 || height <= 0 {
            continue;
        }

        let title = obj
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let wm_class = obj
            .get("wm_class")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let pid = obj
            .get("pid")
            .and_then(Value::as_i64)
            .filter(|&p| p > 0)
            .and_then(|p| u32::try_from(p).ok())
            .unwrap_or(0);
        let focused = obj
            .get("focused")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let above = obj.get("above").and_then(Value::as_bool).unwrap_or(false);

        out.push(ShellWindow {
            id,
            title,
            wm_class,
            pid,
            x,
            y,
            width,
            height,
            focused,
            minimized,
            above,
        });
    }

    Ok(out)
}

fn json_i32(v: Option<&Value>) -> Option<i32> {
    let v = v?;
    if let Some(n) = v.as_i64() {
        i32::try_from(n).ok()
    } else if let Some(f) = v.as_f64() {
        if f.is_finite() {
            let r = f.round();
            if r >= f64::from(i32::MIN) && r <= f64::from(i32::MAX) {
                return Some(r as i32);
            }
        }
        None
    } else {
        None
    }
}

/// Low-level transport abstraction over the companion extension's session D-Bus interface.
pub trait ShellExtClient: Send + Sync {
    fn name_has_owner(&self) -> Result<bool, String>;
    fn list_windows(&self) -> Result<String, String>;
    fn focus_window(&self, id: u32) -> Result<bool, String>;
    fn set_above(&self, id: u32, above: bool) -> Result<bool, String>;
    fn get_work_area(&self, id: u32) -> Result<(i32, i32, i32, i32), String>;
    fn move_window(&self, id: u32, x: i32, y: i32) -> Result<bool, String>;
    fn show_click_ring(&self, x: i32, y: i32) -> Result<bool, String>;
    fn set_active(&self, active: bool) -> Result<bool, String>;
    fn set_window_hidden(&self, id: u32, hidden: bool, passthrough: bool) -> Result<bool, String>;
}

/// Live session D-Bus implementation using a lazily-opened `zbus::blocking::Connection`.
pub struct DbusShellExtClient {
    conn: Mutex<Option<Connection>>,
}

impl DbusShellExtClient {
    pub fn new() -> Self {
        Self {
            conn: Mutex::new(None),
        }
    }

    fn connection(&self) -> Result<Connection, String> {
        let mut slot = self.conn.lock().unwrap();
        if let Some(conn) = slot.as_ref() {
            return Ok(conn.clone());
        }
        let conn = Builder::session()
            .map_err(|e| format!("session D-Bus builder failed: {e}"))?
            .method_timeout(DBUS_TIMEOUT)
            .build()
            .map_err(|e| format!("session D-Bus connect failed: {e}"))?;
        *slot = Some(conn.clone());
        Ok(conn)
    }

    fn reset_connection(&self) {
        *self.conn.lock().unwrap() = None;
    }

    fn shell_proxy<'a>(&self, conn: &'a Connection) -> Result<Proxy<'a>, String> {
        proxy::Builder::new(conn)
            .destination(SHELL_EXT_BUS)
            .map_err(|e| e.to_string())?
            .path(SHELL_EXT_PATH)
            .map_err(|e| e.to_string())?
            .interface(SHELL_EXT_IFACE)
            .map_err(|e| e.to_string())?
            .cache_properties(CacheProperties::No)
            .build()
            .map_err(|e| e.to_string())
    }
}

impl Default for DbusShellExtClient {
    fn default() -> Self {
        Self::new()
    }
}

impl ShellExtClient for DbusShellExtClient {
    fn name_has_owner(&self) -> Result<bool, String> {
        let conn = self.connection()?;
        let dbus: Proxy<'_> = proxy::Builder::new(&conn)
            .destination(DBUS_SERVICE)
            .map_err(|e| e.to_string())?
            .path(DBUS_PATH)
            .map_err(|e| e.to_string())?
            .interface(DBUS_IFACE)
            .map_err(|e| e.to_string())?
            .cache_properties(CacheProperties::No)
            .build()
            .map_err(|e| e.to_string())?;
        match dbus.call("NameHasOwner", &(SHELL_EXT_BUS,)) {
            Ok(owned) => Ok(owned),
            Err(e) => {
                if matches!(e, zbus::Error::InputOutput(_)) {
                    self.reset_connection();
                }
                Err(e.to_string())
            }
        }
    }

    fn list_windows(&self) -> Result<String, String> {
        let conn = self.connection()?;
        let proxy = self.shell_proxy(&conn)?;
        proxy.call("ListWindows", &()).map_err(|e| e.to_string())
    }

    fn focus_window(&self, id: u32) -> Result<bool, String> {
        let conn = self.connection()?;
        let proxy = self.shell_proxy(&conn)?;
        proxy.call("FocusWindow", &(id,)).map_err(|e| e.to_string())
    }

    fn set_above(&self, id: u32, above: bool) -> Result<bool, String> {
        let conn = self.connection()?;
        let proxy = self.shell_proxy(&conn)?;
        match proxy.call("SetAbove", &(id, above)) {
            Ok(ok) => Ok(ok),
            Err(e) => {
                if matches!(e, zbus::Error::InputOutput(_)) {
                    self.reset_connection();
                }
                Err(e.to_string())
            }
        }
    }

    fn get_work_area(&self, id: u32) -> Result<(i32, i32, i32, i32), String> {
        let conn = self.connection()?;
        let proxy = self.shell_proxy(&conn)?;
        match proxy.call("GetWorkArea", &(id,)) {
            Ok(area) => Ok(area),
            Err(e) => {
                if matches!(e, zbus::Error::InputOutput(_)) {
                    self.reset_connection();
                }
                Err(e.to_string())
            }
        }
    }

    fn move_window(&self, id: u32, x: i32, y: i32) -> Result<bool, String> {
        let conn = self.connection()?;
        let proxy = self.shell_proxy(&conn)?;
        match proxy.call("MoveWindow", &(id, x, y)) {
            Ok(ok) => Ok(ok),
            Err(e) => {
                if matches!(e, zbus::Error::InputOutput(_)) {
                    self.reset_connection();
                }
                Err(e.to_string())
            }
        }
    }

    fn show_click_ring(&self, x: i32, y: i32) -> Result<bool, String> {
        let conn = self.connection()?;
        let proxy = self.shell_proxy(&conn)?;
        proxy
            .call("ShowClickRing", &(x, y))
            .map_err(|e| e.to_string())
    }

    fn set_active(&self, active: bool) -> Result<bool, String> {
        let conn = self.connection()?;
        let proxy = self.shell_proxy(&conn)?;
        match proxy.call("SetActive", &(active,)) {
            Ok(ok) => Ok(ok),
            Err(e) => {
                if matches!(e, zbus::Error::InputOutput(_)) {
                    self.reset_connection();
                }
                Err(e.to_string())
            }
        }
    }

    fn set_window_hidden(&self, id: u32, hidden: bool, passthrough: bool) -> Result<bool, String> {
        let conn = self.connection()?;
        let proxy = self.shell_proxy(&conn)?;
        match proxy.call("SetWindowHidden", &(id, hidden, passthrough)) {
            Ok(ok) => Ok(ok),
            Err(e) => {
                if matches!(e, zbus::Error::InputOutput(_)) {
                    self.reset_connection();
                }
                Err(e.to_string())
            }
        }
    }
}

/// No-op client that always reports the companion extension as absent (used by detached tests).
#[cfg(test)]
pub(crate) struct UnavailableClient;

#[cfg(test)]
impl ShellExtClient for UnavailableClient {
    fn name_has_owner(&self) -> Result<bool, String> {
        Ok(false)
    }
    fn list_windows(&self) -> Result<String, String> {
        Err("companion extension unavailable".to_string())
    }
    fn focus_window(&self, _id: u32) -> Result<bool, String> {
        Err("companion extension unavailable".to_string())
    }
    fn set_above(&self, _id: u32, _above: bool) -> Result<bool, String> {
        Err("companion extension unavailable".to_string())
    }
    fn get_work_area(&self, _id: u32) -> Result<(i32, i32, i32, i32), String> {
        Err("companion extension unavailable".to_string())
    }
    fn move_window(&self, _id: u32, _x: i32, _y: i32) -> Result<bool, String> {
        Err("companion extension unavailable".to_string())
    }
    fn show_click_ring(&self, _x: i32, _y: i32) -> Result<bool, String> {
        Err("companion extension unavailable".to_string())
    }
    fn set_active(&self, _active: bool) -> Result<bool, String> {
        Err("companion extension unavailable".to_string())
    }
    fn set_window_hidden(&self, _id: u32, _hidden: bool, _passthrough: bool) -> Result<bool, String> {
        Err("companion extension unavailable".to_string())
    }
}

#[derive(Debug, Default)]
struct ProbeCache {
    available: bool,
    checked_at: Option<Instant>,
}

/// Lazily-probed, TTL-cached bridge to the optional GNOME Shell companion extension.
pub struct ShellExtBridge {
    client: Arc<dyn ShellExtClient>,
    cache: Mutex<ProbeCache>,
    absent_ttl: Duration,
    present_ttl: Duration,
    click_ring_enabled: bool,
}

impl ShellExtBridge {
    /// Construct a live bridge without performing any D-Bus calls.
    pub fn new() -> Self {
        Self {
            client: Arc::new(DbusShellExtClient::new()),
            cache: Mutex::new(ProbeCache::default()),
            absent_ttl: ABSENT_TTL,
            present_ttl: PRESENT_TTL,
            click_ring_enabled: click_ring_enabled_from_env(),
        }
    }

    /// Construct an always-unavailable bridge for detached headless tests.
    #[cfg(test)]
    pub(crate) fn unavailable() -> Self {
        Self {
            client: Arc::new(UnavailableClient),
            cache: Mutex::new(ProbeCache::default()),
            absent_ttl: ABSENT_TTL,
            present_ttl: PRESENT_TTL,
            click_ring_enabled: true,
        }
    }

    /// Construct a bridge backed by a custom `ShellExtClient` for unit testing.
    #[cfg(test)]
    pub(crate) fn with_client(
        client: Arc<dyn ShellExtClient>,
        absent_ttl: Duration,
        present_ttl: Duration,
        click_ring_enabled: bool,
    ) -> Self {
        Self {
            client,
            cache: Mutex::new(ProbeCache::default()),
            absent_ttl,
            present_ttl,
            click_ring_enabled,
        }
    }

    /// Check whether `org.heykalino.Shell` is currently available on the session bus,
    /// using TTL caching to avoid repeated D-Bus probes.
    pub fn is_available(&self) -> bool {
        self.is_available_at(Instant::now())
    }

    fn is_available_at(&self, now: Instant) -> bool {
        {
            let cache = self.cache.lock().unwrap();
            if let Some(checked_at) = cache.checked_at {
                let ttl = if cache.available {
                    self.present_ttl
                } else {
                    self.absent_ttl
                };
                if now.saturating_duration_since(checked_at) < ttl {
                    return cache.available;
                }
            }
        }

        let available = self.client.name_has_owner().unwrap_or(false);
        let mut cache = self.cache.lock().unwrap();
        cache.available = available;
        cache.checked_at = Some(now);
        available
    }

    fn mark_unavailable(&self) {
        let mut cache = self.cache.lock().unwrap();
        cache.available = false;
        cache.checked_at = Some(Instant::now());
    }

    fn list_parsed(&self) -> Option<Vec<ShellWindow>> {
        if !self.is_available() {
            return None;
        }
        match self.client.list_windows() {
            Ok(raw) => parse_windows_json(&raw).ok(),
            Err(_) => {
                self.mark_unavailable();
                None
            }
        }
    }

    /// List parsed visible normal windows ordered front-to-back, or `None` when the
    /// companion extension is unavailable or returns an error.
    pub fn list_windows_parsed(&self) -> Option<Vec<ShellWindow>> {
        self.list_parsed()
    }

    /// List visible normal windows ordered front-to-back, translated into stream-local
    /// coordinates by subtracting `origin`.
    pub fn windows(&self, origin: (i32, i32)) -> Vec<Value> {
        let Some(list) = self.list_parsed() else {
            return Vec::new();
        };
        list.iter()
            .map(|w| w.to_protocol_value(origin))
            .collect()
    }

    /// Return `(id, app)` for the currently focused window, or empty strings when unavailable.
    pub fn focus(&self) -> (String, String) {
        let Some(list) = self.list_parsed() else {
            return Default::default();
        };
        list.into_iter()
            .find(|w| w.focused)
            .map(|w| (w.hex_id(), w.wm_class))
            .unwrap_or_default()
    }

    /// Activate an existing window by app (`wm_class`), title, hex ID, or decimal ID.
    pub fn activate(&self, target: &str) -> Result<(), Error> {
        let Some(list) = self.list_parsed() else {
            return unable("window activation is not supported without the GNOME Shell companion extension");
        };
        let Some(win) = list.iter().find(|w| w.matches_target(target)) else {
            return unable("application window not found");
        };
        match self.client.focus_window(win.id) {
            Ok(true) => Ok(()),
            Ok(false) => unable("window could not be focused"),
            Err(e) => {
                self.mark_unavailable();
                unable(format!("GNOME Shell FocusWindow failed: {e}"))
            }
        }
    }

    /// Toggle always-on-top state for a window by its MetaWindow ID.
    pub fn set_above(&self, id: u32, above: bool) -> Result<(), Error> {
        if !self.is_available() {
            return unable("GNOME Shell companion extension is unavailable");
        }
        match self.client.set_above(id, above) {
            Ok(true) => Ok(()),
            Ok(false) => unable("window not found"),
            Err(e) => {
                self.mark_unavailable();
                unable(format!("GNOME Shell SetAbove failed: {e}"))
            }
        }
    }

    /// Query the logical monitor work area `(x, y, width, height)` for the monitor
    /// containing `id` (or the primary monitor when `id == 0`).
    ///
    /// Returns `None` if the extension is unavailable, returns an empty area, or does not
    /// yet implement `GetWorkArea` (`UnknownMethod`, preserving availability cache).
    pub fn get_work_area(&self, id: u32) -> Option<(i32, i32, i32, i32)> {
        if !self.is_available() {
            return None;
        }
        match self.client.get_work_area(id) {
            Ok((x, y, w, h)) if w > 0 && h > 0 => Some((x, y, w, h)),
            Ok(_) => None,
            Err(e) => {
                if !is_unknown_method_error(&e) {
                    self.mark_unavailable();
                }
                None
            }
        }
    }

    /// Best-effort move of a window to global logical coordinates `(x, y)`.
    ///
    /// If an older version of the companion extension is installed without `MoveWindow`
    /// (`UnknownMethod`), returns `false` without invalidating the availability cache.
    pub fn move_window(&self, id: u32, x: i32, y: i32) -> bool {
        if !self.is_available() {
            return false;
        }
        match self.client.move_window(id, x, y) {
            Ok(ok) => ok,
            Err(e) => {
                if !is_unknown_method_error(&e) {
                    self.mark_unavailable();
                }
                false
            }
        }
    }

    /// Best-effort click-ring overlay at global logical desktop coordinates `(x, y)`.
    /// Returns `true` if the extension acknowledged the ring, `false` otherwise.
    pub fn show_click_ring(&self, x: i32, y: i32) -> bool {
        if !self.click_ring_enabled || !self.is_available() {
            return false;
        }
        match self.client.show_click_ring(x, y) {
            Ok(ok) => ok,
            Err(_) => {
                self.mark_unavailable();
                false
            }
        }
    }

    /// Best-effort focus and raise of a window by its MetaWindow ID (also unminimizes if needed).
    pub fn focus_window(&self, id: u32) -> bool {
        if !self.is_available() {
            return false;
        }
        match self.client.focus_window(id) {
            Ok(ok) => ok,
            Err(e) => {
                if !is_unknown_method_error(&e) {
                    self.mark_unavailable();
                }
                false
            }
        }
    }

    /// Best-effort signal to the GNOME Shell companion extension that an agent run is active
    /// (`true`, enabling dynamic single-key `Esc` capture) or idle (`false`, releasing it).
    ///
    /// If an older version of the companion extension is installed without `SetActive`
    /// (`UnknownMethod`), returns `false` without invalidating the bridge's availability cache
    /// so window geometry, focus, and click-ring support continue working uninterrupted.
    pub fn set_active(&self, active: bool) -> bool {
        if !self.is_available() {
            return false;
        }
        match self.client.set_active(active) {
            Ok(ok) => ok,
            Err(e) => {
                if !is_unknown_method_error(&e) {
                    self.mark_unavailable();
                }
                false
            }
        }
    }

    /// Best-effort temporary hide/restore of a window via `org.heykalino.Shell::SetWindowHidden`.
    ///
    /// - `passthrough = false`: hides the compositor actor during screenshot capture.
    /// - `passthrough = true`: also enables pointer passthrough during overlapping pointer actions.
    ///
    /// If an older version of the companion extension is installed without `SetWindowHidden`
    /// (`UnknownMethod`), returns `false` without invalidating the availability cache.
    pub fn set_window_hidden(&self, id: u32, hidden: bool, passthrough: bool) -> bool {
        if !self.is_available() {
            return false;
        }
        match self.client.set_window_hidden(id, hidden, passthrough) {
            Ok(ok) => ok,
            Err(e) => {
                if !is_unknown_method_error(&e) {
                    self.mark_unavailable();
                }
                false
            }
        }
    }
}

fn is_unknown_method_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("unknownmethod") || lower.contains("no such method")
}

impl Default for ShellExtBridge {
    fn default() -> Self {
        Self::new()
    }
}

/// Build the D-Bus signal match rule for `org.heykalino.Shell::StopRequested` at
/// `/org/heykalino/Shell`.
///
/// Subscribing by well-known `sender` succeeds even when the companion extension is not yet
/// installed or enabled, and automatically receives signals if the extension is enabled or
/// restarted after `kalino-agent` starts.
#[allow(dead_code)]
pub fn stop_requested_match_rule() -> Result<MatchRule<'static>, zbus::Error> {
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(SHELL_EXT_BUS)?
        .path(SHELL_EXT_PATH)?
        .interface(SHELL_EXT_IFACE)?
        .member(STOP_REQUESTED_SIGNAL)?
        .build();
    Ok(rule)
}

/// Build the D-Bus signal match rule for `org.heykalino.Shell::ToggleRequested` at
/// `/org/heykalino/Shell`.
#[allow(dead_code)]
pub fn toggle_requested_match_rule() -> Result<MatchRule<'static>, zbus::Error> {
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(SHELL_EXT_BUS)?
        .path(SHELL_EXT_PATH)?
        .interface(SHELL_EXT_IFACE)?
        .member(TOGGLE_REQUESTED_SIGNAL)?
        .build();
    Ok(rule)
}

/// Build the D-Bus signal match rule covering all signals on `org.heykalino.Shell`
/// at `/org/heykalino/Shell` (`StopRequested`, `ToggleRequested`).
pub fn shell_ext_signals_match_rule() -> Result<MatchRule<'static>, zbus::Error> {
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(SHELL_EXT_BUS)?
        .path(SHELL_EXT_PATH)?
        .interface(SHELL_EXT_IFACE)?
        .build();
    Ok(rule)
}

/// Check whether a received D-Bus signal header matches `org.heykalino.Shell::StopRequested`
/// on `/org/heykalino/Shell`.
pub fn is_stop_requested_signal(
    path: Option<&str>,
    interface: Option<&str>,
    member: Option<&str>,
) -> bool {
    path == Some(SHELL_EXT_PATH)
        && interface == Some(SHELL_EXT_IFACE)
        && member == Some(STOP_REQUESTED_SIGNAL)
}

/// Check whether a received D-Bus signal header matches `org.heykalino.Shell::ToggleRequested`
/// on `/org/heykalino/Shell`.
pub fn is_toggle_requested_signal(
    path: Option<&str>,
    interface: Option<&str>,
    member: Option<&str>,
) -> bool {
    path == Some(SHELL_EXT_PATH)
        && interface == Some(SHELL_EXT_IFACE)
        && member == Some(TOGGLE_REQUESTED_SIGNAL)
}

/// Handle to the background session D-Bus listener for `org.heykalino.Shell` signals
/// (`StopRequested` and `ToggleRequested`).
///
/// Dropping or closing the handle suppresses any further callback invocations cleanly.
pub struct ShellExtStopHandle {
    stopped: Arc<AtomicBool>,
}

impl ShellExtStopHandle {
    /// Start listening for `org.heykalino.Shell::StopRequested` on the session D-Bus in a
    /// non-blocking background thread. Returns immediately.
    #[allow(dead_code)]
    pub fn start(on_stop_requested: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self::start_with_toggle(on_stop_requested, Arc::new(|| {}))
    }

    /// Start listening for both `org.heykalino.Shell::StopRequested` and
    /// `org.heykalino.Shell::ToggleRequested` on the session D-Bus in a single non-blocking
    /// background thread. Returns immediately.
    pub fn start_with_toggle(
        on_stop_requested: Arc<dyn Fn() + Send + Sync>,
        on_toggle_requested: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let stopped = Arc::new(AtomicBool::new(false));
        let thread_stopped = stopped.clone();
        let _ = std::thread::Builder::new()
            .name("kalino-shell-ext-signals".into())
            .spawn(move || {
                run_shell_signal_listener(thread_stopped, on_stop_requested, on_toggle_requested);
            });
        Self { stopped }
    }

    /// Mark the listener stopped so no further callbacks are dispatched.
    pub fn close(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }
}

impl Drop for ShellExtStopHandle {
    fn drop(&mut self) {
        self.close();
    }
}

fn run_shell_signal_listener(
    stopped: Arc<AtomicBool>,
    on_stop_requested: Arc<dyn Fn() + Send + Sync>,
    on_toggle_requested: Arc<dyn Fn() + Send + Sync>,
) {
    if stopped.load(Ordering::SeqCst) {
        return;
    }

    let Ok(conn) = Connection::session() else {
        return;
    };

    let Ok(rule) = shell_ext_signals_match_rule() else {
        return;
    };

    let Ok(iter) = MessageIterator::for_match_rule(rule, &conn, None) else {
        return;
    };

    for msg in iter {
        if stopped.load(Ordering::SeqCst) {
            break;
        }
        let Ok(msg) = msg else {
            break;
        };
        let hdr = msg.header();
        let path = hdr.path().map(|p| p.as_str());
        let iface = hdr.interface().map(|i| i.as_str());
        let member = hdr.member().map(|m| m.as_str());
        if is_stop_requested_signal(path, iface, member) {
            on_stop_requested();
        } else if is_toggle_requested_signal(path, iface, member) {
            on_toggle_requested();
        }
    }
}

/// Whether click-ring feedback is enabled (on by default when the companion extension is active,
/// matching X11's click ring; set `KALINO_CLICK_RING=0` or `false` to opt out).
pub(crate) fn click_ring_enabled_from_env() -> bool {
    parse_click_ring_env(std::env::var("KALINO_CLICK_RING").ok().as_deref())
}

fn parse_click_ring_env(val: Option<&str>) -> bool {
    !matches!(
        val.map(str::trim),
        Some(v)
            if v.eq_ignore_ascii_case("0")
                || v.eq_ignore_ascii_case("false")
                || v.eq_ignore_ascii_case("off")
                || v.eq_ignore_ascii_case("no")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    /// Serializes live session D-Bus tests that claim the shared `org.heykalino.Shell` bus name.
    static DBUS_BUS_TEST_LOCK: Mutex<()> = Mutex::new(());

    struct MockShellExtClient {
        owned: AtomicBool,
        fail_list: AtomicBool,
        fail_focus: AtomicBool,
        fail_ring: AtomicBool,
        fail_set_active: Mutex<Option<String>>,
        fail_set_window_hidden: Mutex<Option<String>>,
        fail_get_work_area: Mutex<Option<String>>,
        fail_move_window: Mutex<Option<String>>,
        work_area: Mutex<(i32, i32, i32, i32)>,
        windows_json: Mutex<String>,
        owner_probes: AtomicUsize,
        focused_ids: Mutex<Vec<u32>>,
        above_calls: Mutex<Vec<(u32, bool)>>,
        move_calls: Mutex<Vec<(u32, i32, i32)>>,
        ring_calls: Mutex<Vec<(i32, i32)>>,
        active_calls: Mutex<Vec<bool>>,
        hidden_calls: Mutex<Vec<(u32, bool, bool)>>,
    }

    impl MockShellExtClient {
        fn available(windows_json: &str) -> Self {
            Self {
                owned: AtomicBool::new(true),
                fail_list: AtomicBool::new(false),
                fail_focus: AtomicBool::new(false),
                fail_ring: AtomicBool::new(false),
                fail_set_active: Mutex::new(None),
                fail_set_window_hidden: Mutex::new(None),
                fail_get_work_area: Mutex::new(None),
                fail_move_window: Mutex::new(None),
                work_area: Mutex::new((0, 32, 1920, 1048)),
                windows_json: Mutex::new(windows_json.to_string()),
                owner_probes: AtomicUsize::new(0),
                focused_ids: Mutex::new(Vec::new()),
                above_calls: Mutex::new(Vec::new()),
                move_calls: Mutex::new(Vec::new()),
                ring_calls: Mutex::new(Vec::new()),
                active_calls: Mutex::new(Vec::new()),
                hidden_calls: Mutex::new(Vec::new()),
            }
        }

        fn absent() -> Self {
            let m = Self::available("[]");
            m.owned.store(false, Ordering::SeqCst);
            m
        }
    }

    impl ShellExtClient for MockShellExtClient {
        fn name_has_owner(&self) -> Result<bool, String> {
            self.owner_probes.fetch_add(1, Ordering::SeqCst);
            Ok(self.owned.load(Ordering::SeqCst))
        }

        fn list_windows(&self) -> Result<String, String> {
            if self.fail_list.load(Ordering::SeqCst) {
                return Err("org.freedesktop.DBus.Error.ServiceUnknown".to_string());
            }
            Ok(self.windows_json.lock().unwrap().clone())
        }

        fn focus_window(&self, id: u32) -> Result<bool, String> {
            if self.fail_focus.load(Ordering::SeqCst) {
                return Err("org.freedesktop.DBus.Error.NoReply".to_string());
            }
            self.focused_ids.lock().unwrap().push(id);
            Ok(true)
        }

        fn set_above(&self, id: u32, above: bool) -> Result<bool, String> {
            self.above_calls.lock().unwrap().push((id, above));
            Ok(true)
        }

        fn get_work_area(&self, _id: u32) -> Result<(i32, i32, i32, i32), String> {
            if let Some(err) = self.fail_get_work_area.lock().unwrap().clone() {
                return Err(err);
            }
            Ok(*self.work_area.lock().unwrap())
        }

        fn move_window(&self, id: u32, x: i32, y: i32) -> Result<bool, String> {
            if let Some(err) = self.fail_move_window.lock().unwrap().clone() {
                return Err(err);
            }
            self.move_calls.lock().unwrap().push((id, x, y));
            Ok(true)
        }

        fn show_click_ring(&self, x: i32, y: i32) -> Result<bool, String> {
            if self.fail_ring.load(Ordering::SeqCst) {
                return Err("org.freedesktop.DBus.Error.NoReply".to_string());
            }
            self.ring_calls.lock().unwrap().push((x, y));
            Ok(true)
        }

        fn set_active(&self, active: bool) -> Result<bool, String> {
            if let Some(err) = self.fail_set_active.lock().unwrap().clone() {
                return Err(err);
            }
            self.active_calls.lock().unwrap().push(active);
            Ok(true)
        }

        fn set_window_hidden(&self, id: u32, hidden: bool, passthrough: bool) -> Result<bool, String> {
            if let Some(err) = self.fail_set_window_hidden.lock().unwrap().clone() {
                return Err(err);
            }
            self.hidden_calls.lock().unwrap().push((id, hidden, passthrough));
            Ok(true)
        }
    }

    #[test]
    fn parse_windows_preserves_stacking_filters_minimized_and_non_normal_and_translates_origin() {
        let raw = r#"[
            {"id": 42, "title": "Front Editor", "wm_class": "Code", "pid": 1234, "x": 2020, "y": 150, "width": 1200, "height": 800, "focused": true, "minimized": false, "above": false, "window_type": "normal"},
            {"id": 43, "title": "Hidden Minimized", "wm_class": "Files", "pid": 2222, "x": 1950, "y": 50, "width": 600, "height": 400, "focused": false, "minimized": true, "above": false},
            {"id": 44, "title": "Top Bar Dock", "wm_class": "gnome-shell", "pid": 1000, "x": 1920, "y": 0, "width": 1920, "height": 32, "focused": false, "minimized": false, "above": true, "window_type": "dock"},
            {"id": 45, "title": "Zero Size Ghost", "wm_class": "Ghost", "pid": 3333, "x": 2000, "y": 200, "width": 0, "height": 100, "focused": false, "minimized": false, "above": false},
            {"id": 10, "title": "Back Browser", "wm_class": "firefox", "pid": -1, "x": 1920, "y": 120, "width": 1000, "height": 700, "focused": false, "minimized": false, "above": false}
        ]"#;

        let parsed = parse_windows_json(raw).expect("valid JSON should parse");
        assert_eq!(parsed.len(), 2);
        // Front-to-back stacking order preserved: 42 before 10.
        assert_eq!(parsed[0].id, 42);
        assert_eq!(parsed[0].wm_class, "Code");
        assert!(parsed[0].focused);
        assert_eq!(parsed[1].id, 10);
        assert_eq!(parsed[1].pid, 0); // negative pid clamped to 0

        // Translate for secondary monitor at positive origin (1920, 0).
        let v0 = parsed[0].to_protocol_value((1920, 0));
        assert_eq!(
            v0,
            json!({
                "id": "0x0000002a",
                "app": "Code",
                "title": "Front Editor",
                "x": 100,
                "y": 150,
                "w": 1200,
                "h": 800,
                "pid": 1234
            })
        );

        // Translate for left-of-primary monitor at negative origin (-1920, 120).
        let v1 = parsed[1].to_protocol_value((-1920, 120));
        assert_eq!(v1["x"], json!(3840));
        assert_eq!(v1["y"], json!(0));
        assert_eq!(v1["w"], json!(1000));
        assert_eq!(v1["h"], json!(700));
    }

    #[test]
    fn absent_extension_caches_negative_probe_and_recovers_after_ttl() {
        let client = Arc::new(MockShellExtClient::absent());
        let bridge = ShellExtBridge::with_client(
            client.clone(),
            Duration::from_secs(5),
            Duration::from_secs(2),
            true,
        );

        let t0 = Instant::now();
        assert!(!bridge.is_available_at(t0));
        assert_eq!(client.owner_probes.load(Ordering::SeqCst), 1);

        // Subsequent checks within ABSENT_TTL must hit the cache (no D-Bus spam).
        assert!(!bridge.is_available_at(t0 + Duration::from_secs(1)));
        assert!(!bridge.is_available_at(t0 + Duration::from_secs(4)));
        assert_eq!(client.owner_probes.load(Ordering::SeqCst), 1);

        // Extension gets enabled by user; after ABSENT_TTL expires, bridge detects it.
        client.owned.store(true, Ordering::SeqCst);
        assert!(bridge.is_available_at(t0 + Duration::from_secs(5)));
        assert_eq!(client.owner_probes.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn mocked_bridge_supports_windows_focus_activate_set_above_and_click_ring() {
        let sample = r#"[
            {"id": 16, "title": "Terminal", "wm_class": "org.gnome.Terminal", "pid": 500, "x": 1970, "y": 80, "width": 800, "height": 500, "focused": true, "minimized": false, "above": false},
            {"id": 32, "title": "Mozilla Firefox", "wm_class": "firefox", "pid": 600, "x": 1920, "y": 0, "width": 1920, "height": 1080, "focused": false, "minimized": false, "above": false}
        ]"#;
        let client = Arc::new(MockShellExtClient::available(sample));
        let bridge = ShellExtBridge::with_client(
            client.clone(),
            Duration::from_secs(5),
            Duration::from_secs(2),
            true,
        );

        assert!(bridge.is_available());

        // windows() translates by origin (1920, 0).
        let wins = bridge.windows((1920, 0));
        assert_eq!(wins.len(), 2);
        assert_eq!(wins[0]["id"], "0x00000010");
        assert_eq!(wins[0]["x"], 50);
        assert_eq!(wins[0]["y"], 80);
        assert_eq!(wins[1]["id"], "0x00000020");
        assert_eq!(wins[1]["x"], 0);

        // focus() returns the focused window's (hex_id, app).
        assert_eq!(
            bridge.focus(),
            ("0x00000010".to_string(), "org.gnome.Terminal".to_string())
        );

        // activate() matches by app, title, hex id, and decimal id.
        bridge.activate("firefox").unwrap();
        bridge.activate("Terminal").unwrap();
        bridge.activate("0x00000020").unwrap();
        bridge.activate("16").unwrap();
        assert_eq!(*client.focused_ids.lock().unwrap(), vec![32, 16, 32, 16]);
        assert!(bridge.activate("NonexistentApp").is_err());

        // set_above() forwards to SetAbove.
        bridge.set_above(16, true).unwrap();
        assert_eq!(*client.above_calls.lock().unwrap(), vec![(16, true)]);

        // get_work_area() and move_window() forward to GetWorkArea and MoveWindow.
        assert_eq!(bridge.get_work_area(16), Some((0, 32, 1920, 1048)));
        assert!(bridge.move_window(16, 1544, 137));
        assert_eq!(*client.move_calls.lock().unwrap(), vec![(16, 1544, 137)]);

        // show_click_ring() forwards to ShowClickRing.
        assert!(bridge.show_click_ring(2100, 300));
        assert_eq!(*client.ring_calls.lock().unwrap(), vec![(2100, 300)]);
    }

    #[test]
    fn rpc_errors_invalidate_availability_and_degrade_gracefully() {
        let client = Arc::new(MockShellExtClient::available("[]"));
        client.fail_list.store(true, Ordering::SeqCst);
        let bridge = ShellExtBridge::with_client(
            client.clone(),
            Duration::from_secs(5),
            Duration::from_secs(2),
            true,
        );

        assert!(bridge.is_available());
        // ListWindows error invalidates availability and returns empty without panic.
        assert!(bridge.windows((0, 0)).is_empty());
        assert!(!bridge.is_available());
        assert_eq!(bridge.focus(), (String::new(), String::new()));
        assert!(bridge.activate("firefox").is_err());
        assert!(!bridge.show_click_ring(10, 20));
    }

    #[test]
    fn click_ring_env_opt_out_disables_show_click_ring_without_affecting_geometry() {
        assert!(parse_click_ring_env(None));
        assert!(parse_click_ring_env(Some("1")));
        assert!(parse_click_ring_env(Some("true")));
        assert!(!parse_click_ring_env(Some("0")));
        assert!(!parse_click_ring_env(Some("false")));
        assert!(!parse_click_ring_env(Some("OFF")));
        assert!(!parse_click_ring_env(Some("no")));

        let client = Arc::new(MockShellExtClient::available("[]"));
        let bridge = ShellExtBridge::with_client(
            client.clone(),
            Duration::from_secs(5),
            Duration::from_secs(2),
            false,
        );
        assert!(bridge.is_available());
        assert!(!bridge.show_click_ring(100, 200));
        assert!(client.ring_calls.lock().unwrap().is_empty());
    }

    #[test]
    fn stop_requested_match_rule_and_signal_matching() {
        let rule = stop_requested_match_rule().expect("match rule should build");
        assert_eq!(rule.msg_type(), Some(zbus::message::Type::Signal));
        assert_eq!(
            rule.sender().map(|s| s.as_str()),
            Some(SHELL_EXT_BUS)
        );
        assert_eq!(
            rule.path_spec(),
            Some(&zbus::match_rule::PathSpec::Path(
                SHELL_EXT_PATH.try_into().unwrap()
            ))
        );
        assert!(rule.to_string().contains("type='signal'"));
        assert!(rule.to_string().contains("sender='org.heykalino.Shell'"));
        assert!(rule.to_string().contains("path='/org/heykalino/Shell'"));
        assert!(rule.to_string().contains("interface='org.heykalino.Shell'"));
        assert!(rule.to_string().contains("member='StopRequested'"));
        assert_eq!(
            rule.interface().map(|i| i.as_str()),
            Some(SHELL_EXT_IFACE)
        );
        assert_eq!(
            rule.member().map(|m| m.as_str()),
            Some(STOP_REQUESTED_SIGNAL)
        );

        assert!(is_stop_requested_signal(
            Some(SHELL_EXT_PATH),
            Some(SHELL_EXT_IFACE),
            Some(STOP_REQUESTED_SIGNAL),
        ));
        assert!(!is_stop_requested_signal(
            Some("/org/heykalino/Other"),
            Some(SHELL_EXT_IFACE),
            Some(STOP_REQUESTED_SIGNAL),
        ));
        assert!(!is_stop_requested_signal(
            Some(SHELL_EXT_PATH),
            Some("org.other.Shell"),
            Some(STOP_REQUESTED_SIGNAL),
        ));
        assert!(!is_stop_requested_signal(
            Some(SHELL_EXT_PATH),
            Some(SHELL_EXT_IFACE),
            Some("OtherSignal"),
        ));
        assert!(!is_stop_requested_signal(
            None,
            Some(SHELL_EXT_IFACE),
            Some(STOP_REQUESTED_SIGNAL),
        ));
    }

    #[test]
    fn stop_handle_gracefully_handles_missing_session_dbus() {
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_cb = hits.clone();
        // Must return immediately without panicking or blocking even when no D-Bus session exists.
        let handle = ShellExtStopHandle::start(Arc::new(move || {
            hits_cb.fetch_add(1, Ordering::SeqCst);
        }));
        handle.close();
        drop(handle);
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn stop_handle_receives_signal_across_late_start_and_restart_when_session_bus_present() {
        let _bus_guard = DBUS_BUS_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Only run the live D-Bus assertion when a session bus is available (e.g. dbus-run-session).
        let Ok(probe_conn) = Connection::session() else {
            return;
        };
        drop(probe_conn);

        let hits = Arc::new(AtomicUsize::new(0));
        let hits_cb = hits.clone();

        // Start listening BEFORE org.heykalino.Shell has any owner on the session bus.
        let handle = ShellExtStopHandle::start(Arc::new(move || {
            hits_cb.fetch_add(1, Ordering::SeqCst);
        }));
        std::thread::sleep(Duration::from_millis(100));

        // 1. Extension starts later, claims org.heykalino.Shell, and emits StopRequested.
        {
            let ext_conn = Connection::session().expect("extension session conn");
            ext_conn
                .request_name(SHELL_EXT_BUS)
                .expect("request_name org.heykalino.Shell");
            ext_conn
                .emit_signal(
                    None::<&str>,
                    SHELL_EXT_PATH,
                    SHELL_EXT_IFACE,
                    STOP_REQUESTED_SIGNAL,
                    &(),
                )
                .expect("emit first StopRequested");

            let deadline = Instant::now() + Duration::from_secs(2);
            while hits.load(Ordering::SeqCst) < 1 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(hits.load(Ordering::SeqCst), 1);
        }

        // 2. Extension restarts (previous owner dropped, new connection claims org.heykalino.Shell).
        std::thread::sleep(Duration::from_millis(50));
        let ext_conn2 = Connection::session().expect("extension restart session conn");
        ext_conn2
            .request_name(SHELL_EXT_BUS)
            .expect("re-claim org.heykalino.Shell");
        ext_conn2
            .emit_signal(
                None::<&str>,
                SHELL_EXT_PATH,
                SHELL_EXT_IFACE,
                STOP_REQUESTED_SIGNAL,
                &(),
            )
            .expect("emit second StopRequested");

        let deadline = Instant::now() + Duration::from_secs(2);
        while hits.load(Ordering::SeqCst) < 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(hits.load(Ordering::SeqCst), 2);

        // 3. Closing the handle suppresses any further callbacks.
        handle.close();
        ext_conn2
            .emit_signal(
                None::<&str>,
                SHELL_EXT_PATH,
                SHELL_EXT_IFACE,
                STOP_REQUESTED_SIGNAL,
                &(),
            )
            .expect("emit third StopRequested");
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(hits.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn set_active_forwards_and_preserves_bridge_on_unknown_method() {
        let client = Arc::new(MockShellExtClient::available("[]"));
        let bridge = ShellExtBridge::with_client(
            client.clone(),
            Duration::from_secs(5),
            Duration::from_secs(2),
            true,
        );

        assert!(bridge.set_active(true));
        assert!(bridge.set_active(false));
        assert_eq!(*client.active_calls.lock().unwrap(), vec![true, false]);

        // Older extension without SetActive returns UnknownMethod: bridge stays available.
        *client.fail_set_active.lock().unwrap() =
            Some("org.freedesktop.DBus.Error.UnknownMethod: No such method 'SetActive'".into());
        assert!(!bridge.set_active(true));
        assert!(bridge.is_available());

        // Real transport/service error invalidates availability cache.
        *client.fail_set_active.lock().unwrap() =
            Some("org.freedesktop.DBus.Error.ServiceUnknown".into());
        assert!(!bridge.set_active(true));
        assert!(!bridge.is_available());
    }

    #[test]
    fn get_work_area_and_move_window_preserve_bridge_on_unknown_method() {
        let client = Arc::new(MockShellExtClient::available("[]"));
        let bridge = ShellExtBridge::with_client(
            client.clone(),
            Duration::from_secs(5),
            Duration::from_secs(2),
            true,
        );

        // Older extension without GetWorkArea / MoveWindow returns UnknownMethod: bridge stays available.
        *client.fail_get_work_area.lock().unwrap() =
            Some("org.freedesktop.DBus.Error.UnknownMethod: No such method 'GetWorkArea'".into());
        *client.fail_move_window.lock().unwrap() =
            Some("org.freedesktop.DBus.Error.UnknownMethod: No such method 'MoveWindow'".into());
        assert_eq!(bridge.get_work_area(1), None);
        assert!(bridge.is_available());
        assert!(!bridge.move_window(1, 100, 200));
        assert!(bridge.is_available());

        // Real transport/service error invalidates availability cache.
        *client.fail_move_window.lock().unwrap() =
            Some("org.freedesktop.DBus.Error.ServiceUnknown".into());
        assert!(!bridge.move_window(1, 100, 200));
        assert!(!bridge.is_available());
    }

    #[test]
    fn dbus_set_active_roundtrip_when_session_bus_present() {
        let _bus_guard = DBUS_BUS_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(probe_conn) = Connection::session() else {
            return;
        };
        drop(probe_conn);

        struct MockShellDbus {
            calls: Arc<Mutex<Vec<bool>>>,
            moves: Arc<Mutex<Vec<(u32, i32, i32)>>>,
        }

        #[zbus::interface(name = "org.heykalino.Shell")]
        impl MockShellDbus {
            fn set_active(&self, active: bool) -> bool {
                self.calls.lock().unwrap().push(active);
                true
            }
            fn get_work_area(&self, _id: u32) -> (i32, i32, i32, i32) {
                (0, 32, 1920, 1048)
            }
            fn move_window(&self, id: u32, x: i32, y: i32) -> bool {
                self.moves.lock().unwrap().push((id, x, y));
                true
            }
        }

        let calls = Arc::new(Mutex::new(Vec::new()));
        let moves = Arc::new(Mutex::new(Vec::new()));
        let svc = MockShellDbus {
            calls: calls.clone(),
            moves: moves.clone(),
        };
        let _server = Builder::session()
            .expect("server builder")
            .name(SHELL_EXT_BUS)
            .expect("request bus name")
            .serve_at(SHELL_EXT_PATH, svc)
            .expect("serve at path")
            .build()
            .expect("start mock org.heykalino.Shell");

        let bridge = ShellExtBridge::new();
        assert!(bridge.is_available());
        assert!(bridge.set_active(true));
        assert!(bridge.set_active(false));
        assert_eq!(*calls.lock().unwrap(), vec![true, false]);
        assert_eq!(bridge.get_work_area(42), Some((0, 32, 1920, 1048)));
        assert!(bridge.move_window(42, 1544, 137));
        assert_eq!(*moves.lock().unwrap(), vec![(42, 1544, 137)]);
    }

    #[test]
    fn set_window_hidden_forwards_and_preserves_bridge_on_unknown_method() {
        let client = Arc::new(MockShellExtClient::available("[]"));
        let bridge = ShellExtBridge::with_client(
            client.clone(),
            Duration::from_secs(5),
            Duration::from_secs(2),
            true,
        );

        assert!(bridge.set_window_hidden(99, true, false));
        assert!(bridge.set_window_hidden(99, false, false));
        assert!(bridge.set_window_hidden(99, true, true));
        assert_eq!(
            *client.hidden_calls.lock().unwrap(),
            vec![(99, true, false), (99, false, false), (99, true, true)]
        );

        // Older extension without SetWindowHidden returns UnknownMethod: bridge stays available.
        *client.fail_set_window_hidden.lock().unwrap() =
            Some("org.freedesktop.DBus.Error.UnknownMethod: No such method 'SetWindowHidden'".into());
        assert!(!bridge.set_window_hidden(99, true, false));
        assert!(bridge.is_available());

        // Real transport/service error invalidates availability cache.
        *client.fail_set_window_hidden.lock().unwrap() =
            Some("org.freedesktop.DBus.Error.ServiceUnknown".into());
        assert!(!bridge.set_window_hidden(99, true, false));
        assert!(!bridge.is_available());
    }

    #[test]
    fn toggle_requested_match_rule_and_signal_matching() {
        let rule = toggle_requested_match_rule().expect("toggle match rule should build");
        assert!(rule.to_string().contains("member='ToggleRequested'"));
        assert!(is_toggle_requested_signal(
            Some(SHELL_EXT_PATH),
            Some(SHELL_EXT_IFACE),
            Some(TOGGLE_REQUESTED_SIGNAL),
        ));
        assert!(!is_toggle_requested_signal(
            Some(SHELL_EXT_PATH),
            Some(SHELL_EXT_IFACE),
            Some(STOP_REQUESTED_SIGNAL),
        ));

        let combined = shell_ext_signals_match_rule().expect("combined rule should build");
        assert!(combined.to_string().contains("sender='org.heykalino.Shell'"));
        assert!(combined.to_string().contains("interface='org.heykalino.Shell'"));
        assert!(!combined.to_string().contains("member="));
    }

    #[test]
    fn signal_handle_dispatches_both_stop_and_toggle_when_session_bus_present() {
        let _bus_guard = DBUS_BUS_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(probe_conn) = Connection::session() else {
            return;
        };
        drop(probe_conn);

        let stops = Arc::new(AtomicUsize::new(0));
        let toggles = Arc::new(AtomicUsize::new(0));
        let stops_cb = stops.clone();
        let toggles_cb = toggles.clone();

        let handle = ShellExtStopHandle::start_with_toggle(
            Arc::new(move || {
                stops_cb.fetch_add(1, Ordering::SeqCst);
            }),
            Arc::new(move || {
                toggles_cb.fetch_add(1, Ordering::SeqCst);
            }),
        );
        std::thread::sleep(Duration::from_millis(100));

        let ext_conn = Connection::session().expect("extension session conn");
        ext_conn
            .request_name(SHELL_EXT_BUS)
            .expect("request_name org.heykalino.Shell");
        ext_conn
            .emit_signal(
                None::<&str>,
                SHELL_EXT_PATH,
                SHELL_EXT_IFACE,
                TOGGLE_REQUESTED_SIGNAL,
                &(),
            )
            .expect("emit ToggleRequested");
        ext_conn
            .emit_signal(
                None::<&str>,
                SHELL_EXT_PATH,
                SHELL_EXT_IFACE,
                STOP_REQUESTED_SIGNAL,
                &(),
            )
            .expect("emit StopRequested");

        let deadline = Instant::now() + Duration::from_secs(2);
        while (toggles.load(Ordering::SeqCst) < 1 || stops.load(Ordering::SeqCst) < 1)
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(toggles.load(Ordering::SeqCst), 1);
        assert_eq!(stops.load(Ordering::SeqCst), 1);
        handle.close();
    }
}
