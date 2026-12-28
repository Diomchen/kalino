//! Where the agent keeps its own things (its settings, its log), and its log: under everything but the wire, so any
//! part (the tray's settings, a panic) can write a line.

use crate::wire;
use std::io::Write;
use std::path::PathBuf;

/// Where the agent keeps its settings and its log: Kalino's folder (kalino_wire::folder), %LOCALAPPDATA%\Kalino unless
/// the user put Kalino elsewhere.
pub fn home() -> PathBuf {
    crate::folder::kalino()
}

/// A line in the agent's log (a program with no console has nowhere else to say it).
pub fn log(line: &str) {
    let dir = home();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(crate::folder::AGENT_LOG)) {
        let _ = writeln!(f, "{} {line}", wire::wall_clock());
    }
}
