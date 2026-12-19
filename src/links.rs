use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Flags;
use regex::Regex;

#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Web(String),
    /// With the line to show.
    File(PathBuf, Option<usize>),
}

impl Target {
    pub fn name(&self) -> String {
        match self {
            Target::Web(url) => url.split_once("://").map_or(url.as_str(), |u| u.1).trim_end_matches('/').to_owned(),
            Target::File(path, _) => path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned(),
        }
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Target::Web(url) => f.write_str(url),
            Target::File(path, None) => write!(f, "{}", path.display()),
            Target::File(path, Some(line)) => write!(f, "{}:{line}", path.display()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub target: Target,
    /// The cells it covers, line by line.
    pub cells: Vec<(i32, Range<usize>)>,
}

/// A line of text, which may go over several lines of the grid. One char per cell.
pub struct Text {
    pub start: i32,
    pub chars: Vec<char>,
    columns: usize,
}

impl Text {
    pub fn around<T: EventListener>(term: &Term<T>, line: i32) -> Self {
        let (grid, columns) = (term.grid(), term.columns());
        let wraps = |line: i32| grid[Line(line)][Column(columns - 1)].flags.contains(Flags::WRAPLINE);
        let (mut start, mut end) = (line, line);
        // Some programs print one endless line.
        while start > term.topmost_line().0 && line - start < 500 && wraps(start - 1) {
            start -= 1;
        }
        while end < term.screen_lines() as i32 - 1 && end - line < 500 && wraps(end) {
            end += 1;
        }
        let spacers = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
        let cells = (start..=end).flat_map(|line| (0..columns).map(move |c| &grid[Line(line)][Column(c)]));
        let chars = cells.map(|cell| if cell.flags.intersects(spacers) { '\0' } else { cell.c }).collect();
        Self { start, chars, columns }
    }

    pub fn lines(&self) -> i32 {
        (self.chars.len() / self.columns) as i32
    }

    pub fn cells(&self, range: Range<usize>) -> Vec<(i32, Range<usize>)> {
        let mut cells = Vec::new();
        let mut at = range.start;
        while at < range.end {
            let row = at / self.columns;
            let end = range.end.min((row + 1) * self.columns);
            cells.push((self.start + row as i32, at - row * self.columns..end - row * self.columns));
            at = end;
        }
        cells
    }

    fn word(&self, range: &Range<usize>) -> String {
        self.chars[range.clone()].iter().filter(|&&c| c != '\0').collect()
    }
}

fn splits(c: char) -> bool {
    c.is_whitespace() || (c.is_control() && c != '\0') || "\"'`<>|*─│┃".contains(c)
}

/// The part of a line around `at` that could be an address or a file.
fn candidate(chars: &[char], at: usize) -> Option<Range<usize>> {
    if splits(*chars.get(at)?) {
        return None;
    }
    let mut start = (0..at).rev().find(|&i| splits(chars[i])).map_or(0, |i| i + 1);
    let mut end = (at..chars.len()).find(|&i| splits(chars[i])).unwrap_or(chars.len());
    if let Some(i) = (start..end.saturating_sub(2)).find(|&i| chars[i..i + 3] == [':', '/', '/']) {
        // Addresses may follow other text at once, like in [name](https://...).
        let scheme = (start..i).rev().take_while(|&i| chars[i].is_ascii_alphabetic()).last().unwrap_or(i);
        if at >= scheme { start = scheme } else { end = scheme }
    }
    while start < end && "([{".contains(chars[start]) {
        start += 1;
    }
    while start < end {
        let last = chars[end - 1];
        let open = match last {
            ')' => Some('('),
            ']' => Some('['),
            '}' => Some('{'),
            '.' | ',' | ';' | ':' | '!' | '?' | '\0' => None,
            _ => break,
        };
        let count = |c: char| chars[start..end].iter().filter(|&&other| other == c).count();
        if open.is_some_and(|open| count(open) >= count(last)) {
            break;
        }
        end -= 1;
    }
    (start..end).contains(&at).then_some(start..end)
}

pub fn resolve(word: &str, folder: Option<&Path>) -> Option<Target> {
    static PLACE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(.+?)(?::([0-9]+)(?::[0-9]+)?|\(([0-9]+)(?:,[0-9]+)?\))$").expect("a pattern"));
    if let Some((scheme, rest)) = word.split_once("://")
        && (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
    {
        let has_host = rest.starts_with(|c: char| c.is_alphanumeric() || c == '[');
        return has_host.then(|| Target::Web(word.to_owned()));
    }
    let word = match word.strip_prefix("file://") {
        Some(path) => {
            let path = crate::marks::percent_decode(path.strip_prefix("localhost").unwrap_or(path));
            if path.as_bytes().get(2) == Some(&b':') { path[1..].to_owned() } else { path }
        }
        None => word.to_owned(),
    };
    let file = |name: &str| {
        // Windows signs in to \\server\share just to look whether a file is there.
        if name.is_empty() || name.replace('/', "\\").starts_with("\\\\") {
            return None;
        }
        let path = match name.strip_prefix('~').filter(|rest| rest.starts_with(['/', '\\'])) {
            Some(rest) => dirs::home_dir()?.join(&rest[1..]),
            None if Path::new(name).is_absolute() => name.into(),
            None => folder?.join(name),
        };
        // One kind of slash, shells and links mix them.
        let path = if cfg!(windows) { PathBuf::from(path.to_string_lossy().replace('/', "\\")) } else { path };
        path.exists().then_some(path)
    };
    if let Some(path) = file(&word) {
        return Some(Target::File(path, None));
    }
    let place = PLACE.captures(&word)?;
    let line = place.get(2).or(place.get(3))?.as_str().parse().ok()?;
    Some(Target::File(file(&place[1])?, Some(line)))
}

pub fn at<T: EventListener>(term: &Term<T>, point: Point, folder: Option<&Path>) -> Option<Link> {
    let text = Text::around(term, point.line.0);
    let i = (point.line.0 - text.start) as usize * text.columns + point.column.0;
    let named = |i: usize| {
        let cell = &term.grid()[Line(text.start + (i / text.columns) as i32)][Column(i % text.columns)];
        cell.hyperlink().filter(|link| !link.uri().starts_with("ffs:"))
    };
    if let Some(link) = named(i) {
        let same = |&i: &usize| named(i).as_ref() == Some(&link);
        let start = (0..i).rev().take_while(same).last().unwrap_or(i);
        let end = (i..text.chars.len()).take_while(same).last().unwrap_or(i) + 1;
        return Some(Link { target: resolve(link.uri(), None)?, cells: text.cells(start..end) });
    }
    let range = candidate(&text.chars, i)?;
    Some(Link { target: resolve(&text.word(&range), folder)?, cells: text.cells(range) })
}

/// Every link in these lines, the last one first.
pub fn all<T: EventListener>(term: &Term<T>, lines: &[i32], folder: Option<&Path>) -> Vec<Target> {
    let mut found: Vec<Target> = Vec::new();
    for &line in lines {
        let text = Text::around(term, line);
        let first = (line - text.start) as usize * text.columns;
        let mut column = 0;
        while column < text.columns {
            let Some(range) = candidate(&text.chars, first + column) else {
                column += 1;
                continue;
            };
            let link = at(term, Point::new(Line(line), Column(column)), folder);
            column = range.end - first;
            if let Some(link) = link.filter(|link| !found.contains(&link.target)) {
                found.push(link.target);
            }
        }
    }
    found.reverse();
    found
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

    use super::*;
    use crate::session::GridSize;

    fn word(text: &str, under: &str) -> Option<String> {
        let chars: Vec<char> = text.chars().collect();
        let at = text[..text.find(under).unwrap()].chars().count();
        candidate(&chars, at).map(|range| chars[range].iter().collect())
    }

    #[test]
    fn addresses_end_where_people_mean_them_to() {
        for (text, under, want) in [
            ("see https://a.b/c, then", "a.b", "https://a.b/c"),
            (
                "(https://en.wikipedia.org/wiki/Rust_(language))",
                "wiki",
                "https://en.wikipedia.org/wiki/Rust_(language)",
            ),
            ("[docs](http://localhost:3000/x?a=1&b=[2])", "local", "http://localhost:3000/x?a=1&b=[2]"),
            ("error at src/app.rs:12:5:", "app", "src/app.rs:12:5"),
            ("\"C:\\a b\" 'notes.md'", "notes", "notes.md"),
        ] {
            assert_eq!(word(text, under).as_deref(), Some(want), "{text}");
        }
        assert_eq!(word("a  b", "  "), None);
    }

    #[test]
    fn only_files_that_exist_are_links() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let file = |name: &str, line| {
            let path = here.join(name);
            let path = if cfg!(windows) { path.to_string_lossy().replace('/', "\\").into() } else { path };
            Some(Target::File(path, line))
        };
        assert_eq!(resolve("README.md", Some(here)), file("README.md", None));
        assert_eq!(resolve("src/app.rs:12:5", Some(here)), file("src/app.rs", Some(12)));
        assert_eq!(resolve("src/app.rs(12,5)", Some(here)), file("src/app.rs", Some(12)));
        assert_eq!(resolve("README.md", None), None);
        for text in ["nope.md", r"\\server\share\x.md", "//server/x.md", "file://server/x.md", "javascript:alert(1)"] {
            assert_eq!(resolve(text, Some(here)), None, "{text}");
        }
        assert_eq!(resolve("https://", None), None);
        assert_eq!(resolve("HTTPS://a.b", None), Some(Target::Web("HTTPS://a.b".into())));
    }

    #[test]
    fn links_are_found_across_lines() {
        let size = GridSize { cols: 20, lines: 5 };
        let mut term = Term::new(Config::default(), &size, VoidListener);
        let text = "go https://example.com/long/way ok\r\n\x1b]8;;https://b.c/\x1b\\here\x1b]8;;\x1b\\ there";
        Processor::<StdSyncHandler>::new().advance(&mut term, text.as_bytes());
        let link = at(&term, Point::new(Line(1), Column(3)), None).unwrap();
        assert_eq!(link.target, Target::Web("https://example.com/long/way".into()));
        assert_eq!(link.cells, [(0, 3..20), (1, 0..11)]);
        let named = at(&term, Point::new(Line(2), Column(2)), None).unwrap();
        assert_eq!((named.target, named.cells), (Target::Web("https://b.c/".into()), vec![(2, 0..4)]));
        assert_eq!(at(&term, Point::new(Line(2), Column(6)), None), None);
        let all = all(&term, &[0, 1, 2, 3, 4], None);
        assert_eq!(all, [Target::Web("https://b.c/".into()), Target::Web("https://example.com/long/way".into())]);
    }
}
