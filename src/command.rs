use std::collections::BTreeMap;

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
    SplitDown,
    OtherPane,
    Zoomed,
    Find,
    Links,
    /// One of the links that the palette lists.
    Link(usize),
    MovePreview,
    Palette,
    Settings,
    Suggest,
    Record,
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

pub type Keys = BTreeMap<String, String>;

struct Listed {
    icon: char,
    name: &'static str,
    id: &'static str,
    key: &'static str,
    command: Command,
}

const fn listed(icon: char, name: &'static str, id: &'static str, key: &'static str, command: Command) -> Listed {
    Listed { icon, name, id, key, command }
}

const LISTED: [Listed; 24] = [
    listed(icon::ADD, "New tab", "new-tab", "T", Command::NewTab),
    listed(icon::WINDOW, "New window", "new-window", "N", Command::NewWindow),
    listed(icon::SPLIT, "Split pane to the right", "split", "D", Command::Split),
    listed(icon::SPLIT, "Split pane down", "split-down", "S", Command::SplitDown),
    listed(icon::SPLIT, "Go to the next pane", "other-pane", "J", Command::OtherPane),
    listed(icon::MAXIMIZE, "Show only this pane, or all", "zoom-pane", "Z", Command::Zoomed),
    listed(icon::SEARCH, "Search in the output", "find", "F", Command::Find),
    listed(icon::WINDOW, "Look at a link or file on the screen", "links", "L", Command::Links),
    listed(icon::TAB, "Move the preview to a tab, or back", "move-preview", "P", Command::MovePreview),
    listed(icon::CLOSE, "Close pane, preview or tab", "close", "W", Command::Close),
    listed(icon::SETTINGS, "Settings", "settings", ",", Command::Settings),
    listed(icon::SEARCH, "Suggest commands and files", "suggest", "Space", Command::Suggest),
    listed(icon::WINDOW, "Start or stop recording", "record", "M", Command::Record),
    listed(icon::UP, "Previous command", "previous-command", "Up", Command::PreviousBlock),
    listed(icon::DOWN, "Next command", "next-command", "Down", Command::NextBlock),
    listed(icon::COPY, "Copy output of command", "copy-output", "O", Command::CopyOutput),
    listed(icon::REPLAY, "Type command again", "type-again", "R", Command::Rerun),
    listed(icon::COLLAPSE, "Hide or show output of command", "hide-output", "E", Command::Collapse),
    listed(icon::COPY, "Copy", "copy", "C", Command::Copy),
    listed(icon::PASTE, "Paste", "paste", "V", Command::Paste),
    listed(icon::ZOOM_IN, "Larger text", "larger", "+", Command::Zoom(1.0)),
    listed(icon::ZOOM_OUT, "Smaller text", "smaller", "-", Command::Zoom(-1.0)),
    listed(icon::SEARCH, "Normal text size", "normal-size", "0", Command::Zoom(0.0)),
    listed(icon::SEARCH, "Command palette", "palette", "K", Command::Palette),
];

const MAC: bool = cfg!(target_os = "macos");

pub fn count() -> usize {
    LISTED.len()
}

pub fn name(i: usize) -> &'static str {
    LISTED[i].name
}

pub fn id(i: usize) -> &'static str {
    LISTED[i].id
}

pub fn ids() -> Vec<&'static str> {
    LISTED.iter().map(|l| l.id).collect()
}

pub fn exists(id: &str) -> bool {
    LISTED.iter().any(|l| l.id == id)
}

pub fn chord(i: usize, keys: &Keys) -> String {
    let Listed { id, key, .. } = LISTED[i];
    if let Some(chord) = keys.get(id).and_then(|c| normalize(c)) {
        return chord;
    }
    let letter = key.chars().all(char::is_alphabetic);
    match (MAC, letter) {
        // Cmd+Space is Spotlight.
        _ if key == "Space" => "Ctrl+Space".into(),
        (true, _) => format!("Cmd+{key}"),
        (false, true) => format!("Ctrl+Shift+{key}"),
        (false, false) => format!("Ctrl+{key}"),
    }
}

pub fn chord_of(id: &str, keys: &Keys) -> String {
    LISTED.iter().position(|l| l.id == id).map_or(String::new(), |i| chord(i, keys))
}

pub fn holder(chord: &str, keys: &Keys) -> Option<usize> {
    (0..LISTED.len()).find(|&i| self::chord(i, keys) == chord)
}

const NAMED: [&str; 24] = [
    "Up", "Down", "Left", "Right", "Home", "End", "PageUp", "PageDown", "Insert", "Delete", "Enter", "Space", "F1",
    "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
];

pub fn normalize(text: &str) -> Option<String> {
    let text = text.trim();
    let (mods, key) = match text.strip_suffix('+') {
        Some(mods) => (mods, "+"),
        None => text.rsplit_once('+').unwrap_or(("", text)),
    };
    let (mut ctrl, mut shift, mut alt, mut cmd) = (false, false, false, false);
    for name in mods.split('+').map(str::trim).filter(|m| !m.is_empty()) {
        match name.to_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "shift" => shift = true,
            "alt" | "option" => alt = true,
            "cmd" | "command" | "super" | "win" => cmd = true,
            _ => return None,
        }
    }
    let key = key.trim();
    let key = match NAMED.iter().find(|n| n.eq_ignore_ascii_case(key)) {
        Some(name) => name.to_string(),
        None if key.chars().count() == 1 => key.to_uppercase(),
        None => return None,
    };
    write(ctrl, shift, alt, cmd, &key)
}

fn write(ctrl: bool, shift: bool, alt: bool, cmd: bool, key: &str) -> Option<String> {
    let function = key.len() > 1 && key.starts_with('F');
    if !(ctrl || alt || cmd || function) {
        return None;
    }
    let shift = shift && (key.chars().count() > 1 || key.chars().all(char::is_alphabetic));
    let mods = [(ctrl, "Ctrl+"), (shift, "Shift+"), (alt, "Alt+"), (cmd, "Cmd+")];
    Some(mods.iter().filter(|m| m.0).map(|m| m.1).collect::<String>() + key)
}

pub fn pressed(key: &Key, mods: ModifiersState) -> Option<String> {
    let name = match key {
        Key::Named(named) => {
            let name = format!("{named:?}");
            let name = name.strip_prefix("Arrow").unwrap_or(&name).to_owned();
            NAMED.contains(&name.as_str()).then_some(name)?
        }
        Key::Character(c) if c == "=" => "+".into(),
        Key::Character(c) => c.to_uppercase(),
        _ => return None,
    };
    write(mods.control_key(), mods.shift_key(), mods.alt_key(), mods.super_key(), &name)
}

pub fn search(query: &str, tabs: &[String], keys: &Keys) -> Vec<(char, String, String, Command)> {
    let listed = (0..LISTED.len())
        .filter(|&i| !matches!(LISTED[i].command, Command::Palette))
        .map(|i| (LISTED[i].icon, LISTED[i].name.to_owned(), chord(i, keys), LISTED[i].command));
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

pub fn shortcut(key: &Key, mods: ModifiersState, keys: &Keys) -> Option<Command> {
    let (ctrl, shift) = (mods.control_key(), mods.shift_key());
    if let Some(i) = pressed(key, mods).and_then(|chord| holder(&chord, keys)) {
        return Some(LISTED[i].command);
    }
    Some(match key {
        Key::Named(NamedKey::Tab) if ctrl && shift => Command::PreviousTab,
        Key::Named(NamedKey::Tab) if ctrl => Command::NextTab,
        Key::Named(NamedKey::PageUp) if shift => Command::Scroll(Scroll::PageUp),
        Key::Named(NamedKey::PageDown) if shift => Command::Scroll(Scroll::PageDown),
        Key::Named(NamedKey::Home) if ctrl && shift => Command::Scroll(Scroll::Top),
        Key::Named(NamedKey::End) if ctrl && shift => Command::Scroll(Scroll::Bottom),
        Key::Named(NamedKey::Insert) if shift => Command::Paste,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_leave_the_shell_its_keys() {
        let key = |c: &str| Key::Character(c.into());
        let ctrl_shift = ModifiersState::CONTROL | ModifiersState::SHIFT;
        if !MAC {
            assert!(matches!(shortcut(&key("T"), ctrl_shift, &Keys::new()), Some(Command::NewTab)));
            assert!(matches!(shortcut(&key("c"), ctrl_shift, &Keys::new()), Some(Command::Copy)));
            assert!(matches!(
                shortcut(&Key::Named(NamedKey::ArrowUp), ctrl_shift, &Keys::new()),
                Some(Command::PreviousBlock)
            ));
            assert!(matches!(shortcut(&key("="), ModifiersState::CONTROL, &Keys::new()), Some(Command::Zoom(1.0))));
        }
        for c in ["c", "t", "w", "v", "n", "r", "k", "d", "e", "o", "j", "s", "z", "f", "l", "p"] {
            assert!(shortcut(&key(c), ModifiersState::CONTROL, &Keys::new()).is_none(), "Ctrl+{c}");
            assert!(shortcut(&key(c), ModifiersState::empty(), &Keys::new()).is_none(), "{c}");
        }
        assert!(shortcut(&Key::Named(NamedKey::ArrowUp), ModifiersState::empty(), &Keys::new()).is_none());
        assert!(shortcut(&Key::Named(NamedKey::Tab), ModifiersState::SHIFT, &Keys::new()).is_none());
    }

    #[test]
    fn search_matches_all_words_in_any_order() {
        let names =
            |q: &str| search(q, &["ffs · pwsh".into()], &Keys::new()).into_iter().map(|e| e.1).collect::<Vec<_>>();
        assert_eq!(names("output copy"), ["Copy output of command"]);
        assert_eq!(names("TAB 1"), ["Go to tab 1: ffs · pwsh"]);
        assert!(names("zzz").is_empty());
        assert_eq!(names("").len(), LISTED.len());
    }

    #[test]
    fn shortcuts_can_be_changed() {
        let keys = Keys::from([("new-tab".to_owned(), "shift+ctrl+n".to_owned()), ("split".into(), "alt+f5".into())]);
        let ctrl_shift = ModifiersState::CONTROL | ModifiersState::SHIFT;
        let n = Key::Character("N".into());
        assert!(matches!(shortcut(&n, ctrl_shift, &keys), Some(Command::NewTab)));
        assert!(matches!(shortcut(&Key::Named(NamedKey::F5), ModifiersState::ALT, &keys), Some(Command::Split)));
        for (text, want) in [
            ("ctrl++", Some("Ctrl++")),
            ("Ctrl+Shift+,", Some("Ctrl+,")),
            ("t", None),
            ("shift+t", None),
            ("ctrl+tt", None),
            ("f5", Some("F5")),
        ] {
            assert_eq!(normalize(text).as_deref(), want, "{text}");
        }
    }
}
