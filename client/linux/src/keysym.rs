//! Shared XKB keysym mapping for X11 and Wayland (XDG RemoteDesktop Portal) input backends.

use kalino_agent_core::{
    keys::{self, Modifier},
    wire::{bad, Error},
};
use xkeysym::{key, Keysym};

/// Map a Kalino modifier to its XKB keysym.
pub fn modifier(m: Modifier) -> Option<u32> {
    Some(match m {
        Modifier::Control => key::Control_L,
        Modifier::Shift => key::Shift_L,
        Modifier::Alt => key::Alt_L,
        Modifier::Win => key::Super_L,
        Modifier::Function => return None,
    })
}

/// Map a Kalino key name (modifier, single character, or named key) to its XKB keysym.
pub fn symbol(name: &str) -> Result<u32, Error> {
    if let Some(m) = keys::modifier(name).and_then(modifier) {
        return Ok(m);
    }
    if name.chars().count() == 1 {
        return Ok(Keysym::from_char(name.chars().next().unwrap()).raw());
    }
    let k = keys::canonical(name);
    Ok(match k.as_str() {
        "return" => key::Return,
        "escape" => key::Escape,
        "tab" => key::Tab,
        "space" => key::space,
        "backspace" => key::BackSpace,
        "delete" => key::Delete,
        "insert" => key::Insert,
        "home" => key::Home,
        "end" => key::End,
        "pageup" => key::Page_Up,
        "pagedown" => key::Page_Down,
        "left" => key::Left,
        "right" => key::Right,
        "up" => key::Up,
        "down" => key::Down,
        "capslock" => key::Caps_Lock,
        "numlock" => key::Num_Lock,
        "scrolllock" => key::Scroll_Lock,
        "pause" => key::Pause,
        "printscreen" => key::Print,
        "menu" => key::Menu,
        "volumeup" => key::XF86_AudioRaiseVolume,
        "volumedown" => key::XF86_AudioLowerVolume,
        "mute" => key::XF86_AudioMute,
        _ => match k.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
            Some(n @ 1..=24) => key::F1 + n - 1,
            _ => return bad(format!("unknown key {name}")),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_modifiers_and_named_keys() {
        assert_eq!(modifier(Modifier::Control), Some(key::Control_L));
        assert_eq!(modifier(Modifier::Shift), Some(key::Shift_L));
        assert_eq!(modifier(Modifier::Alt), Some(key::Alt_L));
        assert_eq!(modifier(Modifier::Win), Some(key::Super_L));
        assert_eq!(modifier(Modifier::Function), None);

        assert_eq!(symbol("ctrl").unwrap(), key::Control_L);
        assert_eq!(symbol("Return").unwrap(), key::Return);
        assert_eq!(symbol("enter").unwrap(), key::Return);
        assert_eq!(symbol("esc").unwrap(), key::Escape);
        assert_eq!(symbol("f1").unwrap(), key::F1);
        assert_eq!(symbol("f12").unwrap(), key::F12);
        assert_eq!(symbol("a").unwrap(), Keysym::from_char('a').raw());
        assert_eq!(symbol("A").unwrap(), Keysym::from_char('A').raw());
        assert!(symbol("not_a_real_key").is_err());
    }
}
