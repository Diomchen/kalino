//! What the agent marks on the screen: where it clicked (Ring), drawn on a thread of its own over a connection of its
//! own. That thread also has the server keep every window's picture apart (the screen's windows redirected), which
//! lets a picture of the screen be taken behind the agent's own windows (Screen::grab).
use crate::ring::Ring;
use crate::screen::Screen;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Arc;
use std::time::Duration;
use x11rb::protocol::composite::{self, ConnectionExt as _};
use x11rb::protocol::shape::ConnectionExt as _;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Where the marks are drawn: the clicks to mark go to their thread.
pub struct Marks(SyncSender<(i16, i16)>);

impl Marks {
    pub fn new(screen: Arc<Screen>) -> Marks {
        let (tx, rx) = mpsc::sync_channel(64);
        std::thread::spawn(move || {
            if let Err(e) = run(&screen, rx) {
                eprintln!("Kalino cannot mark its clicks: {e}")
            }
        });
        Marks(tx)
    }

    /// A click at a point, marked a moment.
    pub fn click(&self, point: Option<(f64, f64)>) {
        if let Some((x, y)) = point {
            let _ = self.0.try_send((x as i16, y as i16));
        }
    }
}

fn run(screen: &Screen, rx: Receiver<(i16, i16)>) -> Result<()> {
    let (x, _) = x11rb::connect(None)?;
    x.composite_query_version(0, 4)?.reply()?;
    x.shape_query_version()?.reply()?;
    x.composite_redirect_subwindows(screen.root, composite::Redirect::AUTOMATIC)?.check()?;
    let mut ring = Ring::new(&x, screen)?;
    loop {
        let wait = if ring.showing() { Duration::from_millis(16) } else { Duration::from_secs(3600) };
        let click = match rx.recv_timeout(wait) {
            Ok(p) => Some(p),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        };
        ring.update(&x, screen, click)?;
    }
}
