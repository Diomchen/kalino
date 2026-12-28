//! The agent's routes, each as /health lists it, its method and its path ("GET /near"): what the router answers, and
//! what a host asks by (parts). Said here once.

pub const RUN: &str = "POST /run";
pub const OBSERVE: &str = "GET /observe";
pub const WATCH: &str = "GET /watch";
pub const SETTLED: &str = "GET /settled";
pub const FOCUS: &str = "GET /focus";
pub const USER: &str = "GET /user";
pub const ESC: &str = "GET /esc";
pub const HEALTH: &str = "GET /health";
pub const MIC: &str = "GET /mic";
pub const STATE: &str = "GET /state";
pub const HEARS: &str = "GET /listen";
pub const LISTEN: &str = "POST /listen";
pub const INBOX: &str = "GET /inbox";
pub const SIGN_IN: &str = "POST /signin";
pub const SHOW: &str = "POST /show";
pub const ELEMENT: &str = "GET /element";
pub const NEAR: &str = "GET /near";
pub const ELEMENTS: &str = "GET /elements";

/// A route's method and path: ("GET", "/near").
pub fn parts(route: &'static str) -> (&'static str, &'static str) {
    route.split_once(' ').unwrap_or(("GET", route))
}
