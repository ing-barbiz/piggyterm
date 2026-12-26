//! Translates key presses into the bytes a terminal program expects.

use alacritty_terminal::term::TermMode;
use eframe::egui::{Key, Modifiers};

/// Returns `None` for keys that produce text, which arrive as text events.
pub fn encode(key: Key, m: Modifiers, mode: TermMode) -> Option<Vec<u8>> {
    // Ctrl with Alt is AltGr on many layouts, so it is left to text input.
    if m.ctrl && !m.alt {
        if let Some(byte) = control_byte(key) {
            return Some(vec![byte]);
        }
    }
    let modifier = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.ctrl as u8;
    let letter = |c: char| match modifier {
        1 if mode.contains(TermMode::APP_CURSOR) => format!("\x1bO{c}"),
        1 => format!("\x1b[{c}"),
        _ => format!("\x1b[1;{modifier}{c}"),
    };
    let tilde = |n: u8| match modifier {
        1 => format!("\x1b[{n}~"),
        _ => format!("\x1b[{n};{modifier}~"),
    };
    let function = |c: char| match modifier {
        1 => format!("\x1bO{c}"),
        _ => format!("\x1b[1;{modifier}{c}"),
    };
    let sequence = match key {
        Key::Enter => "\r".into(),
        Key::Backspace => "\x7f".into(),
        Key::Escape => "\x1b".into(),
        Key::Tab if m.shift => "\x1b[Z".into(),
        Key::Tab => "\t".into(),
        Key::ArrowUp => letter('A'),
        Key::ArrowDown => letter('B'),
        Key::ArrowRight => letter('C'),
        Key::ArrowLeft => letter('D'),
        Key::Home => letter('H'),
        Key::End => letter('F'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::F1 => function('P'),
        Key::F2 => function('Q'),
        Key::F3 => function('R'),
        Key::F4 => function('S'),
        Key::F5 => tilde(15),
        Key::F6 => tilde(17),
        Key::F7 => tilde(18),
        Key::F8 => tilde(19),
        Key::F9 => tilde(20),
        Key::F10 => tilde(21),
        Key::F11 => tilde(23),
        Key::F12 => tilde(24),
        _ => return None,
    };
    Some(sequence.into_bytes())
}

fn control_byte(key: Key) -> Option<u8> {
    match key {
        Key::Space => Some(0x00),
        Key::OpenBracket => Some(0x1b),
        Key::Backslash => Some(0x1c),
        Key::CloseBracket => Some(0x1d),
        _ => match key.symbol_or_name().as_bytes() {
            [c @ b'A'..=b'Z'] => Some(c - b'A' + 1),
            _ => None,
        },
    }
}

/// Prepares clipboard text for the remote side.
pub fn paste(text: &str, mode: TermMode) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if mode.contains(TermMode::BRACKETED_PASTE) {
        // A pasted escape could end the bracket early and run commands.
        format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")).into_bytes()
    } else {
        text.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(key: Key, m: Modifiers, mode: TermMode) -> Option<String> {
        encode(key, m, mode).map(|b| String::from_utf8(b).unwrap())
    }

    #[test]
    fn control_letters() {
        assert_eq!(encode(Key::C, Modifiers::CTRL, TermMode::empty()), Some(vec![3]));
        assert_eq!(encode(Key::Z, Modifiers::CTRL, TermMode::empty()), Some(vec![26]));
    }

    #[test]
    fn altgr_is_left_to_text() {
        assert_eq!(encode(Key::E, Modifiers::CTRL | Modifiers::ALT, TermMode::empty()), None);
    }

    #[test]
    fn arrows_follow_cursor_mode() {
        assert_eq!(enc(Key::ArrowUp, Modifiers::NONE, TermMode::empty()).unwrap(), "\x1b[A");
        assert_eq!(enc(Key::ArrowUp, Modifiers::NONE, TermMode::APP_CURSOR).unwrap(), "\x1bOA");
        assert_eq!(enc(Key::ArrowLeft, Modifiers::CTRL, TermMode::APP_CURSOR).unwrap(), "\x1b[1;5D");
    }

    #[test]
    fn paste_cannot_escape_the_bracket() {
        assert_eq!(paste("a\r\nb\nc", TermMode::empty()), b"a\rb\rc");
        assert_eq!(paste("x\x1b[201~y", TermMode::BRACKETED_PASTE), b"\x1b[200~x[201~y\x1b[201~");
    }
}
