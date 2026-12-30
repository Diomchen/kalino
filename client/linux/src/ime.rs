//! The input method, put off while text is typed: one that is on (fcitx, or IBus with an engine of its own, as a Chinese
//! one) would take the letters and the punctuation as input to compose.
use std::{
    io::Read,
    process::{Child, Command, ExitStatus, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

const WITHIN: Duration = Duration::from_secs(1); // its command answers in some 10 ms; one that hangs is left
const SETTLE: Duration = Duration::from_millis(200); // the application takes the last keys before it is on again
const MAX_OUTPUT_BYTES: u64 = 4096;

/// Puts the input method back on when it goes.
pub struct Off {
    back: Vec<String>, // the command that does it; none when none was on
}

impl Drop for Off {
    fn drop(&mut self) {
        if !self.back.is_empty() {
            sleep(SETTLE);
            ask(&self.back.iter().map(String::as_str).collect::<Vec<_>>());
        }
    }
}

/// Puts the input method off, if one is on.
pub fn off() -> Off {
    let back = turned_off().unwrap_or_default();
    Off { back }
}

/// The command that puts the input method back on, once it is off; None when none was on.
fn turned_off() -> Option<Vec<String>> {
    for tool in ["fcitx5-remote", "fcitx-remote"] {
        if let Some(state) = ask(&[tool]) {
            if state == "2" && ask(&[tool, "-c"]).is_some() {
                return Some(vec![tool.into(), "-o".into()]);
            }
            return None;
        }
    }
    let engine = ask(&["ibus", "engine"])?; // none: no daemon
    let valid = !engine.is_empty()
        && !engine.starts_with("xkb:")
        && !engine.chars().any(char::is_whitespace);
    if valid && ask(&["ibus", "engine", "xkb:us::eng"]).is_some() {
        Some(vec!["ibus".into(), "engine".into(), engine])
    } else {
        None
    }
}

/// What a command prints, when there is such a command and it succeeds in time.
fn ask(command: &[&str]) -> Option<String> {
    ask_with_timeout(command, WITHIN)
}

fn ask_with_timeout(command: &[&str], timeout: Duration) -> Option<String> {
    let (&prog, args) = command.split_first()?;
    let mut child = Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let Some(status) = wait_within(&mut child, timeout) else {
        drop(child.stdout.take());
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    if !status.success() {
        return None;
    }
    let mut out = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.by_ref().take(MAX_OUTPUT_BYTES).read_to_string(&mut out);
    }
    Some(out.trim().to_string())
}

fn wait_within(child: &mut Child, timeout: Duration) -> Option<ExitStatus> {
    let begun = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {
                if begun.elapsed() >= timeout {
                    return None;
                }
                sleep(Duration::from_millis(2));
            }
            Err(_) => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ask_with_timeout_handles_missing_nonzero_normal_and_hanging_commands() {
        assert_eq!(ask_with_timeout(&[], Duration::from_millis(50)), None);
        assert_eq!(
            ask_with_timeout(&["nonexistent-kalino-ime-binary-xyz"], Duration::from_millis(50)),
            None
        );
        assert_eq!(ask_with_timeout(&["false"], Duration::from_millis(200)), None);
        assert_eq!(
            ask_with_timeout(&["echo", "  xkb:us::eng  "], Duration::from_millis(200)).as_deref(),
            Some("xkb:us::eng")
        );

        let started = Instant::now();
        assert_eq!(
            ask_with_timeout(&["sleep", "5"], Duration::from_millis(40)),
            None
        );
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "hanging IME subprocess must be killed promptly without blocking"
        );
    }

    #[test]
    fn off_never_blocks_or_panics_without_ime_daemon() {
        let started = Instant::now();
        let guard = off();
        drop(guard);
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}
