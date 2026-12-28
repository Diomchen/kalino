//! The controls under and round a point of the screen, read off the tree a system keeps of a window's (UI Automation's
//! on Windows, AT-SPI's on Linux): what a click is about to land on, what bears the name it was given when it lands
//! beside it, and the list of the front window's controls the host acts on by ref (elements). The walk is here; how a
//! tree is read is the platform's (Tree); what the host holds to as well (the roles, the keys and the caps of GET /near
//! and of the list) is the wire's, taken in under the same names.

pub use kalino_wire::controls::{budget_of, covers, role, secret, window_reach, BUDGET, ELEMENTS, ELEMENTS_PARTIAL,
                                LONGEST_BUDGET_MS, NO_POINT, PARTIAL};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A box on the screen, in logical units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Area {
    fn holds(&self, b: &Area) -> bool {
        b.x >= self.x && b.y >= self.y && b.x + b.w <= self.x + self.w && b.y + b.h <= self.y + self.h
    }

    fn meets(&self, b: &Area) -> bool {
        b.x < self.x + self.w && self.x < b.x + b.w && b.y < self.y + self.h && self.y < b.y + b.h
    }

    /// The part of it within `b`; one of no size where none is.
    pub fn within(&self, b: &Area) -> Area {
        let (x, y) = (self.x.max(b.x), self.y.max(b.y));
        Area { x, y, w: ((self.x + self.w).min(b.x + b.w) - x).max(0.0), h: ((self.y + self.h).min(b.y + b.h) - y).max(0.0) }
    }
}

/// The most characters of a control's name, or of its value, that are read.
pub const LONGEST: usize = 200;

/// Roles whose name is that of a place, not of a thing in it to click.
const PLACES: [&str; 13] = [role::WINDOW, role::PAGE, role::PANEL, role::MENU, "menu bar", "tool bar", "status bar", "list",
                            "tree", "table", "page tab list", "scroll bar", "separator"];

/// A control as its tree describes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Control {
    pub role: &'static str,
    pub label: String,
    pub area: Option<Area>,         // None: it has none of its own, and what it holds may be anywhere
    pub live: bool,                 // it shows and can be used
}

/// What a control says of itself besides what a walk needs, for the list (elements): what it holds (a field's words,
/// where a slider stands; never a password's, secret), the actions it takes by name, and whether it is selected.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    pub value: String,
    pub actions: Vec<String>,
    pub selected: bool,
}

pub trait Tree {
    type Node;
    fn read(&self, node: &Self::Node) -> Control;
    /// What holds it; None for the topmost.
    fn parent(&self, node: &Self::Node) -> Option<Self::Node>;
    /// What it holds; None when the app does not say in time.
    fn children(&self, node: &Self::Node) -> Option<Vec<Self::Node>>;
    /// Whether no other window lies over the middle of a control.
    fn clear(&self, area: &Area) -> bool;
    /// What else it says of itself, for the list (elements); nothing more where the tree tells only what read() does.
    /// Never what a control of a secret role holds: such a value is not to be read at all.
    fn details(&self, _node: &Self::Node) -> Details {
        Details::default()
    }
}

const DEEPEST: usize = 12;          // controls read from the one at the point up to its window
const HIGHEST: usize = 40;          // steps up to the one that holds the whole reach
/// The most controls read round a point without a budget (GET /near as 0.2.0 read it), and at a point (/element).
pub const MOST: usize = 600;

/// How many controls a reading may take for each millisecond of its budget: 600 at the default 150 ms, 4000 at 1 s. For a
/// whole window the time ends the reading, not the count.
pub const PER_MS: f64 = 4.0;

/// How many controls a reading with this budget may take (PER_MS).
pub fn most(budget: Duration) -> usize {
    (budget.as_secs_f64() * 1000.0 * PER_MS).round() as usize
}

/// The controls at (x, y), [role, label], from the deepest, `at`, up to their window. Where the system's answer is a bare
/// panel (over a title bar the app draws), what lies there is looked for in the whole window, the smallest first. None
/// when nothing but the window and its panels is read by `until`, as of an app that draws its own controls: the core goes
/// by the model's words then.
pub fn path<T: Tree>(tree: &T, at: T::Node, (x, y): (f64, f64), until: Instant) -> Vec<[String; 2]> {
    let mut out = Vec::new();
    let mut top = at;
    loop {
        let c = tree.read(&top);
        let on = c.role != role::WINDOW && out.len() + 1 < DEEPEST;
        out.push([c.role.to_string(), c.label]);
        match if on { tree.parent(&top) } else { None } {
            Some(p) => top = p,
            None => break,
        }
    }
    if out.iter().any(|[r, _]| r != role::WINDOW && r != role::PANEL) {
        return out;
    }
    let everywhere = Area { x: f64::MIN / 4.0, y: f64::MIN / 4.0, w: f64::MAX / 2.0, h: f64::MAX / 2.0 };
    let bounds = Bounds { until, most: MOST, kept: usize::MAX, reading: false };
    let point = Area { x, y, w: 0.0, h: 0.0 };
    let (found, all) = within(tree, vec![top], &point, everywhere, &bounds, |_| false, |c, _| named(c), |_, c| Some(c));
    let mut there: Vec<Control> = if all { found.into_iter().map(|(_, c)| c).collect() } else { Vec::new() };
    let size = |c: &Control| c.area.map_or(0.0, |a| a.w * a.h);
    there.sort_by(|a, b| size(a).total_cmp(&size(b)));
    there.into_iter().map(|c| [c.role.to_string(), c.label]).collect()
}

/// How a reading round a point goes: how far (reach), until when and over how many controls at most (budget_of, most),
/// and the screen it is on, which its frames are cut to.
pub struct Reading {
    pub reach: f64,
    pub until: Instant,
    pub most: usize,
    pub screen: Area,
}

/// What bears a name within the reach of (x, y), where `at` is the deepest control (or, for a reading that covers the
/// screen, the window read whole): looked for in the smallest one above it that holds the whole reach (its window or
/// page at most). What was read before the reading ended, and whether that was all of it.
pub fn near<T: Tree>(tree: &T, at: T::Node, (x, y): (f64, f64), how: &Reading) -> (Vec<Control>, bool) {
    let reach = how.reach;
    let round = Area { x: x - reach, y: y - reach, w: 2.0 * reach, h: 2.0 * reach };
    let mut top = at;
    for _ in 0..HIGHEST {
        let c = tree.read(&top);
        if c.role == role::WINDOW || c.role == role::PAGE || c.area.map_or(false, |a| a.holds(&round)) {
            break;
        }
        match tree.parent(&top) {
            Some(p) => top = p,
            None => break,
        }
    }
    controls(within(tree, vec![top], &round, how.screen, &how.bounds(), |_| false, |c, _| named(c), |_, c| Some(c)))
}

/// What bears a name in a whole window and in its app's open menus and popups (`tops`, the window first), all that
/// shows on the screen, read level by level from all of them together within one reading's limits: the window in front
/// as GET /near reads it where the reach covers the screen (covers). What was read, and whether that was all of it.
pub fn in_whole<T: Tree>(tree: &T, tops: Vec<T::Node>, how: &Reading) -> (Vec<Control>, bool) {
    controls(within(tree, tops, &how.screen, how.screen, &how.bounds(), |_| false, |c, _| named(c), |_, c| Some(c)))
}

/// The controls of what a walk kept, its nodes left out.
fn controls<N>((found, all): (Vec<(N, Control)>, bool)) -> (Vec<Control>, bool) {
    (found.into_iter().map(|(_, c)| c).collect(), all)
}

impl Reading {
    fn bounds(&self) -> Bounds {
        Bounds { until: self.until, most: self.most, kept: usize::MAX, reading: false }
    }
}

/// About how long the list is read for, by platform (by std::env::consts::OS's names; the Mac's agent reads its row).
/// A page Firefox is still drawing answers AT-SPI slowly, and Linux reads the list while the picture is made, so the
/// answer waits little longer for it: on the bench's guest, 150 ms cut 2 readings in 100 short of the page's
/// controls where 80 ms cut 17 (12-26).
pub const ELEMENTS_BUDGETS: [(&str, Duration); 3] = [("macos", Duration::from_millis(80)),
                                                     ("linux", Duration::from_millis(150)),
                                                     ("windows", Duration::from_millis(80))];

/// How long a platform's list is read for (ELEMENTS_BUDGETS); a platform not there, the Mac's.
pub fn elements_budget(os: &str) -> Duration {
    ELEMENTS_BUDGETS.iter().find(|(name, _)| *name == os).unwrap_or(&ELEMENTS_BUDGETS[0]).1
}

/// Roles whose controls are listed for what they hold though they bear no name: a field, a box to pick in, a slider.
const HOLDERS: [&str; 6] = ["entry", "text", "password text", "combo box", "spin button", "slider"];

/// Roles whose controls act (a click or typing does something there), in the trees' words: inside a named link (which
/// says all it holds, its name having the words of its text, its heading and its pictures) the list keeps these alone.
/// "unknown" is an app's own control on Windows, which may be one to click.
const ACTING: [&str; 16] = [role::BUTTON, "toggle button", "check box", "radio button", role::MENU_ITEM,
                            "check menu item", "radio menu item", "combo box", "entry", "password text", "spin button",
                            "slider", "page tab", role::LINK, "split button", "unknown"];

/// The list of the front window's controls (`tops`, in the order they are read: what lies on top first, its app's open
/// menus and popups, then the window and its page): those that act or say something (a name, or a value where they
/// hold one), that show on the `screen` and are clear of other windows, read as a screen reader reads them (each, then
/// all it holds, then what follows it: a cut ends at the bottom of a page, wherever its controls lie in the tree), a
/// named link's text, heading and pictures not again (ACTING), ELEMENTS at most and until `until`; each with what else
/// it says of itself (details), a password's value never read (secret). What was read, and whether that was all of it.
pub fn elements<T: Tree>(tree: &T, tops: Vec<T::Node>, screen: Area, until: Instant)
    -> (Vec<(T::Node, Control, Details)>, bool) {
    let bounds = Bounds { until, most: usize::MAX, kept: ELEMENTS, reading: true };
    let says = |c: &Control| c.role == role::LINK && named(c);
    let wanted = |c: &Control, said: bool| {
        (named(c) || HOLDERS.contains(&c.role)) && (!said || ACTING.contains(&c.role))
    };
    let (found, all) = within(tree, tops, &screen, screen, &bounds, says, wanted, |n, c| {
        let mut d = tree.details(n);
        if secret(c.role) {
            d.value.clear();                // whatever a tree gave: a password is never listed
        }
        (named(&c) || !d.value.trim().is_empty()).then_some((c, d))
    });
    (found.into_iter().map(|(n, (c, d))| (n, c, d)).collect(), all)
}

/// How many readings in a row may miss a control before its ref is forgotten (Refs).
pub const FORGET: usize = 3;

/// The refs of the listed controls (elements), by which the host acts on them (an action's target): "e" and a number.
/// A control keeps its ref from one reading to the next while it is there, whichever route read it, and loses it once
/// FORGET whole readings in a row have not seen it (a reading cut short did not look everywhere, and forgets nothing);
/// a ref is never given to another control, the numbers only going up. The Mac's agent keeps its refs the same way.
pub struct Refs<N> {
    known: Mutex<(u64, Vec<(u64, N, usize)>)>,  // the last number given; each control's, it, readings that missed it
}

impl<N> Default for Refs<N> {
    fn default() -> Self {
        Refs { known: Mutex::new((0, Vec::new())) }
    }
}

impl<N: Clone + PartialEq> Refs<N> {
    /// The refs of what a reading found, in its order: each control's own, a new one for one first seen; where the
    /// reading was whole, every other control one reading more unseen.
    pub fn read(&self, found: &[N], whole: bool) -> Vec<String> {
        let mut known = self.known.lock().unwrap();
        let (last, all) = &mut *known;
        for k in all.iter_mut().filter(|_| whole) {
            k.2 += 1;
        }
        let refs = found.iter().map(|n| match all.iter_mut().find(|k| k.1 == *n) {
            Some(k) => {
                k.2 = 0;
                k.0
            }
            None => {
                *last += 1;
                all.push((*last, n.clone(), 0));
                *last
            }
        }).map(|number| format!("e{number}")).collect();
        all.retain(|k| k.2 < FORGET);
        refs
    }

    /// The control a ref names; None where none of the last FORGET readings gave it.
    pub fn node(&self, r: &str) -> Option<N> {
        let number: u64 = r.strip_prefix('e')?.parse().ok()?;
        self.known.lock().unwrap().1.iter().find(|k| k.0 == number).map(|k| k.1.clone())
    }
}

/// The list as an agent gives it (GET /elements, and the elements of /observe and of a look): one object a control,
/// with the fields of the core's protocol Element and no others, each with its ref (Refs).
pub fn elements_json(found: &[(String, Control, Details)]) -> Vec<Value> {
    found.iter().filter_map(|(r, c, d)| c.area.map(|a| json!({
        "ref": r, "role": c.role, "label": c.label, "value": d.value, "frame": {"x": a.x, "y": a.y, "w": a.w, "h": a.h},
        "actions": d.actions, "selected": d.selected,
    }))).collect()
}

/// Roles whose controls scroll what they hold: what lies in them shows within them alone. A web page as AT-SPI names
/// it ("document web") too, for a walk that reads AT-SPI's own names (Linux's GET /near).
pub const SCROLLS: [&str; 7] = [role::PAGE, "list", "tree", "table", "scroll pane", "viewport", "document web"];

/// Whether a role is that of a place, whose name is no control's (PLACES).
pub fn place(role: &str) -> bool {
    PLACES.contains(&role)
}

/// Whether a control bears a name of its own: a label, on what is no place (PLACES).
fn named(c: &Control) -> bool {
    !c.label.trim().is_empty() && !place(c.role)
}

/// How far a walk goes: until when, over how many controls read, and how many kept at most; and in which order: as a
/// screen reader reads (`reading`: each control, then all it holds, then what follows it), else level by level.
struct Bounds {
    until: Instant,
    most: usize,
    kept: usize,
    reading: bool,
}

/// What a box holds, read from `tops` in their order, then breadth first (level by level, so a reading cut short keeps
/// what is highest) or as a screen reader reads (Bounds), into what comes into the box only; each frame cut to the part
/// of it that shows (within the screen, its top and what scrolls round it), and what shows nowhere in the box skipped
/// with all it holds. Of the controls that can be used and that `wanted` takes (told whether the control lies inside
/// one that `says` all it holds), those clear of other windows go to `keep`, which makes of each what is kept, or
/// nothing. What was kept with each one's node, and whether all of it was read (within the bounds, every control
/// saying what it holds).
#[allow(clippy::too_many_arguments)]
fn within<T: Tree, R>(tree: &T, tops: Vec<T::Node>, round: &Area, screen: Area, bounds: &Bounds,
                      says: impl Fn(&Control) -> bool, wanted: impl Fn(&Control, bool) -> bool,
                      mut keep: impl FnMut(&T::Node, Control) -> Option<R>)
    -> (Vec<(T::Node, R)>, bool) {
    let first: Vec<_> = tops.into_iter().map(|top| (top, screen, true, false)).collect();
    // read from the back as a screen reader reads, each one's children put there last to first; else from the front
    let mut queue: VecDeque<(T::Node, Area, bool, bool)> =
        if bounds.reading { first.into_iter().rev().collect() } else { first.into_iter().collect() };
    let mut out = Vec::new();
    let mut read = 0;
    while let Some((node, shown, first, said)) = if bounds.reading { queue.pop_back() } else { queue.pop_front() } {
        if read >= bounds.most || out.len() >= bounds.kept || Instant::now() >= bounds.until {
            return (out, false);
        }
        read += 1;
        let mut c = tree.read(&node);
        c.area = c.area.map(|a| a.within(&shown));
        if c.area.map_or(false, |a| a.w <= 0.0 || a.h <= 0.0 || !a.meets(round)) {
            continue;                       // nor what it holds
        }
        let Some(held) = tree.children(&node) else { return (out, false) };
        let inside = match c.area {
            Some(a) if first || SCROLLS.contains(&c.role) => a,
            _ => shown,
        };
        let quiet = said || says(&c);
        let under = held.into_iter().map(|n| (n, inside, false, quiet));
        if bounds.reading {
            queue.extend(under.collect::<Vec<_>>().into_iter().rev());
        } else {
            queue.extend(under);
        }
        if c.live && wanted(&c, said) && c.area.map_or(false, |a| tree.clear(&a)) {
            if let Some(kept) = keep(&node, c) {
                out.push((node, kept));
            }
        }
    }
    (out, true)
}

/// GET /near's answer, and /element's, `ms` milliseconds after they were asked for; `partial` where the reading ended
/// before all of the reach was read (PARTIAL).
pub fn near_json(found: &[Control], ms: f64, partial: bool) -> Value {
    let one = |c: &Control| c.area.map(|a| json!({"role": c.role, "label": c.label,
                                                  "frame": {"x": a.x, "y": a.y, "w": a.w, "h": a.h}}));
    let mut out = json!({"near": found.iter().filter_map(one).collect::<Vec<_>>(), "ms": ms});
    if partial {
        out[PARTIAL] = json!(true);
    }
    out
}

pub fn path_json(path: &[[String; 2]], ms: f64) -> Value {
    json!({"path": path, "ms": ms})
}
