//! What the host and the agent hold to about the controls of the screen: the roles they are named by, which of
//! them are never read (secret), how GET /near is asked and what its answer says (its budget, the point and the
//! reach for a click that gives none), and the list of the front window's controls (elements) at its longest. How
//! the agent reads them off the tree a system keeps is crates/agent's controls.rs.

use std::time::Duration;

/// What a control is, by the name AT-SPI has for it, whatever the system calls it: the core knows by these which ones
/// do something when clicked, and asks the user about a button that sends or deletes (CONTROL_ROLES in
/// crates/judge/src/safety.rs). One it does not know would go by without a question.
pub mod role {
    pub const BUTTON: &str = "push button";
    pub const MENU_ITEM: &str = "menu item";
    pub const LINK: &str = "link";
    pub const MENU: &str = "menu";
    pub const WINDOW: &str = "frame";
    pub const PAGE: &str = "document frame";
    pub const PANEL: &str = "panel";
}

/// Whether a control of this role holds a password, which is never read into the list (elements), whatever a tree
/// gives: any platform's name for one says so (AT-SPI's "password text", the Mac's AXSecureTextField).
pub fn secret(role: &str) -> bool {
    let role = role.to_lowercase();
    role.contains("password") || role.contains("secure")
}

/// GET /near's query names the point (x, y) and how far round it to read (reach), in logical units, and `budget`: the
/// milliseconds the agent may spend reading (budget_of). Without one, an agent reads as 0.2.0 did: all that lies within
/// reach in its own time, or nothing where it could not read all of it (the Mac's agent reads for 150 ms then). An
/// agent that knows no budget reads as it did, and its answer is read as before.
pub const BUDGET: &str = "budget";
/// GET /near's answer is {"near": [...], "ms": n}, each frame in it the part of the control that shows, and `partial`:
/// true besides where controls were still to be read when the budget, or the limit on how many are read (the agent's
/// most, 4 a millisecond), ended the reading; the answer then has what was read. The key is left out otherwise.
pub const PARTIAL: &str = "partial";
/// The longest budget GET /near takes, in milliseconds.
pub const LONGEST_BUDGET_MS: f64 = 5000.0;
/// The point GET /near is asked at for a click that gives none: with a reach that covers the screen (window_reach), the
/// window with the keyboard's focus is read whole.
pub const NO_POINT: i32 = -1;

/// GET /near's budget as the query gives it: milliseconds, decimals taken; one below 0 is 0 (nothing is read, and the
/// answer is partial), and none is longer than LONGEST_BUDGET_MS. None where it gives none, or none that is a number.
pub fn budget_of(asked: Option<&str>) -> Option<Duration> {
    let ms = asked.and_then(|s| s.trim().parse::<f64>().ok()).filter(|ms| !ms.is_nan())?;
    Some(Duration::from_secs_f64(ms.clamp(0.0, LONGEST_BUDGET_MS) / 1000.0))
}

/// The reach that covers the whole screen from any point of it and from NO_POINT: the screen's diagonal, rounded up.
pub fn window_reach(width: f64, height: f64) -> f64 {
    width.hypot(height).ceil()
}

/// Whether a reach round (x, y) takes in the whole window: its square covers the whole screen, `width` by `height`. The
/// window read is then the one with the keyboard's focus, never one of the agent's own; elsewise the one at the point.
pub fn covers(x: f64, y: f64, reach: f64, width: f64, height: f64) -> bool {
    x - reach <= 0.0 && y - reach <= 0.0 && x + reach >= width && y + reach >= height
}

/// The key beside a list (elements) that the cap or the budget cut short: "elements_partial": true, left out otherwise;
/// in GET /elements' answer and in /observe's and a look's.
pub const ELEMENTS_PARTIAL: &str = "elements_partial";
/// The most controls the list of the front window has (elements): the wire's, the same on every agent that lists GET
/// /elements (the Mac's too).
pub const ELEMENTS: usize = 150;

/// What an element's `info` may carry besides its accessibility attributes: the file or folder a Finder row or
/// sidebar item stands for (path), that file's modification time, ISO 8601 with a UTC offset (modified), the text of
/// Finder's kind column, such as "PDF Document" (kind), a column header's sort order, AXSortDirection (sort).
pub const INFO_KEYS: &[&str] = &["path", "modified", "kind", "sort"];
pub const SORT_ORDERS: &[&str] = &["asc", "desc"];
