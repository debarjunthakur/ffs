use std::ops::Range;
use std::time::{Duration, Instant};

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::Term;
use regex::RegexBuilder;

use crate::links::Text;

const MOST: usize = 50_000;

/// The cells of one match, line by line. Lines count from the top of the scrollback.
type Hit = Vec<(i32, Range<usize>)>;

#[derive(Default)]
pub struct Search {
    pub query: String,
    pub regex: bool,
    pub case: bool,
    pub hits: Vec<Hit>,
    pub current: usize,
    pub wrong: bool,
    /// The text has changed since.
    pub stale: bool,
    ran: Option<(Instant, Duration)>,
}

impl Search {
    pub fn new(query: String) -> Self {
        Self { query, ..Self::default() }
    }

    /// Searches again if something has changed. Returns how long to wait if that would be too often.
    pub fn update<T: EventListener>(&mut self, term: &Term<T>) -> Option<Duration> {
        if !self.stale {
            return None;
        }
        if let Some((at, cost)) = self.ran
            && at.elapsed() < cost * 10
        {
            return Some(cost * 10 - at.elapsed());
        }
        let started = Instant::now();
        let before = self.hits.get(self.current).cloned();
        self.run(term);
        let same = before.and_then(|hit| self.hits.iter().position(|h| *h == hit));
        self.current = same.unwrap_or(self.hits.len().saturating_sub(1));
        (self.stale, self.ran) = (false, Some((started, started.elapsed())));
        None
    }

    /// After the query or an option has changed.
    pub fn restart(&mut self) {
        (self.stale, self.ran) = (true, None);
        self.hits.clear();
    }

    fn run<T: EventListener>(&mut self, term: &Term<T>) {
        self.hits.clear();
        self.wrong = false;
        if self.query.is_empty() {
            return;
        }
        let pattern = if self.regex { self.query.clone() } else { regex::escape(&self.query) };
        let Ok(pattern) = RegexBuilder::new(&pattern).case_insensitive(!self.case).build() else {
            self.wrong = true;
            return;
        };
        let history = term.history_size() as i32;
        let mut line = term.topmost_line().0;
        // The cell of every byte.
        let (mut text, mut cells) = (String::new(), Vec::new());
        while line < term.screen_lines() as i32 && self.hits.len() < MOST {
            let row = Text::around(term, line);
            text.clear();
            cells.clear();
            for (i, &c) in row.chars.iter().enumerate().filter(|(_, c)| **c != '\0') {
                text.push(c);
                cells.resize(text.len(), i);
            }
            text.truncate(text.trim_end().len());
            for found in pattern.find_iter(&text).filter(|m| !m.is_empty()) {
                let cells = row.cells(cells[found.start()]..cells[found.end() - 1] + 1);
                // Very long lines come in parts that overlap.
                if cells[0].0 >= line {
                    self.hits.push(cells.into_iter().map(|(line, range)| (line + history, range)).collect());
                }
            }
            line = row.start + row.lines();
        }
    }

    pub fn step(&mut self, down: bool) {
        let n = self.hits.len().max(1);
        self.current = (self.current + if down { 1 } else { n - 1 }) % n;
    }

    pub fn status(&self) -> String {
        match self.hits.len() {
            _ if self.wrong => "not a pattern".into(),
            _ if self.query.is_empty() => String::new(),
            0 => "nothing".into(),
            n => format!("{} of {n}{}", self.current + 1, if n >= MOST { "+" } else { "" }),
        }
    }

    /// The text of every line with a match.
    pub fn lines<T: EventListener>(&self, term: &Term<T>) -> Vec<String> {
        let history = term.history_size() as i32;
        let (mut lines, mut done) = (Vec::new(), term.topmost_line().0);
        for hit in &self.hits {
            let line = hit[0].0 - history;
            if line >= done && line < term.screen_lines() as i32 {
                let text = Text::around(term, line);
                done = text.start + text.lines();
                lines.push(text.chars.iter().filter(|c| **c != '\0').collect::<String>().trim_end().to_owned());
            }
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

    use super::*;
    use crate::session::GridSize;

    fn find(term: &Term<VoidListener>, query: &str, regex: bool, case: bool) -> Search {
        let mut search = Search { query: query.into(), regex, case, stale: true, ..Search::default() };
        assert_eq!(search.update(term), None);
        search
    }

    #[test]
    fn matches_in_the_scrollback_and_across_lines() {
        let mut term = Term::new(Config::default(), &GridSize { cols: 10, lines: 3 }, VoidListener);
        let text = "Error one\r\nüerror 中 two words\r\nfine\r\nlast ERROR";
        Processor::<StdSyncHandler>::new().advance(&mut term, text.as_bytes());
        let all = find(&term, "error", false, false);
        assert_eq!(all.hits, [vec![(0, 0..5)], vec![(1, 1..6)], vec![(4, 5..10)]]);
        assert_eq!((all.current, all.status().as_str()), (2, "3 of 3"));
        assert_eq!(all.lines(&term), ["Error one", "üerror 中 two words", "last ERROR"]);
        assert_eq!(find(&term, "ERROR", false, true).hits.len(), 1);
        assert_eq!(find(&term, "中 two w", false, false).hits, [vec![(1, 7..10), (2, 0..5)]]);
        assert_eq!(find(&term, "^e.*e$", true, false).hits, [vec![(0, 0..9)]]);
        assert!(find(&term, "(", true, false).wrong);
        assert!(find(&term, "(", false, false).hits.is_empty());
        assert!(find(&term, "x*", true, false).hits.is_empty());
    }

    #[test]
    fn a_full_scrollback_is_searched_quickly() {
        let config = Config { scrolling_history: 10_000, ..Config::default() };
        let mut term = Term::new(config, &GridSize { cols: 120, lines: 40 }, VoidListener);
        let text = "a line of output that a build could have printed, with a path /usr/lib/x\r\n".repeat(10_000);
        Processor::<StdSyncHandler>::new().advance(&mut term, text.as_bytes());
        let started = Instant::now();
        assert!(find(&term, "path", false, false).hits.len() > 9_900);
        println!("searched in {:?}", started.elapsed());
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}
