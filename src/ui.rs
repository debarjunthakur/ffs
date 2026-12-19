use crate::complete::{Item, Kind};
use crate::font::UiFont::{Medium, SemiBold};
use crate::gpu::{Frame, Rect};
use crate::panes::Bar;
use crate::search::Search;
use crate::theme::{Rgb, Theme, Ui, mix};

pub const HEADER: f32 = 49.0;
pub const STATUS: f32 = 31.0;
pub const PANE_HEAD: f32 = 39.0;
/// The frames around the output and the input: where the first starts, the space inside and between them.
pub const BOX_TOP: f32 = 30.0;
pub const BOX_SIDE: f32 = 18.0;
pub const BOX_INSIDE: f32 = 12.0;
pub const BOX_GAP: f32 = 12.0;

pub mod icon {
    pub const SETTINGS: char = '\u{e8b8}';
    pub const ADD: char = '\u{e145}';
    pub const SEARCH: char = '\u{ef7a}';
    pub const SPLIT: char = '\u{f674}';
    pub const MINIMIZE: char = '\u{e15b}';
    pub const MAXIMIZE: char = '\u{e3c6}';
    pub const RESTORE: char = '\u{e3e0}';
    pub const CLOSE: char = '\u{e5cd}';
    pub const COPY: char = '\u{e14d}';
    pub const PASTE: char = '\u{e14f}';
    pub const REPLAY: char = '\u{e042}';
    pub const COLLAPSE: char = '\u{e5d6}';
    pub const UP: char = '\u{e316}';
    pub const DOWN: char = '\u{e313}';
    pub const TAB: char = '\u{e8d8}';
    pub const WINDOW: char = '\u{e89e}';
    pub const ZOOM_IN: char = '\u{e8ff}';
    pub const ZOOM_OUT: char = '\u{e900}';
    pub const OS: char = if cfg!(windows) {
        '\u{f088}'
    } else if cfg!(target_os = "macos") {
        '\u{e320}'
    } else {
        '\u{e875}'
    };
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    Tab(usize),
    CloseTab(usize),
    NewTab,
    Palette,
    Split,
    Minimize,
    Maximize,
    CloseWindow,
    MoveWindow,
    Pane(usize),
    Block(usize, u32),
    Entry(usize),
    Suggestion(usize),
    Dismiss,
    Nothing,
    Settings,
    Panel,
    ClosePanel,
    Page(usize),
    Row(usize, usize),
    Slide(usize),
    /// The line between two panes.
    Bar(usize),
    Show(Show),
    Find(Find),
}

/// In the preview.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Show {
    Area,
    Back,
    Reload,
    Outside,
    Move,
    Close,
    Link(usize),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Find {
    Case,
    Regex,
    Up,
    Down,
    Close,
}

pub struct Tab {
    pub icon: char,
    pub label: String,
    pub dot: Option<Rgb>,
}

pub struct PaneHead {
    pub index: usize,
    pub area: Rect,
    pub place: String,
    pub branch: Option<String>,
    pub took: Option<String>,
    pub focused: bool,
    pub alert: bool,
    /// The text has a frame of its own.
    pub boxed: bool,
}

pub struct Palette {
    pub hint: &'static str,
    pub query: String,
    pub selected: usize,
    pub entries: Vec<(char, String, String)>,
}

pub struct View {
    pub scale: f32,
    pub mouse: (f32, f32),
    pub maximized: bool,
    pub split: bool,
    pub bars: Vec<Bar>,
    /// Address of the link under the mouse.
    pub link: Option<String>,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub panes: Vec<PaneHead>,
    pub padding: f32,
    pub palette_keys: String,
    pub status: (String, String),
    pub palette: Option<Palette>,
    pub notice: Option<(String, bool)>,
}

pub fn contains([x, y, w, h]: Rect, (px, py): (f32, f32)) -> bool {
    px >= x && px < x + w && py >= y && py < y + h
}

pub fn draw(frame: &mut Frame, view: &View, theme: &Theme) -> Vec<(Rect, Action)> {
    let ui = theme.ui();
    let mut hits = Vec::new();
    for pane in &view.panes {
        hits.push((pane.area, Action::Pane(pane.index)));
        pane_head(frame, view, pane, theme, &ui);
    }
    hits
}

/// The lines between the panes, and everything around them.
pub fn draw_frame(frame: &mut Frame, view: &View, theme: &Theme, hits: &mut Vec<(Rect, Action)>) {
    let ui = theme.ui();
    let near = (3.0 * view.scale).round();
    for (i, bar) in view.bars.iter().enumerate() {
        let [x, y, w, h] = bar.line;
        let grab = if bar.down { [x, y - near, w, h + 2.0 * near] } else { [x - near, y, w + 2.0 * near, h] };
        let hover = view.palette.is_none() && contains(grab, view.mouse);
        frame.fill(bar.line, 0.0, if hover { theme.accent } else { ui.line });
        hits.push((grab, Action::Bar(i)));
    }
    title_bar(frame, view, theme, &ui, hits);
    status_line(frame, view, theme, &ui, hits);
    if let Some(palette) = &view.palette {
        draw_palette(frame, view, palette, theme, &ui, hits);
    }
}

fn pane_head(frame: &mut Frame, view: &View, pane: &PaneHead, theme: &Theme, ui: &Ui) {
    let s = view.scale;
    let u = |v: f32| (v * s).round();
    let (left, right) = (pane.area[0] + view.padding, pane.area[0] + pane.area[2] - view.padding);
    let (top, mid) = (pane.area[1] + view.padding, pane.area[1] + view.padding + 9.0 * s);
    let dot = match () {
        _ if pane.alert => ui.alert,
        _ if pane.focused => theme.accent,
        _ => mix(ui.back, theme.dim, 0.5),
    };
    frame.fill([left, mid - 4.0 * s, 8.0 * s, 8.0 * s], 4.0 * s, dot);

    let mut end = right;
    if let Some(branch) = &pane.branch {
        let w = frame.label_width(branch, Medium, 12.0 * s).min(160.0 * s);
        end -= w + u(16.0);
        frame.fill([end, top, w + u(16.0), u(18.0)], 4.0 * s, theme.accent);
        frame.label(branch, (end + u(8.0), mid), Medium, 12.0 * s, ui.on_accent, w + 1.0);
        end -= u(8.0);
    } else if let Some(took) = &pane.took {
        end -= frame.label_width(took, Medium, 12.0 * s);
        frame.label(took, (end, mid), Medium, 12.0 * s, ui.muted, f32::MAX);
        end -= u(8.0);
    }
    let color = if pane.focused { theme.fg } else { ui.muted };
    let x = left + u(16.0);
    frame.label(&pane.place, (x, mid), Medium, 12.0 * s, color, end - x);
    if !pane.boxed {
        frame.fill([left, top + u(26.0), right - left, 1.0], 0.0, ui.line);
    }
}

fn title_bar(frame: &mut Frame, view: &View, theme: &Theme, ui: &Ui, hits: &mut Vec<(Rect, Action)>) {
    let s = view.scale;
    let u = |v: f32| (v * s).round();
    let (width, height) = (frame.size.0, u(HEADER));
    let mid = ((height - 1.0) / 2.0).round();
    let mouse = if view.palette.is_some() { (-1.0, -1.0) } else { view.mouse };
    frame.base([0.0, 0.0, width, height], ui.bar);
    frame.fill([0.0, height - 1.0, width, 1.0], 0.0, ui.line);
    hits.push(([0.0, 0.0, width, height], Action::MoveWindow));

    let mut x = width - u(16.0);
    let maximize = if view.maximized { icon::RESTORE } else { icon::MAXIMIZE };
    for (icon, px, action) in [
        (icon::CLOSE, 16.0, Action::CloseWindow),
        (maximize, if view.maximized { 13.0 } else { 15.0 }, Action::Maximize),
        (icon::MINIMIZE, 16.0, Action::Minimize),
    ] {
        x -= u(28.0);
        let rect = [x, mid - u(14.0), u(28.0), u(28.0)];
        let hover = contains(rect, mouse);
        let fg = if hover {
            let (bg, fg) = if action == Action::CloseWindow { (ui.danger_bg, ui.danger) } else { (ui.hover, theme.fg) };
            frame.fill(rect, 8.0 * s, bg);
            fg
        } else {
            ui.muted
        };
        frame.icon(icon, x + u(14.0), mid, px * s, fg);
        hits.push((rect, action));
        x -= u(4.0);
    }
    x -= u(8.0);
    frame.fill([x, mid - u(8.0), 1.0, u(16.0)], 0.0, ui.line);

    x -= u(12.0) + u(32.0);
    let rect = [x, mid - u(16.0), u(32.0), u(32.0)];
    if contains(rect, mouse) {
        frame.fill(rect, 8.0 * s, ui.hover);
    } else if view.split {
        frame.fill(rect, 8.0 * s, ui.pressed);
    }
    frame.icon(icon::SPLIT, x + u(16.0), mid, 18.0 * s, if view.split { theme.fg } else { ui.muted });
    hits.push((rect, Action::Split));

    let text = "Command palette";
    let (text_w, keys_w) =
        (frame.label_width(text, Medium, 12.0 * s), frame.label_width(&view.palette_keys, Medium, 11.0 * s) + u(8.0));
    let wide = width > 820.0 * s;
    let w = if wide { u(12.0) + u(15.0) + u(8.0) + text_w + u(8.0) + keys_w + u(8.0) } else { u(32.0) };
    x -= u(8.0) + w;
    let rect = [x, mid - u(13.0), w, u(26.0)];
    frame.fill(rect, 8.0 * s, if contains(rect, mouse) { ui.hover } else { ui.raised });
    if wide {
        frame.icon(icon::SEARCH, x + u(12.0) + u(7.5), mid, 15.0 * s, theme.accent);
        let at = frame.label(text, (x + u(35.0), mid), Medium, 12.0 * s, theme.fg, f32::MAX) + u(8.0);
        frame.fill([at, mid - u(9.0), keys_w, u(18.0)], 4.0 * s, theme.bg);
        frame.label(&view.palette_keys, (at + u(4.0), mid), Medium, 11.0 * s, ui.muted, f32::MAX);
    } else {
        frame.icon(icon::SEARCH, x + u(16.0), mid, 15.0 * s, theme.accent);
    }
    hits.push((rect, Action::Palette));
    let end = x;

    let mut x = u(16.0);
    frame.logo(x, mid - u(12.0), u(24.0));
    x = frame.label("ffs", (x + u(32.0), mid), SemiBold, 15.0 * s, theme.fg, f32::MAX) + u(20.0);

    let dots = |tab: &Tab| if tab.dot.is_some() { u(16.0) } else { 0.0 };
    let fixed: f32 = view.tabs.iter().map(|t| u(63.0) + dots(t) + u(4.0)).sum::<f32>() + u(4.0);
    let room = ((end - u(48.0) - x - fixed) / view.tabs.len().max(1) as f32).clamp(0.0, 200.0 * s);
    let widths: Vec<f32> =
        view.tabs.iter().map(|t| frame.label_width(&t.label, Medium, 12.0 * s).ceil().min(room)).collect();
    let group = fixed + widths.iter().sum::<f32>();
    frame.fill([x, mid - u(16.0), group, u(32.0)], 8.0 * s, ui.raised);
    let mut at = x + u(4.0);
    for (i, (tab, text_w)) in view.tabs.iter().zip(widths).enumerate() {
        let rect = [at, mid - u(12.0), u(63.0) + text_w + dots(tab), u(24.0)];
        let (active, hover) = (i == view.active, contains(rect, mouse));
        if active {
            frame.fade([rect[0], rect[1] + 1.0, rect[2], rect[3]], 6.0 * s, 2.0 * s, [0, 0, 0], 28);
            frame.fill(rect, 6.0 * s, theme.bg);
        } else if hover {
            frame.fill(rect, 6.0 * s, ui.hover);
        }
        let color = if active || hover { theme.fg } else { ui.muted };
        frame.icon(tab.icon, at + u(12.0) + u(7.5), mid, 15.0 * s, if active { theme.accent } else { color });
        frame.label(&tab.label, (at + u(35.0), mid), Medium, 12.0 * s, color, text_w + 1.0);
        if let Some(dot) = tab.dot {
            frame.fill([at + u(43.0) + text_w, mid - 4.0 * s, 8.0 * s, 8.0 * s], 4.0 * s, dot);
        }
        hits.push((rect, Action::Tab(i)));
        let close = [rect[0] + rect[2] - u(22.0), mid - u(9.0), u(18.0), u(18.0)];
        let over = contains(close, mouse);
        if over {
            frame.fill(close, 5.0 * s, ui.danger_bg);
        }
        frame.icon(icon::CLOSE, close[0] + u(9.0), mid, 13.0 * s, if over { ui.danger } else { ui.muted });
        hits.push((close, Action::CloseTab(i)));
        at += rect[2] + u(4.0);
    }

    let rect = [x + group + u(12.0), mid - u(16.0), u(32.0), u(32.0)];
    let hover = contains(rect, mouse);
    if hover {
        frame.fill(rect, 8.0 * s, ui.hover);
    }
    frame.icon(icon::ADD, rect[0] + u(16.0), mid, 18.0 * s, if hover { theme.fg } else { ui.muted });
    hits.push((rect, Action::NewTab));
}

fn status_line(frame: &mut Frame, view: &View, theme: &Theme, ui: &Ui, hits: &mut Vec<(Rect, Action)>) {
    let s = view.scale;
    let u = |v: f32| (v * s).round();
    let (w, h) = (frame.size.0, u(STATUS));
    let top = frame.size.1 - h;
    let mid = top + (h / 2.0).round();
    if let Some((notice, bad)) = &view.notice {
        let (bg, fg) = if *bad { (ui.danger_bg, ui.danger) } else { (ui.pressed, theme.fg) };
        frame.fill([0.0, top, w, h], 0.0, bg);
        frame.label(notice, (u(24.0), mid), Medium, 12.0 * s, fg, w - u(48.0));
        return;
    }
    frame.base([0.0, top, w, h], ui.bar);
    frame.fill([0.0, top, w, 1.0], 0.0, ui.line);
    if let Some(link) = &view.link {
        let key = if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" };
        let how = format!("{key}+click to look at it here, {key}+Shift+click to open it outside");
        let room = w - u(48.0);
        let how_w = frame.label_width(&how, Medium, 12.0 * s);
        let x =
            frame.label(link, (u(24.0), mid), Medium, 12.0 * s, theme.accent, (room - how_w - u(24.0)).max(room / 2.0));
        frame.label(&how, (x + u(16.0), mid), Medium, 12.0 * s, ui.muted, w - u(24.0) - x - u(16.0));
        return;
    }
    let end = frame.label(&view.status.0, (u(24.0), mid), Medium, 12.0 * s, theme.fg, w / 2.0);
    frame.label("UTF-8", (end + u(16.0), mid), Medium, 12.0 * s, ui.muted, f32::MAX);
    let gear = [w - u(24.0) - u(20.0), mid - u(11.0), u(22.0), u(22.0)];
    let hover = view.palette.is_none() && contains(gear, view.mouse);
    if hover {
        frame.fill(gear, 6.0 * s, ui.hover);
    }
    frame.icon(icon::SETTINGS, gear[0] + u(11.0), mid, 14.0 * s, if hover { theme.fg } else { ui.muted });
    hits.push((gear, Action::Settings));
    let text_w = frame.label_width(&view.status.1, Medium, 12.0 * s);
    if w > 480.0 * s {
        frame.label(&view.status.1, (gear[0] - u(10.0) - text_w, mid), Medium, 12.0 * s, ui.muted, f32::MAX);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn suggestions(
    frame: &mut Frame,
    at: (f32, f32),
    items: &[Item],
    selected: usize,
    theme: &Theme,
    s: f32,
    mouse: (f32, f32),
    hits: &mut Vec<(Rect, Action)>,
) {
    const ROWS: usize = 8;
    let ui = theme.ui();
    let u = |v: f32| (v * s).round();
    let first = selected.saturating_sub(ROWS - 1);
    let rows = items.len().min(ROWS);
    let text_w = items.iter().map(|i| frame.label_width(&i.text, Medium, 13.0 * s)).fold(0.0, f32::max);
    let w = (text_w + u(64.0)).clamp(u(220.0), u(560.0)).min(frame.size.0 - u(32.0));
    let h = rows as f32 * u(28.0) + u(12.0);
    let below = at.1 + frame.cell.h + u(4.0);
    let y = if below + h < frame.size.1 - u(STATUS) { below } else { (at.1 - h - u(4.0)).max(0.0) };
    let x = (at.0 - u(34.0)).clamp(u(16.0), frame.size.0 - w - u(16.0));
    frame.fade([x + u(4.0), y + u(8.0), w - u(8.0), h - u(4.0)], 10.0 * s, 14.0 * s, [0; 3], 56);
    frame.fill([x - 1.0, y - 1.0, w + 2.0, h + 2.0], 11.0 * s, ui.line);
    frame.fill([x, y, w, h], 10.0 * s, theme.bg);
    hits.push(([x, y, w, h], Action::Nothing));
    for (i, item) in items.iter().enumerate().skip(first).take(rows) {
        let rect = [x + u(6.0), y + u(6.0) + (i - first) as f32 * u(28.0), w - u(12.0), u(28.0)];
        let mid = rect[1] + u(14.0);
        if i == selected {
            frame.fill(rect, 6.0 * s, ui.pressed);
        } else if contains(rect, mouse) {
            frame.fill(rect, 6.0 * s, ui.bar);
        }
        let icon = match item.kind {
            Kind::Command => "\u{f02da}",
            Kind::Folder => "\u{f024b}",
            Kind::File => "\u{f0214}",
        };
        let color = if i == selected { theme.accent } else { ui.muted };
        frame.label(icon, (x + u(14.0), mid), Medium, 13.0 * s, color, f32::MAX);
        frame.label(&item.text, (x + u(36.0), mid), Medium, 13.0 * s, theme.fg, w - u(52.0));
        hits.push((rect, Action::Suggestion(i)));
    }
    if items.len() > rows {
        let (size, from) = (rows as f32 / items.len() as f32, first as f32 / items.len() as f32);
        let track = h - u(12.0);
        frame.fill([x + w - u(5.0), y + u(6.0) + track * from, u(3.0), track * size], 1.5 * s, ui.pressed);
    }
}

/// The search box in the top right corner of a pane.
pub fn search(
    frame: &mut Frame,
    area: Rect,
    search: &Search,
    theme: &Theme,
    s: f32,
    mouse: (f32, f32),
    hits: &mut Vec<(Rect, Action)>,
) {
    let ui = theme.ui();
    let u = |v: f32| (v * s).round();
    let w = u(420.0).min(area[2] - u(16.0));
    let [x, y, w, h] = [area[0] + area[2] - w - u(8.0), area[1] + u(8.0), w, u(40.0)];
    frame.fade([x, y + u(4.0), w, h], 10.0 * s, 12.0 * s, [0; 3], 60);
    frame.fill([x - 1.0, y - 1.0, w + 2.0, h + 2.0], 11.0 * s, ui.line);
    frame.fill([x, y, w, h], 10.0 * s, theme.bg);
    hits.push(([x, y, w, h], Action::Nothing));
    let mid = y + u(20.0);

    let mut right = x + w - u(6.0);
    let mut button = |frame: &mut Frame, what: Result<char, &str>, on: bool, action: Find| {
        right -= u(28.0);
        let rect = [right, mid - u(13.0), u(26.0), u(26.0)];
        let hover = contains(rect, mouse);
        if on || hover {
            frame.fill(rect, 6.0 * s, if on { theme.accent } else { ui.hover });
        }
        let color = if on { ui.on_accent } else { ui.muted };
        match what {
            Ok(icon) => frame.icon(icon, right + u(13.0), mid, 16.0 * s, color),
            Err(text) => {
                let w = frame.label_width(text, SemiBold, 12.0 * s);
                frame.label(text, (right + u(13.0) - w / 2.0, mid), SemiBold, 12.0 * s, color, f32::MAX);
            }
        }
        hits.push((rect, Action::Find(action)));
        right
    };
    button(frame, Ok(icon::CLOSE), false, Find::Close);
    button(frame, Ok(icon::DOWN), false, Find::Down);
    button(frame, Ok(icon::UP), false, Find::Up);
    button(frame, Err(".*"), search.regex, Find::Regex);
    let right = button(frame, Err("Aa"), search.case, Find::Case);

    let status = search.status();
    let status_w = frame.label_width(&status, Medium, 12.0 * s);
    let bad = search.hits.is_empty() && !status.is_empty();
    let at = right - u(8.0) - status_w;
    frame.label(&status, (at, mid), Medium, 12.0 * s, if bad { ui.danger } else { ui.muted }, f32::MAX);
    frame.icon(icon::SEARCH, x + u(20.0), mid, 15.0 * s, theme.accent);
    let (left, room) = (x + u(36.0), at - x - u(48.0));
    // The end of a long query is what is being typed.
    let mut query = search.query.as_str();
    while frame.label_width(query, Medium, 13.0 * s) > room && !query.is_empty() {
        query = &query[query.chars().next().map_or(0, char::len_utf8)..];
    }
    let end = if search.query.is_empty() {
        frame.label("Search", (left, mid), Medium, 13.0 * s, ui.muted, room);
        left
    } else {
        frame.label(query, (left, mid), Medium, 13.0 * s, theme.fg, f32::MAX)
    };
    frame.fill([end + 1.0, mid - u(8.0), (1.5 * s).round(), u(16.0)], 0.0, theme.accent);
}

pub fn recording(frame: &mut Frame, time: std::time::Duration, keys: &str, theme: &Theme, s: f32) {
    let ui = theme.ui();
    let u = |v: f32| (v * s).round();
    let text = format!("{}:{:02}  {keys} to stop", time.as_secs() / 60, time.as_secs() % 60);
    let w = frame.label_width(&text, Medium, 12.0 * s) + u(34.0);
    let mid = frame.size.1 - (STATUS * s / 2.0).round();
    let x = ((frame.size.0 - w) / 2.0).round();
    frame.fill([x, mid - u(11.0), w, u(22.0)], 11.0 * s, ui.danger_bg);
    frame.fill([x + u(10.0), mid - u(4.0), u(8.0), u(8.0)], 4.0 * s, ui.danger);
    frame.label(&text, (x + u(24.0), mid), Medium, 12.0 * s, ui.danger, f32::MAX);
}

pub fn palette_rows(height: f32, scale: f32) -> usize {
    ((height / scale - 96.0 - 46.0 - 40.0) / 41.0).clamp(1.0, 10.0) as usize
}

fn draw_palette(
    frame: &mut Frame,
    view: &View,
    palette: &Palette,
    theme: &Theme,
    ui: &Ui,
    hits: &mut Vec<(Rect, Action)>,
) {
    let s = view.scale;
    let u = |v: f32| (v * s).round();
    let (width, height) = frame.size;
    frame.fade([0.0, 0.0, width, height], 0.0, 0.0, mix(theme.fg, [0, 0, 0], 0.5), 51);
    hits.push(([0.0, 0.0, width, height], Action::Dismiss));

    let rows = palette_rows(height, s);
    let first = palette.selected.saturating_sub(rows - 1);
    let shown = palette.entries.len().clamp(1, rows);
    let w = u(512.0).min(width - u(32.0));
    let h = u(46.0) + u(16.0) + shown as f32 * u(37.0) + (shown - 1) as f32 * u(4.0);
    let (x, y) = (((width - w) / 2.0).round(), u(96.0).min((height - h).max(0.0)));
    frame.fade([x + u(12.0), y + u(24.0), w - u(24.0), h - u(12.0)], 12.0 * s, 24.0 * s, [0, 0, 0], 60);
    frame.fill([x - 1.0, y - 1.0, w + 2.0, h + 2.0], 13.0 * s, ui.line);
    frame.fill([x, y, w, h], 12.0 * s, theme.bg);
    hits.push(([x, y, w, h], Action::Nothing));

    let mid = y + u(22.0);
    frame.icon(icon::SEARCH, x + u(25.0), mid, 18.0 * s, theme.accent);
    let (text_x, room) = (x + u(42.0), w - u(100.0));
    let end = if palette.query.is_empty() {
        frame.label(palette.hint, (text_x, mid), Medium, 14.0 * s, ui.muted, room);
        text_x - 1.0
    } else {
        frame.label(&palette.query, (text_x, mid), Medium, 14.0 * s, theme.fg, room)
    };
    frame.fill([end + 1.0, mid - u(9.0), (1.5 * s).round(), u(18.0)], 0.0, theme.accent);
    let esc = frame.label_width("Esc", Medium, 11.0 * s) + u(8.0);
    frame.fill([x + w - u(16.0) - esc, mid - u(9.0), esc, u(18.0)], 4.0 * s, ui.raised);
    frame.label("Esc", (x + w - u(12.0) - esc, mid), Medium, 11.0 * s, ui.muted, f32::MAX);
    frame.fill([x, y + u(45.0), w, 1.0], 0.0, ui.line);

    let mut top = y + u(54.0);
    if palette.entries.is_empty() {
        frame.label("Nothing matches", (x + u(20.0), top + u(18.0)), Medium, 14.0 * s, ui.muted, w - u(40.0));
    }
    for (i, (icon, name, keys)) in palette.entries.iter().enumerate().skip(first).take(rows) {
        let rect = [x + u(8.0), top, w - u(16.0), u(37.0)];
        let mid = top + u(18.0);
        let selected = i == palette.selected;
        if selected {
            frame.fill(rect, 8.0 * s, ui.bar);
        }
        frame.icon(*icon, x + u(28.0), mid, 16.0 * s, if selected { theme.accent } else { ui.muted });
        let keys_w = frame.label_width(keys, Medium, 12.0 * s);
        let right = x + w - u(20.0) - keys_w;
        frame.label(name, (x + u(44.0), mid), Medium, 14.0 * s, theme.fg, right - x - u(56.0));
        frame.label(keys, (right, mid), Medium, 12.0 * s, ui.muted, f32::MAX);
        hits.push((rect, Action::Entry(i)));
        top += u(41.0);
    }
}
