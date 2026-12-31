use crate::access::{self, Access, Acted, Near};
use crate::apps;
use crate::audio;
use crate::backend::Backend;
use kalino_agent_core::{
    action::Action,
    app::App,
    controls,
    desktop::Desktop,
    frame::Frame,
    hand::obj,
    picture::{encode, Format},
    rest::Redraws,
    wire::{Error, Json},
};
use serde_json::{json, Value};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

pub struct Linux {
    pub backend: Arc<dyn Backend>,
    pub access: Access,
    pub app: OnceLock<Arc<App>>, // the window's side, where the agent has its window
}

impl Linux {
    pub fn new(backend: Arc<dyn Backend>) -> Self {
        Self {
            backend,
            access: Access::default(),
            app: OnceLock::new(),
        }
    }
}

impl Desktop for Linux {
    fn generation(&self) -> u64 {
        self.backend.generation()
    }
    fn observed(&self, generation: u64) {
        self.backend.observed(generation)
    }
    fn check_input(&self, generation: u64) -> Result<(), Error> {
        self.backend.check_input(generation)
    }
    fn set_active(&self, active: bool) {
        self.backend.set_active(active)
    }
    fn redraws(&self) -> Option<Arc<Redraws>> {
        self.backend.redraws()
    }
    fn grab(&self) -> Result<Frame, Error> {
        self.backend.grab()
    }
    fn perform(&self, a: &Action) -> Result<(), Error> {
        if !a.target.is_empty() && matches!(a.kind.as_str(), "click" | "type" | "press" | "select" | "set_value") {
            return self.by_ref(a);
        }
        if a.kind == "activate_app" {
            self.backend.check_input(self.backend.generation())?;
            return apps::open(&a.string("app").unwrap_or_default(), self.backend.as_ref());
        }
        self.backend.perform(a)
    }
    fn composed(&self, f: &Frame, width: usize) -> Result<Frame, Error> {
        self.backend.compose(f, width)
    }
    fn encode(&self, f: &Frame, fmt: Format) -> Result<Vec<u8>, Error> {
        encode(f, fmt).map_err(Error::Unable)
    }
    fn windows(&self) -> Vec<Value> {
        self.backend.windows()
    }
    fn focus(&self) -> (String, String) {
        self.backend.focus()
    }
    fn reads_elements(&self) -> bool {
        true
    }
    /// The focused window's controls, with its app's open menus and popups, read through AT-SPI as the walk of
    /// kalino_agent_core::controls reads them (Access::elements). When the backend provides global window
    /// geometry (X11), matches by unique title and checks cross-window occlusion; otherwise (Wayland),
    /// discovers the active window directly via AT-SPI2.
    fn elements(&self) -> (Vec<Value>, bool) {
        let (sw, sh, _) = self.screen();
        if !self.backend.has_window_geometry() {
            let origin = self.backend.screen_origin();
            let (mut items, partial) = self.access.elements(None, (sw, sh), origin, &|_, _, _| true);
            for item in &mut items {
                shift_frame(item, origin.0, origin.1);
            }
            return (items, partial);
        }
        let origin = self.backend.screen_origin();
        let windows = self.windows();
        let Some(window) = self.focused(&windows) else {
            return (Vec::new(), false);
        };
        let title = window["title"].as_str().unwrap_or_default();
        if title.is_empty() || windows.iter().filter(|w| w["title"] == title).count() != 1 {
            return (Vec::new(), false);
        }
        let middle = |p: &str, l: &str| (window[p].as_i64().unwrap_or(0) + window[l].as_i64().unwrap_or(0) / 2) as i32;
        let (mut items, partial) = self.access.elements(
            Some((
                middle("x", "w").saturating_add(origin.0),
                middle("y", "h").saturating_add(origin.1),
                title,
            )),
            (sw, sh),
            origin,
            &|gx, gy, t| lands(&windows, gx - f64::from(origin.0), gy - f64::from(origin.1), t),
        );
        for item in &mut items {
            shift_frame(item, origin.0, origin.1);
        }
        (items, partial)
    }
    fn reads_controls(&self) -> bool {
        true
    }
    fn element_at(&self, x: i32, y: i32) -> Option<Value> {
        let (ox, oy) = self.backend.screen_origin();
        if !self.backend.has_window_geometry() {
            return Some(self.access.read(x.saturating_add(ox), y.saturating_add(oy), "", None));
        }
        let windows = self.windows();
        let title = front(&windows, x, y)
            .and_then(|w| w["title"].as_str())
            .unwrap_or_default();
        Some(self.access.read(x.saturating_add(ox), y.saturating_add(oy), title, None))
    }
    /// A reach that covers the screen reads the window with the keyboard's focus whole
    /// (controls::covers), from any point, NO_POINT too; never one of the agent's own.
    fn near(&self, x: i32, y: i32, reach: i32, budget: Option<Duration>) -> Option<Value> {
        let (sw, sh, _) = self.screen();
        let empty = || Some(json!({"near":[],"ms":0}));
        let whole = controls::covers(x.into(), y.into(), reach.into(), sw, sh);
        if !self.backend.has_window_geometry() {
            if !whole && (x < 0 || y < 0 || x as f64 >= sw || y as f64 >= sh || reach as f64 > sw) {
                return empty();
            }
            let origin = self.backend.screen_origin();
            let (gx, gy) = if whole {
                (x, y)
            } else {
                (x.saturating_add(origin.0), y.saturating_add(origin.1))
            };
            let ask = Near { reach, budget, screen: (sw as i32, sh as i32), origin, whole };
            let mut answer = self.access.read(gx, gy, "", Some(ask));
            if let Some(items) = answer["near"].as_array_mut() {
                for item in items.iter_mut() {
                    shift_frame(item, origin.0, origin.1);
                }
                items.retain(|item| {
                    if item[access::POPUP] == true {
                        return true;
                    }
                    let (u, v) = frame_center(&item["frame"]);
                    u >= 0 && v >= 0 && (u as f64) < sw && (v as f64) < sh
                });
                for item in items.iter_mut().filter_map(Value::as_object_mut) {
                    item.shift_remove(access::POPUP);
                }
            }
            return Some(answer);
        }
        let windows = self.windows();
        let found = if whole {
            self.focused(&windows)
        } else {
            front(&windows, x, y)
        };
        let Some(window) = found else {
            return empty();
        };
        let title = window["title"].as_str().unwrap_or_default();
        if title.is_empty()
            || (!whole && (x < 0 || y < 0 || x as f64 >= sw || y as f64 >= sh || reach as f64 > sw))
            || windows.iter().filter(|w| w["title"] == title).count() != 1
        {
            return empty();
        }
        let origin = self.backend.screen_origin();
        // read whole from the window's middle, which the reach takes in all of it from
        let middle = |p: &str, l: &str| (window[p].as_i64().unwrap_or(0) + window[l].as_i64().unwrap_or(0) / 2) as i32;
        let (u, v) = if whole { (middle("x", "w"), middle("y", "h")) } else { (x, y) };
        let ask = Near { reach, budget, screen: (sw as i32, sh as i32), origin, whole };
        let mut answer = self.access.read(u.saturating_add(origin.0), v.saturating_add(origin.1), title, Some(ask));
        let current = self.windows();
        let still = if whole { current.contains(window) } else { front(&current, u, v) == Some(window) };
        if !still {
            return empty();
        }
        if let Some(items) = answer["near"].as_array_mut() {
            for item in items.iter_mut() {
                shift_frame(item, origin.0, origin.1);
            }
            items.retain(|item| {
                if item[access::POPUP] == true {
                    return true; // over the windows of X, where they cannot be told apart
                }
                let (u, v) = frame_center(&item["frame"]);
                u >= 0
                    && v >= 0
                    && (u as f64) < sw
                    && (v as f64) < sh
                    && front(&current, u, v) == Some(window)
            });
            for item in items.iter_mut().filter_map(Value::as_object_mut) {
                item.shift_remove(access::POPUP);
            }
        }
        Some(answer)
    }
    fn screen(&self) -> (f64, f64, f64) {
        self.backend.screen_size()
    }
    fn health(&self) -> Json {
        let status = self.backend.health();
        obj(json!({
            "platform": "Linux",
            "apps": true,
            "dock": apps::dock(),
            "input": status.input,
            "missing": status.missing,
            "permissions": {
                "screen": status.screen,
                "input": status.input_ready,
                "microphone": self.has_microphone()
            }
        }))
    }
    fn show(&self, what: &Json) {
        if let Some(app) = self.app.get() {
            app.show(what)
        }
    }
    fn open(&self, url: &str) -> bool {
        Command::new("xdg-open").arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().is_ok()
    }
    fn has_microphone(&self) -> bool {
        audio::has_microphone()
    }
    fn microphone(&self, take: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), Error> {
        audio::microphone(take)
    }
    fn has_playing(&self) -> bool {
        audio::has_playing()
    }
    fn playing(&self, take: &mut dyn FnMut(&[u8]) -> bool) -> Result<(), Error> {
        audio::playing(take)
    }
}

impl Linux {
    /// The focused window; where that is none listed (a popup of its own has the focus), the frontmost one; never one
    /// of the agent's own.
    fn focused<'w>(&self, windows: &'w [Value]) -> Option<&'w Value> {
        let (focused, _) = self.focus();
        let listed = windows.iter().filter(|w| !mine(w));
        listed.clone().find(|w| w["id"] == focused.as_str()).or_else(|| listed.clone().next())
    }

    /// An action on a control of the list, found again by its ref (the action's target, Access::act): a click where
    /// it shows (a press, a select or typing that AT-SPI cannot do there clicks it too, plainly), or what AT-SPI does
    /// to it; typing then goes where the keyboard is.
    fn by_ref(&self, a: &Action) -> Result<(), Error> {
        let (sw, sh, _) = self.screen();
        let origin = self.backend.screen_origin();
        let acted = if self.backend.has_window_geometry() {
            let windows = self.windows();
            self.access.act(a, (sw, sh), origin, &|gx, gy, t| {
                lands(&windows, gx - f64::from(origin.0), gy - f64::from(origin.1), t)
            })?
        } else {
            self.access.act(a, (sw, sh), origin, &|_, _, _| true)?
        };
        if let Acted::At(x, y) = acted {
            let lx = x - f64::from(origin.0);
            let ly = y - f64::from(origin.1);
            let mut click = Action::new("click", "", if a.kind == "click" { a.args.clone() } else { Json::new() });
            click.args.insert("x".into(), json!(lx.round()));
            click.args.insert("y".into(), json!(ly.round()));
            click.window = a.window.clone();
            self.perform(&click)?;
        }
        if a.kind == "type" {
            let mut typing = a.clone();
            typing.target.clear();
            return self.perform(&typing);
        }
        Ok(())
    }
}

/// Translate an AT-SPI2 item's `frame` from global desktop coordinates into stream-local
/// coordinates by subtracting the monitor origin `(ox, oy)`.
fn shift_frame(item: &mut Value, ox: i32, oy: i32) {
    if ox == 0 && oy == 0 {
        return;
    }
    let Some(frame) = item.get_mut("frame").and_then(Value::as_object_mut) else {
        return;
    };
    for (key, delta) in [("x", ox), ("y", oy)] {
        if let Some(val) = frame.get_mut(key) {
            if let Some(n) = val.as_i64() {
                *val = json!(n - i64::from(delta));
            } else if let Some(n) = val.as_f64() {
                *val = json!(n - f64::from(delta));
            }
        }
    }
}

fn frame_center(f: &Value) -> (i32, i32) {
    let center = |p: &str, w: &str| {
        (f[p].as_f64().unwrap_or_default() + f[w].as_f64().unwrap_or_default() * 0.5)
            .round_ties_even() as i32
    };
    (center("x", "w"), center("y", "h"))
}

/// Whether a window is one of the agent's own.
fn mine(w: &&Value) -> bool {
    w["pid"].as_u64() == Some(std::process::id().into())
}

/// Whether a click at (x, y) lands in the window of that title: the first window there, front to back, the agent's own
/// looked through (a click goes through them).
fn lands(windows: &[Value], x: f64, y: f64, title: &str) -> bool {
    windows.iter().filter(|w| !mine(w)).find(|w| holds(w, x as i64, y as i64)).map_or(false, |w| w["title"] == title)
}

fn front(windows: &[Value], x: i32, y: i32) -> Option<&Value> {
    windows.iter().find(|w| holds(w, x.into(), y.into()))
}

/// Whether a window's box holds the point (x, y).
fn holds(w: &Value, x: i64, y: i64) -> bool {
    let pos = |k: &str| w[k].as_i64().unwrap_or(0);
    (pos("x")..pos("x") + pos("w")).contains(&x) && (pos("y")..pos("y") + pos("h")).contains(&y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::tests::FakeBus;
    use crate::backend::BackendHealth;
    use kalino_agent_core::wire::unable;
    use std::sync::Mutex;

    struct MockBackend {
        has_geometry: bool,
        origin: (i32, i32),
        windows: Vec<Value>,
        focus: (String, String),
        health: BackendHealth,
        performed: Mutex<Vec<Action>>,
        takeover: bool,
    }

    impl MockBackend {
        fn wayland() -> Self {
            Self::wayland_at((0, 0))
        }

        fn wayland_at(origin: (i32, i32)) -> Self {
            Self {
                has_geometry: false,
                origin,
                windows: Vec::new(),
                focus: Default::default(),
                health: BackendHealth {
                    input: "portal",
                    screen: false,
                    input_ready: true,
                    missing: vec!["screen".into()],
                },
                performed: Mutex::new(Vec::new()),
                takeover: false,
            }
        }

        fn x11(windows: Vec<Value>, focus: (&str, &str)) -> Self {
            Self {
                has_geometry: true,
                origin: (0, 0),
                windows,
                focus: (focus.0.into(), focus.1.into()),
                health: BackendHealth {
                    input: "xtest",
                    screen: true,
                    input_ready: true,
                    missing: Vec::new(),
                },
                performed: Mutex::new(Vec::new()),
                takeover: false,
            }
        }
    }

    impl Backend for MockBackend {
        fn check_input(&self, _generation: u64) -> Result<(), Error> {
            if self.takeover {
                unable("user took over; observe again")
            } else {
                Ok(())
            }
        }
        fn screen_size(&self) -> (f64, f64, f64) {
            (1920.0, 1080.0, 1.0)
        }
        fn screen_origin(&self) -> (i32, i32) {
            self.origin
        }
        fn grab(&self) -> Result<Frame, Error> {
            Frame::new(1, 1, vec![0, 0, 0, 255]).map_err(Error::Unable)
        }
        fn compose(&self, frame: &Frame, _width: usize) -> Result<Frame, Error> {
            Ok(frame.clone())
        }
        fn perform(&self, action: &Action) -> Result<(), Error> {
            self.performed.lock().unwrap().push(action.clone());
            Ok(())
        }
        fn has_window_geometry(&self) -> bool {
            self.has_geometry
        }
        fn windows(&self) -> Vec<Value> {
            self.windows.clone()
        }
        fn focus(&self) -> (String, String) {
            self.focus.clone()
        }
        fn health(&self) -> BackendHealth {
            self.health.clone()
        }
    }

    fn linux_with(backend: Arc<MockBackend>) -> Linux {
        let (bus, _, _) = FakeBus::sample_two_windows();
        Linux {
            backend,
            access: Access::with_mock(Arc::new(bus)),
            app: OnceLock::new(),
        }
    }

    #[test]
    fn wayland_elements_and_by_ref_work_without_x11_window_geometry() {
        let backend = Arc::new(MockBackend::wayland());
        let linux = linux_with(backend.clone());

        let (items, partial) = linux.elements();
        assert!(!partial);
        let submit = items
            .iter()
            .find(|v| v["label"] == "Submit")
            .expect("Submit button should be discovered via AT-SPI2");
        let target = submit["ref"].as_str().unwrap().to_string();

        let action = Action::new("click", &target, Json::new());
        linux.perform(&action).expect("by_ref click should succeed without X11 windows");

        let performed = backend.performed.lock().unwrap();
        assert_eq!(performed.len(), 1);
        assert_eq!(performed[0].kind, "click");
        assert_eq!(performed[0].point(), Some((150.0, 120.0)));
    }

    #[test]
    fn wayland_element_at_and_near_work_without_x11_window_geometry() {
        let backend = Arc::new(MockBackend::wayland());
        let linux = linux_with(backend);

        let at = linux.element_at(150, 120).unwrap();
        let path = at["path"].as_array().unwrap();
        assert_eq!(path[0], json!(["push button", "Submit"]));

        let near = linux.near(-1, -1, 3000, Some(Duration::from_secs(1))).unwrap();
        let items = near["near"].as_array().unwrap();
        let labels: Vec<&str> = items.iter().filter_map(|v| v["label"].as_str()).collect();
        assert!(labels.contains(&"Submit"));
        assert!(labels.contains(&"Copy"));
        // Internal POPUP marker must be stripped before returning to callers.
        assert!(items.iter().all(|v| v.get(access::POPUP).is_none()));
    }

    #[test]
    fn x11_near_preserves_window_occlusion_filtering() {
        // An occluding window covers (0..300, 0..300) in front of Active Window.
        let windows = vec![
            json!({"id": "0x2", "app": "Cover", "title": "Cover", "x": 0, "y": 0, "w": 300, "h": 300, "pid": 99999}),
            json!({"id": "0x1", "app": "ActiveApp", "title": "Active Window", "x": 0, "y": 0, "w": 800, "h": 600, "pid": 88888}),
        ];
        let backend = Arc::new(MockBackend::x11(windows, ("0x1", "ActiveApp")));
        let linux = linux_with(backend);

        let near = linux.near(-1, -1, 3000, Some(Duration::from_secs(1))).unwrap();
        let items = near["near"].as_array().unwrap();
        let labels: Vec<&str> = items.iter().filter_map(|v| v["label"].as_str()).collect();
        // Submit at (150, 120) is occluded by Cover on X11, while popup item Copy remains visible.
        assert!(!labels.contains(&"Submit"));
        assert!(labels.contains(&"Copy"));
    }

    #[test]
    fn health_surfaces_backend_readiness_and_missing_permissions() {
        let backend = Arc::new(MockBackend::wayland());
        let linux = linux_with(backend);

        let health = linux.health();
        assert_eq!(health["platform"], "Linux");
        assert_eq!(health["input"], "portal");
        assert_eq!(health["missing"], json!(["screen"]));
        assert_eq!(health["permissions"]["screen"], false);
        assert_eq!(health["permissions"]["input"], true);
    }

    #[test]
    fn activate_app_checks_input_takeover_before_launching() {
        let mut backend = MockBackend::wayland();
        backend.takeover = true;
        let linux = linux_with(Arc::new(backend));

        let mut args = Json::new();
        args.insert("app".into(), json!("Firefox"));
        let action = Action::new("activate_app", "", args);
        assert!(linux.perform(&action).is_err());
    }

    fn linux_with_offset(backend: Arc<MockBackend>, ox: i32, oy: i32) -> Linux {
        let (mut bus, _, _) = FakeBus::sample_two_windows();
        for node in bus.nodes.values_mut() {
            if node.extents.2 > 0 && node.extents.3 > 0 {
                node.extents.0 += ox;
                node.extents.1 += oy;
            }
        }
        Linux {
            backend,
            access: Access::with_mock(Arc::new(bus)),
            app: OnceLock::new(),
        }
    }

    #[test]
    fn wayland_multimonitor_origin_translates_elements_element_at_near_and_by_ref() {
        for (ox, oy) in [(1920, 0), (-1920, 120)] {
            let backend = Arc::new(MockBackend::wayland_at((ox, oy)));
            let linux = linux_with_offset(backend.clone(), ox, oy);

            // 1. elements() clips to the secondary monitor in global AT-SPI2 coordinates
            //    and returns stream-local logical frames.
            let (items, partial) = linux.elements();
            assert!(!partial);
            let submit = items
                .iter()
                .find(|v| v["label"] == "Submit")
                .expect("Submit button on secondary monitor should be discovered");
            assert_eq!(submit["frame"], json!({"x": 100.0, "y": 100.0, "w": 100.0, "h": 40.0}));
            let copy = items
                .iter()
                .find(|v| v["label"] == "Copy")
                .expect("Popup item on secondary monitor should be discovered");
            assert_eq!(copy["frame"], json!({"x": 210.0, "y": 210.0, "w": 100.0, "h": 30.0}));

            // 2. element_at() translates stream-local (150, 120) -> global (ox+150, oy+120).
            let at = linux.element_at(150, 120).unwrap();
            let path = at["path"].as_array().unwrap();
            assert_eq!(path[0], json!(["push button", "Submit"]));

            // 3. near() translates both point-local queries and whole-screen queries,
            //    and returns stream-local frames.
            let near_pt = linux.near(150, 120, 100, Some(Duration::from_secs(1))).unwrap();
            let pt_items = near_pt["near"].as_array().unwrap();
            let pt_submit = pt_items
                .iter()
                .find(|v| v["label"] == "Submit")
                .expect("point near() should find Submit on secondary monitor");
            assert_eq!(pt_submit["frame"], json!({"x": 100, "y": 100, "w": 100, "h": 40}));

            let near_all = linux.near(-1, -1, 3000, Some(Duration::from_secs(1))).unwrap();
            let all_items = near_all["near"].as_array().unwrap();
            let all_copy = all_items
                .iter()
                .find(|v| v["label"] == "Copy")
                .expect("whole near() should find popup Copy on secondary monitor");
            assert_eq!(all_copy["frame"], json!({"x": 210, "y": 210, "w": 100, "h": 30}));

            // 4. by_ref() translates global landing center back to stream-local (150, 120).
            let target = submit["ref"].as_str().unwrap().to_string();
            let action = Action::new("click", &target, Json::new());
            linux.perform(&action).expect("by_ref click should succeed on secondary monitor");

            let performed = backend.performed.lock().unwrap();
            assert_eq!(performed.len(), 1);
            assert_eq!(performed[0].kind, "click");
            assert_eq!(performed[0].point(), Some((150.0, 120.0)));
        }
    }

    #[test]
    fn wayland_with_shell_extension_geometry_honors_multimonitor_origin_and_occlusion() {
        let (ox, oy) = (1920, 0);
        // Active Window is at stream-local (0, 0, 800, 600); no occluder over Submit at (150, 120).
        let windows = vec![
            json!({"id": "0x00000001", "app": "ActiveApp", "title": "Active Window", "x": 0, "y": 0, "w": 800, "h": 600, "pid": 88888}),
        ];
        let mut backend = MockBackend::x11(windows, ("0x00000001", "ActiveApp"));
        backend.origin = (ox, oy);
        backend.health.input = "portal";
        let backend = Arc::new(backend);
        let linux = linux_with_offset(backend.clone(), ox, oy);

        let (items, partial) = linux.elements();
        assert!(!partial);
        let submit = items
            .iter()
            .find(|v| v["label"] == "Submit")
            .expect("Submit button should be discovered with extension geometry on secondary monitor");
        assert_eq!(submit["frame"], json!({"x": 100.0, "y": 100.0, "w": 100.0, "h": 40.0}));

        let at = linux.element_at(150, 120).unwrap();
        assert_eq!(at["path"].as_array().unwrap()[0], json!(["push button", "Submit"]));

        let near = linux.near(-1, -1, 3000, Some(Duration::from_secs(1))).unwrap();
        let near_items = near["near"].as_array().unwrap();
        let near_submit = near_items
            .iter()
            .find(|v| v["label"] == "Submit")
            .expect("near() should return stream-local Submit with extension geometry");
        assert_eq!(near_submit["frame"], json!({"x": 100, "y": 100, "w": 100, "h": 40}));

        let target = submit["ref"].as_str().unwrap().to_string();
        linux
            .perform(&Action::new("click", &target, Json::new()))
            .expect("by_ref click should translate back to stream-local coords");
        let performed = backend.performed.lock().unwrap();
        assert_eq!(performed.len(), 1);
        assert_eq!(performed[0].point(), Some((150.0, 120.0)));
    }
}
