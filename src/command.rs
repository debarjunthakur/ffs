use alacritty_terminal::grid::Scroll;
use winit::keyboard::{Key, ModifiersState, NamedKey};

use crate::ui::icon;

#[derive(Debug, Clone, Copy)]
pub enum Command {
    NewTab,
    NewWindow,
    Close,
    NextTab,
    PreviousTab,
    Tab(usize),
    Split,
    OtherPane,
    Palette,
    Copy,
    Paste,
    CopyOutput,
    Rerun,
    Collapse,
    PreviousBlock,
    NextBlock,
    Zoom(f32),
    Scroll(Scroll),
}

const LISTED: [(char, &str, &str, Command); 16] = [
    (icon::ADD, "New tab", "T", Command::NewTab),
    (icon::WINDOW, "New window", "N", Command::NewWindow),
    (icon::SPLIT, "Split pane on or off", "D", Command::Split),
    (icon::SPLIT, "Go to the other pane", "J", Command::OtherPane),
    (icon::CLOSE, "Close pane or tab", "W", Command::Close),
    (icon::UP, "Previous command", "Up", Command::PreviousBlock),
    (icon::DOWN, "Next command", "Down", Command::NextBlock),
    (icon::COPY, "Copy output of command", "O", Command::CopyOutput),
    (icon::REPLAY, "Type command again", "R", Command::Rerun),
    (icon::COLLAPSE, "Hide or show output of command", "E", Command::Collapse),
    (icon::COPY, "Copy", "C", Command::Copy),
    (icon::PASTE, "Paste", "V", Command::Paste),
    (icon::SEARCH, "Command palette", "K", Command::Palette),
    (icon::ZOOM_IN, "Larger text", "+", Command::Zoom(1.0)),
    (icon::ZOOM_OUT, "Smaller text", "-", Command::Zoom(-1.0)),
    (icon::SEARCH, "Normal text size", "0", Command::Zoom(0.0)),
];

const MAC: bool = cfg!(target_os = "macos");

pub fn keys(key: &str) -> String {
    match (MAC, key) {
        (true, _) => format!("⌘{key}"),
        (false, "+" | "-" | "0") => format!("Ctrl+{key}"),
        _ => format!("Ctrl+Shift+{key}"),
    }
}

pub fn search(query: &str, tabs: &[String]) -> Vec<(char, String, String, Command)> {
    let listed = LISTED
        .iter()
        .filter(|(.., command)| !matches!(command, Command::Palette))
        .map(|&(icon, name, key, command)| (icon, name.to_owned(), keys(key), command));
    let tabs = tabs
        .iter()
        .enumerate()
        .map(|(i, t)| (icon::TAB, format!("Go to tab {}: {t}", i + 1), String::new(), Command::Tab(i)));
    let query = query.to_lowercase();
    listed
        .chain(tabs)
        .filter(|(_, name, ..)| {
            let name = name.to_lowercase();
            query.split_whitespace().all(|word| name.contains(word))
        })
        .collect()
}

pub fn shortcut(key: &Key, mods: ModifiersState) -> Option<Command> {
    let (ctrl, shift, alt) = (mods.control_key(), mods.shift_key(), mods.alt_key());
    let main = if MAC { mods.super_key() } else { ctrl && shift && !alt };
    let zoom = if MAC { mods.super_key() } else { ctrl && !alt };
    match key {
        Key::Named(NamedKey::Tab) if ctrl && shift => return Some(Command::PreviousTab),
        Key::Named(NamedKey::Tab) if ctrl => return Some(Command::NextTab),
        Key::Named(NamedKey::PageUp) if shift => return Some(Command::Scroll(Scroll::PageUp)),
        Key::Named(NamedKey::PageDown) if shift => return Some(Command::Scroll(Scroll::PageDown)),
        Key::Named(NamedKey::Home) if ctrl && shift => return Some(Command::Scroll(Scroll::Top)),
        Key::Named(NamedKey::End) if ctrl && shift => return Some(Command::Scroll(Scroll::Bottom)),
        Key::Named(NamedKey::Insert) if shift => return Some(Command::Paste),
        _ => {}
    }
    let name = match key {
        Key::Named(NamedKey::ArrowUp) => "Up".into(),
        Key::Named(NamedKey::ArrowDown) => "Down".into(),
        Key::Character(c) if c == "=" => "+".into(),
        Key::Character(c) => c.to_uppercase(),
        _ => return None,
    };
    let &(.., command) = LISTED.iter().find(|(_, _, key, _)| *key == name)?;
    let held = if matches!(command, Command::Zoom(_)) { zoom } else { main };
    held.then_some(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_leave_the_shell_its_keys() {
        let key = |c: &str| Key::Character(c.into());
        let ctrl_shift = ModifiersState::CONTROL | ModifiersState::SHIFT;
        if !MAC {
            assert!(matches!(shortcut(&key("T"), ctrl_shift), Some(Command::NewTab)));
            assert!(matches!(shortcut(&key("c"), ctrl_shift), Some(Command::Copy)));
            assert!(matches!(shortcut(&Key::Named(NamedKey::ArrowUp), ctrl_shift), Some(Command::PreviousBlock)));
            assert!(matches!(shortcut(&key("="), ModifiersState::CONTROL), Some(Command::Zoom(1.0))));
        }
        for c in ["c", "t", "w", "v", "n", "r", "k", "d", "e", "o", "j"] {
            assert!(shortcut(&key(c), ModifiersState::CONTROL).is_none(), "Ctrl+{c}");
            assert!(shortcut(&key(c), ModifiersState::empty()).is_none(), "{c}");
        }
        assert!(shortcut(&Key::Named(NamedKey::ArrowUp), ModifiersState::empty()).is_none());
        assert!(shortcut(&Key::Named(NamedKey::Tab), ModifiersState::SHIFT).is_none());
    }

    #[test]
    fn search_matches_all_words_in_any_order() {
        let names = |q: &str| search(q, &["ffs · pwsh".into()]).into_iter().map(|e| e.1).collect::<Vec<_>>();
        assert_eq!(names("output copy"), ["Copy output of command"]);
        assert_eq!(names("TAB 1"), ["Go to tab 1: ffs · pwsh"]);
        assert!(names("zzz").is_empty());
        assert_eq!(names("").len(), LISTED.len());
    }
}
