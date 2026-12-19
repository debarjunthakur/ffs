// Text and Markdown for the preview, set in the font of the terminal.

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

use crate::gpu::wide;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Look {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub muted: bool,
    pub link: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub text: String,
    pub look: Look,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    /// `marker` stands left of the first line, the other lines are as far right as the text after it.
    Text {
        marker: String,
        spans: Vec<Span>,
        size: f32,
    },
    Code(String),
    Table(Vec<Vec<Vec<Span>>>),
    Rule,
    Picture(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub item: Item,
    pub indent: usize,
    pub quoted: usize,
    /// Space above, in lines.
    pub above: f32,
}

#[derive(Debug, Default, PartialEq)]
pub struct Page {
    pub items: Vec<Placed>,
    pub links: Vec<String>,
    /// The files of pictures.
    pub pictures: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub column: usize,
    pub text: String,
    pub look: Look,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Back {
    None,
    Code,
    Rule,
    Picture(usize),
}

/// One line as it is drawn. Sizes are relative to those of normal text.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub y: f32,
    pub height: f32,
    pub size: f32,
    pub indent: usize,
    pub quoted: usize,
    pub back: Back,
    pub runs: Vec<Run>,
    /// The item it belongs to.
    pub item: usize,
}

fn plain(text: &str, look: Look) -> Vec<Span> {
    vec![Span { text: text.to_owned(), look }]
}

/// A file as it is, with line numbers.
pub fn text(source: &str) -> Page {
    let digits = source.lines().count().max(1).to_string().len();
    let items = source.lines().enumerate().map(|(i, line)| Placed {
        item: Item::Text {
            marker: format!("{:>digits$}  ", i + 1),
            spans: plain(&line.replace('\t', "    "), Look::default()),
            size: 1.0,
        },
        indent: 0,
        quoted: 0,
        above: 0.0,
    });
    Page { items: items.collect(), ..Page::default() }
}

/// The files of a folder, each one a link.
pub fn folder(entries: Vec<(String, String)>) -> Page {
    let mut page = Page::default();
    for (name, path) in entries {
        let look = Look { link: Some(page.links.len()), ..Look::default() };
        page.links.push(path);
        let item = Item::Text { marker: String::new(), spans: plain(&name, look), size: 1.0 };
        page.items.push(Placed { item, indent: 0, quoted: 0, above: 0.0 });
    }
    page
}

pub fn markdown(source: &str) -> Page {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let mut b = Builder { above: 0.0, size: 1.0, ..Builder::default() };
    for event in Parser::new_ext(source, options) {
        b.event(event);
    }
    b.flush();
    b.page
}

#[derive(Default)]
struct Builder {
    page: Page,
    spans: Vec<Span>,
    look: Look,
    size: f32,
    above: f32,
    marker: String,
    /// The number of the next item, or None for bullets.
    lists: Vec<Option<u64>>,
    quoted: usize,
    code: Option<String>,
    table: Vec<Vec<Vec<Span>>>,
    skip: usize,
    /// The picture we are in is a link only because it is far away.
    own_link: bool,
}

/// Pictures from the web are not loaded: pages must not see who reads them.
fn far(source: &str) -> bool {
    source.contains("://") || source.starts_with("//") || source.starts_with("data:")
}

impl Builder {
    fn push(&mut self, item: Item) {
        let indent = 2 * self.lists.len().saturating_sub(1);
        let above = if self.page.items.is_empty() { 0.0 } else { self.above };
        self.page.items.push(Placed { item, indent, quoted: self.quoted, above });
        self.above = 0.6;
    }

    fn flush(&mut self) {
        let spans = std::mem::take(&mut self.spans);
        let marker = std::mem::take(&mut self.marker);
        if spans.iter().any(|s| !s.text.trim().is_empty()) || !marker.trim().is_empty() {
            // Later paragraphs of a list item start below its text.
            let marker = if marker.is_empty() && !self.lists.is_empty() { "  ".into() } else { marker };
            self.push(Item::Text { marker, spans, size: self.size });
        }
    }

    fn add(&mut self, text: &str, look: Look) {
        match self.spans.last_mut() {
            Some(last) if last.look == look => last.text.push_str(text),
            _ => self.spans.push(Span { text: text.into(), look }),
        }
    }

    fn event(&mut self, event: Event) {
        if self.skip > 0 {
            match event {
                Event::Start(_) => self.skip += 1,
                Event::End(_) => self.skip -= 1,
                _ => {}
            }
            return;
        }
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) => match &mut self.code {
                Some(code) => code.push_str(&text),
                None => self.add(&text, self.look),
            },
            Event::Code(text) => self.add(&text, Look { code: true, ..self.look }),
            Event::SoftBreak => self.add(" ", self.look),
            Event::HardBreak => self.add("\n", self.look),
            Event::Rule => self.push(Item::Rule),
            Event::TaskListMarker(done) => self.marker = if done { "\u{f0132} " } else { "\u{f0131} " }.into(),
            Event::InlineHtml(html) | Event::Html(html) => {
                let tag = html.trim().to_ascii_lowercase();
                if tag.starts_with("<br") {
                    self.add("\n", self.look);
                } else if tag.starts_with("<img")
                    && let Some(source) = attribute(&html, "src").filter(|source| !far(source))
                {
                    self.picture(source);
                }
            }
            _ => {}
        }
    }

    fn picture(&mut self, source: &str) {
        let marker = std::mem::take(&mut self.marker);
        self.flush();
        self.marker = marker;
        self.push(Item::Picture(self.page.pictures.len()));
        self.page.pictures.push(source.to_owned());
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Heading { level, .. } => {
                self.flush();
                let level = level as usize;
                self.size = [1.7, 1.4, 1.2, 1.0, 1.0, 1.0][level - 1];
                self.above = if level < 3 { 1.2 } else { 0.9 };
                self.look.bold = true;
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.quoted += 1;
            }
            Tag::CodeBlock(_) => {
                self.flush();
                self.code = Some(String::new());
            }
            Tag::List(first) => {
                self.flush();
                self.lists.push(first);
                if self.lists.len() > 1 {
                    self.above = 0.0;
                }
            }
            Tag::Item => {
                self.flush();
                let depth = self.lists.len();
                self.marker = match self.lists.last_mut() {
                    Some(Some(n)) => {
                        *n += 1;
                        format!("{}. ", *n - 1)
                    }
                    _ => if depth % 2 == 1 { "• " } else { "◦ " }.into(),
                };
            }
            Tag::Emphasis => self.look.italic = true,
            Tag::Strong => self.look.bold = true,
            Tag::Strikethrough => self.look.strike = true,
            Tag::Link { dest_url, .. } => {
                self.look.link = Some(self.page.links.len());
                self.page.links.push(dest_url.into_string());
            }
            Tag::Image { dest_url, .. } if far(&dest_url) => {
                self.own_link = self.look.link.is_none();
                if self.own_link {
                    self.look.link = Some(self.page.links.len());
                    self.page.links.push(dest_url.into_string());
                }
                self.add("[", self.look);
            }
            Tag::Image { dest_url, .. } => {
                self.picture(&dest_url);
                self.skip = 1;
            }
            Tag::Table(_) => {
                self.flush();
                self.table = Vec::new();
            }
            Tag::TableHead => {
                self.table.push(Vec::new());
                self.look.bold = true;
            }
            Tag::TableRow => self.table.push(Vec::new()),
            Tag::MetadataBlock(_) => self.skip = 1,
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.flush(),
            TagEnd::Heading(_) => {
                self.flush();
                (self.size, self.look.bold, self.above) = (1.0, false, 0.4);
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.quoted -= 1;
            }
            TagEnd::CodeBlock => {
                let code = self.code.take().unwrap_or_default();
                self.push(Item::Code(code.trim_end_matches('\n').replace('\t', "    ")));
            }
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
                self.above = if self.lists.is_empty() { 0.6 } else { 0.0 };
            }
            TagEnd::Item => {
                self.flush();
                self.above = 0.0;
            }
            TagEnd::Emphasis => self.look.italic = false,
            TagEnd::Strong => self.look.bold = false,
            TagEnd::Strikethrough => self.look.strike = false,
            TagEnd::Image => {
                self.add("]", self.look);
                if self.own_link {
                    self.look.link = None;
                }
            }
            TagEnd::Link => self.look.link = None,
            TagEnd::TableHead => self.look.bold = false,
            TagEnd::TableCell => {
                let cell = std::mem::take(&mut self.spans);
                if let Some(row) = self.table.last_mut() {
                    row.push(cell);
                }
            }
            TagEnd::Table => {
                let table = std::mem::take(&mut self.table);
                self.push(Item::Table(table));
            }
            _ => {}
        }
    }
}

fn attribute<'a>(html: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = html.split_once(&format!("{name}=\""))?;
    rest.split_once('"').map(|(value, _)| value)
}

/// Breaks text into lines of at most `width` columns, at spaces if there are any.
fn wrap(spans: &[Span], width: usize) -> Vec<Vec<Run>> {
    let width = width.max(2);
    let chars: Vec<(char, Look)> = spans.iter().flat_map(|s| s.text.chars().map(|c| (c, s.look))).collect();
    let mut lines = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        let (mut end, mut used, mut space) = (start, 0, None);
        while end < chars.len() && chars[end].0 != '\n' {
            used += wide(chars[end].0) as usize;
            if used > width {
                break;
            }
            if chars[end].0 == ' ' {
                space = Some(end);
            }
            end += 1;
        }
        let next = if end < chars.len() && chars[end].0 != '\n' && chars[end].0 != ' ' {
            // A space at the very start is indentation.
            match space.filter(|&s| chars[start..s].iter().any(|c| c.0 != ' ')) {
                Some(at) => {
                    end = at;
                    at + 1
                }
                None => end.max(start + 1),
            }
        } else {
            end + 1
        };
        let mut runs: Vec<Run> = Vec::new();
        let mut column = 0;
        for &(c, look) in &chars[start..end.max(start)] {
            match runs.last_mut() {
                Some(run) if run.look == look => run.text.push(c),
                _ => runs.push(Run { column, text: c.into(), look }),
            }
            column += wide(c) as usize;
        }
        lines.push(runs);
        start = next;
    }
    if lines.is_empty() {
        lines.push(Vec::new());
    }
    lines
}

fn width(spans: &[Span]) -> usize {
    let text: String = spans.iter().map(|s| s.text.as_str()).collect();
    text.split('\n').map(|line| line.chars().map(|c| wide(c) as usize).sum()).max().unwrap_or(0)
}

/// How wide the columns of a table get: what they need, or a fair share of the room.
fn table_widths(rows: &[Vec<Vec<Span>>], room: usize) -> Vec<usize> {
    let n = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut widths = vec![1; n];
    for row in rows {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(width(cell));
        }
    }
    let room = room.saturating_sub(3 * n.saturating_sub(1)).max(3 * n);
    let mut over = widths.iter().sum::<usize>().saturating_sub(room);
    while over > 0 {
        let widest = (0..n).max_by_key(|&i| widths[i]).expect("a table has columns");
        widths[widest] -= 1;
        over -= 1;
    }
    widths
}

/// Places the page in `columns` cells. `tall` gives the height of a picture for a width, both in cells.
pub fn lay_out(page: &Page, columns: usize, tall: impl Fn(usize, usize) -> f32) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    let mut y = 0.0;
    for (i, Placed { item, indent, quoted, above }) in page.items.iter().enumerate() {
        let left = indent + 2 * quoted;
        let room = columns.saturating_sub(left).max(4);
        y += above;
        let mut put = |height: f32, size: f32, back: Back, runs: Vec<Run>| {
            lines.push(Line { y, height, size, indent: left, quoted: *quoted, back, runs, item: i });
            y += height;
        };
        match item {
            Item::Text { marker, spans, size } => {
                let hang = marker.chars().count();
                let room = ((room as f32 / size) as usize).saturating_sub(hang);
                for (n, mut runs) in wrap(spans, room).into_iter().enumerate() {
                    runs.iter_mut().for_each(|run| run.column += hang);
                    if n == 0 && hang > 0 {
                        let look = Look { muted: true, ..Look::default() };
                        runs.insert(0, Run { column: 0, text: marker.clone(), look });
                    }
                    put(*size, *size, Back::None, runs);
                }
            }
            Item::Code(code) => {
                put(0.4, 1.0, Back::Code, Vec::new());
                for line in code.split('\n') {
                    for mut runs in wrap(&plain(line, Look::default()), room.saturating_sub(2)) {
                        runs.iter_mut().for_each(|run| run.column += 1);
                        put(0.85, 1.0, Back::Code, runs);
                    }
                }
                put(0.4, 1.0, Back::Code, Vec::new());
            }
            Item::Table(rows) => {
                let widths = table_widths(rows, room);
                for row in rows {
                    let cells: Vec<Vec<Vec<Run>>> = row.iter().zip(&widths).map(|(cell, &w)| wrap(cell, w)).collect();
                    for n in 0..cells.iter().map(Vec::len).max().unwrap_or(0) {
                        let (mut runs, mut x) = (Vec::new(), 0);
                        for (cell, w) in cells.iter().zip(&widths) {
                            let moved = |run: &Run| Run { column: run.column + x, ..run.clone() };
                            runs.extend(cell.get(n).into_iter().flatten().map(moved));
                            x += w + 3;
                        }
                        put(1.0, 1.0, Back::None, runs);
                    }
                    put(0.3, 1.0, Back::Rule, Vec::new());
                }
            }
            Item::Rule => put(1.0, 1.0, Back::Rule, Vec::new()),
            Item::Picture(n) => put(tall(*n, room), 1.0, Back::Picture(*n), Vec::new()),
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(source: &str, columns: usize) -> Vec<String> {
        let lines = lay_out(&markdown(source), columns, |_, _| 3.0);
        let line = |line: &Line| {
            let mut text = " ".repeat(line.indent);
            for run in &line.runs {
                let used = text.chars().map(|c| wide(c) as usize).sum::<usize>();
                text += &" ".repeat(line.indent + run.column - used);
                text += &run.text;
            }
            match line.back {
                Back::Rule => "---".into(),
                Back::Picture(n) => format!("picture {n}"),
                _ => text,
            }
        };
        lines.iter().map(line).filter(|text| !text.trim().is_empty()).collect()
    }

    #[test]
    fn markdown_keeps_its_structure() {
        let source = "---\ntitle: x\n---\n# Big\nSome *soft* and **hard** text\nthat goes on.\n\n- one\n  - deep\n- [x] done\n\n3. c\n4. d\n\n> quoted\n\n```rust\nfn x() {}\n```\n\n| a | bb |\n|---|---|\n| 1 | 2 |\n\n![alt](a.png) after ![far](https://x.y/z.png)\n";
        let want = [
            "Big",
            "Some soft and hard text that",
            "goes on.",
            "• one",
            "  ◦ deep",
            "\u{f0132} done",
            "3. c",
            "4. d",
            "  quoted",
            " fn x() {}",
            "a   bb",
            "---",
            "1   2",
            "---",
            "picture 0",
            " after [far]",
        ];
        assert_eq!(shown(source, 30), want);
        let page = markdown(source);
        assert_eq!((page.links, page.pictures), (vec!["https://x.y/z.png".to_owned()], vec!["a.png".to_owned()]));
    }

    #[test]
    fn long_words_and_tables_stay_inside() {
        let source = "a verylongwordthatdoesnotfit 中中中中中中\n\n| name | what it is |\n|-|-|\n| x | a long story about nothing |";
        for columns in [4, 10, 17] {
            let lines = lay_out(&markdown(source), columns, |_, _| 1.0);
            for line in lines.iter().filter(|_| columns >= 10) {
                for run in &line.runs {
                    let end = run.column + run.text.chars().map(|c| wide(c) as usize).sum::<usize>();
                    assert!(end <= columns, "{columns}: {run:?}");
                }
            }
        }
    }

    #[test]
    fn looks_and_links() {
        let page = markdown("a [b **c**](x.md) `d`");
        let Item::Text { spans, .. } = &page.items[0].item else { panic!() };
        assert_eq!(page.links, ["x.md"]);
        assert_eq!(spans.len(), 5);
        assert_eq!((spans[2].look.bold, spans[2].look.link, spans[4].look.code), (true, Some(0), true));
    }

    #[test]
    fn text_has_line_numbers() {
        let lines = lay_out(&text("a\n\tb"), 20, |_, _| 1.0);
        assert_eq!(lines[1].runs[0].text, "2  ");
        assert_eq!((lines[1].runs[1].column, lines[1].runs[1].text.as_str()), (3, "    b"));
        assert_eq!(lines.iter().map(|l| l.item).collect::<Vec<_>>(), [0, 1]);
    }
}
