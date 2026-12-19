// Block ids live in the cells as hyperlinks: ffs:p:ID for prompts, ffs:i:ID for input.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Dimensions, Grid, Scroll};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell, Flags, Hyperlink};
use alacritty_terminal::term::{Term, TermMode};

use crate::marks::Mark;

const KEPT: usize = 10_000;

#[derive(Default)]
pub struct Block {
    pub command: String,
    started: Option<Instant>,
    pub took: Option<Duration>,
    pub exit: Option<i32>,
    pub collapsed: bool,
}

impl Block {
    pub fn running(&self) -> bool {
        self.started.is_some() && self.took.is_none()
    }

    pub fn failed(&self) -> bool {
        self.exit.is_some_and(|code| code != 0)
    }
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Phase {
    #[default]
    Between,
    Prompt,
    Input,
    Running,
}

#[derive(Default)]
pub struct Blocks {
    list: BTreeMap<u32, Block>,
    current: u32,
    phase: Phase,
    pub selected: Option<u32>,
    kept: Vec<Text>,
    kept_until: Option<Instant>,
}

struct Text {
    start: i32,
    rows: i32,
    cells: Vec<char>,
    links: Vec<(usize, char, u32)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    pub line: Line,
    pub block: Option<u32>,
    pub head: bool,
    pub hidden: usize,
    /// Columns that are not drawn, and how far the others move.
    pub skip: usize,
    pub shift: i32,
    /// Pixels below the top of the pane's text.
    pub y: f32,
}

impl Row {
    fn new(line: i32, block: Option<u32>) -> Self {
        Self { line: Line(line), block, head: false, hidden: 0, skip: 0, shift: 0, y: 0.0 }
    }
}

/// The tallest the input box gets, in lines.
const INPUT: usize = 12;

impl Blocks {
    pub fn get(&self, id: u32) -> Option<&Block> {
        self.list.get(&id)
    }

    pub fn running(&self) -> bool {
        self.phase == Phase::Running
    }

    pub fn at_prompt(&self) -> bool {
        self.phase == Phase::Input
    }

    pub fn apply<T: EventListener>(&mut self, mark: &Mark, term: &mut Term<T>) -> Option<&Block> {
        match mark {
            Mark::Prompt => {
                // Prompts are redrawn after a resize or Ctrl+L.
                if !matches!(self.phase, Phase::Prompt | Phase::Input) {
                    self.current += 1;
                    self.list.insert(self.current, Block::default());
                    if self.list.len() > KEPT {
                        self.list.pop_first();
                    }
                }
                self.phase = Phase::Prompt;
                link_new_text(term, Some(format!("ffs:p:{}", self.current)));
            }
            Mark::Input if self.phase == Phase::Prompt => {
                self.phase = Phase::Input;
                link_new_text(term, None);
            }
            Mark::Run(command) if matches!(self.phase, Phase::Prompt | Phase::Input) => {
                self.phase = Phase::Running;
                link_new_text(term, None);
                let typed = link_typed(term, self.current);
                if let Some(block) = self.list.get_mut(&self.current) {
                    block.command = command.clone().unwrap_or(typed);
                    block.started = Some(Instant::now());
                }
            }
            Mark::Done(exit) => {
                link_new_text(term, None);
                if std::mem::take(&mut self.phase) == Phase::Running {
                    let block = self.list.get_mut(&self.current)?;
                    block.took = block.started.map(|at| at.elapsed());
                    block.exit = *exit;
                    return Some(block);
                }
            }
            _ => {}
        }
        None
    }

    // ConPTY repaints after a resize and drops the hyperlinks.
    pub fn keep<T: EventListener>(&mut self, term: &mut Term<T>) {
        self.restore(term);
        let mut now = texts(term);
        now.retain(|text| !text.links.is_empty() && !text.cells.is_empty());
        let missing = |old: &Text| !now.iter().any(|text| text.links[0].2 == old.links[0].2);
        let old: Vec<Text> = self.kept.drain(..).filter(missing).collect();
        now.extend(old);
        now.sort_by_key(|text| text.links[0].2);
        self.kept = now;
        self.kept_until = Some(Instant::now() + Duration::from_secs(1));
    }

    pub fn restoring(&self) -> bool {
        !self.kept.is_empty()
    }

    pub fn restore<T: EventListener>(&mut self, term: &mut Term<T>) {
        if self.kept_until.is_none_or(|until| until < Instant::now()) {
            self.kept.clear();
            return;
        }
        let mut lines = texts(term);
        let (columns, cursor) = (term.columns(), term.grid().cursor.point.line.0);
        // Bottom up: the same command may appear twice.
        for old in self.kept.iter().rev() {
            let linked = &old.cells[..old.links.last().map_or(0, |l| l.0 + 1).min(old.cells.len())];
            let same = |line: &Text| {
                let rows = line.start..line.start + line.rows;
                line.cells == old.cells || (rows.contains(&cursor) && line.cells.starts_with(linked))
            };
            let Some(at) = lines.iter().rposition(same) else { continue };
            if lines[at].links.is_empty() {
                for &(i, kind, id) in &old.links {
                    let (line, column) = (lines[at].start + (i / columns) as i32, i % columns);
                    let link = Hyperlink::new(Some("ffs"), format!("ffs:{kind}:{id}"));
                    term.grid_mut()[Line(line)][Column(column)].set_hyperlink(Some(link));
                }
            }
            lines.truncate(at);
        }
    }

    pub fn toggle_collapsed(&mut self, id: u32) {
        if let Some(block) = self.list.get_mut(&id).filter(|b| b.took.is_some()) {
            block.collapsed = !block.collapsed;
        }
    }

    pub fn rows<T: EventListener>(&self, term: &Term<T>) -> Vec<Row> {
        let (grid, screen) = (term.grid(), term.screen_lines());
        let bottom = screen as i32 - 1 - grid.display_offset() as i32;
        let row = Row::new;
        if self.list.is_empty() || term.mode().contains(TermMode::ALT_SCREEN) {
            return (bottom + 1 - screen as i32..=bottom).map(|line| row(line, None)).collect();
        }

        // Bottom up: a block is identified by the prompt above its output.
        let mut rows = Vec::with_capacity(screen);
        let mut output = Vec::new();
        let mut hidden = 0;
        for line in (grid.topmost_line().0..=bottom).rev() {
            if rows.len() >= screen {
                break;
            }
            let Some((kind, id)) = link(grid, Line(line)) else {
                output.push(line);
                continue;
            };
            if !output.is_empty() {
                if self.get(id).is_some_and(|b| b.collapsed) {
                    hidden = output.len();
                } else {
                    rows.extend(output.iter().map(|&line| row(line, Some(id))));
                }
                output.clear();
            }
            let head = is_head(grid, line, kind, id);
            rows.push(Row { head, hidden: if head { std::mem::take(&mut hidden) } else { 0 }, ..row(line, Some(id)) });
        }
        let blank = |line: i32| grid[Line(line)].into_iter().all(|cell| cell.c == ' ');
        while output.last().is_some_and(|&line| line <= bottom - screen as i32 && blank(line)) {
            output.pop();
        }
        rows.extend(output.iter().map(|&line| row(line, None)));
        rows.truncate(screen);
        rows.reverse();
        rows
    }

    /// For the layout with an input box: commands and their output without prompts, then what is being typed.
    /// Also returns where the second part starts.
    pub fn boxed_rows<T: EventListener>(&self, term: &Term<T>) -> (Vec<Row>, usize) {
        let (grid, screen, columns) = (term.grid(), term.screen_lines() as i32, term.columns());
        let (top, cursor) = (grid.topmost_line().0, grid.cursor.point.line.0);
        let blank = |line: i32| grid[Line(line)].into_iter().all(|cell| cell.c == ' ');
        let prompt_end = |line: i32| {
            let row = &grid[Line(line)];
            let last = (0..columns).rev().find(|&c| is_prompt(&row[Column(c)]))?;
            // ConPTY moves the cursor instead of printing the space at the end of a prompt.
            let gap = last + 2 < columns && row[Column(last)].c != ' ' && row[Column(last + 1)].c == ' ';
            let typed = line != cursor || grid.cursor.point.column.0 > last + 1;
            Some(last + 1 + (gap && typed) as usize)
        };
        let mut end = (0..screen).rev().find(|&line| !blank(line)).unwrap_or(-1);
        if self.running() {
            end = end.max(cursor);
        }

        let mut input = Vec::new();
        if matches!(self.phase, Phase::Prompt | Phase::Input) {
            let ours = |line: i32| link(grid, Line(line)) == Some(('p', self.current));
            let last = (top..=cursor).rev().take(screen as usize).find(|&line| ours(line));
            let start = last.unwrap_or(cursor);
            let used = end.max(cursor);
            end = (top..start).rev().find(|&line| !ours(line)).unwrap_or(top - 1);
            let most = INPUT.min(screen as usize / 2).max(1) as i32;
            let first = if cursor < start + most { start } else { cursor + 1 - most };
            input.extend((first..=used.min(first + most - 1)).map(|line| {
                let skip = if line == start { prompt_end(line).unwrap_or(0) } else { 0 };
                let shift = if skip > 0 { 2 - skip as i32 } else { 0 };
                Row { skip, shift, ..Row::new(line, None) }
            }));
        }

        // Bottom up: a block is identified by the prompt above its output.
        let room = screen as usize + 1 - input.len().max(1);
        let (mut rows, mut output) = (Vec::new(), Vec::new());
        let (mut hidden, mut edge) = (0, grid.display_offset() == 0);
        for line in (top..=end - grid.display_offset() as i32).rev() {
            if rows.len() >= room {
                break;
            }
            let Some((kind, id)) = link(grid, Line(line)) else {
                if !(edge && blank(line) && !(self.running() && line == cursor)) {
                    edge = false;
                    output.push(Row::new(line, None));
                }
                continue;
            };
            edge = true;
            if self.get(id).is_some_and(|b| b.collapsed) {
                hidden = output.len();
            } else {
                rows.extend(output.iter().map(|row| Row { block: Some(id), ..*row }));
            }
            output.clear();
            let typed_below = rows.last().is_some_and(|r| r.block == Some(id) && link(grid, r.line) == Some(('i', id)));
            if kind != 'p' {
                rows.push(Row::new(line, Some(id)));
                continue;
            }
            let skip = prompt_end(line).unwrap_or(0);
            let typed = (skip..columns).any(|c| grid[Line(line)][Column(c)].c != ' ');
            let last = line + 1 >= screen || link(grid, Line(line + 1)) != Some(('p', id));
            let hidden = if last { std::mem::take(&mut hidden) } else { 0 };
            if last && typed {
                rows.push(Row { head: true, hidden, skip, shift: -(skip as i32), ..Row::new(line, Some(id)) });
            } else if last && typed_below {
                let row = rows.last_mut().expect("checked above");
                (row.head, row.hidden) = (true, hidden);
            }
        }
        rows.extend(output);
        rows.truncate(room);
        rows.reverse();
        let first = rows.len();
        rows.append(&mut input);
        (rows, first)
    }

    /// Shows the output a line is in again.
    pub fn unfold<T: EventListener>(&mut self, term: &Term<T>, line: i32) {
        let grid = term.grid();
        let owner = (grid.topmost_line().0..=line).rev().find_map(|line| link(grid, Line(line)));
        if let Some(block) = owner.and_then(|(_, id)| self.list.get_mut(&id)) {
            block.collapsed = false;
        }
    }

    /// The command that runs now, and since when.
    pub fn current(&self) -> Option<(&str, Instant)> {
        let block = self.get(self.current).filter(|b| b.running())?;
        Some((&block.command, block.started?))
    }

    /// No prompt has come yet.
    pub fn starting(&self) -> bool {
        self.list.is_empty()
    }

    pub fn jump<T: EventListener>(&mut self, term: &mut Term<T>, down: bool) {
        let grid = term.grid();
        let heads: Vec<(i32, u32)> = (grid.topmost_line().0..term.screen_lines() as i32)
            .filter_map(|line| {
                let (kind, id) = link(grid, Line(line))?;
                is_head(grid, line, kind, id).then_some((line, id))
            })
            .collect();
        let at = self.selected.and_then(|id| heads.iter().position(|h| h.1 == id));
        let next = match (at, down) {
            (None, false) => heads.len().checked_sub(if self.at_prompt() { 2 } else { 1 }),
            (None, true) => None,
            (Some(i), false) => Some(i.saturating_sub(1)),
            (Some(i), true) => Some(i + 1),
        };
        let Some(&(line, id)) = next.and_then(|i| heads.get(i)) else {
            self.selected = None;
            return term.scroll_display(Scroll::Bottom);
        };
        self.selected = Some(id);
        let offset = grid.display_offset() as i32;
        let screen = term.screen_lines() as i32;
        if !(-offset..screen - offset).contains(&line) {
            term.scroll_display(Scroll::Delta((-line).clamp(0, term.history_size() as i32) - offset));
        }
    }

    pub fn target(&self) -> Option<u32> {
        self.selected.or_else(|| self.list.iter().rev().find(|(_, b)| b.took.is_some()).map(|(&id, _)| id))
    }

    pub fn output<T: EventListener>(&self, term: &Term<T>, id: u32) -> Option<String> {
        let grid = term.grid();
        let lines = || grid.topmost_line().0..term.screen_lines() as i32;
        let typed = lines().rev().find(|&line| link(grid, Line(line)).is_some_and(|(_, i)| i == id))?;
        let next = (typed + 1..lines().end).find(|&line| link(grid, Line(line)).is_some());
        let last = next.unwrap_or(lines().end) - 1;
        if last <= typed {
            return None;
        }
        let end = Point::new(Line(last), term.last_column());
        let text = term.bounds_to_string(Point::new(Line(typed + 1), Column(0)), end);
        let text = text.trim_end();
        (!text.is_empty()).then(|| text.to_owned())
    }
}

fn texts<T: EventListener>(term: &Term<T>) -> Vec<Text> {
    let (grid, screen, columns) = (term.grid(), term.screen_lines() as i32, term.columns());
    let wraps = |line: i32| grid[Line(line)][Column(columns - 1)].flags.contains(Flags::WRAPLINE);
    let top = term.topmost_line().0;
    let mut line = top.max(-screen);
    while line > top && wraps(line - 1) {
        line -= 1;
    }
    let mut texts = Vec::new();
    while line < screen {
        let mut text = Text { start: line, rows: 0, cells: Vec::new(), links: Vec::new() };
        loop {
            for c in 0..columns {
                let cell = &grid[Line(line)][Column(c)];
                if let Some((kind, id)) = cell_link(cell) {
                    text.links.push((text.cells.len(), kind, id));
                }
                text.cells.push(cell.c);
            }
            line += 1;
            if line >= screen || !wraps(line - 1) {
                break;
            }
        }
        text.rows = line - text.start;
        let used = text.cells.iter().rposition(|&c| c != ' ').map_or(0, |i| i + 1);
        text.cells.truncate(used);
        texts.push(text);
    }
    texts
}

fn link_new_text<T: EventListener>(term: &mut Term<T>, link: Option<String>) {
    term.grid_mut().cursor.template.set_hyperlink(link.map(|uri| Hyperlink::new(Some("ffs"), uri)));
}

fn link_typed<T: EventListener>(term: &mut Term<T>, id: u32) -> String {
    let end = term.grid().cursor.point.line.0;
    let top = term.topmost_line().0.max(end - 500);
    let columns = term.columns();
    let prompt = (top..=end).rev().find_map(|line| {
        let row = &term.grid()[Line(line)];
        let last = (0..columns).rev().find(|&c| cell_link(&row[Column(c)]) == Some(('p', id)))?;
        Some((line, last + 1))
    });
    let Some((line, column)) = prompt else { return String::new() };
    let start = if column < columns { (line, column) } else { (line + 1, 0) };
    if start.0 >= end {
        return String::new();
    }
    let link = Hyperlink::new(Some("ffs"), format!("ffs:i:{id}"));
    for line in start.0..end {
        let first = if line == start.0 { start.1 } else { 0 };
        for c in first..columns {
            let cell = &mut term.grid_mut()[Line(line)][Column(c)];
            if c == first || cell.c != ' ' {
                cell.set_hyperlink(Some(link.clone()));
            }
        }
    }
    let end = Point::new(Line(end - 1), term.last_column());
    term.bounds_to_string(Point::new(Line(start.0), Column(start.1)), end).trim().to_owned()
}

fn cell_link(cell: &Cell) -> Option<(char, u32)> {
    let link = cell.hyperlink()?;
    let (kind, id) = link.uri().strip_prefix("ffs:")?.split_once(':')?;
    Some((kind.chars().next()?, id.parse().ok()?))
}

fn link(grid: &Grid<Cell>, line: Line) -> Option<(char, u32)> {
    let row = &grid[line];
    (0..grid.columns().min(8)).find_map(|c| cell_link(&row[Column(c)]))
}

pub fn is_prompt(cell: &Cell) -> bool {
    cell_link(cell).is_some_and(|(kind, _)| kind == 'p')
}

fn is_head(grid: &Grid<Cell>, line: i32, kind: char, id: u32) -> bool {
    kind == 'p' && (line <= grid.topmost_line().0 || link(grid, Line(line - 1)) != Some((kind, id)))
}

pub fn time(took: Duration) -> String {
    let (ms, s) = (took.as_millis(), took.as_secs());
    match s {
        0 => format!("{ms}ms"),
        1..60 => format!("{:.2}s", took.as_secs_f64()),
        60..3600 => format!("{}m {:02}s", s / 60, s % 60),
        _ => format!("{}h {:02}m", s / 3600, s / 60 % 60),
    }
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::vte::ansi::Processor;

    use super::*;
    use crate::marks::{Piece, Scanner};
    use crate::session::GridSize;

    struct Shell {
        term: Term<VoidListener>,
        blocks: Blocks,
        parser: Processor,
        scanner: Scanner,
    }

    impl Shell {
        fn new(cols: usize, lines: usize) -> Self {
            Self {
                term: Term::new(Config::default(), &GridSize { cols, lines }, VoidListener),
                blocks: Blocks::default(),
                parser: Processor::new(),
                scanner: Scanner::default(),
            }
        }

        fn print(&mut self, text: &str) {
            self.scanner.feed(text.as_bytes(), |piece| match piece {
                Piece::Text(t) => self.parser.advance(&mut self.term, t),
                Piece::Mark(m) => {
                    self.blocks.apply(&m, &mut self.term);
                }
            });
        }

        fn run(&mut self, command: &str, output: &str, exit: i32) {
            self.print(&format!(
                "\x1b]133;A\x07$ \x1b]133;B\x07{command}\r\n\x1b]133;C\x07{output}\x1b]133;D;{exit}\x07"
            ));
        }

        fn screen(&self) -> Vec<String> {
            let text = |r: &Row| {
                let end = Point::new(r.line, self.term.last_column());
                self.term.bounds_to_string(Point::new(r.line, Column(0)), end).trim_end().to_owned()
            };
            self.blocks.rows(&self.term).iter().map(text).collect()
        }
    }

    #[test]
    fn a_command_becomes_a_block() {
        let mut s = Shell::new(20, 10);
        s.run("ls -la", "one\r\ntwo\r\n", 0);
        s.run("false", "", 1);
        s.print("\x1b]133;A\x07$ \x1b]133;B\x07");
        let (a, b) = (s.blocks.get(1).unwrap(), s.blocks.get(2).unwrap());
        assert_eq!((a.command.as_str(), a.exit, a.failed()), ("ls -la", Some(0), false));
        assert_eq!((b.command.as_str(), b.exit, b.failed()), ("false", Some(1), true));
        assert_eq!(s.blocks.output(&s.term, 1).unwrap(), "one\ntwo");
        assert_eq!(s.blocks.output(&s.term, 2), None);
        let heads: Vec<_> = s.blocks.rows(&s.term).iter().map(|r| (r.block, r.head)).take(5).collect();
        assert_eq!(heads, [(Some(1), true), (Some(1), false), (Some(1), false), (Some(2), true), (Some(3), true)]);
    }

    /// Output and input as they are drawn, with `*` before the first line of a block.
    fn boxed(s: &Shell) -> (Vec<String>, Vec<String>) {
        let (rows, first) = s.blocks.boxed_rows(&s.term);
        let text = |r: &Row| {
            let cells = (r.skip..s.term.columns()).map(|c| s.term.grid()[r.line][Column(c)].c);
            format!("{}{}", if r.head { "*" } else { "" }, cells.collect::<String>().trim_end())
        };
        (rows[..first].iter().map(text).collect(), rows[first..].iter().map(text).collect())
    }

    #[test]
    fn output_and_input_are_apart_and_without_prompts() {
        let mut s = Shell::new(20, 8);
        // A prompt of two lines, with an empty one before it.
        let prompt = "\x1b]133;A\x07\r\nme in ~/code\r\n$ \x1b]133;B\x07";
        s.print(&format!("{prompt}ls\r\n\x1b]133;C\x07one\r\ntwo\r\n\x1b]133;D;0\x07"));
        s.print(&format!("{prompt}git st"));
        assert_eq!(boxed(&s), (vec!["*ls".into(), "one".into(), "two".into()], vec!["git st".into()]));
        // A menu of the shell below the input belongs to it.
        s.print("\r\nstash status");
        assert_eq!(boxed(&s).1, ["git st", "stash status"]);

        // While it runs, a command is output, with the line the cursor is on.
        s.print("\r\x1b[1A\x1b[2C\r\n\x1b[K\x1b]133;C\x07");
        let (output, input) = boxed(&s);
        assert_eq!((output.last().unwrap().as_str(), input.len()), ("", 0));
        assert_eq!(s.blocks.current().unwrap().0, "git st");
    }

    #[test]
    fn boxed_output_can_be_scrolled_to_its_start() {
        let mut s = Shell::new(20, 5);
        for i in 0..9 {
            s.run(&format!("echo {i}"), &format!("{i}\r\n"), 0);
        }
        s.run("", "", 0);
        s.print("\x1b]133;A\x07$ \x1b]133;B\x07");
        assert_eq!(boxed(&s).0.last().unwrap(), "8");
        assert_eq!(boxed(&s).0.len(), 5);
        s.term.scroll_display(Scroll::Top);
        assert_eq!(boxed(&s).0[0], "*echo 0");
        s.term.scroll_display(Scroll::Bottom);
        s.blocks.toggle_collapsed(9);
        let (rows, first) = s.blocks.boxed_rows(&s.term);
        assert_eq!((rows[first - 1].head, rows[first - 1].hidden), (true, 1));
    }

    #[test]
    fn blocks_survive_scrolling_and_resizing() {
        let mut s = Shell::new(20, 5);
        s.run("a long command here", "first output line ok\r\nx\r\n", 3);
        for _ in 0..6 {
            s.run("echo", "y\r\n", 0);
        }
        s.term.resize(GridSize { cols: 11, lines: 5 });
        assert_eq!(s.blocks.output(&s.term, 1).unwrap(), "first output line ok\nx");
        s.term.resize(GridSize { cols: 40, lines: 8 });
        assert_eq!(s.blocks.output(&s.term, 1).unwrap(), "first output line ok\nx");
        assert_eq!(s.blocks.get(1).unwrap().command, "a long command here");
    }

    #[test]
    fn collapsing_hides_only_the_output() {
        let mut s = Shell::new(20, 8);
        s.run("one", "a\r\nb\r\nc\r\n", 0);
        s.run("two", "d\r\n", 0);
        s.print("\x1b]133;A\x07$ \x1b]133;B\x07");
        s.blocks.toggle_collapsed(1);
        assert_eq!(s.screen()[..4], ["$ one", "$ two", "d", "$"]);
        assert_eq!(s.blocks.rows(&s.term)[0].hidden, 3);
        s.blocks.toggle_collapsed(1);
        assert_eq!(s.screen()[..4], ["$ one", "a", "b", "c"]);
    }

    #[test]
    fn hidden_output_is_not_replaced_by_empty_lines() {
        let mut s = Shell::new(20, 4);
        s.print("\r\n\r\n");
        s.run("one", "a\r\nb\r\nc\r\n", 0);
        s.print("\x1b]133;A\x07$ \x1b]133;B\x07");
        s.blocks.toggle_collapsed(1);
        assert_eq!(s.screen(), ["$ one", "$"]);
    }

    #[test]
    fn marks_come_back_when_the_screen_is_printed_again() {
        let mut s = Shell::new(30, 8);
        s.run("echo a long line of words", "out\r\n", 0);
        s.run("echo", "\r\n", 1);
        s.run("echo", "\r\n", 0);
        s.print("\x1b]133;A\x07$ \x1b]133;B\x07ty");
        s.term.resize(GridSize { cols: 12, lines: 8 });
        s.blocks.keep(&mut s.term);
        s.print("\x1b[H\x1b[2J$ echo a long line of words\r\nout\r\n");
        s.term.resize(GridSize { cols: 20, lines: 10 });
        s.blocks.keep(&mut s.term);
        s.print("\x1b[H\x1b[2J$ echo a long line of words\r\nout\r\n$ echo\r\n\r\n$ echo\r\n\r\n$ typ");
        assert!(s.blocks.rows(&s.term).iter().all(|r| !r.head));
        s.blocks.restore(&mut s.term);
        let heads: Vec<_> =
            s.blocks.rows(&s.term).iter().filter(|r| r.head).map(|r| (r.line.0, r.block.unwrap())).collect();
        assert_eq!(heads, [(0, 1), (3, 2), (5, 3), (7, 4)]);
        assert_eq!(s.blocks.output(&s.term, 1).unwrap(), "out");
    }

    #[test]
    fn jumping_goes_through_the_prompts() {
        let mut s = Shell::new(20, 4);
        for i in 0..10 {
            s.run(&format!("cmd{i}"), "out\r\n", 0);
        }
        s.print("\x1b]133;A\x07$ \x1b]133;B\x07");
        for want in [10, 9, 8] {
            s.blocks.jump(&mut s.term, false);
            assert_eq!(s.blocks.selected, Some(want));
            assert!(s.blocks.rows(&s.term).iter().any(|r| r.head && r.block == Some(want)), "{want} is not visible");
        }
        s.blocks.jump(&mut s.term, true);
        assert_eq!(s.blocks.target(), Some(9));
    }

    #[test]
    fn a_redrawn_prompt_is_not_a_new_block() {
        let mut s = Shell::new(20, 4);
        s.print("\x1b]133;A\x07$ \x1b]133;B\x07ab\r\x1b]133;A\x07$ \x1b]133;B\x07ab\r\n\x1b]133;C\x07");
        assert_eq!(s.blocks.get(1).unwrap().command, "ab");
        assert!(s.blocks.running() && s.blocks.get(2).is_none());
    }

    #[test]
    fn times() {
        let t = |ms| time(Duration::from_millis(ms));
        assert_eq!([t(142), t(4184), t(125_000), t(3_900_000)], ["142ms", "4.18s", "2m 05s", "1h 05m"]);
    }
}
