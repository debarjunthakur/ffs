use alacritty_terminal::term::TermMode;
use winit::keyboard::{Key, ModifiersState, NamedKey};

pub fn encode(key: &Key, text: Option<&str>, mods: ModifiersState, mode: TermMode) -> Option<Vec<u8>> {
    let (shift, alt, ctrl) = (mods.shift_key(), mods.alt_key(), mods.control_key());
    let m = 1 + shift as u8 + 2 * alt as u8 + 4 * ctrl as u8;
    let esc = |s: &str| Some(if alt { format!("\x1b{s}") } else { s.to_owned() }.into_bytes());
    let letter = |c: char| {
        Some(
            match m {
                1 if mode.contains(TermMode::APP_CURSOR) => format!("\x1bO{c}"),
                1 => format!("\x1b[{c}"),
                _ => format!("\x1b[1;{m}{c}"),
            }
            .into_bytes(),
        )
    };
    let tilde = |n: u8| Some(if m == 1 { format!("\x1b[{n}~") } else { format!("\x1b[{n};{m}~") }.into_bytes());
    let f1_4 = |c: char| Some(if m == 1 { format!("\x1bO{c}") } else { format!("\x1b[1;{m}{c}") }.into_bytes());

    match key {
        Key::Named(named) => match named {
            NamedKey::Enter => esc("\r"),
            NamedKey::Backspace => esc(if ctrl { "\x08" } else { "\x7f" }),
            NamedKey::Tab if shift => Some(b"\x1b[Z".to_vec()),
            NamedKey::Tab => esc("\t"),
            NamedKey::Escape => esc("\x1b"),
            NamedKey::Space => esc(if ctrl { "\0" } else { " " }),
            NamedKey::ArrowUp => letter('A'),
            NamedKey::ArrowDown => letter('B'),
            NamedKey::ArrowRight => letter('C'),
            NamedKey::ArrowLeft => letter('D'),
            NamedKey::Home => letter('H'),
            NamedKey::End => letter('F'),
            NamedKey::Insert => tilde(2),
            NamedKey::Delete => tilde(3),
            NamedKey::PageUp => tilde(5),
            NamedKey::PageDown => tilde(6),
            NamedKey::F1 => f1_4('P'),
            NamedKey::F2 => f1_4('Q'),
            NamedKey::F3 => f1_4('R'),
            NamedKey::F4 => f1_4('S'),
            NamedKey::F5 => tilde(15),
            NamedKey::F6 => tilde(17),
            NamedKey::F7 => tilde(18),
            NamedKey::F8 => tilde(19),
            NamedKey::F9 => tilde(20),
            NamedKey::F10 => tilde(21),
            NamedKey::F11 => tilde(23),
            NamedKey::F12 => tilde(24),
            _ => None,
        },
        Key::Character(s) => {
            let c = s.chars().next()?;
            // Ctrl+Alt is AltGr on Windows.
            if ctrl && !alt {
                let code = match c.to_ascii_lowercase() {
                    c @ 'a'..='z' => c as u8 - b'a' + 1,
                    '@' | '2' => 0,
                    '[' | '3' => 0x1b,
                    '\\' | '4' => 0x1c,
                    ']' | '5' => 0x1d,
                    '^' | '6' => 0x1e,
                    '_' | '/' | '-' | '7' => 0x1f,
                    '8' => 0x7f,
                    _ => return None,
                };
                return Some(vec![code]);
            }
            let typed = text.filter(|t| !t.chars().any(char::is_control)).unwrap_or(s);
            if alt && !ctrl { esc(typed) } else { Some(typed.as_bytes().to_vec()) }
        }
        _ => text.map(|t| t.as_bytes().to_vec()),
    }
}

pub fn mouse(
    button: u8,
    pressed: bool,
    moved: bool,
    col: usize,
    line: usize,
    mods: ModifiersState,
    mode: TermMode,
) -> Option<Vec<u8>> {
    let code = button + 32 * moved as u8 + 8 * mods.alt_key() as u8 + 16 * mods.control_key() as u8;
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if pressed { 'M' } else { 'm' };
        return Some(format!("\x1b[<{code};{};{}{end}", col + 1, line + 1).into_bytes());
    }
    // The legacy encoding has no release button.
    let code = if pressed { code } else { code | 3 };
    let byte = |n: usize| u8::try_from(n + 33).ok();
    Some(vec![0x1b, b'[', b'M', 32 + code, byte(col)?, byte(line)?])
}

pub fn paste(text: &str, mode: TermMode) -> Vec<u8> {
    if mode.contains(TermMode::BRACKETED_PASTE) {
        // Strip escapes so pasted text cannot end bracketed paste.
        let clean: String = text.chars().filter(|c| *c != '\x1b' && *c != '\x03').collect();
        format!("\x1b[200~{clean}\x1b[201~").into_bytes()
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: ModifiersState = ModifiersState::empty();

    fn named(k: NamedKey, mods: ModifiersState, mode: TermMode) -> Vec<u8> {
        encode(&Key::Named(k), None, mods, mode).unwrap()
    }

    fn typed(c: &str, mods: ModifiersState) -> Option<Vec<u8>> {
        encode(&Key::Character(c.into()), Some(c), mods, TermMode::NONE)
    }

    #[test]
    fn named_keys() {
        assert_eq!(named(NamedKey::ArrowUp, NONE, TermMode::NONE), b"\x1b[A");
        assert_eq!(named(NamedKey::ArrowUp, NONE, TermMode::APP_CURSOR), b"\x1bOA");
        assert_eq!(named(NamedKey::ArrowLeft, ModifiersState::CONTROL, TermMode::APP_CURSOR), b"\x1b[1;5D");
        assert_eq!(named(NamedKey::Delete, ModifiersState::SHIFT, TermMode::NONE), b"\x1b[3;2~");
        assert_eq!(named(NamedKey::Backspace, ModifiersState::CONTROL, TermMode::NONE), b"\x08");
        assert_eq!(named(NamedKey::Tab, ModifiersState::SHIFT, TermMode::NONE), b"\x1b[Z");
    }

    #[test]
    fn characters() {
        assert_eq!(typed("c", ModifiersState::CONTROL).unwrap(), [3]);
        assert_eq!(typed("C", ModifiersState::CONTROL).unwrap(), [3]);
        assert_eq!(typed("b", ModifiersState::ALT).unwrap(), b"\x1bb");
        assert_eq!(typed("€", ModifiersState::CONTROL | ModifiersState::ALT).unwrap(), "€".as_bytes());
        assert_eq!(typed(";", ModifiersState::CONTROL), None);
    }

    #[test]
    fn mouse_reports() {
        assert_eq!(mouse(0, true, false, 4, 9, NONE, TermMode::SGR_MOUSE).unwrap(), b"\x1b[<0;5;10M");
        assert_eq!(mouse(0, false, false, 4, 9, NONE, TermMode::SGR_MOUSE).unwrap(), b"\x1b[<0;5;10m");
        assert_eq!(mouse(0, true, false, 0, 0, NONE, TermMode::NONE).unwrap(), b"\x1b[M !!");
        assert_eq!(mouse(0, true, false, 300, 0, NONE, TermMode::NONE), None);
    }

    #[test]
    fn paste_cannot_escape_its_brackets() {
        let evil = paste("a\x1b[201~rm -rf", TermMode::BRACKETED_PASTE);
        assert_eq!(evil, b"\x1b[200~a[201~rm -rf\x1b[201~");
        assert_eq!(paste("a\r\nb\nc", TermMode::NONE), b"a\rb\rc");
    }
}
