use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use fontdb::{Database, Family, Query, Stretch, Style, Weight};
use swash::scale::image::{Content, Image};
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::zeno::Format;
use swash::{CacheKey, FontRef};

static SYSTEM: LazyLock<Database> = LazyLock::new(|| {
    let mut db = Database::new();
    db.load_system_fonts();
    db
});

pub fn warm_up() {
    std::thread::spawn(|| LazyLock::force(&SYSTEM));
}

const EMOJI: &[&str] = &["Segoe UI Emoji", "Apple Color Emoji", "Noto Color Emoji"];
const TEXT: &[&str] = &[
    "Cascadia Mono",
    "Consolas",
    "Menlo",
    "DejaVu Sans Mono",
    "Segoe UI Symbol",
    "Apple Symbols",
    "Microsoft YaHei",
    "Yu Gothic",
    "Malgun Gothic",
    "PingFang SC",
    "Hiragino Sans",
    "Apple SD Gothic Neo",
    "Noto Sans CJK SC",
    "Segoe UI",
];

#[derive(Clone)]
struct Face {
    data: Arc<[u8]>,
    offset: u32,
    key: CacheKey,
}

impl Face {
    fn new(data: &[u8], index: usize) -> Option<Self> {
        let font = FontRef::from_index(data, index)?;
        Some(Self { offset: font.offset, key: font.key, data: data.into() })
    }

    fn installed(id: fontdb::ID) -> Option<Self> {
        SYSTEM.with_face_data(id, |data, index| Self::new(data, index as usize))?
    }

    fn font(&self) -> FontRef<'_> {
        FontRef { data: &self.data, offset: self.offset, key: self.key }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Variant {
    pub bold: bool,
    pub italic: bool,
}

pub const PLAIN: Variant = Variant { bold: false, italic: false };

pub fn families() -> Vec<String> {
    let names = SYSTEM.faces().filter(|f| f.monospaced).filter_map(|f| f.families.first().map(|f| f.0.clone()));
    names.collect::<std::collections::BTreeSet<_>>().into_iter().collect()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cell {
    pub w: f32,
    pub h: f32,
    pub baseline: f32,
    pub glyph_h: f32,
    pub stroke: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UiFont {
    Medium,
    SemiBold,
    Icons,
}

pub struct Fonts {
    faces: [Face; 4],
    ui: [Face; 3],
    symbols: Face,
    fallbacks: HashMap<char, Option<Face>>,
    scaler: ScaleContext,
}

impl Fonts {
    pub fn new(family: &str) -> (Self, Option<String>) {
        let bundled = || {
            [
                &include_bytes!("../assets/fonts/SplineSansMono-Regular.ttf")[..],
                include_bytes!("../assets/fonts/SplineSansMono-SemiBold.ttf"),
                include_bytes!("../assets/fonts/SplineSansMono-Italic.ttf"),
                include_bytes!("../assets/fonts/SplineSansMono-SemiBoldItalic.ttf"),
            ]
            .map(|data| Face::new(data, 0).expect("bundled font"))
        };
        let installed = |bold, italic| {
            let id = SYSTEM.query(&Query {
                families: &[Family::Name(family)],
                weight: if bold { Weight::BOLD } else { Weight::NORMAL },
                stretch: Stretch::Normal,
                style: if italic { Style::Italic } else { Style::Normal },
            })?;
            Face::installed(id)
        };
        let mut notice = None;
        let faces = if family.is_empty() {
            bundled()
        } else {
            match (installed(false, false), installed(true, false), installed(false, true), installed(true, true)) {
                (Some(a), Some(b), Some(c), Some(d)) => [a, b, c, d],
                _ => {
                    notice = Some(format!("The font \"{family}\" is not installed. Using Spline Sans Mono."));
                    bundled()
                }
            }
        };
        let ui = [
            &include_bytes!("../assets/fonts/InstrumentSans-Medium.ttf")[..],
            include_bytes!("../assets/fonts/InstrumentSans-SemiBold.ttf"),
            include_bytes!("../assets/fonts/MaterialSymbols-ffs.ttf"),
        ]
        .map(|data| Face::new(data, 0).expect("bundled font"));
        let symbols = include_bytes!("../assets/fonts/SymbolsNerdFontMono-Regular.ttf");
        let fonts = Self {
            faces,
            ui,
            symbols: Face::new(symbols, 0).expect("bundled font"),
            fallbacks: HashMap::new(),
            scaler: ScaleContext::new(),
        };
        (fonts, notice)
    }

    pub fn cell(&self, px: f32, line_height: f32) -> Cell {
        let font = self.faces[0].font();
        let m = font.metrics(&[]).scale(px);
        let w = font.glyph_metrics(&[]).scale(px).advance_width(font.charmap().map('M'));
        let natural = m.ascent + m.descent + m.leading;
        let h = (px * line_height).round().max(1.0);
        Cell {
            w: w.round().max(1.0),
            h,
            baseline: ((h - natural) / 2.0 + m.leading / 2.0 + m.ascent).round(),
            glyph_h: (px * 0.95).round(),
            stroke: m.stroke_size.round().max(1.0),
        }
    }

    pub fn ui_advance(&self, c: char, font: UiFont, px: f32) -> Option<f32> {
        let font = self.ui[font as usize].font();
        let glyph = font.charmap().map(c);
        (glyph != 0).then(|| font.glyph_metrics(&[]).scale(px).advance_width(glyph))
    }

    pub fn ui_raster(&mut self, c: char, font: UiFont, px: f32) -> Option<Image> {
        let font = self.ui[font as usize].font();
        let glyph = font.charmap().map(c);
        let mut scaler = self.scaler.builder(font).size(px).build();
        Render::new(&[Source::Outline]).format(Format::Alpha).render(&mut scaler, glyph)
    }

    pub fn raster(&mut self, c: char, variant: Variant, px: f32, cell: Cell, span: u32) -> Option<Image> {
        let room = cell.w * span as f32;
        if let Some(data) = crate::boxdraw::draw(c, room as u32, cell.h as u32) {
            let mut image = Image { content: Content::Mask, data, ..Image::default() };
            image.placement.top = cell.baseline as i32;
            image.placement.width = room as u32;
            image.placement.height = cell.h as u32;
            return Some(image);
        }

        let main = &self.faces[variant.bold as usize + 2 * variant.italic as usize];
        let is_main = span == 1 && main.font().charmap().map(c) != 0;
        let face = if is_main {
            main.clone()
        } else if span == 1 && self.symbols.font().charmap().map(c) != 0 {
            self.symbols.clone()
        } else {
            let main = main.clone();
            self.fallbacks.entry(c).or_insert_with(|| find_installed(c, span)).clone().unwrap_or(main)
        };

        let font = face.font();
        let glyph = font.charmap().map(c);
        let mut px = px;
        if !is_main {
            let advance = font.glyph_metrics(&[]).scale(px).advance_width(glyph);
            if advance > room {
                px *= room / advance;
            }
        }
        let mut scaler = self.scaler.builder(font).size(px).hint(true).build();
        Render::new(&[Source::ColorOutline(0), Source::ColorBitmap(StrikeWith::BestFit), Source::Outline])
            .format(Format::Alpha)
            .render(&mut scaler, glyph)
    }
}

fn find_installed(c: char, span: u32) -> Option<Face> {
    let has = |id| {
        SYSTEM
            .with_face_data(id, |data, i| {
                FontRef::from_index(data, i as usize).is_some_and(|f| f.charmap().map(c) != 0)
            })
            .unwrap_or(false)
    };
    let preferred = if span == 2 { [EMOJI, TEXT] } else { [TEXT, EMOJI] };
    let named = preferred
        .into_iter()
        .flatten()
        .filter_map(|name| SYSTEM.query(&Query { families: &[Family::Name(name)], ..Query::default() }));
    let id = named.chain(SYSTEM.faces().map(|f| f.id)).find(|&id| has(id))?;
    Face::installed(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_fonts_cover_text_and_prompt_icons() {
        let (mut fonts, notice) = Fonts::new("");
        assert!(notice.is_none());
        let cell = fonts.cell(16.0, 1.7);
        assert!(cell.w >= 8.0 && cell.h > cell.baseline && cell.baseline > 0.0, "{cell:?}");
        for c in ['g', '\u{e0a0}', '\u{f09b}', '\u{f07b}'] {
            let image = fonts.raster(c, PLAIN, 16.0, cell, 1).unwrap();
            assert!(image.data.iter().any(|&p| p > 128), "{c:?} is blank");
            assert!(image.placement.width as f32 <= cell.w + 2.0, "{c:?} is too wide");
        }
    }

    #[test]
    fn unknown_family_falls_back() {
        assert!(Fonts::new("No Such Font 123").1.unwrap().contains("not installed"));
    }
}
