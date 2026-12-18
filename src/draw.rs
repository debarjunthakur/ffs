use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};

use crate::blocks::{self, Blocks, Row};
use crate::font::{PLAIN, UiFont, Variant};
use crate::fx::{Effects, Light, Screen, Shown};
use crate::gpu::{Frame, Rect, wide};
use crate::theme::{Rgb, Theme, Ui};

pub fn table_color(i: usize, changed: &Colors, theme: &Theme) -> Rgb {
    const BG: usize = NamedColor::Background as usize;
    const CURSOR: usize = NamedColor::Cursor as usize;
    const DIM: usize = NamedColor::DimBlack as usize;
    const DIM_END: usize = NamedColor::DimWhite as usize;
    if let Some(c) = changed[i] {
        return [c.r, c.g, c.b];
    }
    match i {
        0..=255 => theme.indexed(i as u8),
        BG => theme.bg,
        CURSOR => theme.accent,
        DIM..=DIM_END => dim(table_color(i - DIM, changed, theme)),
        _ => theme.fg,
    }
}

fn color(c: Color, changed: &Colors, theme: &Theme) -> Rgb {
    match c {
        Color::Spec(c) => [c.r, c.g, c.b],
        Color::Indexed(i) => table_color(i as usize, changed, theme),
        Color::Named(n) => table_color(n as usize, changed, theme),
    }
}

fn dim(c: Rgb) -> Rgb {
    c.map(|v| (v as u16 * 2 / 3) as u8)
}

pub struct Pane<'a, T> {
    pub term: &'a Term<T>,
    pub blocks: &'a Blocks,
    pub rows: &'a [Row],
    pub area: Rect,
    pub at: (f32, f32),
    pub active: bool,
    pub focused: bool,
    pub cursor_on: bool,
    pub preedit: &'a str,
    pub fx: &'a Effects,
    pub scale: f32,
}

pub fn terminal<T: EventListener>(frame: &mut Frame, pane: &Pane<T>, theme: &Theme, ui: &Ui) {
    let Pane { term, blocks, rows, area, at, .. } = *pane;
    let content = term.renderable_content();
    let (colors, cell, grid) = (content.colors, frame.cell, term.grid());
    let default_bg = table_color(NamedColor::Background as usize, colors, theme);
    let own_bg = default_bg == theme.bg;
    frame.base(area, if own_bg && !pane.active { ui.back } else { default_bg });
    let y_of = |i: usize| at.1 + i as f32 * cell.h;
    for (i, row) in rows.iter().enumerate() {
        if row.block.is_some() && row.block == blocks.selected {
            frame.background([area[0], y_of(i), area[2], cell.h], ui.raised);
        }
    }

    let cursor = content.cursor;
    let shape = match cursor.shape {
        CursorShape::Hidden => CursorShape::Hidden,
        _ if !pane.focused => CursorShape::HollowBlock,
        _ if !pane.cursor_on => CursorShape::Hidden,
        shape => shape,
    };
    let mut cursor_span = 1;
    let history = term.history_size();
    let mut moving = pane.fx.letters(history);

    for (i, row) in rows.iter().enumerate() {
        let y = y_of(i);
        for column in 0..term.columns() {
            let item = &grid[row.line][Column(column)];
            let point = Point::new(row.line, Column(column));
            let flags = item.flags;
            let x = at.0 + column as f32 * cell.w;
            let span = if flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
            let (mut fg, mut bg, variant) = look(item, colors, default_bg, theme);
            if content.selection.is_some_and(|s| s.contains(point)) {
                bg = theme.selection;
            }
            if bg != default_bg {
                frame.background([x, y, cell.w, cell.h], bg);
            }
            if point == cursor.point {
                cursor_span = span;
                if shape == CursorShape::Block {
                    fg = default_bg;
                }
            }
            if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER | Flags::HIDDEN) {
                continue;
            }

            match moving.remove(&(row.line.0, column)) {
                Some((was, motion, true))
                    if item.c == ' ' || item.c == was.c || flags.intersects(Flags::DIM | Flags::ITALIC) =>
                {
                    frame.moved(was, (x, y), &motion, ui.alert, pane.scale)
                }
                Some((was, motion, false)) if was.c == item.c => {
                    frame.moved(Shown { color: fg, ..was }, (x, y), &motion, theme.accent, pane.scale);
                }
                _ => frame.char(item.c, x, y, fg, variant, span),
            }
            for &mark in item.zerowidth().unwrap_or_default() {
                // Joiners and variation selectors have no glyph.
                if !matches!(mark, '\u{200b}'..='\u{200f}' | '\u{fe00}'..='\u{fe0f}') {
                    frame.mark(mark, x, y, fg, variant, span);
                }
            }
            if flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT) {
                let under = item.underline_color().map_or(fg, |c| color(c, colors, theme));
                decorate(frame, flags, (x, y), cell.w * span as f32, fg, under);
            }
        }
    }

    lights(frame, pane, history, theme);
    block_marks(frame, pane, theme, ui);

    let Some(i) = rows.iter().position(|r| r.line == cursor.point.line) else { return };
    let (mut x, y) = (at.0 + cursor.point.column.0 as f32 * cell.w, y_of(i));
    let (h, t) = (cell.h, cell.stroke);

    for c in pane.preedit.chars() {
        let span = wide(c);
        let w = cell.w * span as f32;
        frame.fill([x, y, w, h], 0.0, theme.selection);
        frame.char(c, x, y, theme.fg, PLAIN, span);
        frame.fill([x, y + h - t, w, t], 0.0, theme.accent);
        x += w;
    }
    if !pane.preedit.is_empty() {
        return;
    }

    let (top, tall) = ((y + cell.baseline - cell.glyph_h).round(), (cell.glyph_h * 1.25).round());
    let w = cell.w * cursor_span as f32;
    let tint = table_color(NamedColor::Cursor as usize, colors, theme);
    match shape {
        CursorShape::Block => frame.background([x, top, w, tall], tint),
        CursorShape::Underline => frame.fill([x, top + tall - 2.0 * t, w, 2.0 * t], 0.0, tint),
        CursorShape::Beam => frame.fill([x, top, 2.0 * t, tall], 0.0, tint),
        CursorShape::HollowBlock => {
            for side in [[x, top, w, t], [x, top + tall - t, w, t], [x, top, t, tall], [x + w - t, top, t, tall]] {
                frame.fill(side, 0.0, tint);
            }
        }
        CursorShape::Hidden => {}
    }
}

pub fn suggestion<T: EventListener>(
    frame: &mut Frame,
    pane: &Pane<T>,
    text: &str,
    room: usize,
    key: Option<f32>,
    theme: &Theme,
) {
    let cursor = pane.term.renderable_content().cursor;
    let Some(row) = pane.rows.iter().position(|r| r.line == cursor.point.line) else { return };
    let cell = frame.cell;
    let (x, y) = (pane.at.0 + cursor.point.column.0 as f32 * cell.w, pane.at.1 + row as f32 * cell.h);
    let grey = crate::theme::mix(theme.bg, theme.fg, 0.5);
    let solid = pane.focused && pane.cursor_on && cursor.shape == CursorShape::Block;
    let mut at = 0;
    for (i, c) in text.chars().enumerate() {
        let span = wide(c) as usize;
        if at + span >= room {
            break;
        }
        let color = if i == 0 && solid { theme.bg } else { grey };
        frame.char(c, x + at as f32 * cell.w, y, color, PLAIN, span as u32);
        at += span;
    }
    if let Some(strength) = key.filter(|_| at + 5 < room) {
        let (s, ui) = (pane.scale, theme.ui());
        let rect = [x + (at as f32 + 1.0) * cell.w, y + cell.h / 2.0 - 9.0 * s, 26.0 * s, 18.0 * s];
        frame.fill(rect, 5.0 * s, crate::theme::mix(ui.raised, theme.accent, strength));
        let color = crate::theme::mix(ui.muted, ui.on_accent, strength);
        frame.label("→", (rect[0] + 7.0 * s, y + cell.h / 2.0), UiFont::Medium, 12.0 * s, color, f32::MAX);
    }
}

fn look(item: &Cell, colors: &Colors, default_bg: Rgb, theme: &Theme) -> (Rgb, Rgb, Variant) {
    let flags = item.flags;
    let mut variant = Variant { bold: flags.contains(Flags::BOLD), italic: flags.contains(Flags::ITALIC) };
    let mut fg = color(item.fg, colors, theme);
    let mut bg = color(item.bg, colors, theme);
    if item.extra.is_some() && item.fg == Color::Named(NamedColor::Foreground) && blocks::is_prompt(item) {
        fg = theme.accent;
        variant.bold = true;
    } else if item.fg == Color::Named(NamedColor::Foreground) && bg != default_bg {
        fg = theme.text_on(bg);
    }
    if flags.contains(Flags::DIM) {
        fg = dim(fg);
    }
    if flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
    }
    (fg, bg, variant)
}

pub fn screen<T: EventListener>(term: &Term<T>, theme: &Theme, at_prompt: bool) -> Screen {
    let content = term.renderable_content();
    let (grid, columns) = (term.grid(), term.columns());
    let default_bg = table_color(NamedColor::Background as usize, content.colors, theme);
    let mut cells = Vec::with_capacity(columns * term.screen_lines());
    let mut prompt = None;
    for line in 0..term.screen_lines() {
        for column in 0..columns {
            let item = &grid[Line(line as i32)][Column(column)];
            if at_prompt && item.extra.is_some() && blocks::is_prompt(item) {
                prompt = Some(cells.len());
            }
            let hidden = item.flags.contains(Flags::HIDDEN);
            let spacer = item.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER);
            let (color, _, variant) = look(item, content.colors, default_bg, theme);
            let c = if spacer {
                '\0'
            } else if hidden {
                ' '
            } else {
                item.c
            };
            cells.push(Shown { c, color, variant, span: if item.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 } });
        }
    }
    let at = grid.cursor.point;
    let cursor = at.line.0 as usize * columns + at.column.0;
    Screen {
        cells,
        columns,
        history: term.history_size(),
        alternate: term.mode().contains(TermMode::ALT_SCREEN),
        cursor,
        cursor_visible: content.cursor.shape != CursorShape::Hidden,
        input: prompt.map(|p| p + 1).filter(|&p| p <= cursor),
    }
}

fn lights<T>(frame: &mut Frame, pane: &Pane<T>, history: usize, theme: &Theme) {
    let (cell, at, s) = (frame.cell, pane.at, pane.scale);
    for light in pane.fx.lights(history) {
        match light {
            Light::Spot { x, y, radius, hot, alpha } => {
                let line = y.floor() as i32;
                let Some(row) = pane.rows.iter().position(|r| r.line.0 == line) else { continue };
                let y = row as f32 + y.rem_euclid(1.0);
                let color = if hot { theme.ansi[1] } else { theme.accent };
                frame.glow(at.0 + x * cell.w, at.1 + y * cell.h, radius * s, color, alpha);
            }
            Light::Cell { line, column, alpha } => {
                let Some(row) = pane.rows.iter().position(|r| r.line.0 == line) else { continue };
                let rect = [at.0 + column as f32 * cell.w, at.1 + row as f32 * cell.h, cell.w, cell.h];
                frame.shine(rect, theme.accent, alpha);
            }
        }
    }
}

fn block_marks<T: EventListener>(frame: &mut Frame, pane: &Pane<T>, theme: &Theme, ui: &Ui) {
    let Pane { term, blocks, rows, at, scale: s, .. } = *pane;
    let cell = frame.cell;
    let cursor_line = term.grid().cursor.point.line;
    let mut i = 0;
    while i < rows.len() {
        let id = rows[i].block;
        let len = rows[i..].iter().take_while(|r| r.block == id).count();
        let block = id.and_then(|id| blocks.get(id));
        if let Some(block) = block.filter(|b| b.running() || b.took.is_some()) {
            let color = match () {
                _ if block.failed() => ui.alert,
                _ if block.running() => theme.accent,
                _ => ui.line,
            };
            let used = rows[i..i + len].iter().take_while(|r| !block.running() || r.line <= cursor_line).count();
            let (y, h) = (at.1 + i as f32 * cell.h, used as f32 * cell.h);
            frame.fill([at.0 - 13.0 * s, y + 3.0 * s, (3.0 * s).round(), h - 6.0 * s], 1.5 * s, color);

            let head = &rows[i];
            if head.head && block.took.is_some() {
                let mut parts = Vec::new();
                if head.hidden > 0 {
                    parts.push(format!("{} {} hidden", head.hidden, if head.hidden == 1 { "line" } else { "lines" }));
                }
                if let Some(code) = block.exit.filter(|&code| code != 0) {
                    parts.push(format!("exit {code}"));
                }
                parts.extend(block.took.map(blocks::time));
                let px = 12.0 * s;
                let line = &term.grid()[head.line];
                let fits = |text: &String| {
                    let cells = (frame.label_width(text, UiFont::Medium, px) / cell.w).ceil() as usize + 1;
                    let first = term.columns().saturating_sub(cells);
                    first > 0 && (first..term.columns()).all(|c| line[Column(c)].c == ' ')
                };
                if let Some(text) = [parts.join(" · "), parts.swap_remove(0)].into_iter().find(fits) {
                    let w = frame.label_width(&text, UiFont::Medium, px);
                    let right = at.0 + term.columns() as f32 * cell.w;
                    let color = if block.failed() { ui.alert } else { theme.dim };
                    let y = at.1 + (i as f32 + 0.5) * cell.h;
                    frame.label(&text, (right - w, y), UiFont::Medium, px, color, f32::MAX);
                }
            }
        }
        i += len;
    }
}

fn decorate(frame: &mut Frame, flags: Flags, (x, y): (f32, f32), w: f32, fg: Rgb, under: Rgb) {
    let (t, h) = (frame.cell.stroke, frame.cell.h);
    let top = (y + frame.cell.baseline + 2.0 * t).min(y + h - t);
    if flags.contains(Flags::STRIKEOUT) {
        frame.fill([x, y + frame.cell.baseline - (frame.cell.glyph_h * 0.35).round(), w, t], 0.0, fg);
    }
    if flags.contains(Flags::DOUBLE_UNDERLINE) {
        frame.fill([x, top - 2.0 * t, w, t], 0.0, under);
        frame.fill([x, top, w, t], 0.0, under);
    } else if flags.contains(Flags::UNDERCURL) {
        let step = (w / 4.0).ceil();
        for i in 0..4 {
            let x0 = x + i as f32 * step;
            let up = if i % 2 == 0 { 0.0 } else { t };
            frame.fill([x0, top - up, step.min(x + w - x0).max(0.0), t], 0.0, under);
        }
    } else if flags.intersects(Flags::DOTTED_UNDERLINE | Flags::DASHED_UNDERLINE) {
        let dash = if flags.contains(Flags::DOTTED_UNDERLINE) { t } else { (w / 3.0).floor().max(t) };
        let mut x0 = x;
        while x0 < x + w {
            frame.fill([x0, top, dash.min(x + w - x0), t], 0.0, under);
            x0 += 2.0 * dash;
        }
    } else if flags.contains(Flags::UNDERLINE) {
        frame.fill([x, top, w, t], 0.0, under);
    }
}
