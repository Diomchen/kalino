//! The controls of the windows on the desktop, read on the dedicated accessibility bus (AT-SPI): the control path at a
//! point (GET /element), the clickable targets near one (GET /near), and the list of the front window's controls (GET
//! /elements) read with the walk of kalino_agent_core::controls, by whose refs an action finds its control again. Every
//! question goes to AT-SPI through Atspi: the bus's answers (Dbus), or a test's.
use kalino_agent_core::action::Action;
use kalino_agent_core::controls::{self, role, Area, Control, Details, Refs, Tree, LONGEST};
use kalino_agent_core::wire::{stale, unable, Error};
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    sync::Mutex,
    time::{Duration, Instant},
};
use zbus::{
    blocking::{connection::Builder, proxy, Connection, Proxy},
    proxy::CacheProperties,
    zvariant::{ObjectPath, OwnedObjectPath},
    Result,
};

pub type Node = (String, OwnedObjectPath);
const REGISTRY: &str = "org.a11y.atspi.Registry";
const ROOT: &str = "/org/a11y/atspi/accessible/root";
const ACC: &str = "org.a11y.atspi.Accessible";
const COMPONENT: &str = "org.a11y.atspi.Component";
const ACTION: &str = "org.a11y.atspi.Action";
const TEXT: &str = "org.a11y.atspi.Text";
const EDITABLE_TEXT: &str = "org.a11y.atspi.EditableText";
const VALUE: &str = "org.a11y.atspi.Value";
const SELECTION: &str = "org.a11y.atspi.Selection";
const TIMEOUT: Duration = Duration::from_millis(200);
/// The most actions asked of one object (a control has one to three).
const ACTIONS_MOST: i32 = 16;
/// AT-SPI's relation of a window to the content it shows (ATSPI_RELATION_EMBEDS): a browser's page.
const EMBEDS: u32 = 13;

/// AT-SPI's state bits, as GetState gives them (its two words, the low one first).
pub mod state {
    pub const ACTIVE: u64 = 1 << 1;
    pub const CHECKED: u64 = 1 << 4;
    pub const EDITABLE: u64 = 1 << 7;
    pub const ENABLED: u64 = 1 << 8;
    pub const FOCUSED: u64 = 1 << 12;
    pub const SELECTED: u64 = 1 << 23;
    pub const SENSITIVE: u64 = 1 << 24;
    pub const SHOWING: u64 = 1 << 25;
    pub const VISIBLE: u64 = 1 << 30;
}
use state::*;

/// What the agent asks AT-SPI of an object, and has it do: the bus's answers (Dbus), or a test's.
pub trait Atspi {
    fn children(&self, n: &Node) -> Result<Vec<Node>>;
    fn child_count(&self, n: &Node) -> Result<i32>;
    fn parent(&self, n: &Node) -> Result<Node>;
    fn role(&self, n: &Node) -> Result<String>;
    fn name(&self, n: &Node) -> Result<String>;
    fn description(&self, n: &Node) -> Result<String>;
    /// Its states, AT-SPI's two words in one (state).
    fn states(&self, n: &Node) -> Result<u64>;
    fn interfaces(&self, n: &Node) -> Result<Vec<String>>;
    /// What a window shows as its content (its EMBEDS relation): a browser's page.
    fn embeds(&self, n: &Node) -> Result<Vec<Node>>;
    /// Where it is on the screen: left, top, width, height.
    fn extents(&self, n: &Node) -> Result<(i32, i32, i32, i32)>;
    fn contains(&self, n: &Node, x: i32, y: i32) -> Result<bool>;
    /// What of it lies at a point of the screen, the deepest it knows.
    fn at_point(&self, n: &Node, x: i32, y: i32) -> Result<Node>;
    /// Its actions' names, in their order: the first is what a click does.
    fn actions(&self, n: &Node) -> Result<Vec<String>>;
    fn act(&self, n: &Node, index: i32) -> Result<bool>;
    /// What it says (Text), `most` characters at most.
    fn text(&self, n: &Node, most: i32) -> Result<String>;
    fn value(&self, n: &Node) -> Result<f64>;
    fn set_text(&self, n: &Node, text: &str) -> Result<bool>;
    fn set_value(&self, n: &Node, value: f64) -> Result<()>;
    fn focus(&self, n: &Node) -> Result<bool>;
    /// Its place among what its parent holds.
    fn index(&self, n: &Node) -> Result<i32>;
    /// Have `holder` select what it holds at `index`.
    fn select(&self, holder: &Node, index: i32) -> Result<bool>;
}

/// AT-SPI on the bus: each question one call, to a proxy that keeps no copy of the object's properties (a proxy that
/// did would ask the bus to tell it of each change, a call or two more for every object).
pub struct Dbus<'a>(pub &'a Connection);

impl Dbus<'_> {
    fn on<'n>(&self, n: &'n Node, interface: &'static str) -> Result<Proxy<'n>> {
        proxy::Builder::new(self.0)
            .destination(n.0.as_str())?
            .path(n.1.as_str())?
            .interface(interface)?
            .cache_properties(CacheProperties::No)
            .build()
    }
}

impl Atspi for Dbus<'_> {
    fn children(&self, n: &Node) -> Result<Vec<Node>> {
        self.on(n, ACC)?.call("GetChildren", &())
    }
    fn child_count(&self, n: &Node) -> Result<i32> {
        self.on(n, ACC)?.get_property("ChildCount")
    }
    fn parent(&self, n: &Node) -> Result<Node> {
        self.on(n, ACC)?.get_property("Parent")
    }
    fn role(&self, n: &Node) -> Result<String> {
        self.on(n, ACC)?.call("GetRoleName", &())
    }
    fn name(&self, n: &Node) -> Result<String> {
        self.on(n, ACC)?.get_property("Name")
    }
    fn description(&self, n: &Node) -> Result<String> {
        self.on(n, ACC)?.get_property("Description")
    }
    fn states(&self, n: &Node) -> Result<u64> {
        let words: Vec<u32> = self.on(n, ACC)?.call("GetState", &())?;
        Ok(words.iter().take(2).enumerate().fold(0, |all, (i, w)| all | u64::from(*w) << (32 * i)))
    }
    fn interfaces(&self, n: &Node) -> Result<Vec<String>> {
        self.on(n, ACC)?.call("GetInterfaces", &())
    }
    fn embeds(&self, n: &Node) -> Result<Vec<Node>> {
        let set: Vec<(u32, Vec<Node>)> = self.on(n, ACC)?.call("GetRelationSet", &())?;
        Ok(set.into_iter().filter(|(kind, _)| *kind == EMBEDS).flat_map(|(_, to)| to).collect())
    }
    fn extents(&self, n: &Node) -> Result<(i32, i32, i32, i32)> {
        self.on(n, COMPONENT)?.call("GetExtents", &(0u32,))
    }
    fn contains(&self, n: &Node, x: i32, y: i32) -> Result<bool> {
        self.on(n, COMPONENT)?.call("Contains", &(x, y, 0u32))
    }
    fn at_point(&self, n: &Node, x: i32, y: i32) -> Result<Node> {
        self.on(n, COMPONENT)?.call("GetAccessibleAtPoint", &(x, y, 0u32))
    }
    /// Each action's name by itself: GetActions has the app put together every action's description and key binding
    /// too, and Firefox (141, on Ubuntu) crashed in that call while its page was being built.
    fn actions(&self, n: &Node) -> Result<Vec<String>> {
        let action = self.on(n, ACTION)?;
        let count: i32 = action.get_property("NActions")?;
        (0..count.clamp(0, ACTIONS_MOST)).map(|i| action.call("GetName", &(i,))).collect()
    }
    fn act(&self, n: &Node, index: i32) -> Result<bool> {
        self.on(n, ACTION)?.call("DoAction", &(index,))
    }
    fn text(&self, n: &Node, most: i32) -> Result<String> {
        let text = self.on(n, TEXT)?;
        let count: i32 = text.get_property("CharacterCount").unwrap_or(most);
        text.call("GetText", &(0i32, count.clamp(0, most)))
    }
    fn value(&self, n: &Node) -> Result<f64> {
        self.on(n, VALUE)?.get_property("CurrentValue")
    }
    fn set_text(&self, n: &Node, text: &str) -> Result<bool> {
        self.on(n, EDITABLE_TEXT)?.call("SetTextContents", &(text,))
    }
    fn set_value(&self, n: &Node, value: f64) -> Result<()> {
        Ok(self.on(n, VALUE)?.set_property("CurrentValue", value)?)
    }
    fn focus(&self, n: &Node) -> Result<bool> {
        self.on(n, COMPONENT)?.call("GrabFocus", &())
    }
    fn index(&self, n: &Node) -> Result<i32> {
        self.on(n, ACC)?.call("GetIndexInParent", &())
    }
    fn select(&self, holder: &Node, index: i32) -> Result<bool> {
        self.on(holder, SELECTION)?.call("SelectChild", &(index,))
    }
}

fn bus() -> Result<Connection> {
    let session = Builder::session()?.method_timeout(TIMEOUT).build()?;
    let address: String = Proxy::new(&session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus")?
        .call("GetAddress", &())?;
    Builder::address(address.as_str())?
        .method_timeout(TIMEOUT)
        .build()
}

/// The registry's root, whose children are the applications.
fn registry() -> Node {
    (REGISTRY.into(), ObjectPath::from_str_unchecked(ROOT).into())
}

/// Whether a node names an object: none where an answer names nothing.
fn real(n: &Node) -> bool {
    !n.0.is_empty() && !n.1.ends_with("/null")
}

/// Whether a call failed for want of an answer in time (the method's timeout), not for the object being gone.
fn timed_out(e: &zbus::Error) -> bool {
    matches!(e, zbus::Error::InputOutput(io) if io.kind() == std::io::ErrorKind::TimedOut)
}

fn window<A: Atspi>(bus: &A, x: i32, y: i32, title: &str, start: Instant) -> Result<Option<Node>> {
    Ok(window_of(bus, x, y, title, start)?.map(|(_, w)| w))
}

/// The window of that title at (x, y), with the application it is of.
/// When `title` is empty (e.g. on Wayland without global window stacking), prefers a showing window
/// containing `(x, y)` that carries AT-SPI's `ACTIVE` state.
fn window_of<A: Atspi>(bus: &A, x: i32, y: i32, title: &str, start: Instant) -> Result<Option<(Node, Node)>> {
    let apps = bus.children(&registry())?;
    let mut chosen = None;
    let mut fallback = None;
    'apps: for app in apps {
        if start.elapsed() > TIMEOUT {
            break;
        }
        let Ok(windows) = bus.children(&app) else {
            continue;
        };
        for w in windows {
            if start.elapsed() > TIMEOUT {
                break 'apps;
            }
            if !title.is_empty() {
                let name = bus.name(&w).unwrap_or_default();
                if name != title {
                    continue;
                }
                if bus.contains(&w, x, y).unwrap_or(false) {
                    chosen = Some((app.clone(), w));
                    break 'apps;
                }
            } else if bus.contains(&w, x, y).unwrap_or(false) {
                let states = bus.states(&w).ok();
                if states.is_some_and(|s| s & (SHOWING | VISIBLE) != SHOWING | VISIBLE) {
                    continue;
                }
                if states.is_some_and(|s| s & ACTIVE != 0) {
                    chosen = Some((app.clone(), w));
                    break 'apps;
                }
                if fallback.is_none() {
                    fallback = Some((app.clone(), w));
                }
            }
        }
    }
    Ok(chosen.or(fallback))
}

/// The active (or focused) showing top-level window discovered directly via AT-SPI2, without
/// requiring X11 window stacking or geometry.
fn active_window<A: Atspi>(bus: &A, start: Instant) -> Result<Option<(Node, Node)>> {
    let apps = bus.children(&registry())?;
    let mut fallback = None;
    'apps: for app in apps {
        if start.elapsed() > TIMEOUT {
            break;
        }
        let Ok(windows) = bus.children(&app) else {
            continue;
        };
        for w in windows {
            if start.elapsed() > TIMEOUT {
                break 'apps;
            }
            if !real(&w) {
                continue;
            }
            let Ok(states) = bus.states(&w) else {
                continue;
            };
            if states & SHOWING == 0 || states & VISIBLE == 0 {
                continue;
            }
            if states & ACTIVE != 0 {
                return Ok(Some((app.clone(), w)));
            }
            if states & FOCUSED != 0 && fallback.is_none() {
                fallback = Some((app.clone(), w));
            }
        }
    }
    Ok(fallback)
}

fn path<A: Atspi>(bus: &A, x: i32, y: i32, title: &str) -> Result<Vec<(String, String)>> {
    let start = Instant::now();
    let mut chosen = window(bus, x, y, title, start)?;
    let mut chain = Vec::new();
    while let Some(node) = chosen.take() {
        if chain.len() >= 40 || start.elapsed() > TIMEOUT * 3 {
            break;
        }
        let role = bus.role(&node)?;
        let name = bus.name(&node).unwrap_or_default();
        chain.push((role, name));
        chosen = bus.at_point(&node, x, y).ok().filter(|n| real(n) && n != &node);
    }
    chain.reverse();
    Ok(chain)
}

// Walk the hit-test path at the intended landing point. An overlapping sibling can hide
// a control whose bounding rectangle and state still look usable.
fn hits<A: Atspi>(
    bus: &A,
    root: &Node,
    target: &Node,
    x: i32,
    y: i32,
    start: Instant,
    limit: Duration,
) -> Result<bool> {
    let mut n = root.clone();
    for _ in 0..40 {
        if n == *target {
            return Ok(true);
        }
        if start.elapsed() > limit {
            return Ok(false);
        }
        let child = bus.at_point(&n, x, y)?;
        if child == n || !real(&child) {
            break;
        }
        n = child;
    }
    Ok(false)
}

/// What GET /near asks: how far round the point, for how long at most (controls::budget_of; without
/// a budget as 0.2.0 read, OBJECTS objects in 600 ms, and nothing where it could not read all of
/// them), the screen it is on, which frames are cut to, and whether the window is read whole:
/// then with its application's open menus and popups (popups).
pub struct Near {
    pub reach: i32,
    pub budget: Option<Duration>,
    pub screen: (i32, i32),
    pub origin: (i32, i32),
    pub whole: bool,
}

/// The most objects this walk reads round a point without a budget, as 0.2.0's Linux agent read them (the shared
/// walk's is controls::MOST); one with it once GET /near reads with the shared walk.
const OBJECTS: usize = 256;

/// The most open menus and popups read with a window whole.
const POPUPS: usize = 8;

/// The application's open menus and popups beside its window: the other windows it shows (a menu
/// that dropped down, a list, a tooltip), its other frames left out; POPUPS of them at most.
fn popups<A: Atspi>(bus: &A, app: &Node, window: &Node, start: Instant, limit: Duration) -> Result<Vec<Node>> {
    let all = bus.children(app)?;
    let mut out = Vec::new();
    for n in all {
        if out.len() == POPUPS || start.elapsed() > limit {
            break;
        }
        if n == *window || !real(&n) {
            continue;
        }
        let (states, role) = (bus.states(&n)?, bus.role(&n)?);
        if states & SHOWING != 0 && states & VISIBLE != 0 && role != "frame" {
            out.push(n);
        }
    }
    Ok(out)
}

/// Marks an item of the answer that lies in one of the application's popups, which are no client
/// windows of X: the agent checks no window in front of it, and takes the mark off.
pub const POPUP: &str = "popup";

/// A box as (left, top, width, height), cut to the part of it within another (controls' Area::within); None where
/// none is.
fn cut(b: (i32, i32, i32, i32), within: (i32, i32, i32, i32)) -> Option<(i32, i32, i32, i32)> {
    let to = |(l, t, w, h): (i32, i32, i32, i32)| Area { x: l.into(), y: t.into(), w: w.into(), h: h.into() };
    let a = to(b).within(&to(within));
    (a.w > 0.0 && a.h > 0.0).then(|| (a.x as i32, a.y as i32, a.w as i32, a.h as i32))
}

// Read level by level, so that a reading the budget cuts short keeps what is highest (tool bars,
// headings): what was read by then is returned, said to be partial where objects were left.
// Without a budget, only a complete neighbourhood is returned, as in 0.2.0: a partial list could
// turn two identical buttons into an apparently unique match. Each frame is the part of the object
// that shows: within the screen, the window and what scrolls round it; what shows nowhere within
// reach is skipped with all it holds.
fn nearby<A: Atspi>(
    bus: &A,
    x: i32,
    y: i32,
    title: &str,
    ask: &Near,
    start: Instant,
) -> Result<(Vec<Value>, bool)> {
    let found = if title.is_empty() && ask.whole {
        active_window(bus, start)?
    } else {
        window_of(bus, x, y, title, start)?
    };
    let Some((app, window)) = found else {
        return Ok((vec![], false));
    };
    let (x, y) = if title.is_empty() && ask.whole {
        match bus.extents(&window) {
            Ok((l, t, w, h)) if w > 0 && h > 0 => (l + w / 2, t + h / 2),
            _ => (x, y),
        }
    } else {
        (x, y)
    };
    let (reach, limit) = (ask.reach, ask.budget.unwrap_or(TIMEOUT * 3));
    let ended = |result: Vec<Value>| Ok(if ask.budget.is_some() { (result, true) } else { (vec![], false) });
    let mut roots = vec![window.clone()];
    if ask.whole {
        roots.extend(popups(bus, &app, &window, start, limit)?);
    }
    let screen = (ask.origin.0, ask.origin.1, ask.screen.0, ask.screen.1);
    let mut pending: VecDeque<(Node, (i32, i32, i32, i32), bool, usize)> =
        roots.iter().enumerate().map(|(i, r)| (r.clone(), screen, true, i)).collect();
    let mut result = Vec::new();
    let mut left = ask.budget.map_or(OBJECTS, controls::most);
    while let Some((node, shown, first, from)) = pending.pop_front() {
        if start.elapsed() > limit || left == 0 {
            return ended(result);
        }
        left -= 1;
        let extents = bus.extents(&node)?;
        let Some((l, t, w, h)) = cut(extents, shown) else {
            continue;
        };
        let dx = x.abs_diff(x.clamp(l, l.saturating_add(w)));
        let dy = y.abs_diff(y.clamp(t, t.saturating_add(h)));
        if f64::from(dx).hypot(f64::from(dy)) > f64::from(reach) {
            continue;
        }
        let state = bus.states(&node)?;
        if state & SHOWING == 0 || state & VISIBLE == 0 {
            continue;
        }
        let role = bus.role(&node)?;
        if matches!(
            role.as_str(),
            "push button"
                | "button"
                | "toggle button"
                | "radio button"
                | "check box"
                | "menu item"
                | "page tab"
                | "link"
                | "list item"
                | "entry"
                | "combo box"
                | "tree item"
                | "table cell"
        ) {
            if state & ENABLED != 0 && state & SENSITIVE != 0 {
                let name = bus.name(&node)?;
                let center = |offset: i32, length: i32| {
                    (f64::from(offset) + f64::from(length) * 0.5).round_ties_even() as i32
                };
                if !name.trim().is_empty()
                    && hits(bus, &roots[from], &node, center(l, w), center(t, h), start, limit)?
                {
                    let mut item = json!({"role":role,"label":name,"frame":{"x":l,"y":t,"w":w,"h":h}});
                    if from > 0 {
                        item[POPUP] = json!(true);
                    }
                    result.push(item);
                }
            }
            continue;
        }
        let count = bus.child_count(&node)?;
        if count < 0 || count as usize + pending.len() > left {
            return ended(result);
        }
        if count > 0 {
            let children = bus.children(&node)?;
            if children.len() != count as usize && ask.budget.is_none() {
                return ended(result);
            }
            let inside = if first || controls::SCROLLS.contains(&role.as_str()) { (l, t, w, h) } else { shown };
            pending.extend(children.into_iter().map(|n| (n, inside, false, from)))
        }
    }
    if start.elapsed() > limit {
        return ended(result);
    }
    Ok((result, false))
}

/// The most role names kept (AT-SPI has some 130); a name past them reads as "unknown".
const ROLE_NAMES: usize = 512;

/// A role as AT-SPI names it, in the words of controls::role where the walk tells such roles apart: a window of any
/// kind is a frame, a page of any kind a document frame, what only holds others a panel, a button a push button. Each
/// other name kept once, to last as long as the agent.
pub fn role_word(name: &str) -> &'static str {
    static NAMES: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    match name {
        "frame" | "window" | "dialog" | "file chooser" | "alert" => role::WINDOW,
        "panel" | "filler" | "section" | "grouping" | "layered pane" | "root pane" | "glass pane" | "split pane"
        | "form" | "landmark" | "internal frame" => role::PANEL,
        "push button" | "button" => role::BUTTON,
        page if page.starts_with("document") => role::PAGE,
        other => {
            let mut names = NAMES.lock().unwrap();
            if let Some(kept) = names.iter().find(|n| **n == other) {
                return kept;
            }
            if names.len() >= ROLE_NAMES {
                return "unknown";
            }
            let kept: &'static str = Box::leak(other.to_owned().into_boxed_str());
            names.push(kept);
            kept
        }
    }
}

/// What a walk read of an object, for details() to go on from: its role and states.
#[derive(Clone, Copy)]
struct Seen {
    role: &'static str,
    states: u64,
}

/// The front window and its app's open menus and popups as AT-SPI tells them, for the walk of
/// kalino_agent_core::controls: each object's role, name (else its description, where it is no place), where it is on
/// the screen (none where it says nothing of its own; nowhere where it does not show, so the walk passes over all it
/// holds) and whether it can be used; what it holds; whether no other window lies over a point (`clear`, the X
/// windows' answer, or one of the popups' boxes, over the windows of X); and what else it says of itself.
pub struct Window<'a, A: Atspi> {
    bus: &'a A,
    clear: &'a dyn Fn(f64, f64) -> bool,
    popups: Vec<Area>,
    page: Option<Node>,
    seen: RefCell<HashMap<Node, Seen>>,
}

impl<'a, A: Atspi> Window<'a, A> {
    /// The window's tree, with the page it shows (`page`, read as a top of its own) left out of what holds it.
    pub fn new(bus: &'a A, clear: &'a dyn Fn(f64, f64) -> bool, popups: &[Node], page: Option<Node>) -> Self {
        let popups = popups.iter().filter_map(|p| area(bus.extents(p).ok()?)).collect();
        Window { bus, clear, popups, page, seen: RefCell::new(HashMap::new()) }
    }
}

/// A box AT-SPI gives, where it is one: some say a size of none or below for what has no place of its own.
fn area((l, t, w, h): (i32, i32, i32, i32)) -> Option<Area> {
    (w > 0 && h > 0).then(|| Area { x: l.into(), y: t.into(), w: w.into(), h: h.into() })
}

/// The box of what does not show: no size, so the walk passes over it and all it holds.
const NOWHERE: Area = Area { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };

impl<A: Atspi> Tree for Window<'_, A> {
    type Node = Node;

    fn read(&self, n: &Node) -> Control {
        let states = self.bus.states(n).unwrap_or(0);
        if states & SHOWING == 0 {
            return Control { role: role::PANEL, label: String::new(), area: Some(NOWHERE), live: false };
        }
        let role = role_word(&self.bus.role(n).unwrap_or_default());
        self.seen.borrow_mut().insert(n.clone(), Seen { role, states });
        let mut label = self.bus.name(n).unwrap_or_default();
        if label.trim().is_empty() && !controls::place(role) {
            label = self.bus.description(n).unwrap_or_default();
        }
        Control {
            role,
            label: label.trim().chars().take(LONGEST).collect(),
            area: self.bus.extents(n).ok().and_then(area),
            live: states & (VISIBLE | ENABLED | SENSITIVE) == VISIBLE | ENABLED | SENSITIVE,
        }
    }

    fn parent(&self, n: &Node) -> Option<Node> {
        if role_word(&self.bus.role(n).ok()?) == role::WINDOW {
            return None;
        }
        self.bus.parent(n).ok().filter(real)
    }

    fn children(&self, n: &Node) -> Option<Vec<Node>> {
        match self.bus.children(n) {
            Ok(held) => Some(held.into_iter().filter(|c| real(c) && self.page.as_ref() != Some(c)).collect()),
            Err(e) if timed_out(&e) => None,
            Err(_) => Some(Vec::new()),     // gone meanwhile, or it holds none
        }
    }

    fn clear(&self, a: &Area) -> bool {
        let (x, y) = (a.x + a.w / 2.0, a.y + a.h / 2.0);
        self.popups.iter().any(|p| p.x <= x && x < p.x + p.w && p.y <= y && y < p.y + p.h) || (self.clear)(x, y)
    }

    /// Its actions where it has some; what it holds where it is a field one types in (EDITABLE) or a slider or the
    /// like (Value), never for a password (controls::secret), which is not asked for at all; whether it is selected
    /// or checked.
    fn details(&self, n: &Node) -> Details {
        let Some(seen) = self.seen.borrow().get(n).copied() else {
            return Details::default();
        };
        let interfaces = self.bus.interfaces(n).unwrap_or_default();
        let has = |name: &str| interfaces.iter().any(|i| i == name);
        let actions = if has(ACTION) { self.bus.actions(n).unwrap_or_default() } else { Vec::new() };
        let value = if controls::secret(seen.role) {
            String::new()
        } else if seen.states & EDITABLE != 0 && has(TEXT) {
            self.bus.text(n, LONGEST as i32).unwrap_or_default()
        } else if has(VALUE) && !has(TEXT) {
            self.bus.value(n).map_or(String::new(), |v| v.to_string())
        } else {
            String::new()
        };
        Details { value, actions, selected: seen.states & (SELECTED | CHECKED) != 0 }
    }
}

/// Whether a click at (x, y) lands in the window of that title, no other one lying over it there (the X windows').
pub type Clear<'a> = &'a dyn Fn(f64, f64, &str) -> bool;

/// The list of the front window's controls (controls::elements): when `at` gives a window's point
/// and title (from X11 geometry), the window is looked for where `front` says the last reading
/// found it, then among every app's; when `at` is `None` (no global window geometry, e.g. Wayland),
/// the active showing window is located directly via AT-SPI2. Nothing where there is no such window.
fn listed<A: Atspi>(
    bus: &A,
    at: Option<(i32, i32, &str)>,
    screen: (f64, f64),
    origin: (i32, i32),
    clear: Clear,
    until: Instant,
    front: &Mutex<Option<(String, Node, Node)>>,
) -> Result<(Vec<(Node, Control, Details)>, bool)> {
    let start = Instant::now();
    let (found, title) = match at {
        Some((x, y, title)) => {
            // the window found again where the last reading found it: one question in place of one or more for every app
            let known = front
                .lock()
                .unwrap()
                .clone()
                .filter(|(t, _, w)| t == title && bus.contains(w, x, y).unwrap_or(false))
                .map(|(_, a, w)| (a, w));
            let found = match known {
                Some(f) => Some(f),
                None => window_of(bus, x, y, title, start)?,
            };
            (found, title.to_string())
        }
        None => match active_window(bus, start)? {
            Some((a, w)) => {
                let title = bus.name(&w).unwrap_or_default();
                (Some((a, w)), title)
            }
            None => (None, String::new()),
        },
    };
    let Some((app, window)) = found else {
        return Ok((Vec::new(), true));
    };
    *front.lock().unwrap() = Some((title.clone(), app.clone(), window.clone()));
    let shown = popups(bus, &app, &window, start, until.saturating_duration_since(start))?;
    let there = |x: f64, y: f64| clear(x, y, &title);
    // what lies on top read first (the app's open menus and popups), then the page the window shows, then the window's
    // own: a browser's tool bars and menus take the time before the page otherwise
    let page = bus.embeds(&window).ok().and_then(|p| p.into_iter().find(real));
    let tree = Window::new(bus, &there, &shown, page.clone());
    let tops = shown.into_iter().chain(page).chain(std::iter::once(window)).collect();
    Ok(controls::elements(
        &tree,
        tops,
        Area { x: f64::from(origin.0), y: f64::from(origin.1), w: screen.0, h: screen.1 },
        until,
    ))
}

/// What an action by a ref of the list comes to: a click at a point (the control's middle, as it shows now), or
/// nothing more for the agent to do (the control's own action ran, its text or value was set, it took the focus).
#[derive(Debug, PartialEq)]
pub enum Acted {
    At(f64, f64),
    Done,
}

/// The object that holds `n` up to its application: its window, or the menu or popup it is in. None where it is gone.
fn top<A: Atspi>(bus: &A, n: &Node) -> Option<Node> {
    let mut at = n.clone();
    for _ in 0..40 {
        let up = bus.parent(&at).ok().filter(real)?;
        if bus.role(&up).ok()? == "application" {
            return Some(at);
        }
        at = up;
    }
    None
}

/// Where a click on `n` lands on it now: the middle of the part of it that shows (within its window and the screen),
/// where the window's own answer at that point is it, and no other window lies over it there (`clear`, by the
/// window's name; one of the app's popups lies over the windows of X). None where no such point is.
fn landing<A: Atspi>(bus: &A, n: &Node, screen: (f64, f64), origin: (i32, i32), clear: Clear) -> Option<(f64, f64)> {
    let top = top(bus, n)?;
    let whole = Area { x: f64::from(origin.0), y: f64::from(origin.1), w: screen.0, h: screen.1 };
    let shown = area(bus.extents(n).ok()?)?.within(&area(bus.extents(&top).ok()?)?).within(&whole);
    if shown.w <= 0.0 || shown.h <= 0.0 {
        return None;
    }
    let (x, y) = (shown.x + shown.w / 2.0, shown.y + shown.h / 2.0);
    let popup = role_word(&bus.role(&top).ok()?) != role::WINDOW;
    let at = hits(bus, &top, n, x.round() as i32, y.round() as i32, Instant::now(), TIMEOUT).ok()?;
    (at && (popup || clear(x, y, &bus.name(&top).unwrap_or_default()))).then_some((x, y))
}

/// What an action that names a ref of the list (its target) comes to, the control found again by its ref (stale where
/// the last readings did not give it): a click lands on the middle of what shows of it, or, for a left single click
/// that cannot land there, runs its first action; press runs that action (or clicks it); select has what holds it
/// select it (or presses it); set_value sets its text or its value; type gives it the focus (or clicks it) for the
/// typing to go there.
fn act<A: Atspi>(
    bus: &A,
    n: &Node,
    a: &Action,
    screen: (f64, f64),
    origin: (i32, i32),
    clear: Clear,
) -> std::result::Result<Acted, Error> {
    let first = || bus.actions(n).map_or(false, |all| !all.is_empty()) && bus.act(n, 0).unwrap_or(false);
    let land = |why: &str| match landing(bus, n, screen, origin, clear) {
        Some((x, y)) => Ok(Acted::At(x, y)),
        None => unable(format!("{} cannot be clicked: {why}", a.target)),
    };
    match a.kind.as_str() {
        "click" => {
            let plain = a.string("button").map_or(true, |b| b.is_empty() || b == "left") && a.int("count").unwrap_or(1) == 1;
            match landing(bus, n, screen, origin, clear) {
                Some((x, y)) => Ok(Acted::At(x, y)),
                None if plain && first() => Ok(Acted::Done),
                None => land("something lies over it, or it does not show"),
            }
        }
        "press" => {
            if first() {
                return Ok(Acted::Done);
            }
            land("it has no action, and does not show")
        }
        "select" => {
            let holder = bus.parent(n).ok().filter(real);
            if let (Some(h), Ok(i)) = (holder, bus.index(n)) {
                if bus.select(&h, i).unwrap_or(false) {
                    return Ok(Acted::Done);
                }
            }
            if first() {
                return Ok(Acted::Done);
            }
            land("nothing selects it, and it does not show")
        }
        "type" => {
            if bus.focus(n).unwrap_or(false) {
                return Ok(Acted::Done);
            }
            land("it takes no focus, and does not show")
        }
        "set_value" => {
            let value = a.string("value").unwrap_or_default();
            if bus.set_text(n, &value).unwrap_or(false) {
                return Ok(Acted::Done);
            }
            match value.trim().parse::<f64>() {
                Ok(v) if bus.set_value(n, v).is_ok() => Ok(Acted::Done),
                _ => unable(format!("{} takes no value", a.target)),
            }
        }
        other => unable(format!("{other} names no control here")),
    }
}

#[derive(Default)]
pub struct Access {
    conn: Mutex<Option<Connection>>,
    #[cfg(test)]
    mock: Option<std::sync::Arc<dyn Atspi + Send + Sync>>,
    refs: Refs<Node>,
    front: Mutex<Option<(String, Node, Node)>>,  // the last reading's window: its title, its app, it
}

#[cfg(test)]
impl Atspi for std::sync::Arc<dyn Atspi + Send + Sync> {
    fn children(&self, n: &Node) -> Result<Vec<Node>> { (**self).children(n) }
    fn child_count(&self, n: &Node) -> Result<i32> { (**self).child_count(n) }
    fn parent(&self, n: &Node) -> Result<Node> { (**self).parent(n) }
    fn role(&self, n: &Node) -> Result<String> { (**self).role(n) }
    fn name(&self, n: &Node) -> Result<String> { (**self).name(n) }
    fn description(&self, n: &Node) -> Result<String> { (**self).description(n) }
    fn states(&self, n: &Node) -> Result<u64> { (**self).states(n) }
    fn interfaces(&self, n: &Node) -> Result<Vec<String>> { (**self).interfaces(n) }
    fn embeds(&self, n: &Node) -> Result<Vec<Node>> { (**self).embeds(n) }
    fn extents(&self, n: &Node) -> Result<(i32, i32, i32, i32)> { (**self).extents(n) }
    fn contains(&self, n: &Node, x: i32, y: i32) -> Result<bool> { (**self).contains(n, x, y) }
    fn at_point(&self, n: &Node, x: i32, y: i32) -> Result<Node> { (**self).at_point(n, x, y) }
    fn actions(&self, n: &Node) -> Result<Vec<String>> { (**self).actions(n) }
    fn act(&self, n: &Node, index: i32) -> Result<bool> { (**self).act(n, index) }
    fn text(&self, n: &Node, most: i32) -> Result<String> { (**self).text(n, most) }
    fn value(&self, n: &Node) -> Result<f64> { (**self).value(n) }
    fn set_text(&self, n: &Node, text: &str) -> Result<bool> { (**self).set_text(n, text) }
    fn set_value(&self, n: &Node, value: f64) -> Result<()> { (**self).set_value(n, value) }
    fn focus(&self, n: &Node) -> Result<bool> { (**self).focus(n) }
    fn index(&self, n: &Node) -> Result<i32> { (**self).index(n) }
    fn select(&self, holder: &Node, index: i32) -> Result<bool> { (**self).select(holder, index) }
}

impl Access {
    #[cfg(test)]
    pub fn with_mock(mock: std::sync::Arc<dyn Atspi + Send + Sync>) -> Self {
        Self {
            conn: Mutex::default(),
            mock: Some(mock),
            refs: Refs::default(),
            front: Mutex::default(),
        }
    }

    /// GET /element's answer at (x, y) in the window of that title, or with `near`, GET /near's.
    pub fn read(&self, x: i32, y: i32, title: &str, near: Option<Near>) -> Value {
        let start = Instant::now();
        let mut partial = false;
        let mut run = |bus: &dyn Atspi| -> Option<Value> {
            match &near {
                Some(ask) => nearby(&DynBus(bus), x, y, title, ask, start)
                    .map(|(items, cut)| {
                        partial = cut;
                        json!(items)
                    })
                    .ok(),
                None => path(&DynBus(bus), x, y, title).map(|items| json!(items)).ok(),
            }
        };
        #[cfg(test)]
        if let Some(mock) = &self.mock {
            let result = run(mock.as_ref());
            let mut answer = json!({(if near.is_some() {"near"} else {"path"}):result.unwrap_or(json!([])),"ms":start.elapsed().as_secs_f64()*1000.0});
            if partial {
                answer[controls::PARTIAL] = json!(true);
            }
            return answer;
        }
        let mut conn = self.conn.lock().unwrap();
        if conn.is_none() {
            *conn = bus().ok()
        }
        let result = conn.as_ref().and_then(|c| run(&Dbus(c)));
        if result.is_none() {
            *conn = None
        }
        let mut answer = json!({(if near.is_some() {"near"} else {"path"}):result.unwrap_or(json!([])),"ms":start.elapsed().as_secs_f64()*1000.0});
        if partial {
            answer[controls::PARTIAL] = json!(true);
        }
        answer
    }

    /// GET /elements' list (controls::elements_json) of the front window (by X11 point/title when
    /// `at` is `Some`, or by AT-SPI2 active window when `at` is `None`), with whether the reading
    /// was cut short; each control with its ref, held across readings (controls::Refs). Nothing
    /// where there is no accessibility bus, as before there was a list.
    pub fn elements(
        &self,
        at: Option<(i32, i32, &str)>,
        screen: (f64, f64),
        origin: (i32, i32),
        clear: Clear,
    ) -> (Vec<Value>, bool) {
        let until = Instant::now() + controls::elements_budget(std::env::consts::OS);
        #[cfg(test)]
        if let Some(mock) = &self.mock {
            return match listed(mock, at, screen, origin, clear, until, &self.front) {
                Ok(read) => self.keep(read),
                Err(_) => (Vec::new(), false),
            };
        }
        let mut conn = self.conn.lock().unwrap();
        if conn.is_none() {
            *conn = bus().ok()
        }
        let Some(c) = conn.as_ref() else {
            return (Vec::new(), false);
        };
        match listed(&Dbus(c), at, screen, origin, clear, until, &self.front) {
            Ok(read) => self.keep(read),
            Err(_) => {
                *conn = None;
                (Vec::new(), false)
            }
        }
    }

    /// A reading as the list gives it: each control with its ref (Refs, which count the reading), and whether the
    /// reading was cut short.
    fn keep(&self, (found, all): (Vec<(Node, Control, Details)>, bool)) -> (Vec<Value>, bool) {
        let refs = self.refs.read(&found.iter().map(|(n, _, _)| n.clone()).collect::<Vec<_>>(), all);
        let named: Vec<(String, Control, Details)> = refs.into_iter().zip(found).map(|(r, (_, c, d))| (r, c, d)).collect();
        (controls::elements_json(&named), !all)
    }

    /// What an action whose target is a ref of the list comes to (act): stale where the last readings did not give
    /// it, unable where there is no accessibility bus.
    pub fn act(
        &self,
        a: &Action,
        screen: (f64, f64),
        origin: (i32, i32),
        clear: Clear,
    ) -> std::result::Result<Acted, Error> {
        let Some(n) = self.refs.node(&a.target) else {
            return stale(&a.target);
        };
        #[cfg(test)]
        if let Some(mock) = &self.mock {
            return act(mock, &n, a, screen, origin, clear);
        }
        let mut conn = self.conn.lock().unwrap();
        if conn.is_none() {
            *conn = bus().ok()
        }
        let Some(c) = conn.as_ref() else {
            return unable("no accessibility bus to reach the control by");
        };
        act(&Dbus(c), &n, a, screen, origin, clear)
    }
}

struct DynBus<'a>(&'a dyn Atspi);

impl Atspi for DynBus<'_> {
    fn children(&self, n: &Node) -> Result<Vec<Node>> { self.0.children(n) }
    fn child_count(&self, n: &Node) -> Result<i32> { self.0.child_count(n) }
    fn parent(&self, n: &Node) -> Result<Node> { self.0.parent(n) }
    fn role(&self, n: &Node) -> Result<String> { self.0.role(n) }
    fn name(&self, n: &Node) -> Result<String> { self.0.name(n) }
    fn description(&self, n: &Node) -> Result<String> { self.0.description(n) }
    fn states(&self, n: &Node) -> Result<u64> { self.0.states(n) }
    fn interfaces(&self, n: &Node) -> Result<Vec<String>> { self.0.interfaces(n) }
    fn embeds(&self, n: &Node) -> Result<Vec<Node>> { self.0.embeds(n) }
    fn extents(&self, n: &Node) -> Result<(i32, i32, i32, i32)> { self.0.extents(n) }
    fn contains(&self, n: &Node, x: i32, y: i32) -> Result<bool> { self.0.contains(n, x, y) }
    fn at_point(&self, n: &Node, x: i32, y: i32) -> Result<Node> { self.0.at_point(n, x, y) }
    fn actions(&self, n: &Node) -> Result<Vec<String>> { self.0.actions(n) }
    fn act(&self, n: &Node, index: i32) -> Result<bool> { self.0.act(n, index) }
    fn text(&self, n: &Node, most: i32) -> Result<String> { self.0.text(n, most) }
    fn value(&self, n: &Node) -> Result<f64> { self.0.value(n) }
    fn set_text(&self, n: &Node, text: &str) -> Result<bool> { self.0.set_text(n, text) }
    fn set_value(&self, n: &Node, value: f64) -> Result<()> { self.0.set_value(n, value) }
    fn focus(&self, n: &Node) -> Result<bool> { self.0.focus(n) }
    fn index(&self, n: &Node) -> Result<i32> { self.0.index(n) }
    fn select(&self, holder: &Node, index: i32) -> Result<bool> { self.0.select(holder, index) }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Clone)]
    pub(crate) struct FakeNode {
        pub parent: Option<Node>,
        pub children: Vec<Node>,
        pub role: String,
        pub name: String,
        pub states: u64,
        pub extents: (i32, i32, i32, i32),
        pub interfaces: Vec<String>,
        pub actions: Vec<String>,
    }

    pub(crate) struct FakeBus {
        pub nodes: HashMap<Node, FakeNode>,
    }

    impl FakeBus {
        pub(crate) fn node(name: &str, path: &str) -> Node {
            (name.into(), ObjectPath::from_str_unchecked(path).into())
        }

        pub(crate) fn sample_two_windows() -> (Self, Node, Node) {
            let reg = registry();
            let app1 = Self::node(":1.1", "/app1");
            let app2 = Self::node(":1.2", "/app2");
            let bg_win = Self::node(":1.1", "/app1/win");
            let bg_btn = Self::node(":1.1", "/app1/win/btn");
            let active_win = Self::node(":1.2", "/app2/win");
            let active_btn = Self::node(":1.2", "/app2/win/btn");
            let popup = Self::node(":1.2", "/app2/popup");
            let popup_item = Self::node(":1.2", "/app2/popup/item");

            let live = SHOWING | VISIBLE | ENABLED | SENSITIVE;
            let mut nodes = HashMap::new();
            nodes.insert(
                reg.clone(),
                FakeNode {
                    parent: None,
                    children: vec![app1.clone(), app2.clone()],
                    role: "desktop frame".into(),
                    name: String::new(),
                    states: live,
                    extents: (0, 0, 1920, 1080),
                    interfaces: vec![],
                    actions: vec![],
                },
            );
            nodes.insert(
                app1.clone(),
                FakeNode {
                    parent: Some(reg.clone()),
                    children: vec![bg_win.clone()],
                    role: "application".into(),
                    name: "BackgroundApp".into(),
                    states: live,
                    extents: (0, 0, 0, 0),
                    interfaces: vec![],
                    actions: vec![],
                },
            );
            nodes.insert(
                bg_win.clone(),
                FakeNode {
                    parent: Some(app1.clone()),
                    children: vec![bg_btn.clone()],
                    role: "frame".into(),
                    name: "Background Window".into(),
                    states: SHOWING | VISIBLE,
                    extents: (0, 0, 800, 600),
                    interfaces: vec![],
                    actions: vec![],
                },
            );
            nodes.insert(
                bg_btn.clone(),
                FakeNode {
                    parent: Some(bg_win.clone()),
                    children: vec![],
                    role: "push button".into(),
                    name: "Behind".into(),
                    states: live,
                    extents: (100, 100, 80, 30),
                    interfaces: vec![ACTION.into()],
                    actions: vec!["click".into()],
                },
            );
            nodes.insert(
                app2.clone(),
                FakeNode {
                    parent: Some(reg),
                    children: vec![active_win.clone(), popup.clone()],
                    role: "application".into(),
                    name: "ActiveApp".into(),
                    states: live,
                    extents: (0, 0, 0, 0),
                    interfaces: vec![],
                    actions: vec![],
                },
            );
            nodes.insert(
                active_win.clone(),
                FakeNode {
                    parent: Some(app2.clone()),
                    children: vec![active_btn.clone()],
                    role: "frame".into(),
                    name: "Active Window".into(),
                    states: SHOWING | VISIBLE | ACTIVE,
                    extents: (0, 0, 800, 600),
                    interfaces: vec![],
                    actions: vec![],
                },
            );
            nodes.insert(
                active_btn.clone(),
                FakeNode {
                    parent: Some(active_win.clone()),
                    children: vec![],
                    role: "push button".into(),
                    name: "Submit".into(),
                    states: live,
                    extents: (100, 100, 100, 40),
                    interfaces: vec![ACTION.into()],
                    actions: vec!["click".into()],
                },
            );
            nodes.insert(
                popup.clone(),
                FakeNode {
                    parent: Some(app2),
                    children: vec![popup_item.clone()],
                    role: "menu".into(),
                    name: "Context".into(),
                    states: SHOWING | VISIBLE,
                    extents: (200, 200, 120, 60),
                    interfaces: vec![],
                    actions: vec![],
                },
            );
            nodes.insert(
                popup_item.clone(),
                FakeNode {
                    parent: Some(popup.clone()),
                    children: vec![],
                    role: "menu item".into(),
                    name: "Copy".into(),
                    states: live,
                    extents: (210, 210, 100, 30),
                    interfaces: vec![ACTION.into()],
                    actions: vec!["click".into()],
                },
            );
            (Self { nodes }, active_win, active_btn)
        }

        fn get(&self, n: &Node) -> Result<&FakeNode> {
            self.nodes
                .get(n)
                .ok_or_else(|| zbus::Error::Failure("missing node".into()))
        }

        fn rect_contains((l, t, w, h): (i32, i32, i32, i32), x: i32, y: i32) -> bool {
            w > 0 && h > 0 && x >= l && x < l + w && y >= t && y < t + h
        }
    }

    impl Atspi for FakeBus {
        fn children(&self, n: &Node) -> Result<Vec<Node>> {
            Ok(self.get(n)?.children.clone())
        }
        fn child_count(&self, n: &Node) -> Result<i32> {
            Ok(self.get(n)?.children.len() as i32)
        }
        fn parent(&self, n: &Node) -> Result<Node> {
            self.get(n)?
                .parent
                .clone()
                .ok_or_else(|| zbus::Error::Failure("no parent".into()))
        }
        fn role(&self, n: &Node) -> Result<String> {
            Ok(self.get(n)?.role.clone())
        }
        fn name(&self, n: &Node) -> Result<String> {
            Ok(self.get(n)?.name.clone())
        }
        fn description(&self, _n: &Node) -> Result<String> {
            Ok(String::new())
        }
        fn states(&self, n: &Node) -> Result<u64> {
            Ok(self.get(n)?.states)
        }
        fn interfaces(&self, n: &Node) -> Result<Vec<String>> {
            Ok(self.get(n)?.interfaces.clone())
        }
        fn embeds(&self, _n: &Node) -> Result<Vec<Node>> {
            Ok(Vec::new())
        }
        fn extents(&self, n: &Node) -> Result<(i32, i32, i32, i32)> {
            Ok(self.get(n)?.extents)
        }
        fn contains(&self, n: &Node, x: i32, y: i32) -> Result<bool> {
            Ok(Self::rect_contains(self.get(n)?.extents, x, y))
        }
        fn at_point(&self, n: &Node, x: i32, y: i32) -> Result<Node> {
            for c in &self.get(n)?.children {
                if self.contains(c, x, y)? {
                    return Ok(c.clone());
                }
            }
            Ok(Self::node("", "/org/a11y/atspi/null"))
        }
        fn actions(&self, n: &Node) -> Result<Vec<String>> {
            Ok(self.get(n)?.actions.clone())
        }
        fn act(&self, _n: &Node, _index: i32) -> Result<bool> {
            Ok(true)
        }
        fn text(&self, _n: &Node, _most: i32) -> Result<String> {
            Ok(String::new())
        }
        fn value(&self, _n: &Node) -> Result<f64> {
            Ok(0.0)
        }
        fn set_text(&self, _n: &Node, _text: &str) -> Result<bool> {
            Ok(true)
        }
        fn set_value(&self, _n: &Node, _value: f64) -> Result<()> {
            Ok(())
        }
        fn focus(&self, _n: &Node) -> Result<bool> {
            Ok(true)
        }
        fn index(&self, _n: &Node) -> Result<i32> {
            Ok(0)
        }
        fn select(&self, _holder: &Node, _index: i32) -> Result<bool> {
            Ok(true)
        }
    }

    #[test]
    fn active_window_finds_active_showing_frame() {
        let (bus, active_win, _) = FakeBus::sample_two_windows();
        let found = active_window(&bus, Instant::now()).unwrap();
        assert_eq!(found.map(|(_, w)| w), Some(active_win));
    }

    #[test]
    fn window_of_with_empty_title_prefers_active_window() {
        let (bus, active_win, _) = FakeBus::sample_two_windows();
        let found = window_of(&bus, 120, 120, "", Instant::now()).unwrap();
        assert_eq!(found.map(|(_, w)| w), Some(active_win));
    }

    #[test]
    fn listed_without_x11_geometry_reads_active_window_and_popup() {
        let (bus, _, _) = FakeBus::sample_two_windows();
        let front = Mutex::new(None);
        let until = Instant::now() + Duration::from_secs(2);
        let (items, complete) = listed(&bus, None, (1920.0, 1080.0), (0, 0), &|_, _, _| true, until, &front).unwrap();
        assert!(complete);
        let labels: Vec<&str> = items.iter().map(|(_, c, _)| c.label.as_str()).collect();
        assert!(labels.contains(&"Submit"));
        assert!(labels.contains(&"Copy"));
    }

    #[test]
    fn nearby_whole_without_title_reads_active_window_and_popup() {
        let (bus, _, _) = FakeBus::sample_two_windows();
        let ask = Near {
            reach: 3000,
            budget: Some(Duration::from_secs(1)),
            screen: (1920, 1080),
            origin: (0, 0),
            whole: true,
        };
        let (items, partial) = nearby(&bus, -1, -1, "", &ask, Instant::now()).unwrap();
        assert!(!partial);
        let labels: Vec<&str> = items.iter().filter_map(|v| v["label"].as_str()).collect();
        assert!(labels.contains(&"Submit"));
        assert!(labels.contains(&"Copy"));
    }
}
