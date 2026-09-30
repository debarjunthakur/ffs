use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::{Term, point_to_viewport};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};

use crate::font::Variant;
use crate::gpu::Frame;
use crate::theme::{Rgb, Theme};

const PLAIN: Variant = Variant { bold: false, italic: false };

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

pub fn terminal<T: EventListener>(
    frame: &mut Frame,
    term: &Term<T>,
    theme: &Theme,
    at: (f32, f32),
    focused: bool,
    preedit: &str,
) {
    let content = term.renderable_content();
    let (colors, cell) = (content.colors, frame.cell);
    let default_bg = table_color(NamedColor::Background as usize, colors, theme);
    if default_bg != theme.bg {
        frame.background(0.0, 0.0, frame.size.0, frame.size.1, default_bg);
    }
    let cursor = content.cursor;
    let shape = match cursor.shape {
        CursorShape::Hidden => CursorShape::Hidden,
        _ if !focused => CursorShape::HollowBlock,
        shape => shape,
    };
    let mut cursor_span = 1;

    for item in content.display_iter {
        let flags = item.cell.flags;
        let Some(view) = point_to_viewport(content.display_offset, item.point) else { continue };
        let (x, y) = (at.0 + view.column.0 as f32 * cell.w, at.1 + view.line as f32 * cell.h);
        let span = if flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };

        let mut fg = color(item.cell.fg, colors, theme);
        let mut bg = color(item.cell.bg, colors, theme);
        if flags.contains(Flags::DIM) {
            fg = dim(fg);
        }
        if flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if content.selection.is_some_and(|s| s.contains(item.point)) {
            bg = theme.selection;
        }
        if bg != default_bg {
            frame.background(x, y, cell.w, cell.h, bg);
        }
        if item.point == cursor.point {
            cursor_span = span;
            if shape == CursorShape::Block {
                fg = default_bg;
            }
        }
        if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER | Flags::HIDDEN) {
            continue;
        }

        let variant = Variant { bold: flags.contains(Flags::BOLD), italic: flags.contains(Flags::ITALIC) };
        frame.char(item.cell.c, x, y, fg, variant, span);
        for &mark in item.cell.zerowidth().unwrap_or_default() {
            // Joiners and variation selectors have no glyph.
            if !matches!(mark, '\u{200b}'..='\u{200f}' | '\u{fe00}'..='\u{fe0f}') {
                frame.char(mark, x, y, fg, variant, span);
            }
        }
        if flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT) {
            let under = item.cell.underline_color().map_or(fg, |c| color(c, colors, theme));
            decorate(frame, flags, (x, y), cell.w * span as f32, fg, under);
        }
    }

    let Some(view) =
        point_to_viewport(content.display_offset, cursor.point).filter(|v| v.line < term.screen_lines())
    else {
        return;
    };
    let (mut x, y) = (at.0 + view.column.0 as f32 * cell.w, at.1 + view.line as f32 * cell.h);
    let (h, t) = (cell.h, cell.stroke);

    for c in preedit.chars() {
        // Rough, only used outside the grid.
        let span = if c.is_ascii() { 1 } else { 2 };
        let w = cell.w * span as f32;
        frame.line(x, y, w, h, theme.selection);
        frame.char(c, x, y, theme.fg, PLAIN, span);
        frame.line(x, y + h - t, w, t, theme.accent);
        x += w;
    }
    if !preedit.is_empty() {
        return;
    }

    let w = cell.w * cursor_span as f32;
    let tint = table_color(NamedColor::Cursor as usize, colors, theme);
    match shape {
        CursorShape::Block => frame.background(x, y, w, h, tint),
        CursorShape::Underline => frame.line(x, y + h - 2.0 * t, w, 2.0 * t, tint),
        CursorShape::Beam => frame.line(x, y, 2.0 * t, h, tint),
        CursorShape::HollowBlock => {
            frame.line(x, y, w, t, tint);
            frame.line(x, y + h - t, w, t, tint);
            frame.line(x, y, t, h, tint);
            frame.line(x + w - t, y, t, h, tint);
        }
        CursorShape::Hidden => {}
    }
}

fn decorate(frame: &mut Frame, flags: Flags, (x, y): (f32, f32), w: f32, fg: Rgb, under: Rgb) {
    let (t, h) = (frame.cell.stroke, frame.cell.h);
    let top = (y + frame.cell.baseline + 2.0 * t).min(y + h - t);
    if flags.contains(Flags::STRIKEOUT) {
        frame.line(x, y + (frame.cell.baseline * 0.7).round(), w, t, fg);
    }
    if flags.contains(Flags::DOUBLE_UNDERLINE) {
        frame.line(x, top - 2.0 * t, w, t, under);
        frame.line(x, top, w, t, under);
    } else if flags.contains(Flags::UNDERCURL) {
        let step = (w / 4.0).ceil();
        for i in 0..4 {
            let x0 = x + i as f32 * step;
            let up = if i % 2 == 0 { 0.0 } else { t };
            frame.line(x0, top - up, step.min(x + w - x0).max(0.0), t, under);
        }
    } else if flags.intersects(Flags::DOTTED_UNDERLINE | Flags::DASHED_UNDERLINE) {
        let dash = if flags.contains(Flags::DOTTED_UNDERLINE) { t } else { (w / 3.0).floor().max(t) };
        let mut x0 = x;
        while x0 < x + w {
            frame.line(x0, top, dash.min(x + w - x0), t, under);
            x0 += 2.0 * dash;
        }
    } else if flags.contains(Flags::UNDERLINE) {
        frame.line(x, top, w, t, under);
    }
}

pub fn tabs(frame: &mut Frame, titles: &[&str], active: usize, tab_w: f32, height: f32, theme: &Theme) {
    let cell = frame.cell;
    let strip = [0, 1, 2].map(|i| ((theme.bg[i] as u16 + theme.selection[i] as u16) / 2) as u8);
    frame.background(0.0, 0.0, frame.size.0, height, strip);
    let room = ((tab_w / cell.w) as usize).saturating_sub(2);
    for (i, title) in titles.iter().enumerate() {
        let x = (i as f32 * tab_w).round();
        if i == active {
            frame.background(x, 0.0, tab_w.round(), height, theme.bg);
            frame.line(x, 0.0, tab_w.round(), 2.0 * cell.stroke, theme.accent);
        }
        let color = if i == active { theme.fg } else { theme.dim };
        frame.text(title, x + cell.w, ((height - cell.h) / 2.0).round(), room, color);
    }
}

pub fn notice(frame: &mut Frame, text: &str, theme: &Theme) {
    let cell = frame.cell;
    let h = cell.h + 6.0;
    let y = frame.size.1 - h;
    frame.line(0.0, y, frame.size.0, h, theme.accent);
    let room = ((frame.size.0 / cell.w) as usize).saturating_sub(2);
    frame.text(text, cell.w, y + 3.0, room, theme.bg);
}
