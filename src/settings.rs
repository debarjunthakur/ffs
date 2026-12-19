use std::path::Path;

use toml_edit::{DocumentMut, Item, Table, Value};

use crate::command::{self, Keys};
use crate::config::Config;
use crate::font::PLAIN;
use crate::font::UiFont::{Medium, SemiBold};
use crate::fx::{self, Effects, Style};
use crate::gpu::{Frame, Rect};
use crate::packs;
use crate::theme::{THEMES, Theme};
use crate::ui::{Action, contains, icon};

pub enum Kind {
    Switch,
    Number(f64, f64, f64, &'static str),
    Style(&'static [Style]),
    Choice(&'static [&'static str]),
    Theme,
    Font,
    Picture,
}

pub struct Setting {
    pub name: &'static str,
    path: &'static [&'static str],
    label: &'static str,
    pub kind: Kind,
}

const fn setting(name: &'static str, path: &'static [&'static str], label: &'static str, kind: Kind) -> Setting {
    Setting { name, path, label, kind }
}

use Kind::*;

static SETTINGS: [Setting; 27] = [
    setting("theme", &["theme"], "Theme", Kind::Theme),
    setting("input", &["input"], "Type commands", Choice(&["bottom", "inline"])),
    setting("opacity", &["opacity"], "Opacity", Number(10.0, 100.0, 5.0, "%")),
    setting("blur", &["blur"], "Blur what shows through", Switch),
    setting("font", &["font", "family"], "Font", Kind::Font),
    setting("size", &["font", "size"], "Text size", Number(6.0, 40.0, 1.0, " px")),
    setting("line-height", &["font", "line_height"], "Line height", Number(1.0, 2.5, 0.1, "×")),
    setting("padding", &["padding"], "Space around the text", Number(0.0, 60.0, 4.0, " px")),
    setting("cursor-blink", &["cursor_blink"], "Blinking cursor", Switch),
    setting("wallpaper", &["wallpaper", "image"], "Picture", Picture),
    setting("wallpaper-style", &["wallpaper", "style"], "Show it as", Choice(&["image", "ascii", "ascii-theme"])),
    setting("transparency", &["wallpaper", "transparency"], "Transparency", Number(0.0, 100.0, 5.0, "%")),
    setting("animations", &["animations", "enabled"], "Animations", Switch),
    setting("speed", &["animations", "speed"], "Speed", Number(0.25, 4.0, 0.25, "×")),
    setting("typing", &["animations", "typing"], "Typing", Kind::Style(fx::TYPING)),
    setting("backspace", &["animations", "backspace"], "Deleting", Kind::Style(fx::BACKSPACE)),
    setting("completion", &["animations", "completion"], "Tab completion", Kind::Style(fx::COMPLETION)),
    setting("history", &["animations", "history"], "History (Up and Down)", Kind::Style(fx::HISTORY)),
    setting("submit", &["animations", "submit"], "Fade the command on Enter", Switch),
    setting("reveal", &["animations", "reveal"], "Fade in output", Switch),
    setting("power", &["animations", "power"], "Sparks and cursor trail", Switch),
    setting("suggestions", &["suggestions"], "Suggest commands", Choice(&["ghost", "keycap", "off"])),
    setting("recording", &["recording", "format"], "Record to", Choice(&["gif", "mp4"])),
    setting("scrollback", &["scrollback"], "Lines to scroll back", Number(0.0, 100_000.0, 1000.0, "")),
    setting("background", &["background"], "Keep running for a fast next start", Switch),
    setting("prewarm", &["prewarm"], "Keep a shell ready for the next tab", Switch),
    setting("notifications", &["notifications"], "Notifications", Switch),
];

fn themes() -> impl Iterator<Item = &'static Theme> {
    THEMES.iter().chain(packs::themes())
}

pub fn find(name: &str) -> Option<&'static Setting> {
    let name = match name {
        "delete" => "backspace",
        "tab" => "completion",
        name => name,
    };
    SETTINGS.iter().find(|s| s.name == name)
}

impl Setting {
    pub fn read(&self, config: &Config) -> String {
        if self.name == "animations" {
            return if config.animations.on() { "on" } else { "off" }.into();
        }
        let all = toml::Value::try_from(config).expect("settings are plain values");
        let value = self.path.iter().try_fold(&all, |v, key| v.get(key));
        match value {
            Some(toml::Value::Boolean(on)) => if *on { "on" } else { "off" }.into(),
            Some(toml::Value::Float(f)) => ((f * 100.0).round() / 100.0).to_string(),
            Some(toml::Value::String(s)) if s.is_empty() => {
                if matches!(self.kind, Picture) { "off" } else { "default" }.into()
            }
            Some(toml::Value::String(s)) => s.clone(),
            Some(value) => value.to_string(),
            None => String::new(),
        }
    }

    pub fn choices(&self) -> Vec<String> {
        match self.kind {
            Switch => vec!["on".into(), "off".into()],
            Kind::Style(styles) => {
                styles.iter().map(|s| s.name()).chain(packs::effects().iter().map(|e| e.name.to_owned())).collect()
            }
            Choice(names) => names.iter().map(|n| n.to_string()).collect(),
            Kind::Theme => themes().map(|t| t.name.to_owned()).collect(),
            _ => Vec::new(),
        }
    }

    pub fn write(&self, text: &str, value: &str) -> Result<String, String> {
        let choices = self.choices();
        let value: Value = match self.kind {
            Switch => match value {
                "on" | "true" | "yes" => true.into(),
                "off" | "false" | "no" => false.into(),
                _ => return Err(format!("{} is either on or off, not \"{value}\".", self.name)),
            },
            Number(min, max, _, _) => {
                let number = value.trim_end_matches(['%', 'x', '×']).parse::<f64>().ok();
                let number = number.filter(|n| (min..=max).contains(n));
                let number = number.ok_or_else(|| format!("{} is a number from {min} to {max}.", self.name))?;
                if number.fract() == 0.0 { (number as i64).into() } else { ((number * 100.0).round() / 100.0).into() }
            }
            Kind::Font if value == "default" => "".into(),
            Picture if matches!(value, "off" | "none") => "".into(),
            Kind::Font | Picture => value.into(),
            _ if choices.iter().any(|c| c == value) => value.into(),
            _ => return Err(format!("{} cannot be \"{value}\". Choose one of: {}", self.name, choices.join(", "))),
        };
        edit(text, self.path, value)
    }

    pub fn step(&self, config: &Config, up: bool) -> Option<String> {
        let now = self.read(config);
        if let Number(min, max, step, _) = self.kind {
            let next = now.parse::<f64>().ok()? + if up { step } else { -step };
            return Some(((next.clamp(min, max) * 100.0).round() / 100.0).to_string());
        }
        let choices = self.choices();
        let at = choices.iter().position(|c| *c == now)?;
        let n = choices.len();
        choices.get((at + if up { 1 } else { n - 1 }) % n).cloned()
    }
}

fn edit(text: &str, path: &[&str], mut value: Value) -> Result<String, String> {
    let mistake = |e: String| format!("{e}\nCorrect that first. Nothing was changed.");
    Config::parse(text).map_err(mistake)?;
    let mut doc: DocumentMut = text.parse().map_err(|e| mistake(format!("ffs.toml: {e}")))?;
    let (key, tables) = path.split_last().expect("a path has a name");
    let mut table = doc.as_table_mut() as &mut dyn toml_edit::TableLike;
    for name in tables {
        table = table
            .entry(name)
            .or_insert_with(|| Item::Table(Table::new()))
            .as_table_like_mut()
            .ok_or_else(|| format!("ffs.toml: {name} is not a table"))?;
    }
    match table.get_mut(key) {
        Some(item) => {
            if let Some(old) = item.as_value() {
                *value.decor_mut() = old.decor().clone();
            }
            *item = Item::Value(value);
        }
        None => drop(table.insert(key, Item::Value(value))),
    }
    let text = doc.to_string();
    Config::parse(&text)?;
    Ok(text)
}

pub fn write_key(text: &str, id: &str, chord: &str) -> Result<String, String> {
    edit(text, &["keys", id], chord.into())
}

pub fn file_text() -> Result<String, String> {
    let path = Config::path().ok_or("There is no folder for settings.")?;
    match std::fs::read_to_string(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        other => other.map_err(|e| format!("ffs.toml: {e}")),
    }
}

pub fn save(text: &str) -> Result<(), String> {
    let path = Config::path().ok_or("There is no folder for settings.")?;
    // Follow symlinks to dotfiles.
    let path = path.canonicalize().unwrap_or(path);
    let next = path.with_extension(format!("toml.{}", std::process::id()));
    let write = || {
        std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
        std::fs::write(&next, text)?;
        std::fs::rename(&next, &path)
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&next);
        format!("Could not save ffs.toml: {e}")
    })
}

pub fn command_line(args: &[&str]) -> Option<Result<String, String>> {
    let (&first, values) = args.split_first()?;
    if first == "settings" && values.is_empty() {
        return Some(Config::load().map(|config| {
            let lines = SETTINGS.iter().map(|s| format!("  {:<16} {}", s.name, s.read(&config)));
            lines.collect::<Vec<_>>().join("\n")
        }));
    }
    let setting = find(first)?;
    packs::load();
    Some(change(setting, values))
}

fn change(setting: &Setting, values: &[&str]) -> Result<String, String> {
    let Some((&value, more)) = values.split_first() else {
        let now = setting.read(&Config::load()?);
        let choices = match setting.kind {
            Number(min, max, _, _) => format!("from {min} to {max}"),
            Kind::Font => "any installed monospace font, or default".into(),
            Picture => "a file, desktop, or off".into(),
            _ => setting.choices().join(", "),
        };
        return Ok(format!("{} is {now}\nchoose: {choices}", setting.name));
    };
    let value = match setting.kind {
        Picture if !matches!(value, "off" | "none" | "desktop") && !value.starts_with('~') => {
            let path = std::path::absolute(value).map_err(|e| e.to_string())?;
            if !path.is_file() {
                return Err(format!("There is no picture {}", path.display()));
            }
            path.to_string_lossy().into_owned()
        }
        _ => value.to_owned(),
    };
    let mut text = setting.write(&file_text()?, &value)?;
    let mut done = format!("{}: {value}", setting.name);
    for &extra in more {
        let number = extra.trim_end_matches('%').parse::<f64>().is_ok();
        let name = match setting.kind {
            Kind::Theme if number => "opacity",
            Kind::Font if number => "size",
            Picture if number => "transparency",
            Picture => "wallpaper-style",
            _ => return Err(format!("\"{extra}\" is too much. {} takes one value.", setting.name)),
        };
        text = find(name).expect("a setting").write(&text, extra)?;
        done += &format!(", {name}: {extra}");
    }
    save(&text)?;
    Ok(done)
}

const PAGES: [&str; 6] = ["Look", "Text", "Wallpaper", "Motion", "General", "Keys"];
const WIDTH: f32 = 400.0;

pub enum Row {
    Setting(&'static Setting, String),
    Theme(&'static Theme, bool),
    Font(String, bool),
    Key(usize, String, bool),
    Note(&'static str),
}

pub struct Panel {
    pub page: usize,
    pub first: usize,
    visible: usize,
    pub selected: usize,
    pub focused: bool,
    pub sliding: Option<(usize, Rect)>,
    pub capturing: Option<usize>,
    demos: [Effects; 4],
    demo_round: Option<u128>,
    opened: std::time::Instant,
    families: Vec<String>,
}

impl Panel {
    pub fn new() -> Self {
        Self {
            page: 0,
            first: 0,
            visible: 1,
            selected: 0,
            focused: true,
            sliding: None,
            capturing: None,
            demos: Default::default(),
            demo_round: None,
            opened: std::time::Instant::now(),
            families: crate::font::families(),
        }
    }

    pub fn show(&mut self, page: usize) {
        (self.page, self.first, self.selected, self.capturing) = (page % PAGES.len(), 0, 0, None);
        self.demo_round = None;
    }

    pub fn pages(&self) -> usize {
        PAGES.len()
    }

    pub fn animating(&self, config: &Config) -> bool {
        self.page == 3 && config.animations.on()
    }

    pub fn rows(&self, config: &Config) -> Vec<Row> {
        let named = |names: &[&str]| -> Vec<Row> {
            names.iter().filter_map(|n| find(n)).map(|s| Row::Setting(s, s.read(config))).collect()
        };
        match self.page {
            0 => {
                let themes = themes().map(|t| Row::Theme(t, std::ptr::eq(t, config.theme())));
                named(&["opacity", "blur"]).into_iter().chain(themes).collect()
            }
            1 => {
                let bundled = Row::Font("default".into(), config.font.family.is_empty());
                let fonts = self.families.iter().map(|f| Row::Font(f.clone(), *f == config.font.family));
                named(&["input", "size", "line-height", "padding", "cursor-blink"])
                    .into_iter()
                    .chain([bundled])
                    .chain(fonts)
                    .collect()
            }
            2 => named(&["wallpaper", "wallpaper-style", "transparency"]),
            3 => named(&[
                "animations",
                "speed",
                "typing",
                "backspace",
                "completion",
                "history",
                "submit",
                "reveal",
                "power",
            ]),
            4 => {
                let mut rows =
                    named(&["background", "prewarm", "notifications", "suggestions", "recording", "scrollback"]);
                rows.push(Row::Note("Drop a pack (.zip) here to add its themes and effects."));
                rows.push(Row::Note("The shell to start is set in ffs.toml, see the README."));
                rows
            }
            _ => {
                let key = |i| Row::Key(i, command::chord(i, &config.keys), self.capturing == Some(i));
                let mut rows: Vec<Row> = (0..command::count()).map(key).collect();
                rows.push(Row::Note("Click one, then press the new keys. Backspace brings back the usual ones."));
                rows
            }
        }
    }

    pub fn select(&mut self, down: bool, rows: &[Row]) {
        let next =
            if down { (self.selected + 1).min(rows.len().saturating_sub(1)) } else { self.selected.saturating_sub(1) };
        if !matches!(rows.get(next), None | Some(Row::Note(_))) {
            self.selected = next;
        }
        if self.selected < self.first {
            self.first = self.selected;
        } else if self.selected >= self.first + self.visible {
            self.first = self.selected + 1 - self.visible;
        }
    }

    pub fn scroll(&mut self, lines: i32, rows: usize) {
        let last = rows.saturating_sub(self.visible) as i32;
        self.first = (self.first as i32 - lines).clamp(0, last) as usize;
    }

    pub fn slide(&self, rows: &[Row], x: f32) -> Option<(&'static Setting, String)> {
        let (i, [left, _, width, _]) = self.sliding?;
        let Some(&Row::Setting(setting, _)) = rows.get(i) else { return None };
        let Number(min, max, step, _) = setting.kind else { return None };
        let part = ((x - left) / width).clamp(0.0, 1.0) as f64;
        let value = (min + ((max - min) * part / step).round() * step).min(max);
        Some((setting, ((value * 100.0).round() / 100.0).to_string()))
    }

    pub fn draw(
        &mut self,
        frame: &mut Frame,
        config: &Config,
        s: f32,
        mouse: (f32, f32),
        hits: &mut Vec<(Rect, Action)>,
    ) {
        let (theme, ui) = (config.theme(), config.theme().ui());
        let u = |v: f32| (v * s).round();
        let (top, bottom) = (u(crate::ui::HEADER), frame.size.1 - u(crate::ui::STATUS));
        let w = u(WIDTH).min(frame.size.0 - u(24.0));
        let x = frame.size.0 - w;
        frame.fade([x, top + u(6.0), w, bottom - top - u(12.0)], 0.0, 18.0 * s, [0; 3], 46);
        frame.fill([x, top, w, bottom - top], 0.0, theme.bg);
        frame.fill([x, top, 1.0, bottom - top], 0.0, ui.line);
        hits.push(([x, top, w, bottom - top], Action::Panel));
        let (left, right) = (x + u(20.0), x + w - u(20.0));

        frame.label("Settings", (left, top + u(28.0)), SemiBold, 15.0 * s, theme.fg, f32::MAX);
        let close = [right - u(22.0), top + u(14.0), u(28.0), u(28.0)];
        let hover = contains(close, mouse);
        if hover {
            frame.fill(close, 8.0 * s, ui.hover);
        }
        frame.icon(
            icon::CLOSE,
            close[0] + u(14.0),
            close[1] + u(14.0),
            16.0 * s,
            if hover { theme.fg } else { ui.muted },
        );
        hits.push((close, Action::ClosePanel));

        let mut at = x + u(14.0);
        for (i, name) in PAGES.iter().enumerate() {
            let rect = [at, top + u(50.0), frame.label_width(name, Medium, 12.0 * s).ceil() + u(16.0), u(26.0)];
            let (on, hover) = (i == self.page, contains(rect, mouse));
            if on || hover {
                frame.fill(rect, 8.0 * s, if on { ui.pressed } else { ui.hover });
            }
            let color = if on { theme.fg } else { ui.muted };
            frame.label(name, (at + u(8.0), rect[1] + u(13.0)), Medium, 12.0 * s, color, f32::MAX);
            hits.push((rect, Action::Page(i)));
            at += rect[2] + u(2.0);
        }
        frame.fill([x, top + u(86.0), w, 1.0], 0.0, ui.line);

        self.play_demos(config);
        let rows = self.rows(config);
        let mut y = top + u(94.0);
        self.visible = 0;
        for (i, row) in rows.iter().enumerate().skip(self.first) {
            let chips = chips(frame, row, right - left, s);
            let lines = chips.last().map_or(0.0, |c| c.1[1] + c.1[3]);
            let h = match row {
                Row::Setting(Setting { kind: Switch, .. }, _) => u(40.0),
                Row::Setting(Setting { kind: Number(..), .. }, _) => u(56.0),
                Row::Setting(..) => u(34.0) + lines + u(10.0),
                Row::Theme(..) | Row::Font(..) | Row::Key(..) => u(34.0),
                Row::Note(_) => u(40.0),
            };
            if y + h > bottom - u(8.0) {
                break;
            }
            self.visible += 1;
            let rect = [x + u(10.0), y, w - u(20.0), h];
            let row_hover = contains(rect, mouse) && matches!(row, Row::Theme(..) | Row::Font(..) | Row::Key(..));
            if row_hover {
                frame.fill([rect[0], y + 1.0, rect[2], h - 2.0], 8.0 * s, ui.bar);
            }
            if self.focused && self.selected == i {
                frame.fill([rect[0] - u(4.0), y + u(8.0), u(3.0), h - u(16.0)], 1.5 * s, theme.accent);
            }
            let mid = y + if chips.is_empty() && !matches!(row, Row::Setting(Setting { kind: Number(..), .. }, _)) {
                h / 2.0
            } else {
                u(18.0)
            };
            match row {
                Row::Setting(setting, value) => {
                    let end =
                        frame.label(setting.label, (left, mid), Medium, 13.0 * s, theme.fg, right - left - u(60.0));
                    match setting.kind {
                        Switch => {
                            let on = value == "on";
                            let pill = [right - u(34.0), mid - u(10.0), u(34.0), u(20.0)];
                            frame.fill(pill, 10.0 * s, if on { theme.accent } else { ui.pressed });
                            let knob = if on { pill[0] + u(16.0) } else { pill[0] + u(2.0) };
                            frame.fill(
                                [knob, pill[1] + u(2.0), u(16.0), u(16.0)],
                                8.0 * s,
                                if on { ui.on_accent } else { theme.bg },
                            );
                            hits.push((rect, Action::Row(i, 0)));
                        }
                        Number(min, max, _, unit) => {
                            let text = format!("{value}{unit}");
                            let text_w = frame.label_width(&text, Medium, 12.0 * s);
                            frame.label(&text, (right - text_w, mid), Medium, 12.0 * s, ui.muted, f32::MAX);
                            let track = [left, y + u(38.0), right - left, u(4.0)];
                            let part =
                                ((value.parse::<f64>().unwrap_or(min) - min) / (max - min)).clamp(0.0, 1.0) as f32;
                            frame.fill(track, 2.0 * s, ui.pressed);
                            frame.fill([left, track[1], track[2] * part, track[3]], 2.0 * s, theme.accent);
                            let knob = left + track[2] * part;
                            frame.fill([knob - u(8.0), track[1] - u(6.0), u(16.0), u(16.0)], 8.0 * s, theme.accent);
                            frame.fill([knob - u(4.0), track[1] - u(2.0), u(8.0), u(8.0)], 4.0 * s, ui.on_accent);
                            hits.push(([left - u(8.0), y + u(28.0), track[2] + u(16.0), u(24.0)], Action::Slide(i)));
                        }
                        Kind::Style(_) => self.draw_demo(frame, setting.name, config, (end + u(12.0), mid, right), s),
                        Picture if value != "off" && value != "desktop" => {
                            let name = value.rsplit(['/', '\\']).next().unwrap_or_default();
                            frame.label(name, (end + u(12.0), mid), Medium, 12.0 * s, ui.muted, right - end - u(12.0));
                        }
                        _ => {}
                    }
                }
                Row::Theme(other, on) => {
                    let swatch = [left, mid - u(10.0), u(52.0), u(20.0)];
                    frame.fill([swatch[0] - 1.0, swatch[1] - 1.0, swatch[2] + 2.0, swatch[3] + 2.0], 7.0 * s, ui.line);
                    frame.fill(swatch, 6.0 * s, other.bg);
                    for (k, color) in
                        [other.accent, other.ansi[1], other.ansi[2], other.ansi[4]].into_iter().enumerate()
                    {
                        frame.fill([left + u(7.0 + 10.0 * k as f32), mid - u(4.0), u(8.0), u(8.0)], 4.0 * s, color);
                    }
                    self.choice(frame, other.name, left + u(64.0), right, mid, *on, theme, s);
                    hits.push((rect, Action::Row(i, 0)));
                }
                Row::Font(name, on) => {
                    let name = if name == "default" { "Spline Sans Mono (comes with ffs)" } else { name };
                    self.choice(frame, name, left, right, mid, *on, theme, s);
                    hits.push((rect, Action::Row(i, 0)));
                }
                Row::Key(command, chord, waiting) => {
                    let text = if *waiting { "Press keys..." } else { chord.as_str() };
                    let text_w = frame.label_width(text, Medium, 12.0 * s).ceil();
                    let key = [right - text_w - u(12.0), mid - u(11.0), text_w + u(12.0), u(22.0)];
                    frame.fill(key, 5.0 * s, if *waiting { theme.accent } else { ui.raised });
                    let color = if *waiting { ui.on_accent } else { ui.muted };
                    frame.label(text, (key[0] + u(6.0), mid), Medium, 12.0 * s, color, f32::MAX);
                    let room = key[0] - left - u(8.0);
                    frame.label(command::name(*command), (left, mid), Medium, 13.0 * s, theme.fg, room);
                    hits.push((rect, Action::Row(i, 0)));
                }
                Row::Note(text) => {
                    frame.label(text, (left, mid), Medium, 11.0 * s, ui.muted, right - left);
                }
            }
            for (k, (text, chip, on)) in chips.into_iter().enumerate() {
                let chip = [left + chip[0], y + u(34.0) + chip[1], chip[2], chip[3]];
                let hover = contains(chip, mouse);
                let (bg, fg) = match () {
                    _ if on => (theme.accent, ui.on_accent),
                    _ if hover => (ui.hover, theme.fg),
                    _ => (ui.raised, ui.muted),
                };
                frame.fill(chip, 7.0 * s, bg);
                frame.label(&text, (chip[0] + u(9.0), chip[1] + u(12.0)), Medium, 12.0 * s, fg, f32::MAX);
                hits.push((chip, Action::Row(i, k)));
            }
            y += h;
        }
        if self.first + self.visible < rows.len() || self.first > 0 {
            let track = bottom - top - u(102.0);
            let (size, at) = (self.visible as f32 / rows.len() as f32, self.first as f32 / rows.len() as f32);
            frame.fill([x + w - u(6.0), top + u(94.0) + track * at, u(3.0), track * size], 1.5 * s, ui.pressed);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn choice(&self, frame: &mut Frame, name: &str, x: f32, right: f32, mid: f32, on: bool, theme: &Theme, s: f32) {
        let font = if on { SemiBold } else { Medium };
        frame.label(name, (x, mid), font, 13.0 * s, theme.fg, right - x - 20.0 * s);
        if on {
            frame.fill([right - 10.0 * s, mid - 4.0 * s, 8.0 * s, 8.0 * s], 4.0 * s, theme.accent);
        }
    }

    fn play_demos(&mut self, config: &Config) {
        if !self.animating(config) {
            return;
        }
        let moves = &config.animations;
        let round = self.opened.elapsed().as_millis() * (moves.speed * 100.0) as u128 / 100 / 2000;
        if self.demo_round != Some(round) {
            self.demo_round = Some(round);
            for (demo, (style, text)) in self.demos.iter_mut().zip([
                (moves.typing, DEMO[0]),
                (moves.backspace, DEMO[1]),
                (moves.completion, DEMO[2]),
                (moves.history, DEMO[3]),
            ]) {
                demo.demo(style, text, text == DEMO[0], text == DEMO[1], moves);
            }
        }
    }

    pub fn restart_demos(&mut self) {
        self.opened = std::time::Instant::now();
        self.demo_round = None;
    }

    fn draw_demo(&self, frame: &mut Frame, name: &str, config: &Config, (from, mid, right): (f32, f32, f32), s: f32) {
        let Some(i) = ["typing", "backspace", "completion", "history"].iter().position(|n| *n == name) else { return };
        let (theme, cell) = (config.theme(), frame.cell);
        let x = right - cell.w * DEMO[i].len() as f32;
        if x < from || cell.h > 40.0 * s {
            return;
        }
        let y = (mid - cell.h / 2.0).round();
        let letters = self.demos[i].letters(0);
        for (k, c) in DEMO[i].chars().enumerate() {
            let at = (x + k as f32 * cell.w, y);
            match letters.get(&(0, k)) {
                Some((shown, motion, _)) => {
                    let shown = fx::Shown { color: theme.fg, ..*shown };
                    frame.moved(shown, at, motion, theme.accent, s);
                }
                None if i == 1 && config.animations.on() => {}
                None => frame.char(c, at.0, at.1, theme.fg, PLAIN, 1),
            }
        }
    }
}

const DEMO: [&str; 4] = ["hello world", "delete this", "Documents", "git status"];

fn chips(frame: &Frame, row: &Row, width: f32, s: f32) -> Vec<(String, Rect, bool)> {
    let Row::Setting(setting, value) = row else { return Vec::new() };
    let choices: Vec<(String, bool)> = match setting.kind {
        Kind::Style(_) | Choice(_) => setting.choices().into_iter().map(|c| (c.clone(), c == *value)).collect(),
        Picture => vec![
            ("off".into(), value == "off"),
            ("desktop".into(), value == "desktop"),
            ("choose a file...".into(), value != "off" && value != "desktop"),
        ],
        _ => Vec::new(),
    };
    let (mut x, mut y, h) = (0.0, 0.0, (24.0 * s).round());
    let place = |(text, on): (String, bool)| {
        let w = frame.label_width(&text, Medium, 12.0 * s).ceil() + (18.0 * s).round();
        if x > 0.0 && x + w > width {
            (x, y) = (0.0, y + h + (5.0 * s).round());
        }
        let rect = [x, y, w, h];
        x += w + (5.0 * s).round();
        (text, rect, on)
    };
    choices.into_iter().map(place).collect()
}

pub fn picture_choice(i: usize) -> Option<&'static str> {
    ["off", "desktop"].get(i).copied()
}

pub fn check_keys(keys: &Keys) -> Result<(), String> {
    for (id, chord) in keys {
        if !command::exists(id) {
            return Err(format!("ffs.toml: keys.{id} is not a command. They are {}", command::ids().join(", ")));
        }
        if !chord.is_empty() && command::normalize(chord).is_none() {
            return Err(format!("ffs.toml: keys.{id} = \"{chord}\" is not a shortcut like \"Ctrl+Shift+T\""));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(text: &str, name: &str, value: &str) -> Result<String, String> {
        find(name).unwrap().write(text, value)
    }

    #[test]
    fn comments_and_other_settings_stay() {
        let text = "# mine\ntheme = \"nord\" # cold\n\n[font]\nsize = 14\n";
        assert_eq!(set(text, "theme", "dracula").unwrap(), "# mine\ntheme = \"dracula\" # cold\n\n[font]\nsize = 14\n");
        let text = set(text, "typing", "blur").unwrap();
        assert!(text.starts_with("# mine") && text.contains("[animations]\ntyping = \"blur\""), "{text}");
        let config = Config::parse(&set(&text, "opacity", "80%").unwrap()).unwrap();
        assert_eq!((config.opacity, config.font.size), (80, 14.0));
    }

    #[test]
    fn wrong_values_change_nothing() {
        for (name, value, want) in [
            ("theme", "nope", "Choose one of: ffs, ffs-light"),
            ("opacity", "5", "from 10 to 100"),
            ("speed", "nan", "from 0.25 to 4"),
            ("blur", "maybe", "on or off"),
            ("typing", "wipe", "glitch, blink"),
        ] {
            let e = set("", name, value).unwrap_err();
            assert!(e.contains(want), "{name} {value}: {e}");
        }
        assert!(set("theme = \"nope\"", "opacity", "50").unwrap_err().contains("Nothing was changed"));
    }

    #[test]
    fn every_setting_can_be_read_and_written_back() {
        let config = Config::default();
        for setting in &SETTINGS {
            let value = setting.read(&config);
            assert!(!value.is_empty(), "{}", setting.name);
            let text = setting.write("", &value).unwrap_or_else(|e| panic!("{}: {e}", setting.name));
            assert_eq!(setting.read(&Config::parse(&text).unwrap()), value, "{}", setting.name);
            if let Some(next) = setting.step(&config, false) {
                let text = setting.write("", &next).unwrap_or_else(|e| panic!("{}: {e}", setting.name));
                assert_eq!(setting.read(&Config::parse(&text).unwrap()), next, "{}", setting.name);
            }
        }
    }

    #[test]
    fn shortcuts_are_saved_and_checked() {
        let text = write_key("", "new-tab", "Ctrl+Alt+N").unwrap();
        assert_eq!(Config::parse(&text).unwrap().keys["new-tab"], "Ctrl+Alt+N");
        assert!(write_key("", "fly", "Ctrl+F").unwrap_err().contains("not a command"));
        assert!(write_key("", "new-tab", "N").unwrap_err().contains("not a shortcut"));
    }
}
