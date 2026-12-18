use std::path::{Path, PathBuf};

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, NamedColor};
use serde::{Deserialize, Serialize};

use crate::blocks::{self, Blocks};
use crate::history::History;

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Suggestions {
    Ghost,
    Keycap,
    Off,
}

const ROWS: i32 = 20;
const MOST_COMMANDS: usize = 12;
const MOST_FILES: usize = 40;

#[derive(Debug, Clone, PartialEq)]
pub struct Typed {
    pub text: String,
    pub room: usize,
    pub suggested: bool,
}

pub fn typed<T: EventListener>(term: &Term<T>, blocks: &Blocks) -> Option<Typed> {
    let (grid, columns) = (term.grid(), term.columns());
    if !blocks.at_prompt() || term.mode().contains(TermMode::ALT_SCREEN) || grid.display_offset() > 0 {
        return None;
    }
    let cursor = grid.cursor.point;
    let top = (cursor.line.0 - ROWS).max(term.topmost_line().0);
    let mut line = cursor.line.0;
    let start = loop {
        let end = if line == cursor.line.0 { cursor.column.0 } else { columns };
        if let Some(last) = (0..end).rev().find(|&c| blocks::is_prompt(&grid[Line(line)][Column(c)])) {
            break (line, last + 1);
        }
        if line <= top || !grid[Line(line - 1)][Column(columns - 1)].flags.contains(Flags::WRAPLINE) {
            return None;
        }
        line -= 1;
    };
    let mut text = String::new();
    for line in start.0..=cursor.line.0 {
        let from = if line == start.0 { start.1 } else { 0 };
        let to = if line == cursor.line.0 { cursor.column.0 } else { columns };
        for c in from..to {
            let cell = &grid[Line(line)][Column(c)];
            if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                text.push(cell.c);
                text.extend(cell.zerowidth().unwrap_or_default());
            }
        }
    }
    let row = &grid[cursor.line];
    let next = (cursor.column.0..columns).find(|&c| row[Column(c)].c != ' ');
    let room = match next.map(|c| c - cursor.column.0) {
        None => columns - cursor.column.0,
        Some(gap) if gap >= 6 => gap - 2,
        Some(_) => 0,
    };
    let behind = &row[cursor.column];
    let grey =
        behind.flags.intersects(Flags::DIM | Flags::ITALIC) || behind.fg == Color::Named(NamedColor::BrightBlack);
    Some(Typed { text: text.trim_start().to_owned(), room, suggested: behind.c != ' ' && grey })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Command,
    Folder,
    File,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub kind: Kind,
    pub text: String,
    pub delete: usize,
    pub insert: String,
}

impl Item {
    fn new(kind: Kind, text: String, typed: &str, whole: &str) -> Self {
        match whole.strip_prefix(typed) {
            Some(rest) => Self { kind, text, delete: 0, insert: rest.to_owned() },
            None => Self { kind, text, delete: typed.chars().count(), insert: whole.to_owned() },
        }
    }

    pub fn keys(&self) -> Vec<u8> {
        let mut keys = vec![0x7f; self.delete];
        keys.extend_from_slice(self.insert.as_bytes());
        keys
    }
}

pub fn items(typed: &str, folder: Option<&Path>, history: &History, slash: char) -> Vec<Item> {
    let commands = history.search(typed, folder, MOST_COMMANDS);
    let mut items: Vec<Item> = commands.into_iter().map(|c| Item::new(Kind::Command, c.to_owned(), typed, c)).collect();
    let word = last_word(typed);
    if word.len() < typed.len() || word.contains(['/', '\\']) || word.starts_with(['.', '~']) {
        let files = files(word, folder, slash);
        let at = items.iter().take(4).take_while(|i| i.delete == 0).count();
        items.splice(at..at, files);
    }
    items
}

fn last_word(typed: &str) -> &str {
    let (mut start, mut quote) = (0, None);
    for (i, c) in typed.char_indices() {
        match (quote, c) {
            (Some(q), _) if q == c => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            (None, _) if c.is_whitespace() => start = i + c.len_utf8(),
            _ => {}
        }
    }
    &typed[start..]
}

// TODO: move to a thread, network drives block the UI.
fn files(word: &str, folder: Option<&Path>, slash: char) -> Vec<Item> {
    let path = word.replace(['"', '\''], "");
    let is_slash = |c| c == '/' || (cfg!(windows) && c == '\\');
    let (dir, start) = path.split_at(path.rfind(is_slash).map_or(0, |i| i + 1));
    let place = match dir.strip_prefix('~') {
        Some(rest) => dirs::home_dir().map(|home| home.join(rest.trim_start_matches(is_slash))),
        None if dir.is_empty() => folder.map(Path::to_owned),
        None => Some(folder.unwrap_or(Path::new("")).join(dir)),
    };
    // Skip UNC paths: they block and leak credentials to the server.
    let Some(place) = place.filter(|p: &PathBuf| !p.to_string_lossy().starts_with(['/', '\\']) || !cfg!(windows))
    else {
        return Vec::new();
    };
    let lower = start.to_lowercase();
    let mut found: Vec<(bool, String)> = std::fs::read_dir(&place)
        .into_iter()
        .flatten()
        .take(5000)
        .flatten()
        .filter_map(|entry| Some((!entry.path().is_dir(), entry.file_name().into_string().ok()?)))
        .filter(|(_, name)| {
            name.to_lowercase().starts_with(&lower) && (start.starts_with('.') || !name.starts_with('.'))
        })
        // A newline in a file name would run the command.
        .filter(|(_, name)| !name.contains(char::is_control))
        .collect();
    found.sort_by_cached_key(|(file, name)| (*file, name.to_lowercase()));
    found
        .into_iter()
        .take(MOST_FILES)
        .filter_map(|(file, name)| {
            let end = if file { String::new() } else { slash.to_string() };
            let text = format!("{dir}{name}{end}");
            let whole = quote(&text, &place, &name, &end)?;
            (whole != word).then(|| Item::new(if file { Kind::File } else { Kind::Folder }, text, word, &whole))
        })
        .collect()
}

fn quote(text: &str, place: &Path, name: &str, end: &str) -> Option<String> {
    let plain = |c: char| c.is_alphanumeric() || "_-./\\:~+@%=".contains(c);
    if text.chars().all(plain) {
        return Some(text.to_owned());
    }
    // ~ is not expanded inside quotes.
    let text = if text.starts_with('~') { format!("{}{end}", place.join(name).display()) } else { text.to_owned() };
    (!text.contains('\'')).then(|| format!("'{text}'"))
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::vte::ansi::Processor;

    use super::*;
    use crate::marks::{Piece, Scanner};
    use crate::session::GridSize;

    fn at_prompt(output: &str) -> Option<Typed> {
        let mut term = Term::new(Config::default(), &GridSize { cols: 30, lines: 6 }, VoidListener);
        let (mut blocks, mut parser) =
            (Blocks::default(), Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new());
        Scanner::default().feed(output.as_bytes(), |piece| match piece {
            Piece::Text(text) => parser.advance(&mut term, text),
            Piece::Mark(mark) => drop(blocks.apply(&mark, &mut term).is_some()),
        });
        typed(&term, &blocks)
    }

    #[test]
    fn typed_text() {
        let prompt = "\x1b]133;A\x07~ > \x1b]133;B\x07";
        let text = |rest: &str| at_prompt(&format!("{prompt}{rest}")).map(|t| (t.text, t.room, t.suggested));
        assert_eq!(text("git "), Some(("git ".into(), 22, false)));
        assert_eq!(text("gi\x1b[2mt log\x1b[0m\x1b[5D"), Some(("gi".into(), 0, true)));
        assert_eq!(text("git log\x1b[4D"), Some(("git".into(), 0, false)));
        assert_eq!(text("a\x1b[s\x1b[25G12:00\x1b[u"), Some(("a".into(), 17, false)));
        assert_eq!(text(&"x".repeat(30)), Some(("x".repeat(30), 26, false)));
        assert_eq!(text("a\r\n>> b"), None);
        assert_eq!(at_prompt(&format!("{prompt}ls\r\n\x1b]133;C\x07")), None);
    }

    #[test]
    fn words() {
        assert_eq!(last_word("cd my"), "my");
        assert_eq!(last_word("cd 'my fi"), "'my fi");
        assert_eq!(last_word("cd 'my files/'a"), "'my files/'a");
        assert_eq!(last_word("ls "), "");
    }

    #[test]
    fn paths() {
        let root = std::env::temp_dir().join(format!("ffs-files-{}", std::process::id()));
        std::fs::create_dir_all(root.join("My Docs/deep")).unwrap();
        for file in ["main.rs", "Makefile", ".hidden", "my.txt"] {
            std::fs::write(root.join(file), "").unwrap();
        }
        let history = History::default();
        let find = |typed: &str| -> Vec<(String, usize, String)> {
            items(typed, Some(&root), &history, '/').into_iter().map(|i| (i.text, i.delete, i.insert)).collect()
        };
        assert_eq!(find("cat ma"), [("main.rs".into(), 0, "in.rs".into()), ("Makefile".into(), 2, "Makefile".into())]);
        assert_eq!(find("cd my")[0], ("My Docs/".into(), 2, "'My Docs/'".into()));
        assert_eq!(find("cd 'My Docs/'d"), [("My Docs/deep/".into(), 11, "'My Docs/deep/'".into())]);
        assert!(find("cat ").iter().all(|f| f.0 != ".hidden"));
        assert_eq!(find("cat .h").len(), 1);
        assert!(find("ma").is_empty(), "the first word is a command");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn commands_come_with_the_keys_that_type_them() {
        let mut history = History::default();
        history.add(Some(Path::new("/")), "git push origin");
        let items = |typed| items(typed, Some(Path::new("/")), &history, '/');
        assert_eq!(items("git p")[0].keys(), b"ush origin");
        assert_eq!(items("origin")[0].keys(), [b"\x7f".repeat(6).as_slice(), b"git push origin"].concat());
    }
}
