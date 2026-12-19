use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::command::Keys;
use crate::complete::Suggestions;
use crate::fx::{self, Animations};
use crate::packs;
use crate::record::Recording;
use crate::theme::{THEMES, Theme};
use crate::wallpaper::Wallpaper;

/// Where commands are typed: in a box of their own, or after the prompt of the shell.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Input {
    Bottom,
    Inline,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub theme: String,
    pub input: Input,
    pub scrollback: usize,
    pub padding: f32,
    pub background: bool,
    pub prewarm: bool,
    pub notifications: bool,
    pub shell_integration: bool,
    pub cursor_blink: bool,
    pub opacity: u8,
    pub blur: bool,
    pub suggestions: Suggestions,
    pub recording: Recording,
    pub animations: Animations,
    pub wallpaper: Wallpaper,
    pub font: Font,
    pub keys: Keys,
    pub shell: Option<Shell>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Font {
    pub family: String,
    pub size: f32,
    pub line_height: f32,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Shell {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: "ffs".into(),
            input: Input::Bottom,
            scrollback: 10_000,
            padding: 24.0,
            background: true,
            prewarm: true,
            notifications: true,
            shell_integration: true,
            cursor_blink: true,
            opacity: 100,
            blur: false,
            suggestions: Suggestions::Ghost,
            recording: Recording::default(),
            animations: Animations::default(),
            wallpaper: Wallpaper::default(),
            font: Font::default(),
            keys: Keys::new(),
            shell: None,
        }
    }
}

impl Default for Font {
    fn default() -> Self {
        Self { family: String::new(), size: 13.0, line_height: 1.7 }
    }
}

impl Config {
    pub fn path() -> Option<PathBuf> {
        if let Some(path) = std::env::var_os("FFS_CONFIG") {
            return Some(path.into());
        }
        Some(dirs::config_dir()?.join("ffs").join("ffs.toml"))
    }

    pub fn data_dir() -> Option<PathBuf> {
        match std::env::var_os("FFS_CONFIG") {
            Some(path) => PathBuf::from(path).parent().map(Into::into),
            None => Some(dirs::data_local_dir()?.join("ffs")),
        }
    }

    pub fn load() -> Result<Self, String> {
        packs::load();
        let Some(path) = Self::path() else { return Ok(Self::default()) };
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("ffs.toml: {e}")),
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|e| {
            let line = e.span().map_or(1, |s| text[..s.start].matches('\n').count() + 1);
            format!("ffs.toml line {line}: {}", e.message())
        })?;
        if Theme::find(&config.theme).is_none() {
            return Err(format!("ffs.toml: there is no theme named \"{}\"", config.theme));
        }
        for (name, value, min, max) in [
            ("font.size", config.font.size, 6.0, 96.0),
            ("font.line_height", config.font.line_height, 0.8, 3.0),
            ("padding", config.padding, 0.0, 200.0),
            ("scrollback", config.scrollback as f32, 0.0, 1_000_000.0),
            ("opacity", config.opacity as f32, 10.0, 100.0),
            ("wallpaper.transparency", config.wallpaper.transparency as f32, 0.0, 100.0),
            ("animations.speed", config.animations.speed, 0.25, 4.0),
        ] {
            if !(min..=max).contains(&value) {
                return Err(format!("ffs.toml: {name} must be from {min} to {max}"));
            }
        }
        let moves = &config.animations;
        for (name, style, allowed) in [
            ("typing", moves.typing, fx::TYPING),
            ("backspace", moves.backspace, fx::BACKSPACE),
            ("completion", moves.completion, fx::COMPLETION),
            ("history", moves.history, fx::HISTORY),
        ] {
            if !allowed.contains(&style) && !matches!(style, fx::Style::Pack(_)) {
                let names: Vec<_> = allowed.iter().map(|s| s.name()).collect();
                return Err(format!("ffs.toml: animations.{name} must be one of {}", names.join(", ")));
            }
        }
        crate::settings::check_keys(&config.keys)?;
        Ok(config)
    }

    pub fn boxed(&self) -> bool {
        self.input == Input::Bottom && self.shell_integration
    }

    pub fn theme(&self) -> &'static Theme {
        // The pack may have been removed since.
        // The pack may have been removed since.
        Theme::find(&self.theme).unwrap_or(&THEMES[0])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_files_keep_defaults() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
        let c = Config::parse("theme = \"nord\"\n[font]\nsize = 14\n[shell]\nprogram = \"fish\"").unwrap();
        assert_eq!((c.theme.as_str(), c.font.size, c.font.line_height), ("nord", 14.0, 1.7));
        assert_eq!(c.shell.unwrap(), Shell { program: "fish".into(), args: vec![] });
        Config::default().theme();
    }

    #[test]
    fn mistakes_are_reported() {
        for (text, want) in [
            ("theme = \"nope\"", "no theme named"),
            ("scrollback = 5\nthemes = \"nord\"", "line 2"),
            ("[font]\nsize = 0", "font.size"),
            ("[font]\nsize = nan", "font.size"),
            ("theme = ", "line 1"),
            ("opacity = 5", "opacity"),
            ("[animations]\ntyping = \"wipe\"", "animations.typing must be one of glitch, blink"),
            ("[animations]\ntyping = \"nope\"", "line 2"),
            ("[wallpaper]\nstyle = \"ascii-art\"", "line 2"),
        ] {
            let e = Config::parse(text).unwrap_err();
            assert!(e.contains(want), "{text:?} gave {e:?}");
        }
    }
}
