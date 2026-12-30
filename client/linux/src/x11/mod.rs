//! X11 display, input, and overlay backend for the Linux agent.

mod control;
mod input;
mod keymap;
mod marks;
mod ring;
mod screen;

use crate::backend::{Backend, BackendHealth};
use control::Control;
use kalino_agent_core::{
    action::Action,
    agent::Agent,
    frame::Frame,
    rest::Redraws,
    wire::{unable, Error},
};
use marks::Marks;
use screen::Screen;
use serde_json::Value;
use std::sync::{atomic::Ordering::SeqCst, Arc};
use std::time::{Duration, Instant};

pub struct X11Backend {
    screen: Arc<Screen>,
    control: Arc<Control>,
    marks: Marks,
}

impl X11Backend {
    pub fn open() -> Result<Self, String> {
        let screen = Screen::open().map_err(|e| format!("X11: {e}"))?;
        let screen = Arc::new(screen);
        let control = Control::open().map_err(|e| format!("XTEST and XI2 required: {e}"))?;
        let marks = Marks::new(screen.clone());
        Ok(Self { screen, control, marks })
    }
}

impl Backend for X11Backend {
    fn generation(&self) -> u64 {
        self.control.generation.load(SeqCst)
    }

    fn observed(&self, generation: u64) {
        self.control.observed.store(generation, SeqCst);
    }

    fn check_input(&self, generation: u64) -> Result<(), Error> {
        if self.generation() != generation {
            return unable("input interrupted");
        }
        self.control.check()
    }

    fn watch(&self, agent: Arc<Agent>) {
        self.control.clone().watch(agent);
    }

    fn watch_own_window(&self) {
        let screen = self.screen.clone();
        let control = self.control.clone();
        std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(3);
            while Instant::now() < end {
                let largest = screen
                    .own()
                    .into_iter()
                    .max_by_key(|(_, r)| u32::from(r.width) * u32::from(r.height));
                if let Some((id, _)) = largest {
                    // the window itself, not a tooltip of its
                    let _ = control.watch_window(id);
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
    }

    fn redraws(&self) -> Option<Arc<Redraws>> {
        self.screen.redraws.clone()
    }

    fn screen_size(&self) -> (f64, f64, f64) {
        let (w, h) = self.screen.size().unwrap_or_default();
        (w.into(), h.into(), 1.0)
    }

    fn grab(&self) -> Result<Frame, Error> {
        self.screen.grab()
    }

    fn compose(&self, frame: &Frame, width: usize) -> Result<Frame, Error> {
        Ok(self.screen.compose(frame, width))
    }

    fn perform(&self, a: &Action) -> Result<(), Error> {
        let mut lent = self.control.action.lock().unwrap();
        let mut run = || input::perform(a, &self.control, &mut lent, &self.screen);
        let r = match a.kind.as_str() {
            "click" | "move" | "drag" | "scroll" | "mouse_down" | "mouse_up" => {
                self.screen.through(run)
            }
            _ => run(),
        };
        if lent.any() {
            self.control.give_keys_back_later();
        }
        if r.is_err() {
            self.control.release_all();
        } else if a.kind == "click" {
            self.marks.click(a.point());
        }
        r
    }

    fn has_window_geometry(&self) -> bool {
        true
    }

    fn windows(&self) -> Vec<Value> {
        self.screen.windows()
    }

    fn focus(&self) -> (String, String) {
        self.screen.focus()
    }

    fn activate(&self, target: &str) -> Result<(), Error> {
        self.screen.activate(target)
    }

    fn health(&self) -> BackendHealth {
        BackendHealth {
            input: "xtest",
            screen: true,
            input_ready: true,
            missing: Vec::new(),
        }
    }
}
