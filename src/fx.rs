use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::font::{PLAIN, Variant};
use crate::theme::Rgb;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Style {
    None,
    Glitch,
    Blink,
    Particles,
    Blur,
    Spring,
    Tracking,
    Dissolve,
    Erase,
    Accelerate,
    Scramble,
    Typeout,
    Snap,
    Wipe,
    Pack(&'static str),
}

use Style::*;

const OWN: [Style; 14] = [
    None, Glitch, Blink, Particles, Blur, Spring, Tracking, Dissolve, Erase, Accelerate, Scramble, Typeout, Snap, Wipe,
];

impl Style {
    pub fn name(self) -> String {
        match self {
            Pack(name) => name.into(),
            own => format!("{own:?}").to_lowercase(),
        }
    }
}

pub fn is_own(name: &str) -> bool {
    OWN.iter().any(|s| s.name() == name)
}

impl<'de> Deserialize<'de> for Style {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let name = String::deserialize(from)?;
        let own = OWN.iter().copied().find(|s| s.name() == name);
        own.or_else(|| Some(Pack(crate::packs::effect(&name)?.name)))
            .ok_or_else(|| serde::de::Error::custom(format!("there is no effect named \"{name}\"")))
    }
}

impl Serialize for Style {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(&self.name())
    }
}

pub const TYPING: &[Style] = &[Glitch, Blink, Particles, Blur, Spring, Tracking, None];
pub const BACKSPACE: &[Style] = &[Dissolve, Blink, Erase, Particles, Accelerate, Blur, None];
pub const COMPLETION: &[Style] = &[Scramble, Typeout, Particles, Snap, Blur, None];
pub const HISTORY: &[Style] = &[Wipe, Blur, Typeout, Scramble, Particles, None];

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Animations {
    pub enabled: Option<bool>,
    pub speed: f32,
    pub typing: Style,
    pub backspace: Style,
    pub completion: Style,
    pub history: Style,
    pub submit: bool,
    pub reveal: bool,
    pub power: bool,
}

impl Default for Animations {
    fn default() -> Self {
        Self {
            enabled: Option::None,
            speed: 1.0,
            typing: Glitch,
            backspace: Dissolve,
            completion: Scramble,
            history: Wipe,
            submit: true,
            reveal: true,
            power: true,
        }
    }
}

impl Animations {
    pub fn on(&self) -> bool {
        self.enabled.unwrap_or_else(|| !crate::platform::reduced_motion())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shown {
    pub c: char,
    pub color: Rgb,
    pub variant: Variant,
    pub span: u32,
}

impl Shown {
    fn blank(&self) -> bool {
        self.c == ' ' || self.c == '\0'
    }
}

pub struct Screen {
    pub cells: Vec<Shown>,
    pub columns: usize,
    pub history: usize,
    pub alternate: bool,
    pub cursor: usize,
    pub cursor_visible: bool,
    pub input: Option<usize>,
}

impl Screen {
    fn text_end(&self) -> usize {
        let row = self.cursor / self.columns * self.columns;
        let typed = |(i, s): (usize, &Shown)| !s.blank() && (row + i < self.cursor || !s.variant.italic);
        let used = (0..self.columns).rev().find(|&i| typed((i, &self.cells[row + i])));
        row + used.map_or(0, |i| i + 1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pressed {
    Text(char),
    Delete,
    Tab,
    Vertical,
    Enter,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motion {
    pub dx: f32,
    pub dy: f32,
    pub scale: f32,
    pub alpha: f32,
    pub blur: f32,
    pub split: f32,
    pub instead: Option<char>,
    pub dust: Option<f32>,
    pub flash: f32,
    pub pack: Option<(&'static str, f32)>,
}

const STILL: Motion = Motion {
    dx: 0.0,
    dy: 0.0,
    scale: 1.0,
    alpha: 1.0,
    blur: 0.0,
    split: 0.0,
    instead: Option::None,
    dust: Option::None,
    flash: 0.0,
    pack: Option::None,
};

#[derive(Clone, Copy, PartialEq)]
enum Way {
    Arrive,
    Leave,
    Submit,
}

struct Effect {
    style: Style,
    way: Way,
    start: Instant,
    lasts: Duration,
    history: usize,
    cells: Vec<(usize, Shown)>,
    columns: usize,
    power: bool,
}

pub enum Light {
    Spot { x: f32, y: f32, radius: f32, hot: bool, alpha: f32 },
    Cell { line: i32, column: usize, alpha: f32 },
}

struct Trail {
    from: (f32, f32),
    to: (f32, f32),
    start: Instant,
    history: usize,
}

struct Sweep {
    from: (i32, usize),
    to: (i32, usize),
    start: Instant,
    history: usize,
    columns: usize,
}

#[derive(Default)]
pub struct Effects {
    seen: Option<Screen>,
    pressed: Vec<(Pressed, Instant)>,
    revealing: bool,
    running: Vec<Effect>,
    trail: Option<Trail>,
    sweep: Option<Sweep>,
    speed: f32,
}

const WAIT: Duration = Duration::from_millis(400);
const MOST: usize = 2000;
const TRAIL: Duration = Duration::from_millis(260);
const SWEEP: Duration = Duration::from_millis(280);

impl Effects {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn demo(&mut self, style: Style, text: &str, typed: bool, leaves: bool, config: &Animations) {
        self.clear();
        self.speed = config.speed;
        let shown: Vec<Shown> = text.chars().map(|c| Shown { c, color: [0; 3], variant: PLAIN, span: 1 }).collect();
        let line = Screen {
            cells: shown,
            columns: text.len(),
            history: 0,
            alternate: false,
            cursor: 0,
            cursor_visible: true,
            input: Option::None,
        };
        let quiet = Animations { power: false, ..config.clone() };
        let (way, ms) = if leaves { (Way::Leave, 450) } else { (Way::Arrive, if typed { 550 } else { 750 }) };
        let now = Instant::now();
        let n = line.cells.len();
        if typed {
            for i in 0..n {
                let at = now + Duration::from_millis(90 * i as u64).div_f32(config.speed);
                self.begin(&line, style, way, ms, i..i + 1, at, &quiet);
            }
        } else {
            self.begin(&line, style, way, ms, 0..n, now, &quiet);
        }
    }

    pub fn press(&mut self, key: Pressed, config: &Animations) {
        let now = Instant::now();
        if key == Pressed::Enter {
            self.pressed.clear();
            self.revealing = config.reveal;
            if config.submit
                && let Some(screen) = &self.seen
                && let Some(from) = screen.input
            {
                let range = from..screen.text_end();
                self.start(Blur, Way::Submit, 650, range, now, config);
            }
            return;
        }
        if matches!(key, Pressed::Text(_)) {
            self.revealing = false;
        }
        self.pressed.push((key, now));
    }

    pub fn select(&mut self, from: (i32, usize), to: (i32, usize), config: &Animations) {
        if let Some(screen) = self.seen.as_ref().filter(|_| config.power) {
            self.sweep =
                Some(Sweep { from, to, start: Instant::now(), history: screen.history, columns: screen.columns });
            self.speed = config.speed;
        }
    }

    pub fn update(&mut self, after: Screen, config: &Animations) {
        self.speed = config.speed;
        let now = Instant::now();
        let waiting = !self.pressed.is_empty();
        self.pressed.retain(|(_, at)| now - *at < WAIT);
        self.running.retain(|e| now - e.start < e.lasts && e.history <= after.history);
        let gave_up = waiting && self.pressed.is_empty();
        if let Some(before) = self.seen.take().filter(|_| !gave_up) {
            self.compare(&before, &after, now, config);
            if !self.pressed.is_empty() {
                // vim redraws its ruler first, keep waiting.
                self.seen = Some(before);
                return;
            }
        }
        self.seen = Some(after);
    }

    fn compare(&mut self, before: &Screen, after: &Screen, now: Instant, config: &Animations) {
        let same = before.columns == after.columns && before.cells.len() == after.cells.len();
        if !same || before.alternate != after.alternate || after.history < before.history {
            self.running.clear();
            self.pressed.clear();
            return;
        }
        let moved = (after.history - before.history) * after.columns;
        let old = |i: usize| before.cells.get(i + moved);
        let old_cursor = before.cursor.checked_sub(moved);
        let changed: Vec<usize> = (0..after.cells.len())
            .filter(|&i| old(i).map_or(!after.cells[i].blank(), |o| o.c != after.cells[i].c))
            .collect();
        let steps = old_cursor != Some(after.cursor);

        if let Some(&(key, _)) = self.pressed.last() {
            // Programs hide the cursor while redrawing.
            if (!steps && changed.is_empty()) || (before.cursor_visible && !after.cursor_visible) {
                return;
            }
            let row = after.cursor / after.columns;
            // Ignore status lines, the change is on the cursor row.
            let here: Vec<usize> = changed.iter().copied().filter(|i| i / after.columns == row).collect();
            let restyled = |i: &usize| old(*i) != Some(&after.cells[*i]);
            let after_old = old_cursor.unwrap_or(0)..(row + 1) * after.columns;
            let first = here.first().copied().into_iter().chain(after_old.clone().find(restyled)).min();
            let same_line = old_cursor.is_some_and(|c| c / after.columns == row);
            let gone = |i: &usize| after.cells[*i].blank() && old(*i).is_some_and(|o| !o.blank());
            let was = |i: usize| Some((i, *old(i)?));
            let answered = match key {
                Pressed::Text(_) => {
                    let (mut at, mut found) = (after.cursor, false);
                    let keys = self.pressed.clone();
                    for (key, _) in keys.iter().rev() {
                        let Pressed::Text(c) = *key else { break };
                        let place = if steps {
                            let left = at
                                .checked_sub(1)
                                .map(|i| if after.cells[i].c == '\0' { i.saturating_sub(1) } else { i });
                            left.filter(|&i| {
                                after.cells[i].c == c && (restyled(&i) || here.last().is_some_and(|&last| last >= i))
                            })
                        } else {
                            changed.iter().copied().find(|&i| after.cells[i].c == c)
                        };
                        let Some(i) = place else { break };
                        self.begin(after, config.typing, Way::Arrive, 550, i..i + 1, now, config);
                        (at, found) = (i, true);
                    }
                    found || (here.is_empty() && self.follow(old_cursor, after, now, config))
                }
                Pressed::Other
                    if same_line
                        && old_cursor.is_some_and(|c| c < after.cursor && (c..after.cursor).any(|i| restyled(&i))) =>
                {
                    self.begin(after, config.completion, Way::Arrive, 700, after_old.start..after.cursor, now, config);
                    true
                }
                Pressed::Delete | Pressed::Other => {
                    let passed = match old_cursor {
                        Some(c) if c > after.cursor && c - after.cursor <= 3 * after.columns => after.cursor..c,
                        _ => 0..0,
                    };
                    let cells: Vec<_> = if key == Pressed::Other {
                        passed.filter(gone).filter_map(was).collect()
                    } else if steps && (!here.is_empty() || passed.clone().any(|i| restyled(&i))) {
                        passed.filter_map(was).collect()
                    } else if !steps && changed.len() <= 40 && changed.iter().all(gone) {
                        changed.iter().copied().filter_map(was).collect()
                    } else {
                        Vec::new()
                    };
                    if cells.is_empty() {
                        (key == Pressed::Other || here.is_empty()) && self.follow(old_cursor, after, now, config)
                    } else {
                        self.add(config.backspace, Way::Leave, 450, cells, after, now, config);
                        true
                    }
                }
                Pressed::Tab => match first.filter(|&first| same_line && first < after.cursor) {
                    Some(first) => {
                        self.begin(after, config.completion, Way::Arrive, 700, first..after.cursor, now, config);
                        true
                    }
                    Option::None => steps && !same_line,
                },
                Pressed::Vertical => match (after.input.filter(|_| before.input.is_some()), first) {
                    (Some(input), Some(first)) => {
                        let first = first.max(input);
                        if config.history == Particles {
                            let cells =
                                here.iter().copied().filter(|i| *i >= first && gone(i)).filter_map(was).collect();
                            self.add(Particles, Way::Leave, 450, cells, after, now, config);
                        }
                        self.begin(after, config.history, Way::Arrive, 800, first..after.text_end(), now, config);
                        true
                    }
                    _ => self.follow(old_cursor, after, now, config),
                },
                Pressed::Enter => true,
            };
            if answered {
                self.pressed.clear();
            }
            return;
        }

        if self.revealing && moved * 2 < after.cells.len() {
            let new: Vec<usize> = changed.iter().copied().filter(|&i| old(i).is_none_or(Shown::blank)).collect();
            if !new.is_empty() && new.len() <= MOST && new.len() * 3 >= changed.len() * 2 {
                let cells = new.into_iter().map(|i| (i, after.cells[i])).collect();
                self.add(Blur, Way::Arrive, 260, cells, after, now, &Animations { power: false, ..config.clone() });
            }
        }
        if after.input.is_some() && !changed.is_empty() {
            self.revealing = false;
        }
    }

    fn start(
        &mut self,
        style: Style,
        way: Way,
        ms: u64,
        range: std::ops::Range<usize>,
        now: Instant,
        config: &Animations,
    ) {
        let Some(screen) = self.seen.take() else { return };
        self.begin(&screen, style, way, ms, range, now, config);
        self.seen = Some(screen);
    }

    #[allow(clippy::too_many_arguments)]
    fn begin(
        &mut self,
        screen: &Screen,
        style: Style,
        way: Way,
        ms: u64,
        range: std::ops::Range<usize>,
        now: Instant,
        config: &Animations,
    ) {
        let cells = range.filter_map(|i| Some((i, *screen.cells.get(i)?))).collect();
        self.add(style, way, ms, cells, screen, now, config);
    }

    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        style: Style,
        way: Way,
        ms: u64,
        mut cells: Vec<(usize, Shown)>,
        screen: &Screen,
        now: Instant,
        config: &Animations,
    ) {
        cells.retain(|(_, shown)| !shown.blank());
        if cells.is_empty() || (style == None && !config.power) {
            return;
        }
        let lasts = Duration::from_millis(ms).div_f32(config.speed);
        let power = config.power && way != Way::Submit;
        self.running.push(Effect {
            style,
            way,
            start: now,
            lasts,
            history: screen.history,
            cells,
            columns: screen.columns,
            power,
        });
    }

    fn follow(&mut self, from: Option<usize>, after: &Screen, now: Instant, config: &Animations) -> bool {
        let Some(from) = from.filter(|&from| from != after.cursor) else { return false };
        if config.power && after.cursor_visible {
            let place = |i: usize| ((i % after.columns) as f32 + 0.5, (i / after.columns) as f32 + 0.5);
            self.trail = Some(Trail { from: place(from), to: place(after.cursor), start: now, history: after.history });
        }
        true
    }

    pub fn active(&self) -> bool {
        let on = |start: Instant, lasts: Duration| start.elapsed() < lasts.div_f32(self.speed.max(0.1));
        self.running.iter().any(|e| e.start.elapsed() < e.lasts)
            || self.trail.as_ref().is_some_and(|t| on(t.start, TRAIL))
            || self.sweep.as_ref().is_some_and(|s| on(s.start, SWEEP))
    }

    // TODO: effects drift once the scrollback is full.
    pub fn letters(&self, history: usize) -> HashMap<(i32, usize), (Shown, Motion, bool)> {
        let mut letters = HashMap::new();
        for effect in &self.running {
            let t = effect.start.elapsed().as_secs_f32() / effect.lasts.as_secs_f32();
            if t >= 1.0 {
                continue;
            }
            let up = history.saturating_sub(effect.history) as i32;
            for (n, (i, shown)) in effect.cells.iter().enumerate() {
                let motion = effect.motion(n, t, *i);
                if motion != STILL || effect.way == Way::Leave {
                    let place = ((i / effect.columns) as i32 - up, i % effect.columns);
                    letters.insert(place, (*shown, motion, effect.way == Way::Leave));
                }
            }
        }
        letters
    }

    pub fn lights(&self, history: usize) -> Vec<Light> {
        let mut lights = Vec::new();
        for effect in self.running.iter().filter(|e| e.power && e.cells.len() < 200) {
            let t = effect.start.elapsed().as_secs_f32() * self.speed / 0.38;
            let Some(&(i, _)) = effect.cells.last() else { continue };
            if t < 1.0 {
                let up = history.saturating_sub(effect.history) as f32;
                let (x, y) = ((i % effect.columns) as f32 + 1.0, (i / effect.columns) as f32 + 0.5 - up);
                for k in 0..9 {
                    let seed = (i * 31 + k) as f32;
                    let (angle, far) = (hash(seed, 1.0) * std::f32::consts::TAU, 0.6 + 1.6 * hash(seed, 2.0));
                    let out = ease_out(t) * far;
                    lights.push(Light::Spot {
                        x: x + angle.cos() * out * 1.6,
                        y: y + angle.sin() * out * 0.6 + t * t * 0.3,
                        radius: 1.1 + hash(seed, 3.0),
                        hot: effect.way == Way::Leave,
                        alpha: (1.0 - t) * 0.9,
                    });
                }
            }
        }
        if let Some(trail) = &self.trail {
            let t = trail.start.elapsed().as_secs_f32() * self.speed / TRAIL.as_secs_f32();
            if t < 1.0 {
                let up = history.saturating_sub(trail.history) as f32;
                let between = |k: f32| {
                    let mix = |a: f32, b: f32| a + (b - a) * k;
                    (mix(trail.from.0, trail.to.0), mix(trail.from.1, trail.to.1) - up)
                };
                let (head, tail) = (ease_out((t * 1.7).min(1.0)), ease_in_out(t));
                let cells = (trail.to.0 - trail.from.0).hypot((trail.to.1 - trail.from.1) * 2.0) * (head - tail).abs();
                let spots = ((cells * 2.0).ceil() as usize).clamp(1, 80);
                for k in 0..=spots {
                    let along = k as f32 / spots as f32;
                    let (x, y) = between(tail + (head - tail) * along);
                    let alpha = (1.0 - t * t) * 0.3 * (0.3 + 0.7 * along);
                    lights.push(Light::Spot { x, y, radius: 3.0 + 3.0 * along, hot: false, alpha });
                }
            }
        }
        if let Some(Sweep { from, to, start, history: then, columns }) = &self.sweep {
            let t = start.elapsed().as_secs_f32() * self.speed / SWEEP.as_secs_f32();
            let up = history.saturating_sub(*then) as i32;
            let place = |(line, column): (i32, usize)| line as i64 * *columns as i64 + column as i64;
            let (first, last) = (place(*from), place(*to));
            let head = first as f32 - 4.0 + ease_in_out(t.min(1.0)) * ((last - first) as f32 + 8.0);
            if t < 1.0 {
                for i in (head as i64 - 7).max(first)..=(head as i64 + 7).min(last) {
                    let alpha = 0.55 * (-((i as f32 - head) / 3.0).powi(2)).exp();
                    let line = i.div_euclid(*columns as i64) as i32 - up;
                    lights.push(Light::Cell { line, column: i.rem_euclid(*columns as i64) as usize, alpha });
                }
            }
        }
        lights
    }
}

impl Effect {
    fn motion(&self, n: usize, t: f32, seed: usize) -> Motion {
        let many = self.cells.len() > 1;
        let along = if many { n as f32 / (self.cells.len() - 1) as f32 } else { 0.0 };
        if self.way == Way::Submit && t > 0.8 {
            return Motion { alpha: smooth((t - 0.8) / 0.2), ..STILL };
        }
        let t = if self.way == Way::Submit { t / 0.8 } else { t };
        let leaves = self.way != Way::Arrive;
        let flash = if self.power { (1.0 - t * self.lasts.as_secs_f32() / 0.16).max(0.0) } else { 0.0 };
        if self.style == Particles {
            let t = if leaves { t } else { 1.0 - t };
            return Motion { dust: Some(t - (1.0 - along) * 0.45), flash, ..STILL };
        }

        let order = if leaves && many { 1.0 - along } else { along };
        let order = if self.style == Accelerate { order.sqrt() } else { order };
        let stagger = match self.style {
            _ if !many => 0.0,
            Accelerate | Wipe => 0.85,
            Typeout | Erase => 0.97,
            _ => 0.55,
        };
        let done = ((t - order * stagger) / (1.0 - stagger)).clamp(0.0, 1.0);
        let progress = if leaves { 1.0 - done } else { done };
        if progress <= 0.0 {
            return Motion { alpha: 0.0, ..STILL };
        }
        let still = Motion { flash, ..STILL };
        if progress >= 1.0 || self.style == None {
            return if self.style == None && leaves { Motion { alpha: 0.0, ..STILL } } else { still };
        }

        let soft = 1.0 - ease_out(progress);
        let alpha = (progress * 2.5).min(1.0);
        match self.style {
            Spring | Snap => {
                let s = progress - 1.0;
                let back = 1.0 + 4.0 * s * s * s + 3.0 * s * s;
                Motion { scale: 0.3 + 0.7 * back, dy: (1.0 - back) * 0.5, blur: soft * 1.5, alpha, ..still }
            }
            Tracking => Motion { dx: soft * 1.4, blur: soft * 3.0, alpha, ..still },
            Glitch | Scramble => {
                const NOISE: &[u8] = b"!<>-_/[]{}=+*^?#%&";
                let left = 1.0 - progress;
                let step = (progress * 12.0).floor();
                let noise = NOISE[(hash(seed as f32, step + 5.0) * NOISE.len() as f32) as usize % NOISE.len()] as char;
                Motion {
                    dx: (hash(seed as f32, step) - 0.5) * left * 1.2,
                    split: left * 2.8,
                    blur: left * 1.2,
                    instead: (progress < 0.55).then_some(noise),
                    alpha,
                    ..still
                }
            }
            Blink => Motion { alpha: 0.5 - 0.5 * (progress * 9.42478).cos(), ..still },
            Wipe | Accelerate => Motion { blur: soft * 2.0, dy: soft * 0.12, alpha, ..still },
            Dissolve => Motion { blur: soft * 7.0, scale: 1.0 + soft * 0.4, dy: -soft * 0.55, alpha, ..still },
            Pack(name) => Motion { pack: Some((name, progress)), ..still },
            Erase => Motion { instead: Some('_'), ..still },
            Typeout => still,
            _ => Motion { blur: soft * 6.0, scale: 1.0 + soft * 0.25, dy: soft * 0.2, alpha, ..still },
        }
    }
}

pub fn hash(a: f32, b: f32) -> f32 {
    ((a * 12.9898 + b * 78.233).sin() * 43758.547).rem_euclid(1.0)
}

pub fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

fn ease_in_out(t: f32) -> f32 {
    if t < 0.5 { 4.0 * t * t * t } else { 1.0 - (2.0 - 2.0 * t).powi(3) / 2.0 }
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(history: usize, lines: &[&str]) -> Screen {
        let columns = 20;
        let mut cells = Vec::new();
        let (mut cursor, mut input) = (0, Option::None);
        for (row, line) in lines.iter().enumerate() {
            if let Some(at) = line.chars().position(|c| c == '|') {
                cursor = row * columns + at;
                input = line.starts_with("$ ").then_some(row * columns + 2);
            }
            let suggested = line.find('{').map_or(usize::MAX, |i| line[..i].replace('|', "").len());
            let text = line.replace(['|', '{', '}'], "");
            cells.extend(format!("{text:columns$}").chars().enumerate().map(|(i, c)| Shown {
                c,
                color: [0; 3],
                variant: Variant { bold: false, italic: i >= suggested && c != ' ' },
                span: 1,
            }));
        }
        Screen { cells, columns, history, alternate: false, cursor, cursor_visible: true, input }
    }

    fn after(key: Option<Pressed>, from: Screen, to: Screen) -> Option<(String, Style, bool)> {
        let (mut fx, config) = (Effects::default(), Animations::default());
        fx.update(from, &config);
        if let Some(key) = key {
            fx.press(key, &config);
        }
        fx.update(to, &config);
        fx.running.last().map(|e| (e.cells.iter().map(|c| c.1.c).collect(), e.style, e.way == Way::Leave))
    }

    #[test]
    fn keys_at_a_prompt() {
        let s = |line: &str| screen(0, &["old", line, ""]);
        let is = |text: &str, style, leaves| Some((text.to_owned(), style, leaves));
        assert_eq!(after(Some(Pressed::Text('s')), s("$ l|"), s("$ ls|")), is("s", Glitch, false));
        assert_eq!(after(Some(Pressed::Text('x')), s("$ a|bc"), s("$ ax|bc")), is("x", Glitch, false));
        assert_eq!(after(Some(Pressed::Delete), s("$ ls|"), s("$ l|")), is("s", Dissolve, true));
        assert_eq!(after(Some(Pressed::Delete), s("$ git push|"), s("$ git |")), is("push", Dissolve, true));
        assert_eq!(after(Some(Pressed::Tab), s("$ cd Do|"), s("$ cd Documents|")), is("cuments", Scramble, false));
        assert_eq!(after(Some(Pressed::Vertical), s("$ |"), s("$ git log|")), is("gitlog", Wipe, false));
        assert_eq!(after(Some(Pressed::Enter), s("$ ls|"), s("$ ls|")), is("ls", Blur, false));
        assert_eq!(after(Some(Pressed::Text('c')), s("$ e|{cho hi}"), s("$ ec|{ho hi}")), is("c", Glitch, false));
        assert_eq!(after(Some(Pressed::Delete), s("$ ec|{ho hi}"), s("$ e|{cho hi}")), is("c", Dissolve, true));
        assert_eq!(after(Some(Pressed::Other), s("$ ec|{ho}"), s("$ echo|")), is("ho", Scramble, false));
        assert_eq!(after(Some(Pressed::Enter), s("$ ec|{ho}"), s("$ ec|")), is("ec", Blur, false));
        assert_eq!(after(Some(Pressed::Text('s')), s("Password: |"), s("Password: |")), Option::None);
    }

    #[test]
    fn full_screen_programs() {
        let typed = after(Some(Pressed::Text('i')), screen(0, &["> h", "", "|"]), screen(0, &["> hi", "", "|"]));
        assert_eq!(typed.unwrap().0, "i");
        let (mut fx, config) = (Effects::default(), Animations::default());
        fx.update(screen(0, &["ab|c", "def", ""]), &config);
        fx.press(Pressed::Text('j'), &config);
        fx.update(screen(0, &["abc", "de|f", ""]), &config);
        assert!(fx.running.is_empty() && fx.trail.is_some() && fx.active());
    }

    #[test]
    fn vim_draws_its_status_line_first() {
        let config = Animations::default();
        let (from, ruler) = (["a|bc def", "", "1,2"], ["a|bc def", "", "1,3"]);
        let newest = |key, steps: &[&[&str; 3]]| {
            let mut fx = Effects::default();
            fx.update(screen(0, &from), &config);
            fx.press(key, &config);
            steps.iter().for_each(|s| fx.update(screen(0, *s), &config));
            let letters: Option<String> = fx.running.last().map(|e| e.cells.iter().map(|c| c.1.c).collect());
            (letters, fx.trail.is_some())
        };
        assert_eq!(newest(Pressed::Text('x'), &[&ruler, &["ax|bc def", "", "1,3"]]), (Some("x".into()), false));
        assert_eq!(newest(Pressed::Text('a'), &[&ruler, &["abc| def", "", "1,4"]]), (Option::None, true));
        assert_eq!(newest(Pressed::Delete, &[&["|bc def", "", "1,1"]]), (Some("a".into()), false));
        assert_eq!(newest(Pressed::Delete, &[&["a|c def", "", "1,2"]]), (Option::None, false));
    }

    #[test]
    fn output_fades_in_unless_it_rushes_by() {
        let run = |to: Screen| {
            let (mut fx, config) = (Effects::default(), Animations::default());
            fx.update(screen(0, &["$ ls|", "", "", "", ""]), &config);
            fx.press(Pressed::Enter, &config);
            fx.running.clear();
            fx.update(to, &config);
            fx.running.last().map(|e| e.cells.len())
        };
        assert_eq!(run(screen(0, &["$ ls", "one", "two", "|", ""])), Some(6));
        assert_eq!(run(screen(0, &["$ ls", "one", "two", "$ |", ""])), Some(7));
        assert_eq!(run(screen(40, &["aaaa", "bbbb", "cccc", "dddd", "|"])), Option::None);
        assert_eq!(after(Option::None, screen(0, &["|", "", ""]), screen(0, &["x|", "", ""])), Option::None);
    }

    #[test]
    fn letters_follow_text_that_moves_up_and_end_where_they_belong() {
        let (mut fx, config) = (Effects::default(), Animations::default());
        fx.update(screen(5, &["", "$ ls|", ""]), &config);
        fx.press(Pressed::Enter, &config);
        std::thread::sleep(Duration::from_millis(60));
        assert!(fx.letters(5).contains_key(&(1, 3)));
        assert!(fx.letters(6).contains_key(&(0, 3)));
        for style in [TYPING, BACKSPACE, COMPLETION, HISTORY].concat() {
            let cells =
                vec![(0, Shown { c: 'a', color: [0; 3], variant: Variant { bold: false, italic: false }, span: 1 }); 5];
            let mut e = Effect {
                style,
                way: Way::Arrive,
                start: Instant::now(),
                lasts: Duration::from_secs(1),
                history: 0,
                cells,
                columns: 9,
                power: false,
            };
            for n in 0..5 {
                let end = e.motion(n, 1.0, n);
                assert!(end == STILL || end.dust.is_some_and(|t| t <= 0.0), "{style:?} arrives at {end:?}");
            }
            e.way = Way::Leave;
            for n in 0..5 {
                let end = e.motion(n, 1.0, n);
                assert!(end.alpha == 0.0 || end.dust.is_some_and(|t| t >= 0.55), "{style:?} leaves at {end:?}");
            }
        }
    }
}
