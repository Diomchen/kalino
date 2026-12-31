//! Structured input injection over `org.freedesktop.portal.RemoteDesktop`.
//!
//! Uses Linux evdev button codes (`BTN_LEFT`, `BTN_RIGHT`, `BTN_MIDDLE`), tracks the last injected
//! pointer coordinates for smooth `drag` interpolation (instead of X11 `query_pointer`), and
//! shares XKB keysym mapping with the X11 backend (`crate::keysym`).

use super::portal::{PortalInput, AXIS_HORIZONTAL, AXIS_VERTICAL};
use crate::ime;
use crate::keysym::{char_keysym, modifier, symbol};
use kalino_agent_core::{
    action::{notches, Action},
    keys::{self, Typed},
    wire::{bad, unable, Error},
};
use std::sync::Mutex;
use std::thread::sleep;
use std::time::Duration;

/// Linux evdev pointer button codes (`linux/input-event-codes.h`).
pub const BTN_LEFT: i32 = 0x110;
pub const BTN_RIGHT: i32 = 0x111;
pub const BTN_MIDDLE: i32 = 0x112;

/// Number of interpolation steps for `drag` gestures (matching X11).
const DRAG_STEPS: usize = 24;

/// Return `true` when executing `action` will inject an `Escape` keysym via `RemoteDesktop`.
/// Used by `WaylandBackend::perform` to temporarily suspend GNOME Shell's dynamic bare-`Esc`
/// capture so self-injected `Escape` reaches the target app and never falsely triggers stop.
pub fn action_injects_escape(action: &Action) -> bool {
    let text = |k: &str| action.string(k).unwrap_or_default();
    match action.kind.as_str() {
        "key_down" | "key_up" => symbol(&text("key")).ok() == Some(xkeysym::key::Escape),
        "keys" => {
            let (_, names) = keys::combo(&text("combo"));
            names
                .iter()
                .any(|n| symbol(n).ok() == Some(xkeysym::key::Escape))
        }
        "type" => keys::typing(&text("text")).into_iter().any(|part| match part {
            Typed::Key(k) => symbol(k).ok() == Some(xkeysym::key::Escape),
            Typed::Text(_) => false,
        }),
        _ => false,
    }
}

/// Map a Kalino button name to its Linux evdev button code.
pub fn button_code(name: &str) -> Result<i32, Error> {
    match name {
        "" | "left" => Ok(BTN_LEFT),
        "right" => Ok(BTN_RIGHT),
        "middle" => Ok(BTN_MIDDLE),
        _ => bad("unknown button"),
    }
}

/// Execute `action` via `portal`, tracking pointer coordinates in `pointer` and validating
/// coordinates against `screen_size` `(width, height)` when known.
pub fn perform(
    action: &Action,
    portal: &dyn PortalInput,
    pointer: &Mutex<(f64, f64)>,
    screen_size: (f64, f64),
) -> Result<(), Error> {
    perform_with_delays(
        action,
        portal,
        pointer,
        screen_size,
        Duration::from_millis(12),
        Duration::from_millis(70),
    )
}

fn perform_with_delays(
    a: &Action,
    portal: &dyn PortalInput,
    pointer: &Mutex<(f64, f64)>,
    screen_size: (f64, f64),
    drag_delay: Duration,
    click_delay: Duration,
) -> Result<(), Error> {
    let text = |k: &str| a.string(k).unwrap_or_default();
    let kind = a.kind.as_str();

    // A partial or malformed target must never become a click at the current pointer.
    if (a.args.contains_key("x") || a.args.contains_key("y")) && a.point().is_none() {
        return bad("expected both x and y");
    }

    match kind {
        "type" => return type_text(&text("text"), portal),
        "key_down" | "key_up" => {
            let sym = symbol(&text("key"))?;
            if sym == 0 {
                return bad("unknown key");
            }
            return portal.keyboard_keysym(sym as i32, kind == "key_down");
        }
        "click" | "move" | "drag" | "mouse_down" | "mouse_up" | "keys" | "scroll" => (),
        _ => return unable(format!("unsupported Wayland action: {kind}")),
    }

    let (mods, names) = keys::combo(&text(if kind == "keys" { "combo" } else { "hold" }));
    let syms = names
        .iter()
        .map(|n| symbol(n))
        .collect::<Result<Vec<_>, _>>()?;
    let held: Vec<i32> = mods
        .into_iter()
        .filter_map(modifier)
        .map(|m| m as i32)
        .collect();

    let point = if let Some((x, y)) = a.point() {
        let (w, h) = screen_size;
        if !x.is_finite()
            || !y.is_finite()
            || (w > 0.0 && h > 0.0 && (!(0.0..w).contains(&x) || !(0.0..h).contains(&y)))
        {
            return bad("point outside screen");
        }
        Some((x, y))
    } else {
        None
    };

    let button = button_code(&text("button"))?;

    let mut pressed_mods = Vec::with_capacity(held.len());
    for &m in &held {
        if let Err(e) = portal.keyboard_keysym(m, true) {
            release_keys(portal, &pressed_mods);
            return Err(e);
        }
        pressed_mods.push(m);
    }

    let res = execute_body(
        kind,
        a,
        &text,
        &syms,
        point,
        button,
        portal,
        pointer,
        drag_delay,
        click_delay,
    );

    release_keys(portal, &pressed_mods);
    res
}

#[allow(clippy::too_many_arguments)]
fn execute_body(
    kind: &str,
    a: &Action,
    text: &dyn Fn(&str) -> String,
    syms: &[u32],
    point: Option<(f64, f64)>,
    button: i32,
    portal: &dyn PortalInput,
    pointer: &Mutex<(f64, f64)>,
    drag_delay: Duration,
    click_delay: Duration,
) -> Result<(), Error> {
    if kind == "keys" {
        let mut pressed = Vec::with_capacity(syms.len());
        for &sym in syms {
            if sym == 0 {
                release_keys(portal, &pressed);
                return bad("unknown key");
            }
            let ks = sym as i32;
            if let Err(e) = portal.keyboard_keysym(ks, true) {
                release_keys(portal, &pressed);
                return Err(e);
            }
            pressed.push(ks);
        }
        let mut first_err = None;
        for &ks in pressed.iter().rev() {
            if let Err(e) = portal.keyboard_keysym(ks, false) {
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
        }
        return match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        };
    }

    if kind == "drag" {
        portal.pointer_button(button, true)?;
    }

    if let Some((x, y)) = point {
        if kind == "drag" {
            let (from_x, from_y) = *pointer.lock().unwrap();
            let drag_res = (|| -> Result<(), Error> {
                for i in 1..=DRAG_STEPS {
                    let frac = i as f64 / DRAG_STEPS as f64;
                    let nx = from_x + (x - from_x) * frac;
                    let ny = from_y + (y - from_y) * frac;
                    move_pointer(portal, pointer, nx, ny)?;
                    if !drag_delay.is_zero() {
                        sleep(drag_delay);
                    }
                }
                Ok(())
            })();
            if let Err(e) = drag_res {
                let _ = portal.pointer_button(button, false);
                return Err(e);
            }
        } else {
            move_pointer(portal, pointer, x, y)?;
        }
    }

    match kind {
        "drag" | "mouse_up" => portal.pointer_button(button, false)?,
        "mouse_down" => portal.pointer_button(button, true)?,
        "click" => {
            let count = a.int("count").unwrap_or(1).clamp(1, 10) as u64;
            for i in 0..count {
                if i > 0 && !click_delay.is_zero() {
                    sleep(click_delay);
                }
                portal.pointer_button(button, true)?;
                portal.pointer_button(button, false)?;
            }
        }
        "scroll" => {
            let amount = notches(a.int("amount").unwrap_or(0)) as i32;
            if amount != 0 {
                let horizontal = text("axis") == "h";
                let (axis, steps) = if horizontal {
                    // Positive horizontal scrolls right (+steps in Wayland/libinput).
                    (AXIS_HORIZONTAL, amount)
                } else {
                    // Positive vertical in Kalino scrolls up (-steps in Wayland/libinput).
                    (AXIS_VERTICAL, -amount)
                };
                portal.pointer_axis_discrete(axis, steps)?;
            }
        }
        _ => (),
    }
    Ok(())
}

fn move_pointer(
    portal: &dyn PortalInput,
    pointer: &Mutex<(f64, f64)>,
    x: f64,
    y: f64,
) -> Result<(), Error> {
    portal.pointer_motion_absolute(x, y)?;
    *pointer.lock().unwrap() = (x, y);
    Ok(())
}

fn release_keys(portal: &dyn PortalInput, keys: &[i32]) {
    for &k in keys.iter().rev() {
        let _ = portal.keyboard_keysym(k, false);
    }
}

/// Type text via `NotifyKeyboardKeysym` without relying on X11 `screen.active()`.
fn type_text(text: &str, portal: &dyn PortalInput) -> Result<(), Error> {
    let _off = ime::off();
    let mut syms = Vec::new();
    for part in keys::typing(text) {
        match part {
            Typed::Key(k) => {
                let sym = symbol(k)?;
                if sym != 0 {
                    syms.push(sym);
                }
            }
            Typed::Text(t) => {
                for ch in t.chars() {
                    if let Some(ks) = char_keysym(ch) {
                        syms.push(ks);
                    }
                }
            }
        }
    }
    for sym in syms {
        let ks = sym as i32;
        portal.keyboard_keysym(ks, true)?;
        portal.keyboard_keysym(ks, false)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kalino_agent_core::wire::Json;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use xkeysym::{key, Keysym};

    #[derive(Debug, PartialEq)]
    enum Event {
        Motion(f64, f64),
        Button(i32, bool),
        Axis(u32, i32),
        Keysym(i32, bool),
    }

    #[derive(Default)]
    struct MockPortal {
        events: Mutex<Vec<Event>>,
    }

    impl MockPortal {
        fn take(&self) -> Vec<Event> {
            std::mem::take(&mut *self.events.lock().unwrap())
        }
    }

    impl PortalInput for MockPortal {
        fn pointer_motion_absolute(&self, x: f64, y: f64) -> Result<(), Error> {
            self.events.lock().unwrap().push(Event::Motion(x, y));
            Ok(())
        }
        fn pointer_button(&self, button: i32, pressed: bool) -> Result<(), Error> {
            self.events.lock().unwrap().push(Event::Button(button, pressed));
            Ok(())
        }
        fn pointer_axis_discrete(&self, axis: u32, steps: i32) -> Result<(), Error> {
            self.events.lock().unwrap().push(Event::Axis(axis, steps));
            Ok(())
        }
        fn keyboard_keysym(&self, keysym: i32, pressed: bool) -> Result<(), Error> {
            self.events.lock().unwrap().push(Event::Keysym(keysym, pressed));
            Ok(())
        }
    }

    fn action(kind: &str, args: serde_json::Value) -> Action {
        let map: Json = args.as_object().cloned().unwrap_or_default();
        Action::new(kind, "", map)
    }

    #[test]
    fn maps_evdev_button_codes() {
        assert_eq!(button_code("").unwrap(), BTN_LEFT);
        assert_eq!(button_code("left").unwrap(), BTN_LEFT);
        assert_eq!(button_code("right").unwrap(), BTN_RIGHT);
        assert_eq!(button_code("middle").unwrap(), BTN_MIDDLE);
        assert!(button_code("side").is_err());
    }

    #[test]
    fn click_move_and_drag_use_tracked_pointer_interpolation() {
        let portal = MockPortal::default();
        let pointer = Mutex::new((0.0, 0.0));
        let screen = (1920.0, 1080.0);

        // Move to (100, 200) updates tracked pointer
        perform_with_delays(
            &action("move", json!({"x": 100, "y": 200})),
            &portal,
            &pointer,
            screen,
            Duration::ZERO,
            Duration::ZERO,
        )
        .unwrap();
        assert_eq!(*pointer.lock().unwrap(), (100.0, 200.0));
        assert_eq!(portal.take(), vec![Event::Motion(100.0, 200.0)]);

        // Drag to (340, 440) interpolates 24 steps from (100, 200)
        perform_with_delays(
            &action("drag", json!({"x": 340, "y": 440, "button": "right"})),
            &portal,
            &pointer,
            screen,
            Duration::ZERO,
            Duration::ZERO,
        )
        .unwrap();
        let events = portal.take();
        assert_eq!(events.len(), DRAG_STEPS + 2);
        assert_eq!(events.first(), Some(&Event::Button(BTN_RIGHT, true)));
        assert_eq!(events.last(), Some(&Event::Button(BTN_RIGHT, false)));
        // First interpolated step: 100 + 240/24 = 110, 200 + 240/24 = 210
        assert_eq!(events[1], Event::Motion(110.0, 210.0));
        assert_eq!(events[DRAG_STEPS], Event::Motion(340.0, 440.0));
        assert_eq!(*pointer.lock().unwrap(), (340.0, 440.0));
    }

    #[test]
    fn scroll_maps_vertical_and_horizontal_axes_correctly() {
        let portal = MockPortal::default();
        let pointer = Mutex::new((0.0, 0.0));
        let screen = (1920.0, 1080.0);

        // Positive vertical amount = scroll up = negative discrete steps
        perform_with_delays(
            &action("scroll", json!({"x": 500, "y": 500, "amount": 3})),
            &portal,
            &pointer,
            screen,
            Duration::ZERO,
            Duration::ZERO,
        )
        .unwrap();
        assert_eq!(
            portal.take(),
            vec![Event::Motion(500.0, 500.0), Event::Axis(AXIS_VERTICAL, -3)]
        );

        // Positive horizontal amount = scroll right = positive discrete steps
        perform_with_delays(
            &action("scroll", json!({"axis": "h", "amount": 2})),
            &portal,
            &pointer,
            screen,
            Duration::ZERO,
            Duration::ZERO,
        )
        .unwrap();
        assert_eq!(portal.take(), vec![Event::Axis(AXIS_HORIZONTAL, 2)]);
    }

    #[test]
    fn keys_chord_and_type_text_emit_keysyms() {
        let portal = MockPortal::default();
        let pointer = Mutex::new((0.0, 0.0));
        let screen = (1920.0, 1080.0);

        perform_with_delays(
            &action("keys", json!({"combo": "ctrl+c"})),
            &portal,
            &pointer,
            screen,
            Duration::ZERO,
            Duration::ZERO,
        )
        .unwrap();
        let ctrl = key::Control_L as i32;
        let c = Keysym::from_char('c').raw() as i32;
        assert_eq!(
            portal.take(),
            vec![
                Event::Keysym(ctrl, true),
                Event::Keysym(c, true),
                Event::Keysym(c, false),
                Event::Keysym(ctrl, false),
            ]
        );

        perform_with_delays(
            &action("type", json!({"text": "Hi\n"})),
            &portal,
            &pointer,
            screen,
            Duration::ZERO,
            Duration::ZERO,
        )
        .unwrap();
        let h = Keysym::from_char('H').raw() as i32;
        let i = Keysym::from_char('i').raw() as i32;
        let ret = key::Return as i32;
        assert_eq!(
            portal.take(),
            vec![
                Event::Keysym(h, true),
                Event::Keysym(h, false),
                Event::Keysym(i, true),
                Event::Keysym(i, false),
                Event::Keysym(ret, true),
                Event::Keysym(ret, false),
            ]
        );
    }

    #[test]
    fn rejects_partial_or_out_of_bounds_coordinates() {
        let portal = MockPortal::default();
        let pointer = Mutex::new((0.0, 0.0));
        let screen = (1920.0, 1080.0);

        assert!(perform_with_delays(
            &action("click", json!({"x": 10})),
            &portal,
            &pointer,
            screen,
            Duration::ZERO,
            Duration::ZERO,
        )
        .is_err());

        assert!(perform_with_delays(
            &action("click", json!({"x": 2000, "y": 100})),
            &portal,
            &pointer,
            screen,
            Duration::ZERO,
            Duration::ZERO,
        )
        .is_err());

        // Fractional HiDPI logical bounds (e.g. 1.25x on 1080p -> 1536x864 logical)
        let hidpi_125 = (1536.0, 864.0);
        assert!(perform_with_delays(
            &action("move", json!({"x": 1535.5, "y": 863.5})),
            &portal,
            &pointer,
            hidpi_125,
            Duration::ZERO,
            Duration::ZERO,
        )
        .is_ok());
        assert!(perform_with_delays(
            &action("move", json!({"x": 1536.0, "y": 100.0})),
            &portal,
            &pointer,
            hidpi_125,
            Duration::ZERO,
            Duration::ZERO,
        )
        .is_err());
    }

    #[test]
    fn type_text_handles_unicode_non_ascii_and_never_emits_nosymbol() {
        let portal = MockPortal::default();
        let pointer = Mutex::new((0.0, 0.0));
        let screen = (1920.0, 1080.0);

        // Mix Latin-1 accented, CJK, symbol, emoji, control char (\0), tab, and newline
        perform_with_delays(
            &action("type", json!({"text": "café中文€😀\0\t\n"})),
            &portal,
            &pointer,
            screen,
            Duration::ZERO,
            Duration::ZERO,
        )
        .unwrap();

        let events = portal.take();
        // Every emitted keysym must be non-zero (never NoSymbol)
        for ev in &events {
            if let Event::Keysym(ks, _) = ev {
                assert_ne!(*ks, 0, "NotifyKeyboardKeysym must never receive NoSymbol (0)");
            }
        }
        // Expected characters: c, a, f, é, 中, 文, €, 😀, Tab, Return (10 keys => 20 events)
        let expected_syms: Vec<i32> = [
            char_keysym('c').unwrap(),
            char_keysym('a').unwrap(),
            char_keysym('f').unwrap(),
            char_keysym('é').unwrap(),
            char_keysym('中').unwrap(),
            char_keysym('文').unwrap(),
            char_keysym('€').unwrap(),
            char_keysym('😀').unwrap(),
            key::Tab,
            key::Return,
        ]
        .into_iter()
        .map(|s| s as i32)
        .collect();
        let mut expected_events = Vec::with_capacity(expected_syms.len() * 2);
        for ks in expected_syms {
            expected_events.push(Event::Keysym(ks, true));
            expected_events.push(Event::Keysym(ks, false));
        }
        assert_eq!(events, expected_events);
    }

    #[test]
    fn modifier_chords_and_key_down_up_handle_function_and_navigation_keys() {
        let portal = MockPortal::default();
        let pointer = Mutex::new((0.0, 0.0));
        let screen = (1920.0, 1080.0);

        // ctrl+shift+t
        perform_with_delays(
            &action("keys", json!({"combo": "ctrl+shift+t"})),
            &portal,
            &pointer,
            screen,
            Duration::ZERO,
            Duration::ZERO,
        )
        .unwrap();
        let ctrl = key::Control_L as i32;
        let shift = key::Shift_L as i32;
        let t = char_keysym('t').unwrap() as i32;
        assert_eq!(
            portal.take(),
            vec![
                Event::Keysym(ctrl, true),
                Event::Keysym(shift, true),
                Event::Keysym(t, true),
                Event::Keysym(t, false),
                Event::Keysym(shift, false),
                Event::Keysym(ctrl, false),
            ]
        );

        // super+left (modifier + navigation key)
        perform_with_delays(
            &action("keys", json!({"combo": "super+left"})),
            &portal,
            &pointer,
            screen,
            Duration::ZERO,
            Duration::ZERO,
        )
        .unwrap();
        let super_l = key::Super_L as i32;
        let left = key::Left as i32;
        assert_eq!(
            portal.take(),
            vec![
                Event::Keysym(super_l, true),
                Event::Keysym(left, true),
                Event::Keysym(left, false),
                Event::Keysym(super_l, false),
            ]
        );

        // alt+f4 (modifier + function key)
        perform_with_delays(
            &action("keys", json!({"combo": "alt+f4"})),
            &portal,
            &pointer,
            screen,
            Duration::ZERO,
            Duration::ZERO,
        )
        .unwrap();
        let alt = key::Alt_L as i32;
        let f4 = key::F4 as i32;
        assert_eq!(
            portal.take(),
            vec![
                Event::Keysym(alt, true),
                Event::Keysym(f4, true),
                Event::Keysym(f4, false),
                Event::Keysym(alt, false),
            ]
        );

        // Standalone super key
        perform_with_delays(
            &action("keys", json!({"combo": "super"})),
            &portal,
            &pointer,
            screen,
            Duration::ZERO,
            Duration::ZERO,
        )
        .unwrap();
        assert_eq!(
            portal.take(),
            vec![Event::Keysym(super_l, true), Event::Keysym(super_l, false)]
        );

        // key_down / key_up for PageUp, and rejecting control/unknown keys
        perform_with_delays(
            &action("key_down", json!({"key": "pageup"})),
            &portal,
            &pointer,
            screen,
            Duration::ZERO,
            Duration::ZERO,
        )
        .unwrap();
        perform_with_delays(
            &action("key_up", json!({"key": "pageup"})),
            &portal,
            &pointer,
            screen,
            Duration::ZERO,
            Duration::ZERO,
        )
        .unwrap();
        assert_eq!(
            portal.take(),
            vec![
                Event::Keysym(key::Page_Up as i32, true),
                Event::Keysym(key::Page_Up as i32, false),
            ]
        );
        assert!(perform_with_delays(
            &action("key_down", json!({"key": "\0"})),
            &portal,
            &pointer,
            screen,
            Duration::ZERO,
            Duration::ZERO,
        )
        .is_err());
    }

    struct FailingKeyPortal {
        fail_on_call: usize,
        calls: AtomicUsize,
        events: Mutex<Vec<Event>>,
    }

    impl PortalInput for FailingKeyPortal {
        fn pointer_motion_absolute(&self, x: f64, y: f64) -> Result<(), Error> {
            self.events.lock().unwrap().push(Event::Motion(x, y));
            Ok(())
        }
        fn pointer_button(&self, _button: i32, _pressed: bool) -> Result<(), Error> {
            unable("simulated pointer error")
        }
        fn pointer_axis_discrete(&self, _axis: u32, _steps: i32) -> Result<(), Error> {
            Ok(())
        }
        fn keyboard_keysym(&self, keysym: i32, pressed: bool) -> Result<(), Error> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            if n == self.fail_on_call {
                return unable("simulated keysym error");
            }
            self.events.lock().unwrap().push(Event::Keysym(keysym, pressed));
            Ok(())
        }
    }

    #[test]
    fn releases_pressed_modifiers_on_chord_or_pointer_error() {
        let pointer = Mutex::new((0.0, 0.0));
        let screen = (1920.0, 1080.0);

        // Fail on the 3rd keyboard_keysym call (pressing 't' in ctrl+shift+t):
        // both Shift_L and Control_L must be released in reverse order.
        let portal = FailingKeyPortal {
            fail_on_call: 3,
            calls: AtomicUsize::new(0),
            events: Mutex::new(Vec::new()),
        };
        let res = perform_with_delays(
            &action("keys", json!({"combo": "ctrl+shift+t"})),
            &portal,
            &pointer,
            screen,
            Duration::ZERO,
            Duration::ZERO,
        );
        assert!(res.is_err());
        let ctrl = key::Control_L as i32;
        let shift = key::Shift_L as i32;
        assert_eq!(
            *portal.events.lock().unwrap(),
            vec![
                Event::Keysym(ctrl, true),
                Event::Keysym(shift, true),
                Event::Keysym(shift, false),
                Event::Keysym(ctrl, false),
            ]
        );

        // Click with hold="ctrl+shift" where pointer_button fails must release both modifiers.
        let portal2 = FailingKeyPortal {
            fail_on_call: usize::MAX,
            calls: AtomicUsize::new(0),
            events: Mutex::new(Vec::new()),
        };
        let res2 = perform_with_delays(
            &action("click", json!({"x": 50, "y": 50, "hold": "ctrl+shift"})),
            &portal2,
            &pointer,
            screen,
            Duration::ZERO,
            Duration::ZERO,
        );
        assert!(res2.is_err());
        assert_eq!(
            *portal2.events.lock().unwrap(),
            vec![
                Event::Keysym(ctrl, true),
                Event::Keysym(shift, true),
                Event::Motion(50.0, 50.0),
                Event::Keysym(shift, false),
                Event::Keysym(ctrl, false),
            ]
        );
    }

    #[test]
    fn detects_actions_that_inject_escape() {
        assert!(action_injects_escape(&action("keys", json!({"combo": "esc"}))));
        assert!(action_injects_escape(&action("keys", json!({"combo": "escape"}))));
        assert!(action_injects_escape(&action("keys", json!({"combo": "ctrl+esc"}))));
        assert!(action_injects_escape(&action("key_down", json!({"key": "esc"}))));
        assert!(action_injects_escape(&action("key_up", json!({"key": "Escape"}))));
        assert!(!action_injects_escape(&action("keys", json!({"combo": "ctrl+c"}))));
        assert!(!action_injects_escape(&action("key_down", json!({"key": "return"}))));
        assert!(!action_injects_escape(&action("type", json!({"text": "escape"}))));
        assert!(!action_injects_escape(&action("click", json!({"x": 10, "y": 20}))));
    }
}
