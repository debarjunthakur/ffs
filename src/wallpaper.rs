use std::path::PathBuf;

use image::{DynamicImage, GenericImageView, Rgba, RgbaImage, imageops::FilterType};
use serde::{Deserialize, Serialize};

use crate::theme::{Rgb, Theme};

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Wallpaper {
    pub image: String,
    pub style: Look,
    pub transparency: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Look {
    Image,
    Ascii,
    AsciiTheme,
}

impl Default for Wallpaper {
    fn default() -> Self {
        Self { image: String::new(), style: Look::Image, transparency: 70 }
    }
}

pub fn load(wallpaper: &Wallpaper, theme: &Theme) -> Result<RgbaImage, String> {
    let path = match wallpaper.image.strip_prefix('~').filter(|rest| rest.starts_with(['/', '\\'])) {
        _ if wallpaper.image == "desktop" => {
            crate::platform::desktop_picture().ok_or("The desktop has no picture that ffs can find.")?
        }
        Some(rest) => dirs::home_dir().unwrap_or_default().join(&rest[1..]),
        None => PathBuf::from(&wallpaper.image),
    };
    let problem = |e: &dyn std::fmt::Display| format!("Wallpaper {}: {e}", path.display());
    let reader = image::ImageReader::open(&path).and_then(|r| r.with_guessed_format()).map_err(|e| problem(&e))?;
    let picture = reader.decode().map_err(|e| problem(&e))?;
    Ok(match wallpaper.style {
        Look::Image if picture.width().max(picture.height()) > 2560 => {
            picture.resize(2560, 2560, FilterType::Triangle).into_rgba8()
        }
        Look::Image => picture.into_rgba8(),
        Look::Ascii => ascii(&picture, None, theme.is_light()),
        Look::AsciiTheme => ascii(&picture, Some(theme.accent), theme.is_light()),
    })
}

pub fn logo(px: u32) -> RgbaImage {
    let picture = image::load_from_memory(include_bytes!("../public/ffs-256.png")).expect("our own picture");
    picture.resize_exact(px, px, FilterType::Lanczos3).into_rgba8()
}

const COLUMNS: u32 = 160;
const CELL: (u32, u32) = (12, 16);

const GLYPHS: [[u8; 7]; 10] = [
    [0; 7],
    [0, 0, 0, 0, 0, 0b01100, 0b01100],
    [0, 0b01100, 0b01100, 0, 0b01100, 0b01100, 0],
    [0, 0, 0, 0b11111, 0, 0, 0],
    [0, 0, 0b11111, 0, 0b11111, 0, 0],
    [0, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0],
    [0, 0b10101, 0b01110, 0b11111, 0b01110, 0b10101, 0],
    [0b01010, 0b01010, 0b11111, 0b01010, 0b11111, 0b01010, 0b01010],
    [0b11001, 0b11010, 0b00010, 0b00100, 0b01000, 0b01011, 0b10011],
    [0b01110, 0b10001, 0b10111, 0b10101, 0b10111, 0b10000, 0b01110],
];

fn ascii(picture: &DynamicImage, tint: Option<Rgb>, light: bool) -> RgbaImage {
    let (w, h) = picture.dimensions();
    let rows = ((COLUMNS * CELL.0) as f32 * h as f32 / w as f32 / CELL.1 as f32).round().clamp(1.0, 240.0) as u32;
    let small = picture.resize_exact(COLUMNS, rows, FilterType::Triangle).into_rgba8();
    let mut art = RgbaImage::new(COLUMNS * CELL.0, rows * CELL.1);
    for (column, row, &Rgba([r, g, b, a])) in small.enumerate_pixels() {
        let bright = (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / 255.0;
        let dense = if light { 1.0 - bright } else { bright } * a as f32 / 255.0;
        let glyph = GLYPHS[(dense * (GLYPHS.len() - 1) as f32).round() as usize];
        let [r, g, b] = tint.unwrap_or([r, g, b]);
        for (y, line) in glyph.iter().enumerate() {
            for x in (0..5).filter(|x| line & (0b10000 >> x) != 0) {
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let at = (column * CELL.0 + 1 + 2 * x + dx, row * CELL.1 + 1 + 2 * y as u32 + dy);
                    art.put_pixel(at.0, at.1, Rgba([r, g, b, 255]));
                }
            }
        }
    }
    art
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_art_is_dense_where_the_picture_stands_out() {
        let picture = DynamicImage::from(RgbaImage::from_fn(320, 160, |x, _| {
            Rgba(if x < 160 { [0, 0, 0, 255] } else { [255, 255, 255, 255] })
        }));
        let drawn = |art: &RgbaImage, right: bool| {
            art.enumerate_pixels().filter(|(x, _, p)| (*x >= art.width() / 2) == right && p[3] > 0).count()
        };
        let dark = ascii(&picture, None, false);
        assert_eq!(dark.dimensions(), (1920, 960));
        assert!(drawn(&dark, false) < drawn(&dark, true) / 20);
        let light = ascii(&picture, Some([1, 2, 3]), true);
        assert!(drawn(&light, true) < drawn(&light, false) / 20);
        assert!(light.pixels().any(|p| *p == Rgba([1, 2, 3, 255])));
    }

    #[test]
    fn a_missing_picture_is_reported() {
        let w = Wallpaper { image: "no/such.png".into(), ..Default::default() };
        assert!(load(&w, Theme::find("ffs").unwrap()).unwrap_err().contains("such.png"));
    }
}
