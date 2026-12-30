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

/// Map a Unicode scalar value to a valid XKB keysym, returning `None` if no valid keysym exists
/// (never returns `NoSymbol` / `0`).
///
/// Uses `xkeysym::Keysym::from_char` first so ASCII, Latin-1, and legacy named X11 keysyms
/// retain their canonical values, and falls back to the XKB Unicode keysym encoding
/// (`0x0100_0000 | codepoint`) for valid Unicode scalars `>= 0x0100`.
pub fn char_keysym(ch: char) -> Option<u32> {
    if ch.is_control() {
        return None;
    }
    let raw = Keysym::from_char(ch).raw();
    if raw != 0 {
        return Some(raw);
    }
    let cp = ch as u32;
    if (0x0100..=0x10_FFFF).contains(&cp) {
        Some(0x0100_0000 | cp)
    } else {
        None
    }
}

/// Map a Kalino key name (modifier, single character, or named key) to its XKB keysym.
pub fn symbol(name: &str) -> Result<u32, Error> {
    if let Some(m) = keys::modifier(name).and_then(modifier) {
        return Ok(m);
    }
    if name.chars().count() == 1 {
        let ch = name.chars().next().unwrap();
        return match char_keysym(ch) {
            Some(ks) => Ok(ks),
            None => bad(format!("unknown key {name}")),
        };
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

    #[test]
    fn maps_unicode_characters_and_never_returns_nosymbol() {
        // ASCII & Latin-1 accented characters
        assert_eq!(char_keysym('a'), Some(0x0061));
        assert_eq!(char_keysym(' '), Some(key::space));
        assert_eq!(char_keysym('é'), Some(0x00e9));
        assert_eq!(char_keysym('ñ'), Some(0x00f1));
        assert_eq!(char_keysym('ü'), Some(0x00fc));

        // Extended Latin, CJK, symbols, and emoji all produce valid non-zero keysyms
        for ch in ['ł', 'č', '中', '文', '日', '한', '€', '—', '😀', '🚀'] {
            let ks = char_keysym(ch).unwrap_or_else(|| panic!("expected keysym for {ch:?}"));
            assert_ne!(ks, 0, "keysym for {ch:?} must never be NoSymbol");
            let from_raw = Keysym::from_char(ch).raw();
            if from_raw == 0 {
                assert_eq!(ks, 0x0100_0000 | (ch as u32));
            } else {
                assert_eq!(ks, from_raw);
            }
            assert_eq!(symbol(&ch.to_string()).unwrap(), ks);
        }

        // Control characters below 0x0100 without XKB keysyms must return None / Err (never 0)
        for ch in ['\0', '\u{0007}', '\u{001b}', '\u{007f}', '\u{0085}'] {
            assert_eq!(char_keysym(ch), None, "control char {ch:?} must not emit NoSymbol");
            assert!(symbol(&ch.to_string()).is_err());
        }
    }
}
