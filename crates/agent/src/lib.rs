//! What every Rust agent is made of, whatever the desktop: the HTTP API and its server, the pictures, the waits, the
//! conversation, the model menu, the sign-in and Kalino's mark. A platform brings a Desktop (client/win, client/linux).
//! What the core holds to as well (the wire and its routes, the actions, the pictures and their squares, the languages
//! file, the process a child lives as long as) is the wire crate's (crates/wire), taken in under the same names.

pub use kalino_wire::{action, folder, frame, lang, parent, picture, route, signal, wire};

pub mod app_name;
pub mod transcript;
pub mod keys;
pub mod hand;
pub mod pose;
pub mod mark;
pub mod loudness;
pub mod rest;
pub mod controls;
pub mod desktop;
pub mod duplex;
pub mod push;
pub mod http;
pub mod inbox;
pub mod sign_in;
pub mod model_menu;
pub mod bridge;
pub mod child;
pub mod window;
pub mod agent;
pub mod fake;
pub mod app;
pub mod launch;
