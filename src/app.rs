use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use alacritty_terminal::event::{Event as TermEvent, WindowSize};
use alacritty_terminal::grid::Scroll;
use alacritty_terminal::index::{Column, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{ClipboardType, TermMode};
use alacritty_terminal::vte::ansi::Rgb as TermRgb;
use notify::Watcher;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{CursorIcon, ResizeDirection, UserAttentionType, Window, WindowId};

use crate::blocks::Row;
use crate::command::{self, Command};
use crate::complete::{self, Item, Suggestions, Typed};
use crate::config::Config;
use crate::font::{Cell, Fonts};
use crate::fx::{Effects, Pressed};
use crate::gpu::{Frame, Gpu, Layers, Rect};
use crate::history::History;
use crate::record::{self, Recorder};
use crate::resident::Request;
use crate::session::{GridSize, Session, ShellEvent};
use crate::settings::{self, Kind, Panel, Row as SettingRow};
use crate::ui::{self, Action};
use crate::warm::{self, Spare};
use crate::{UserEvent, blocks, draw, keys, packs, platform, trace, tray};

const LONG: Duration = Duration::from_secs(10);
const FRAME: Duration = Duration::from_millis(8);
const BLINK: Duration = Duration::from_millis(500);
/// Shorter commands do not change the input box.
const SETTLE: Duration = Duration::from_millis(300);
const PULSE: Duration = Duration::from_millis(1200);
const BLINK_FOR: Duration = Duration::from_secs(15);

pub struct App {
    proxy: EventLoopProxy<UserEvent>,
    config: Config,
    config_broken: bool,
    fonts: Fonts,
    gpu: Option<Box<Gpu>>,
    windows: HashMap<WindowId, Win>,
    next_session: u64,
    notice: Option<String>,
    news: Option<String>,
    history: Option<History>,
    recorder: Option<Recorder>,
    saving: Vec<std::thread::JoinHandle<()>>,
    clipboard: Option<arboard::Clipboard>,
    first_dir: Option<PathBuf>,
    resident: bool,
    spare: Option<Box<Spare>>,
    warming: Option<(u64, Vec<TermEvent>)>,
    tray: Option<tray::Tray>,
    _watcher: Option<notify::RecommendedWatcher>,
}

struct Tab {
    panes: Vec<Pane>,
    focus: usize,
    split: bool,
}

struct Pane {
    session: Session,
    area: Rect,
    at: (f32, f32),
    grid: GridSize,
    /// Output and input have frames of their own, unless a full-screen program runs.
    boxed: bool,
    /// Where the cursor was in the last frame.
    cursor: (f32, f32),
    rows: Vec<Row>,
    alert: bool,
    messaged: Option<Instant>,
    fx: Effects,
    typed: Option<Typed>,
    ghost: Option<(String, Instant)>,
    shell_suggests: bool,
}

struct Palette {
    query: String,
    selected: usize,
}

struct Suggest {
    typed: String,
    items: Vec<Item>,
    selected: usize,
}

struct Win {
    // Declared before `window`, so it is dropped first.
    surface: Option<(wgpu::Surface<'static>, wgpu::SurfaceConfiguration)>,
    vertices: Option<wgpu::Buffer>,
    window: Arc<Window>,
    tabs: Vec<Tab>,
    active: usize,
    size: PhysicalSize<u32>,
    cell: Cell,
    px: f32,
    zoom: f32,
    focused: bool,
    hidden: bool,
    mods: ModifiersState,
    preedit: String,
    palette: Option<Palette>,
    suggest: Option<Suggest>,
    panel: Option<Panel>,
    mouse: PhysicalPosition<f64>,
    mouse_inside: bool,
    hits: Vec<(Rect, Action)>,
    hover: Option<Action>,
    icon: CursorIcon,
    reported: Option<u8>,
    selecting: bool,
    last_click: Option<(Instant, PhysicalPosition<f64>, u8)>,
    wheel: f32,
    key_at: Option<Instant>,
    typed: Instant,
    next_frame: Option<Instant>,
    /// When the input box has something new to say.
    settle: Option<Duration>,
    opened: Instant,
    drawn: bool,
}

impl Tab {
    fn visible(&self) -> std::ops::Range<usize> {
        if self.split { 0..self.panes.len() } else { self.focus..self.focus + 1 }
    }
}

impl Win {
    fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    fn pane(&self) -> Option<&Pane> {
        self.tab().and_then(|t| t.panes.get(t.focus))
    }

    fn pane_mut(&mut self) -> Option<&mut Pane> {
        self.tabs.get_mut(self.active).and_then(|t| t.panes.get_mut(t.focus))
    }

    fn scale(&self) -> f32 {
        self.window.scale_factor() as f32
    }

    fn padding(&self, config: &Config) -> f32 {
        (config.padding * self.scale()).round()
    }

    fn place(&self, config: &Config, i: usize, n: usize, boxed: bool) -> (Rect, (f32, f32), GridSize) {
        let (s, pad) = (self.scale(), self.padding(config));
        let u = |v: f32| (v * s).round();
        let (top, bottom) = (u(ui::HEADER), u(ui::STATUS));
        let (width, height) = (self.size.width as f32, self.size.height as f32 - top - bottom);
        let w = (width / n as f32).floor();
        let x = i as f32 * w;
        let area = [x, top, if i == 0 { w } else { width - x }, height];
        let (at, right, end) = if boxed {
            let side = pad + u(ui::BOX_SIDE);
            let input = self.cell.h + 2.0 * u(ui::BOX_INSIDE);
            let at = (x + side, top + pad + u(ui::BOX_TOP) + u(ui::BOX_INSIDE));
            (at, side, top + height - pad - input - u(ui::BOX_GAP) - u(ui::BOX_INSIDE))
        } else {
            ((x + pad, top + pad + u(ui::PANE_HEAD)), pad, top + height - pad / 2.0)
        };
        let grid = GridSize {
            cols: ((area[0] + area[2] - right - at.0) / self.cell.w).max(2.0) as usize,
            lines: ((end - at.1) / self.cell.h).max(1.0) as usize,
        };
        (area, at, grid)
    }

    fn layout(&mut self, config: &Config, fonts: &Fonts) {
        self.px = ((config.font.size + self.zoom) * self.scale()).clamp(6.0, 200.0);
        let cell = fonts.cell(self.px, config.font.line_height);
        let changed = cell != self.cell;
        self.cell = cell;
        let places = [1, 2].map(|n| [0, 1].map(|i| [false, true].map(|boxed| self.place(config, i, n, boxed))));
        for tab in &mut self.tabs {
            let visible = tab.visible();
            let n = visible.len();
            for (i, pane) in tab.panes[visible].iter_mut().enumerate() {
                let (area, at, grid) = places[n - 1][i][pane.boxed as usize];
                (pane.area, pane.at) = (area, at);
                if changed || grid != pane.grid {
                    pane.grid = grid;
                    pane.session.resize(grid, cell);
                }
            }
        }
        self.window.request_redraw();
    }

    /// Gives full-screen programs the whole pane, and takes it back when they end.
    fn fit_boxes(&mut self, config: &Config, fonts: &Fonts) {
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        let visible = tab.visible();
        let mut changed = false;
        for pane in &mut tab.panes[visible] {
            let full_screen = pane.session.term.lock().mode().contains(TermMode::ALT_SCREEN);
            let boxed = config.boxed() && pane.session.marked && !full_screen;
            changed |= std::mem::replace(&mut pane.boxed, boxed) != boxed;
        }
        if changed {
            self.layout(config, fonts);
        }
    }

    fn select_tab(&mut self, i: usize) {
        self.active = i;
        self.suggest = None;
        self.preedit.clear();
        self.seen();
    }

    fn select_pane(&mut self, i: usize) {
        if let Some(tab) = self.tabs.get_mut(self.active).filter(|t| i < t.panes.len()) {
            tab.focus = i;
        }
        self.suggest = None;
        self.preedit.clear();
        self.seen();
    }

    fn seen(&mut self) {
        if self.focused
            && let Some(tab) = self.tabs.get_mut(self.active)
        {
            let visible = tab.visible();
            tab.panes[visible].iter_mut().for_each(|p| p.alert = false);
        }
        self.window.set_title(&self.pane().map_or("ffs".into(), |p| p.session.label()));
        self.window.request_redraw();
    }

    fn mouse(&self) -> (f32, f32) {
        (self.mouse.x as f32, self.mouse.y as f32)
    }

    fn action(&self) -> Option<Action> {
        self.hits.iter().rev().find(|(rect, _)| ui::contains(*rect, self.mouse())).map(|h| h.1)
    }

    fn edge(&self) -> Option<ResizeDirection> {
        if self.window.is_maximized() {
            return None;
        }
        let (x, y) = self.mouse();
        if !ui::contains([0.0, 0.0, self.size.width as f32, self.size.height as f32], (x, y)) {
            return None;
        }
        let near = 5.0 * self.scale();
        let (left, right) = (x < near, x >= self.size.width as f32 - near);
        let (top, bottom) = (y < near, y >= self.size.height as f32 - near);
        Some(match (left, right, top, bottom) {
            (true, _, true, _) => ResizeDirection::NorthWest,
            (_, true, true, _) => ResizeDirection::NorthEast,
            (true, _, _, true) => ResizeDirection::SouthWest,
            (_, true, _, true) => ResizeDirection::SouthEast,
            (true, ..) => ResizeDirection::West,
            (_, true, ..) => ResizeDirection::East,
            (_, _, true, _) => ResizeDirection::North,
            (.., true) => ResizeDirection::South,
            _ => return None,
        })
    }

    /// What is under the mouse: the line, the column, and which half of the cell.
    fn mouse_row(&self) -> Option<(Row, usize, Side)> {
        let pane = self.pane()?;
        let (x, y) = ((self.mouse.x as f32 - pane.at.0) / self.cell.w, self.mouse.y as f32 - pane.at.1);
        let row = *pane.rows.iter().rev().find(|r| r.y <= y).or(pane.rows.first())?;
        let x = (x - row.shift as f32).max(row.skip as f32);
        let side = if x.fract() < 0.5 && (x as usize) < pane.grid.cols { Side::Left } else { Side::Right };
        Some((row, (x as usize).min(pane.grid.cols - 1), side))
    }

    /// Column and line as programs count them.
    fn mouse_cell(&self) -> Option<(usize, usize, Side)> {
        let (row, column, side) = self.mouse_row()?;
        let pane = self.pane()?;
        let line = row.line.0 + pane.session.term.lock().grid().display_offset() as i32;
        Some((column, (line.max(0) as usize).min(pane.grid.lines - 1), side))
    }

    fn mouse_point(&self) -> Option<(Point, Side)> {
        let (row, column, side) = self.mouse_row()?;
        Some((Point::new(row.line, Column(column)), side))
    }

    fn blinking(&self, config: &Config) -> bool {
        config.cursor_blink && self.focused && !self.hidden && self.typed.elapsed() < BLINK_FOR
    }

    fn attach(&mut self, gpu: &Gpu) -> Result<(), String> {
        let surface = gpu.instance.create_surface(self.window.clone()).map_err(|e| e.to_string())?;
        let caps = surface.get_capabilities(&gpu.adapter);
        let see_through = [wgpu::CompositeAlphaMode::PreMultiplied, wgpu::CompositeAlphaMode::PostMultiplied];
        let alpha_mode = see_through.into_iter().find(|mode| caps.alpha_modes.contains(mode));
        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::Fifo
        };
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: gpu.format,
            width: self.size.width.max(1),
            height: self.size.height.max(1),
            present_mode,
            alpha_mode: alpha_mode.unwrap_or(wgpu::CompositeAlphaMode::Auto),
            view_formats: vec![],
            desired_maximum_frame_latency: 1,
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&gpu.device, &config);
        self.surface = Some((surface, config));
        self.window.request_redraw();
        Ok(())
    }

    fn render(
        &mut self,
        gpu: &mut Gpu,
        fonts: &mut Fonts,
        config: &Config,
        notice: Option<(&str, bool)>,
        history: Option<&History>,
        recorder: &mut Option<Recorder>,
    ) {
        let mut recorder = recorder.as_mut().filter(|r| r.window == self.window.id());
        let recording = recorder.as_ref().map(|r| r.started.elapsed());
        if self.hidden || self.size.width == 0 || self.size.height == 0 || self.surface.is_none() {
            return;
        }
        let mut layers = self.layers(gpu, fonts, config, notice, history, recording);
        if gpu.full {
            gpu.clear_glyphs();
            layers = self.layers(gpu, fonts, config, notice, history, recording);
        }

        let Some((surface, surface_config)) = &mut self.surface else { return };
        let frame = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            wgpu::CurrentSurfaceTexture::Occluded | wgpu::CurrentSurfaceTexture::Validation => return,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Suboptimal(_) => {
                surface.configure(&gpu.device, surface_config);
                return self.window.request_redraw();
            }
            wgpu::CurrentSurfaceTexture::Timeout => return self.window.request_redraw(),
            wgpu::CurrentSurfaceTexture::Lost => {
                self.surface = None;
                if let Err(e) = self.attach(gpu) {
                    eprintln!("ffs: {e}");
                }
                return;
            }
        };

        let bytes: &[u8] = bytemuck::cast_slice(&layers.quads);
        let vertices = match self.vertices.take() {
            Some(buffer) if buffer.size() >= bytes.len() as u64 => buffer,
            _ => gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("quads"),
                size: (bytes.len() as u64).next_power_of_two().max(64 * 1024),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
        };
        gpu.queue.write_buffer(&vertices, 0, bytes);

        let view = frame.texture.create_view(&Default::default());
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        gpu.draw(&mut encoder, &view, &vertices, &layers, layers.quads.len());
        gpu.queue.submit(Some(encoder.finish()));
        self.window.pre_present_notify();
        gpu.queue.present(frame);
        if let Some(recorder) = &mut recorder {
            recorder.capture(gpu, &layers, &vertices);
        }
        self.vertices = Some(vertices);

        let animating = self.tab().is_some_and(|t| t.panes[t.visible()].iter().any(|p| p.fx.active()));
        let animating = animating || (self.focused && self.panel.as_ref().is_some_and(|p| p.animating(config)));
        let pulsing = config.suggestions == Suggestions::Keycap
            && self.pane().and_then(|p| p.ghost.as_ref()).is_some_and(|g| g.1.elapsed() < PULSE);
        let wait = if animating || pulsing { Some(FRAME) } else { recorder.map(|_| record::FRAME).or(self.settle) };
        self.next_frame = wait.map(|wait| Instant::now() + wait);

        trace("frame");
        if !self.drawn {
            self.drawn = true;
            trace(&format!(
                "window opened {:.1} ms before its first frame, at",
                self.opened.elapsed().as_secs_f64() * 1e3
            ));
        }
    }

    fn layers(
        &mut self,
        gpu: &mut Gpu,
        fonts: &mut Fonts,
        config: &Config,
        notice: Option<(&str, bool)>,
        history: Option<&History>,
        recording: Option<Duration>,
    ) -> Layers {
        let (theme, colors) = (config.theme(), config.theme().ui());
        let size = (self.size.width as f32, self.size.height as f32);
        let scale = self.scale();
        let cursor_on =
            !self.blinking(config) || (self.typed.elapsed().as_millis() / BLINK.as_millis()).is_multiple_of(2);
        let in_use = self.focused && self.palette.is_none() && !self.panel.as_ref().is_some_and(|p| p.focused);
        let mut view = ui::View {
            scale,
            mouse: if self.mouse_inside { self.mouse() } else { (-1.0, -1.0) },
            maximized: self.window.is_maximized(),
            split: self.tab().is_some_and(|t| t.split),
            tabs: Vec::new(),
            active: self.active,
            panes: Vec::new(),
            padding: self.padding(config),
            palette_keys: command::chord_of("palette", &config.keys),
            status: Default::default(),
            palette: self.palette.as_ref().map(|p| ui::Palette {
                query: p.query.clone(),
                selected: p.selected,
                entries: self
                    .entries(&p.query, &config.keys)
                    .into_iter()
                    .map(|(icon, name, keys, _)| (icon, name, keys))
                    .collect(),
            }),
            notice: notice.map(|(text, bad)| (text.to_owned(), bad)),
        };

        let mut frame = Frame::new(gpu, fonts, self.cell, self.px, size);
        frame.opacity = if recording.is_some() { 1.0 } else { config.opacity as f32 / 100.0 };
        let (top, bottom) = ((ui::HEADER * scale).round(), (ui::STATUS * scale).round());
        frame.picture([0.0, top, size.0, size.1 - top - bottom], 1.0 - config.wallpaper.transparency as f32 / 100.0);
        let animate = config.animations.on();
        let (mut anchor, mut settle) = (None, None);
        let padding = self.padding(config);
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            let active = i == self.active;
            let dot = if tab.panes.iter().any(|p| p.alert) {
                Some(colors.alert)
            } else {
                let running = !active && tab.panes.iter().any(|p| p.session.blocks().running());
                running.then_some(theme.accent)
            };
            let label = tab.panes.get(tab.focus).map(|p| p.session.label()).unwrap_or_default();
            view.tabs.push(ui::Tab { label, dot });
            if !active {
                continue;
            }
            for j in tab.visible() {
                let focused = j == tab.focus;
                let pane = &mut tab.panes[j];
                let term = pane.session.term.lock();
                let blocks = pane.session.blocks();
                let boxes = if pane.boxed {
                    let (rows, first) = blocks.boxed_rows(&term);
                    pane.rows = rows;
                    Some(arrange(&mut pane.rows, first, pane.area, pane.at, self.cell, padding, scale))
                } else {
                    pane.rows = blocks.rows(&term);
                    pane.rows.iter_mut().enumerate().for_each(|(i, row)| row.y = i as f32 * self.cell.h);
                    None
                };
                if animate {
                    pane.fx.update(draw::screen(&term, theme, blocks.at_prompt()), &config.animations);
                } else {
                    pane.fx.clear();
                }
                let drawing = draw::Pane {
                    term: &term,
                    blocks: &blocks,
                    rows: &pane.rows,
                    area: pane.area,
                    at: pane.at,
                    boxes,
                    active: focused,
                    focused: focused && in_use,
                    cursor_on,
                    preedit: if focused { &self.preedit } else { "" },
                    fx: &pane.fx,
                    scale,
                };
                draw::terminal(&mut frame, &drawing, theme, &colors);
                let typed = if focused { complete::typed(&term, &blocks) } else { None };
                pane.shell_suggests |= typed.as_ref().is_some_and(|t| t.suggested);
                if typed != pane.typed {
                    let on = config.suggestions != Suggestions::Off && !pane.shell_suggests;
                    let rest = typed.as_ref().filter(|t| on && t.room > 1).and_then(|t| {
                        let command = history?.suggest(&t.text, pane.session.folder.as_deref())?;
                        Some(command[t.text.len()..].to_owned())
                    });
                    pane.ghost = rest.map(|rest| (rest, Instant::now()));
                    pane.typed = typed;
                }
                if let (Some((rest, since)), Some(typed), None) = (&pane.ghost, &pane.typed, &self.suggest) {
                    let pulse = (since.elapsed().as_secs_f32() / PULSE.as_secs_f32()).min(1.0);
                    let key = (config.suggestions == Suggestions::Keycap)
                        .then(|| (pulse * std::f32::consts::PI * 3.0).sin().abs() * (1.0 - pulse));
                    draw::suggestion(&mut frame, &drawing, rest, typed.room, key, theme);
                }
                if boxes.is_some() {
                    let empty = pane.typed.as_ref().is_some_and(|t| t.text.is_empty() && !t.suggested);
                    let hint = match blocks.current() {
                        // Most commands end at once, and a word that only flashes up is noise.
                        Some((_, since)) if since.elapsed() < SETTLE => {
                            settle = Some(SETTLE - since.elapsed());
                            draw::Hint::None
                        }
                        Some((command, _)) => {
                            let name: String = command.chars().filter(|c| !c.is_control()).take(80).collect();
                            draw::Hint::Running(format!("{name} is running and gets your keys"))
                        }
                        None if blocks.starting() => draw::Hint::Muted(format!("Starting {}...", pane.session.shell)),
                        None if empty && self.preedit.is_empty() => draw::Hint::Muted("Type a command".into()),
                        None => draw::Hint::None,
                    };
                    draw::boxes(&mut frame, &drawing, &hint, theme, &colors);
                }
                if focused {
                    let cursor = term.grid().cursor.point;
                    if let Some(row) = pane.rows.iter().find(|r| r.line == cursor.line) {
                        let x = (cursor.column.0 as i32 + row.shift) as f32 * self.cell.w;
                        pane.cursor = (pane.at.0 + x, pane.at.1 + row.y);
                    }
                    anchor = Some(pane.cursor);
                    if let Some(open) = &mut self.suggest {
                        match &pane.typed {
                            Some(typed) if typed.text == open.typed => {}
                            Some(typed) => {
                                (open.typed, open.selected) = (typed.text.clone(), 0);
                                open.items = history.map_or(Vec::new(), |h| suggestions(&pane.session, &typed.text, h));
                            }
                            None => open.items.clear(),
                        }
                        if open.items.is_empty() {
                            self.suggest = None;
                        }
                    }
                }
                view.panes.push(ui::PaneHead {
                    index: j,
                    area: pane.area,
                    place: pane.session.place(),
                    branch: pane.session.branch.clone(),
                    took: pane.session.took.map(blocks::time),
                    focused,
                    alert: pane.alert,
                    boxed: pane.boxed,
                });
                if focused {
                    let os = match std::env::consts::OS {
                        "windows" => "Windows",
                        "macos" => "macOS",
                        _ => "Linux",
                    };
                    let family = &config.font.family;
                    let family = if family.is_empty() { "Spline Sans Mono" } else { family };
                    let size = config.font.size + self.zoom;
                    view.status = (
                        format!("{os} · {}", pane.session.shell),
                        format!("{}×{}    {family} {size}px", pane.grid.cols, pane.grid.lines),
                    );
                }
            }
        }
        let mut hits = ui::draw(&mut frame, &view, theme);
        if let Some(tab) = self.tabs.get(self.active).filter(|_| self.palette.is_none()) {
            for j in tab.visible() {
                let pane = &tab.panes[j];
                for row in &pane.rows {
                    if let Some(id) = row.block {
                        let y = pane.at.1 + row.y;
                        hits.push(([pane.at.0 - 18.0 * scale, y, 13.0 * scale, self.cell.h], Action::Block(j, id)));
                    }
                }
            }
        }
        if let Some(panel) = self.panel.as_mut().filter(|_| self.palette.is_none()) {
            panel.draw(&mut frame, config, scale, view.mouse, &mut hits);
        }
        if let (Some(open), Some(at), None) = (&self.suggest, anchor, &self.palette) {
            ui::suggestions(&mut frame, at, &open.items, open.selected, theme, scale, view.mouse, &mut hits);
        }
        if let Some(time) = recording {
            frame.only_on_screen();
            ui::recording(&mut frame, time, &command::chord_of("record", &config.keys), theme, scale);
        }
        self.hits = hits;
        self.settle = settle;
        frame.finish()
    }

    fn entries(&self, query: &str, keys: &command::Keys) -> Vec<(char, String, String, Command)> {
        let tabs: Vec<String> =
            self.tabs.iter().filter_map(|t| t.panes.get(t.focus)).map(|p| p.session.label()).collect();
        command::search(query, if tabs.len() > 1 { &tabs } else { &[] }, keys)
    }
}

impl App {
    pub fn new(proxy: EventLoopProxy<UserEvent>, first_dir: PathBuf, resident: bool) -> Self {
        let (config, config_error) = match Config::load() {
            Ok(config) => (config, None),
            Err(e) => (Config::default(), Some(e)),
        };
        let (fonts, font_error) = Fonts::new(&config.font.family);
        Self {
            _watcher: watch_config(proxy.clone()),
            proxy,
            config,
            config_broken: config_error.is_some(),
            fonts,
            gpu: None,
            windows: HashMap::new(),
            next_session: 0,
            notice: config_error.or(font_error),
            news: None,
            history: None,
            recorder: None,
            saving: Vec::new(),
            clipboard: None,
            first_dir: Some(first_dir),
            resident,
            spare: None,
            warming: None,
            tray: None,
        }
    }

    fn start_gpu(&self, event_loop: &ActiveEventLoop) {
        let display = event_loop.owned_display_handle();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let start = |backends: wgpu::Backends| {
                let mut descriptor = wgpu::InstanceDescriptor::new_with_display_handle(Box::new(display.clone()));
                descriptor.backends = wgpu::Backends::from_env().unwrap_or(backends);
                // Needed for transparent windows.
                descriptor.backend_options.dx12.presentation_system = wgpu::Dx12SwapchainKind::DxgiFromVisual;
                let lost = proxy.clone();
                Gpu::new(descriptor, move || {
                    let _ = lost.send_event(UserEvent::GpuLost);
                })
            };
            let gpu = if cfg!(windows) {
                // DX12 has the lowest latency here, the rest is fallback.
                start(wgpu::Backends::DX12).or_else(|_| start(wgpu::Backends::all()))
            } else {
                start(wgpu::Backends::all())
            };
            let _ = proxy.send_event(UserEvent::GpuReady(gpu.map(Box::new)));
        });
    }

    fn open_window(&mut self, event_loop: &ActiveEventLoop, dir: &Path, env: HashMap<String, String>) {
        let opened = Instant::now();
        let attributes = Window::default_attributes()
            .with_title("ffs")
            .with_decorations(false)
            .with_transparent(true)
            .with_visible(false)
            .with_min_inner_size(LogicalSize::new(480.0, 280.0))
            .with_inner_size(LogicalSize::new(1160.0, 720.0));
        #[cfg(windows)]
        let attributes = {
            use winit::platform::windows::{CornerPreference, IconExtWindows, WindowAttributesExtWindows};
            attributes
                .with_undecorated_shadow(true)
                .with_corner_preference(CornerPreference::Round)
                .with_window_icon(winit::window::Icon::from_resource(1, None).ok())
                // Avoids a white backing surface when transparent.
                .with_no_redirection_bitmap(true)
        };
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(e) => return eprintln!("ffs: could not open a window: {e}"),
        };
        window.set_ime_allowed(true);
        platform::blur_behind(&window, self.config.blur);
        trace("window");
        let mut win = Win {
            surface: None,
            vertices: None,
            size: window.inner_size(),
            window,
            tabs: Vec::new(),
            active: 0,
            cell: self.fonts.cell(self.config.font.size, self.config.font.line_height),
            px: self.config.font.size,
            zoom: 0.0,
            focused: true,
            hidden: false,
            mods: ModifiersState::empty(),
            preedit: String::new(),
            palette: None,
            suggest: None,
            panel: None,
            mouse: PhysicalPosition::new(-1.0, -1.0),
            mouse_inside: false,
            hits: Vec::new(),
            hover: None,
            icon: CursorIcon::Default,
            reported: None,
            selecting: false,
            last_click: None,
            wheel: 0.0,
            key_at: None,
            typed: opened,
            next_frame: None,
            settle: None,
            opened,
            drawn: false,
        };
        win.layout(&self.config, &self.fonts);
        let id = win.window.id();
        self.windows.insert(id, win);
        self.open_tab(id, dir, env);
        trace("shell started");
        if let (Some(gpu), Some(win)) = (&self.gpu, self.windows.get_mut(&id))
            && let Err(e) = win.attach(gpu)
        {
            self.notice = Some(e);
        }
        self.show(id);
    }

    fn show(&mut self, id: WindowId) {
        let (Some(gpu), Some(win)) = (&mut self.gpu, self.windows.get_mut(&id)) else { return };
        if !win.drawn {
            let notice = notice(&self.notice, &self.news);
            win.render(gpu, &mut self.fonts, &self.config, notice, self.history.as_ref(), &mut self.recorder);
            win.window.set_visible(true);
            win.window.focus_window();
        }
    }

    fn start_session(&mut self, id: WindowId, dir: &Path, n: usize, env: HashMap<String, String>) -> Option<Pane> {
        let win = self.windows.get(&id)?;
        let boxed = self.config.boxed();
        let (cell, (area, at, grid)) = (win.cell, win.place(&self.config, n - 1, n, boxed));
        let session = match self.take_spare(dir, &env, grid, cell) {
            Some(session) => Ok(session),
            None => {
                self.next_session += 1;
                Session::start(self.next_session, &self.config, dir, grid, cell, env, self.proxy.clone())
            }
        };
        match session {
            Ok(session) => Some(Pane {
                session,
                area,
                at,
                grid,
                boxed,
                cursor: at,
                rows: Vec::new(),
                alert: false,
                messaged: None,
                fx: Effects::default(),
                typed: None,
                ghost: None,
                shell_suggests: false,
            }),
            Err(e) => {
                self.notice = Some(e);
                self.redraw_all();
                None
            }
        }
    }

    fn take_spare(&mut self, dir: &Path, env: &HashMap<String, String>, grid: GridSize, cell: Cell) -> Option<Session> {
        if !self.spare.as_ref()?.is_current(env) {
            self.spare = None;
            return None;
        }
        let spare = self.spare.as_mut()?;
        if spare.grid != grid {
            spare.grid = grid;
            spare.session.resize(grid, cell);
        }
        if !spare.go_to(dir) {
            return None;
        }
        trace("took the spare shell");
        self.spare.take().map(|spare| spare.session)
    }

    fn warm_up(&mut self, grid: GridSize, cell: Cell) {
        if !self.config.prewarm || !self.config.shell_integration || self.spare.is_some() || self.warming.is_some() {
            return;
        }
        let Some(folder) = Config::data_dir() else { return };
        self.next_session += 1;
        let id = self.next_session;
        self.warming = Some((id, Vec::new()));
        let (config, proxy) = (self.config.clone(), self.proxy.clone());
        std::thread::spawn(move || {
            let started = SystemTime::now();
            let env = platform::current_env();
            let go = folder.join(format!("go-{}-{id}.txt", std::process::id()));
            let mut with_go = env.clone();
            with_go.insert("FFS_GO".into(), go.to_string_lossy().into_owned());
            let home = warm::home().unwrap_or(Path::new("."));
            let spare = Session::start(id, &config, home, grid, cell, with_go, proxy.clone())
                .map(|session| Box::new(Spare { session, grid, env, started, go }));
            let _ = proxy.send_event(UserEvent::Spare(spare));
        });
    }

    fn open_tab(&mut self, id: WindowId, dir: &Path, env: HashMap<String, String>) {
        let Some(pane) = self.start_session(id, dir, 1, env) else { return };
        let Some(win) = self.windows.get_mut(&id) else { return };
        win.tabs.push(Tab { panes: vec![pane], focus: 0, split: false });
        win.layout(&self.config, &self.fonts);
        win.select_tab(win.tabs.len() - 1);
    }

    fn split(&mut self, id: WindowId) {
        let Some(win) = self.windows.get(&id) else { return };
        let (Some(tab), dir) = (win.tab(), self.folder(id)) else { return };
        let pane = if tab.panes.len() < 2 {
            let Some(pane) = self.start_session(id, &dir, 2, platform::current_env()) else { return };
            Some(pane)
        } else {
            None
        };
        let Some(win) = self.windows.get_mut(&id) else { return };
        let Some(tab) = win.tabs.get_mut(win.active) else { return };
        tab.split = pane.is_some() || !tab.split;
        if let Some(pane) = pane {
            tab.panes.push(pane);
            tab.focus = 1;
        }
        win.layout(&self.config, &self.fonts);
        win.seen();
    }

    fn close_pane(&mut self, event_loop: &ActiveEventLoop, id: WindowId, i: usize, j: usize) {
        let Some(win) = self.windows.get_mut(&id) else { return };
        let Some(tab) = win.tabs.get_mut(i).filter(|t| j < t.panes.len()) else { return };
        tab.panes.remove(j);
        tab.focus = 0;
        tab.split = false;
        if tab.panes.is_empty() {
            win.tabs.remove(i);
            if win.tabs.is_empty() {
                return self.close_window(event_loop, id);
            }
            if i < win.active || win.active == win.tabs.len() {
                win.active -= 1;
            }
        }
        win.preedit.clear();
        win.layout(&self.config, &self.fonts);
        win.seen();
    }

    fn close_window(&mut self, event_loop: &ActiveEventLoop, id: WindowId) {
        if self.recorder.as_ref().is_some_and(|r| r.window == id) {
            self.stop_recording();
        }
        if let Some(win) = self.windows.remove(&id) {
            platform::hide(&win.window);
        }
        if self.windows.is_empty() && !(self.resident && self.config.background) {
            event_loop.exit();
        }
    }

    fn folder(&self, id: WindowId) -> PathBuf {
        let folder = self.windows.get(&id).and_then(Win::pane).and_then(|p| p.session.folder.clone());
        folder.or_else(dirs::home_dir).unwrap_or_default()
    }

    fn load_wallpaper(&mut self) {
        let wallpaper = self.config.wallpaper.clone();
        if wallpaper.image.is_empty() {
            if let Some(gpu) = &mut self.gpu {
                gpu.set_wallpaper(None);
            }
            return;
        }
        let (theme, proxy) = (self.config.theme(), self.proxy.clone());
        std::thread::spawn(move || {
            let picture = crate::wallpaper::load(&wallpaper, theme);
            let _ = proxy.send_event(UserEvent::Wallpaper(wallpaper, picture));
        });
    }

    fn reload_config(&mut self) {
        let config = match Config::load() {
            Ok(config) => config,
            Err(e) => {
                self.notice = Some(e);
                self.config_broken = true;
                return self.redraw_all();
            }
        };
        if config == self.config && !self.config_broken {
            return;
        }
        self.config_broken = false;
        self.notice = None;
        self.apply(config);
    }

    fn apply(&mut self, config: Config) {
        if config.font.family != self.config.font.family {
            (self.fonts, self.notice) = Fonts::new(&config.font.family);
            if let Some(gpu) = &mut self.gpu {
                gpu.clear_glyphs();
            }
        }
        let old = std::mem::replace(&mut self.config, config);
        let shell = |c: &Config| (c.shell.clone(), c.shell_integration, c.prewarm, c.scrollback);
        if shell(&old) != shell(&self.config) {
            self.spare = None;
        }
        self.update_tray();
        self.load_effects();
        let picture = |c: &Config| (c.wallpaper.image.clone(), c.wallpaper.style, c.theme.clone());
        if picture(&old) != picture(&self.config) {
            self.load_wallpaper();
        }
        for win in self.windows.values_mut() {
            if old.blur != self.config.blur {
                platform::blur_behind(&win.window, self.config.blur);
            }
            if old.animations != self.config.animations
                && let Some(panel) = &mut win.panel
            {
                panel.restart_demos();
            }
            win.layout(&self.config, &self.fonts);
            for pane in win.tabs.iter_mut().flat_map(|t| &mut t.panes) {
                pane.session.configure(&self.config);
                (pane.typed, pane.ghost) = (None, None);
            }
        }
        self.redraw_all();
    }

    fn load_effects(&mut self) {
        let moves = &self.config.animations;
        let wanted = [moves.typing, moves.backspace, moves.completion, moves.history];
        if let Some(Err(e)) = self.gpu.as_mut().map(|gpu| gpu.load_effects(&wanted)) {
            self.notice = Some(e);
        }
    }

    fn update_tray(&mut self) {
        let wanted = self.resident && self.config.background;
        if !wanted {
            self.tray = None;
        } else if self.tray.is_none() {
            self.tray = tray::show(self.proxy.clone());
        }
    }

    fn change(&mut self, text: Result<String, String>, save: bool) {
        let config = text.and_then(|text| {
            let config = Config::parse(&text)?;
            if save {
                settings::save(&text)?;
            }
            Ok(config)
        });
        match config {
            Ok(config) => {
                (self.config_broken, self.notice) = (false, None);
                self.apply(config);
            }
            Err(e) => self.complain(&e.replace('\n', " ")),
        }
    }

    fn lose_gpu(&mut self, event_loop: &ActiveEventLoop) {
        self.gpu = None;
        self.stop_recording();
        for win in self.windows.values_mut() {
            win.surface = None;
            win.vertices = None;
        }
        self.start_gpu(event_loop);
    }

    fn redraw_all(&self) {
        self.windows.values().for_each(|w| w.window.request_redraw());
    }

    fn say(&mut self, text: &str) {
        (self.notice, self.news) = (None, Some(text.into()));
        self.redraw_all();
    }

    fn complain(&mut self, text: &str) {
        self.notice = Some(text.into());
        self.redraw_all();
    }

    fn clipboard(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.clipboard.is_none() {
            self.clipboard = arboard::Clipboard::new().ok();
        }
        self.clipboard.as_mut()
    }

    fn copy(&mut self, text: String) {
        if let Some(Err(e)) = self.clipboard().map(|c| c.set_text(text)) {
            self.complain(&format!("Could not copy: {e}"));
        }
    }

    fn paste(&mut self, id: WindowId, text: &str) {
        let Some(pane) = self.windows.get(&id).and_then(Win::pane) else { return };
        let mut term = pane.session.term.lock();
        let bytes = keys::paste(text, *term.mode());
        term.scroll_display(Scroll::Bottom);
        drop(term);
        pane.session.write(bytes);
    }

    fn run(&mut self, event_loop: &ActiveEventLoop, id: WindowId, command: Command) {
        let folder = self.folder(id);
        let Some(win) = self.windows.get_mut(&id) else { return };
        match command {
            Command::NewWindow => self.open_window(event_loop, &folder, platform::current_env()),
            Command::NewTab => self.open_tab(id, &folder, platform::current_env()),
            Command::Close => {
                let (i, j) = (win.active, win.tab().map_or(0, |t| t.focus));
                self.close_pane(event_loop, id, i, j);
            }
            Command::Tab(i) if i < win.tabs.len() => win.select_tab(i),
            Command::Tab(_) => {}
            Command::NextTab | Command::PreviousTab => {
                let n = win.tabs.len().max(1);
                let step = if matches!(command, Command::NextTab) { 1 } else { n - 1 };
                win.select_tab((win.active + step) % n);
            }
            Command::Split => self.split(id),
            Command::OtherPane => {
                if let Some(other) = win.tab().map(|t| 1 - t.focus) {
                    win.select_pane(other);
                    win.layout(&self.config, &self.fonts);
                }
            }
            Command::Palette => {
                win.palette = match win.palette {
                    Some(_) => None,
                    None => Some(Palette { query: String::new(), selected: 0 }),
                };
                win.window.request_redraw();
            }
            Command::Settings => {
                win.panel = if win.panel.is_some() { None } else { Some(Panel::new()) };
                packs::load();
                win.window.request_redraw();
            }
            Command::Suggest => self.suggest(id),
            Command::Record => self.record(id),
            Command::Copy => {
                let text = win.pane().and_then(|p| p.session.term.lock().selection_to_string());
                if let Some(text) = text.filter(|t| !t.is_empty()) {
                    self.copy(text);
                }
            }
            Command::Paste => {
                if let Some(text) = self.clipboard().and_then(|c| c.get_text().ok()) {
                    self.paste(id, &text);
                }
            }
            Command::Zoom(step) => {
                win.zoom = if step == 0.0 { 0.0 } else { (win.zoom + step).clamp(-7.0, 60.0) };
                win.layout(&self.config, &self.fonts);
            }
            Command::Scroll(scroll) => {
                if let Some(pane) = win.pane() {
                    pane.session.term.lock().scroll_display(scroll);
                }
                win.window.request_redraw();
            }
            Command::PreviousBlock | Command::NextBlock => {
                if let Some(pane) = win.pane() {
                    let mut term = pane.session.term.lock();
                    pane.session.blocks().jump(&mut term, matches!(command, Command::NextBlock));
                }
                win.window.request_redraw();
            }
            Command::CopyOutput | Command::Rerun | Command::Collapse => self.use_block(id, command),
        }
    }

    fn suggest(&mut self, id: WindowId) {
        let (Some(win), Some(history)) = (self.windows.get_mut(&id), &self.history) else { return };
        win.window.request_redraw();
        if win.suggest.take().is_some() {
            return;
        }
        let Some(pane) = win.pane() else { return };
        let typed = complete::typed(&pane.session.term.lock(), &pane.session.blocks());
        let items = typed.as_ref().map_or(Vec::new(), |t| suggestions(&pane.session, &t.text, history));
        match typed {
            Some(typed) if !items.is_empty() => win.suggest = Some(Suggest { typed: typed.text, items, selected: 0 }),
            Some(_) => self.say("Nothing to suggest here."),
            None => self.say("Suggestions work at a prompt."),
        }
    }

    fn take_suggestion(&mut self, id: WindowId, i: usize) {
        let Some(win) = self.windows.get_mut(&id) else { return };
        let Some(open) = win.suggest.take() else { return };
        win.window.request_redraw();
        let Some(pane) = win.pane_mut() else { return };
        let typed = complete::typed(&pane.session.term.lock(), &pane.session.blocks());
        if let Some(item) = open.items.get(i).filter(|_| typed.is_some_and(|t| t.text == open.typed)) {
            pane.fx.press(Pressed::Tab, &self.config.animations);
            pane.session.write(item.keys());
        }
    }

    fn suggestion_key(&mut self, id: WindowId, key: &Key) -> bool {
        let Some(win) = self.windows.get_mut(&id).filter(|w| w.mods.is_empty()) else { return false };
        let Key::Named(key) = key else { return false };
        if let Some(open) = &mut win.suggest {
            let n = open.items.len().max(1);
            match key {
                NamedKey::Escape => win.suggest = None,
                NamedKey::ArrowDown => open.selected = (open.selected + 1) % n,
                NamedKey::ArrowUp => open.selected = (open.selected + n - 1) % n,
                NamedKey::Enter | NamedKey::Tab => {
                    let i = open.selected;
                    self.take_suggestion(id, i);
                    return true;
                }
                _ => return false,
            }
            win.window.request_redraw();
            return true;
        }
        if !matches!(key, NamedKey::ArrowRight | NamedKey::End) {
            return false;
        }
        let Some(pane) = win.pane_mut() else { return false };
        let Some((rest, _)) = &pane.ghost else { return false };
        if complete::typed(&pane.session.term.lock(), &pane.session.blocks()) != pane.typed {
            return false;
        }
        pane.session.write(rest.clone().into_bytes());
        pane.fx.press(Pressed::Other, &self.config.animations);
        true
    }

    fn record(&mut self, id: WindowId) {
        if self.recorder.is_some() {
            return self.stop_recording();
        }
        let (Some(win), Some(gpu)) = (self.windows.get(&id), &self.gpu) else { return };
        match Recorder::start(gpu, id, (win.size.width, win.size.height), &self.config.recording) {
            Ok(recorder) => {
                (self.recorder, self.notice, self.news) = (Some(recorder), None, None);
                self.redraw_all();
            }
            Err(e) => self.complain(&e),
        }
    }

    fn stop_recording(&mut self) {
        let Some(recorder) = self.recorder.take() else { return };
        let (worker, proxy) = (recorder.stop(self.gpu.as_deref()), self.proxy.clone());
        self.saving.retain(|thread| !thread.is_finished());
        self.saving.push(std::thread::spawn(move || {
            let done = worker.join().unwrap_or_else(|_| Err("The recording failed.".into()));
            let _ = proxy.send_event(UserEvent::Recorded(done));
        }));
        self.say("Saving the recording...");
    }

    fn use_block(&mut self, id: WindowId, command: Command) {
        let Some(win) = self.windows.get(&id) else { return };
        let Some(session) = win.pane().map(|p| &p.session) else { return };
        let term = session.term.lock();
        let mut blocks = session.blocks();
        let Some(block) = blocks.target() else {
            drop((term, blocks));
            return self.say("No command has run here yet.");
        };
        match command {
            Command::Collapse => {
                blocks.toggle_collapsed(block);
                win.window.request_redraw();
            }
            Command::CopyOutput => {
                let text = blocks.output(&term, block);
                drop((term, blocks));
                match text {
                    Some(text) => self.copy(text),
                    None => self.say("That command printed nothing, or it is no longer in the scrollback."),
                }
            }
            _ => {
                let ready = blocks.at_prompt();
                let text = blocks.get(block).map(|b| b.command.clone()).unwrap_or_default();
                blocks.selected = None;
                drop((term, blocks));
                // Never press Enter: the text may come from untrusted output.
                match text.as_str() {
                    _ if !ready => self.say("Wait until the command that runs now has ended."),
                    "" => {}
                    text => self.paste(id, text),
                }
            }
        }
    }

    fn click(&mut self, event_loop: &ActiveEventLoop, id: WindowId, action: Action, twice: bool) {
        let Some(win) = self.windows.get_mut(&id) else { return };
        match action {
            Action::Tab(i) => win.select_tab(i),
            Action::CloseTab(i) => self.close_tab(event_loop, id, i),
            Action::NewTab => self.run(event_loop, id, Command::NewTab),
            Action::Palette => self.run(event_loop, id, Command::Palette),
            Action::Split => self.run(event_loop, id, Command::Split),
            Action::Minimize => win.window.set_minimized(true),
            Action::Maximize => win.window.set_maximized(!win.window.is_maximized()),
            Action::CloseWindow => self.close_window(event_loop, id),
            Action::MoveWindow if twice => win.window.set_maximized(!win.window.is_maximized()),
            Action::MoveWindow => drop(win.window.drag_window()),
            Action::Pane(i) => win.select_pane(i),
            Action::Block(pane, block) => {
                win.select_pane(pane);
                if let Some(pane) = win.pane() {
                    pane.session.blocks().toggle_collapsed(block);
                }
            }
            Action::Entry(i) => self.choose(event_loop, id, i),
            Action::Suggestion(i) => self.take_suggestion(id, i),
            Action::Dismiss => {
                win.palette = None;
                win.window.request_redraw();
            }
            Action::Nothing => {}
            Action::Settings => self.run(event_loop, id, Command::Settings),
            Action::ClosePanel => {
                win.panel = None;
                win.window.request_redraw();
            }
            Action::Panel | Action::Page(_) | Action::Row(..) | Action::Slide(_) => self.panel_click(id, action),
        }
    }

    fn close_tab(&mut self, event_loop: &ActiveEventLoop, id: WindowId, i: usize) {
        let panes = self.windows.get(&id).and_then(|w| w.tabs.get(i)).map_or(0, |t| t.panes.len());
        (0..panes).rev().for_each(|j| self.close_pane(event_loop, id, i, j));
    }

    fn set(&mut self, name: &str, value: &str, save: bool) {
        let text = settings::file_text().and_then(|text| settings::find(name).expect("a setting").write(&text, value));
        self.change(text, save);
    }

    fn panel_click(&mut self, id: WindowId, action: Action) {
        let Some(win) = self.windows.get_mut(&id) else { return };
        win.window.request_redraw();
        let (scale, x) = (win.scale(), win.mouse.x as f32);
        let hit = win.hits.iter().rev().find(|h| h.1 == action).map(|h| h.0);
        let Some(panel) = &mut win.panel else { return };
        panel.focused = true;
        panel.capturing = None;
        match action {
            Action::Page(page) => panel.show(page),
            Action::Slide(i) => {
                let Some([left, top, width, height]) = hit else { return };
                let side = (8.0 * scale).round();
                (panel.selected, panel.sliding) = (i, Some((i, [left + side, top, width - 2.0 * side, height])));
                self.slide(id, x, false);
            }
            Action::Row(i, choice) => {
                panel.selected = i;
                self.choose_setting(id, i, Some(choice));
            }
            _ => {}
        }
    }

    fn slide(&mut self, id: WindowId, x: f32, save: bool) {
        let Some(panel) = self.windows.get(&id).and_then(|w| w.panel.as_ref()) else { return };
        if let Some((setting, value)) = panel.slide(&panel.rows(&self.config), x)
            && (save || setting.read(&self.config) != value)
        {
            self.set(setting.name, &value, save);
        }
    }

    fn choose_setting(&mut self, id: WindowId, i: usize, choice: Option<usize>) {
        let Some(panel) = self.windows.get_mut(&id).and_then(|w| w.panel.as_mut()) else { return };
        let rows = panel.rows(&self.config);
        match rows.get(i) {
            Some(SettingRow::Setting(setting, _)) if matches!(setting.kind, Kind::Picture) => {
                match choice.and_then(settings::picture_choice) {
                    Some(value) => self.set(setting.name, value, true),
                    None => self.choose_picture(),
                }
            }
            Some(SettingRow::Setting(setting, _)) => {
                let chosen = choice.filter(|_| !matches!(setting.kind, Kind::Switch));
                let value = match chosen {
                    Some(k) => setting.choices().get(k).cloned(),
                    None => setting.step(&self.config, true),
                };
                if let Some(value) = value {
                    self.set(setting.name, &value, true);
                }
            }
            Some(SettingRow::Theme(theme, _)) => self.set("theme", theme.name, true),
            Some(SettingRow::Font(name, _)) => self.set("font", name, true),
            Some(&SettingRow::Key(command, ..)) => panel.capturing = Some(command),
            Some(SettingRow::Note(_)) | None => {}
        }
    }

    fn choose_picture(&self) {
        // macOS only opens dialogs from the main thread.
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Choose a wallpaper")
            .add_filter("Pictures", &["png", "jpg", "jpeg", "gif", "bmp", "webp"])
            .pick_file();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            if let Some(file) = pollster::block_on(dialog) {
                let _ = proxy.send_event(UserEvent::Picture(file.path().to_owned()));
            }
        });
    }

    fn panel_key(&mut self, id: WindowId, event: &KeyEvent) {
        let Some(win) = self.windows.get_mut(&id) else { return };
        win.window.request_redraw();
        let mods = win.mods;
        let Some(panel) = &mut win.panel else { return };
        if let Some(command) = panel.capturing {
            let chord = match &event.logical_key {
                Key::Named(NamedKey::Escape) => {
                    panel.capturing = None;
                    return;
                }
                Key::Named(NamedKey::Backspace) => String::new(),
                key => match command::pressed(key, mods) {
                    Some(chord) => chord,
                    None => return,
                },
            };
            if let Some(other) = command::holder(&chord, &self.config.keys).filter(|&other| other != command) {
                return self.say(&format!("{chord} already belongs to \"{}\".", command::name(other)));
            }
            panel.capturing = None;
            let text = settings::file_text().and_then(|text| settings::write_key(&text, command::id(command), &chord));
            return self.change(text, true);
        }
        let rows = panel.rows(&self.config);
        let selected = panel.selected;
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => win.panel = None,
            Key::Named(NamedKey::Tab) => {
                let step = if mods.shift_key() { panel.pages() - 1 } else { 1 };
                panel.show(panel.page + step);
            }
            Key::Named(key @ (NamedKey::ArrowUp | NamedKey::ArrowDown)) => {
                panel.select(*key == NamedKey::ArrowDown, &rows);
            }
            Key::Named(key @ (NamedKey::ArrowLeft | NamedKey::ArrowRight)) => {
                if let Some(SettingRow::Setting(setting, _)) = rows.get(selected)
                    && let Some(value) = setting.step(&self.config, *key == NamedKey::ArrowRight)
                {
                    self.set(setting.name, &value, true);
                }
            }
            Key::Named(NamedKey::Enter | NamedKey::Space) => self.choose_setting(id, selected, None),
            _ => {}
        }
    }

    fn choose(&mut self, event_loop: &ActiveEventLoop, id: WindowId, i: usize) {
        let Some(win) = self.windows.get_mut(&id) else { return };
        let Some(palette) = win.palette.take() else { return };
        win.window.request_redraw();
        if let Some(&(.., command)) = win.entries(&palette.query, &self.config.keys).get(i) {
            self.run(event_loop, id, command);
        }
    }

    fn palette_key(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: &KeyEvent) {
        let Some(win) = self.windows.get_mut(&id) else { return };
        let Some(count) = win.palette.as_ref().map(|p| win.entries(&p.query, &self.config.keys).len().max(1)) else {
            return;
        };
        let typed = win.mods.is_empty() || win.mods == ModifiersState::SHIFT;
        let Some(palette) = &mut win.palette else { return };
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => win.palette = None,
            Key::Named(NamedKey::ArrowDown) => palette.selected = (palette.selected + 1) % count,
            Key::Named(NamedKey::ArrowUp) => palette.selected = (palette.selected + count - 1) % count,
            Key::Named(NamedKey::Enter) => {
                let i = palette.selected;
                return self.choose(event_loop, id, i);
            }
            Key::Named(NamedKey::Backspace) => {
                palette.query.pop();
                palette.selected = 0;
            }
            _ if typed => {
                let text = event.text.as_deref().unwrap_or_default();
                palette.query.extend(text.chars().filter(|c| !c.is_control()));
                palette.selected = 0;
            }
            _ => {}
        }
        win.window.request_redraw();
    }

    fn key(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: KeyEvent) {
        let Some(win) = self.windows.get_mut(&id) else { return };
        let mods = win.mods;
        win.typed = Instant::now();
        let shortcut = command::shortcut(&event.logical_key, mods, &self.config.keys);
        if win.palette.is_some() && !matches!(shortcut, Some(Command::Palette)) {
            return self.palette_key(event_loop, id, &event);
        }
        let panel = win.panel.as_ref().filter(|p| p.focused);
        if panel.is_some_and(|p| p.capturing.is_some() || shortcut.is_none()) {
            return self.panel_key(id, &event);
        }
        let at_prompt = win.pane().is_some_and(|p| p.session.blocks().at_prompt());
        if let Some(command) = shortcut.filter(|c| at_prompt || !matches!(c, Command::Suggest)) {
            return self.run(event_loop, id, command);
        }
        if self.suggestion_key(id, &event.logical_key) {
            return;
        }
        let Some(win) = self.windows.get_mut(&id) else { return };
        let Some(pane) = win.pane_mut() else { return };
        let mut term = pane.session.term.lock();
        let Some(bytes) = keys::encode(&event.logical_key, event.text.as_deref(), mods, *term.mode()) else { return };
        term.selection = None;
        term.scroll_display(Scroll::Bottom);
        drop(term);
        pane.session.blocks().selected = None;
        pane.fx.press(pressed(&event.logical_key, mods), &self.config.animations);
        pane.session.write(bytes);
        win.key_at = Some(Instant::now());
        if self.notice.take().is_some() | self.news.take().is_some() {
            self.redraw_all();
        }
    }

    fn mouse_button(&mut self, event_loop: &ActiveEventLoop, id: WindowId, button: MouseButton, pressed: bool) {
        let Some(win) = self.windows.get_mut(&id) else { return };
        let code = match button {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
            _ => return,
        };
        if !pressed && button == MouseButton::Left && win.panel.as_ref().is_some_and(|p| p.sliding.is_some()) {
            let x = win.mouse.x as f32;
            self.slide(id, x, true);
            if let Some(panel) = self.windows.get_mut(&id).and_then(|w| w.panel.as_mut()) {
                panel.sliding = None;
            }
            return;
        }
        let mut clicks = 1;
        if pressed && button == MouseButton::Left {
            if let Some(edge) = win.edge() {
                return drop(win.window.drag_resize_window(edge));
            }
            let near = |p: PhysicalPosition<f64>| (p.x - win.mouse.x).hypot(p.y - win.mouse.y) < 4.0;
            if let Some((at, p, n)) = win.last_click
                && near(p)
                && at.elapsed() < Duration::from_millis(400)
            {
                clicks = n % 3 + 1;
            }
            win.last_click = Some((Instant::now(), win.mouse, clicks));
        }
        if pressed {
            let action = win.action();
            match (action, button) {
                (Some(Action::Pane(i)), _) => {
                    if let Some(panel) = &mut win.panel {
                        (panel.focused, panel.capturing) = (false, None);
                    }
                    win.select_pane(i);
                }
                (Some(Action::Tab(i)), MouseButton::Middle) => return self.close_tab(event_loop, id, i),
                (Some(action), MouseButton::Left) => return self.click(event_loop, id, action, clicks == 2),
                _ => return,
            }
        }

        let (Some((column, line, _)), Some((point, side))) = (win.mouse_cell(), win.mouse_point()) else { return };
        let (mods, reported) = (win.mods, win.reported);
        let Some(pane) = win.pane_mut() else { return };
        let mut term = pane.session.term.lock();
        let mode = *term.mode();
        // Shift selects text even when the program uses the mouse.
        let report =
            if pressed { mode.intersects(TermMode::MOUSE_MODE) && !mods.shift_key() } else { reported.is_some() };
        if report {
            drop(term);
            if let Some(bytes) = keys::mouse(code, pressed, false, column, line, mods, mode) {
                pane.session.write(bytes);
            }
            win.reported = pressed.then_some(code);
            return;
        }
        if button != MouseButton::Left {
            return;
        }
        if pressed {
            let kind = match clicks {
                1 => SelectionType::Simple,
                2 => SelectionType::Semantic,
                _ => SelectionType::Lines,
            };
            term.selection = Some(Selection::new(kind, point, side));
        } else if term.selection.as_ref().is_some_and(Selection::is_empty) {
            term.selection = None;
        }
        let selected = term.selection.as_ref().filter(|_| !pressed).and_then(|s| s.to_range(&*term));
        drop(term);
        if let Some(range) = selected {
            let place = |p: Point| (p.line.0, p.column.0);
            pane.fx.select(place(range.start), place(range.end), &self.config.animations);
        }
        win.selecting = pressed;
        win.window.request_redraw();
    }

    fn mouse_moved(&mut self, id: WindowId, position: PhysicalPosition<f64>) {
        let Some(win) = self.windows.get_mut(&id) else { return };
        let before = win.mouse_cell();
        win.mouse = position;
        win.mouse_inside = true;
        if win.panel.as_ref().is_some_and(|p| p.sliding.is_some()) {
            return self.slide(id, position.x as f32, false);
        }
        let cell = win.mouse_cell();
        if win.selecting {
            let Some((point, side)) = win.mouse_point() else { return };
            let Some(pane) = win.pane() else { return };
            let mut term = pane.session.term.lock();
            if (position.y as f32) < pane.at.1 {
                term.scroll_display(Scroll::Delta(1));
            } else if position.y as f32 > pane.area[1] + pane.area[3] {
                term.scroll_display(Scroll::Delta(-1));
            }
            if let Some(selection) = &mut term.selection {
                selection.update(point, side);
            }
            drop(term);
            return win.window.request_redraw();
        }

        let action = win.action();
        let icon = match (win.edge(), action) {
            (Some(edge), _) => edge.into(),
            (_, Some(Action::Pane(_))) => CursorIcon::Text,
            (_, None | Some(Action::MoveWindow | Action::Dismiss | Action::Nothing | Action::Panel)) => {
                CursorIcon::Default
            }
            _ => CursorIcon::Pointer,
        };
        if icon != win.icon {
            win.icon = icon;
            win.window.set_cursor(icon);
        }
        if action != win.hover {
            win.hover = action;
            if let (Some(Action::Entry(i)), Some(palette)) = (action, &mut win.palette) {
                palette.selected = i;
            }
            win.window.request_redraw();
        }

        let (mods, reported) = (win.mods, win.reported);
        let (Some((column, line, _)), Some(pane)) = (cell, win.pane()) else { return };
        let here = reported.is_some() || action == win.tab().map(|t| Action::Pane(t.focus));
        if !here || before.map(|b| (b.0, b.1)) == Some((column, line)) {
            return;
        }
        let mode = *pane.session.term.lock().mode();
        if (mode.contains(TermMode::MOUSE_MOTION) || (mode.contains(TermMode::MOUSE_DRAG) && reported.is_some()))
            && let Some(bytes) = keys::mouse(reported.unwrap_or(3), true, true, column, line, mods, mode)
        {
            pane.session.write(bytes);
        }
    }

    fn wheel(&mut self, id: WindowId, delta: MouseScrollDelta) {
        let Some(win) = self.windows.get_mut(&id) else { return };
        if win.palette.is_some() {
            return;
        }
        win.wheel += match delta {
            MouseScrollDelta::LineDelta(_, y) => y * 3.0,
            MouseScrollDelta::PixelDelta(p) => p.y as f32 / win.cell.h,
        };
        let lines = win.wheel.trunc() as i32;
        win.wheel -= lines as f32;
        if lines == 0 {
            return;
        }
        let action = win.action();
        if let Some(panel) = &mut win.panel
            && matches!(action, Some(Action::Panel | Action::Page(_) | Action::Row(..) | Action::Slide(_)))
        {
            let rows = panel.rows(&self.config).len();
            panel.scroll(lines, rows);
            return win.window.request_redraw();
        }
        let (mods, cell) = (win.mods, win.mouse_cell());
        let under = match win.action() {
            Some(Action::Pane(i) | Action::Block(i, _)) => win.tab().and_then(|t| t.panes.get(i)),
            _ => None,
        };
        let (Some((column, line, _)), Some(pane)) = (cell, under.or(win.pane())) else { return };
        let mut term = pane.session.term.lock();
        let mode = *term.mode();
        let times = lines.unsigned_abs() as usize;
        if mode.intersects(TermMode::MOUSE_MODE) && !mods.shift_key() {
            drop(term);
            let button = if lines > 0 { 64 } else { 65 };
            if let Some(bytes) = keys::mouse(button, true, false, column, line, mods, mode) {
                pane.session.write(bytes.repeat(times));
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            drop(term);
            let key = Key::Named(if lines > 0 { NamedKey::ArrowUp } else { NamedKey::ArrowDown });
            if let Some(bytes) = keys::encode(&key, None, ModifiersState::empty(), mode) {
                pane.session.write(bytes.repeat(times));
            }
        } else {
            term.scroll_display(Scroll::Delta(lines));
            drop(term);
            win.window.request_redraw();
        }
    }

    fn find(&self, session: u64) -> Option<(WindowId, usize, usize)> {
        self.windows.iter().find_map(|(id, win)| {
            win.tabs.iter().enumerate().find_map(|(i, tab)| {
                let j = tab.panes.iter().position(|p| p.session.id == session)?;
                Some((*id, i, j))
            })
        })
    }

    fn answer(session: &Session, size: WindowSize, config: &Config, event: TermEvent) -> Option<TermEvent> {
        let reply = match event {
            TermEvent::PtyWrite(text) => text,
            TermEvent::ColorRequest(index, reply) => {
                let [r, g, b] = draw::table_color(index, session.term.lock().colors(), config.theme());
                reply(TermRgb { r, g, b })
            }
            TermEvent::TextAreaSizeRequest(reply) => reply(size),
            other => return Some(other),
        };
        session.write(reply.into_bytes());
        None
    }

    fn spare_event(&mut self, session: u64, event: TermEvent) {
        if let Some((id, early)) = &mut self.warming
            && *id == session
        {
            return early.push(event);
        }
        let Some(spare) = self.spare.as_mut().filter(|s| s.session.id == session) else { return };
        let cell = self.fonts.cell(self.config.font.size, self.config.font.line_height);
        match Self::answer(&spare.session, spare.grid.window_size(cell), &self.config, event) {
            Some(TermEvent::Title(title)) => spare.session.title = short_title(title),
            Some(TermEvent::ChildExit(_) | TermEvent::Exit) => self.spare = None,
            _ => {}
        }
    }

    fn term_event(&mut self, event_loop: &ActiveEventLoop, session: u64, event: TermEvent) {
        let Some((id, i, j)) = self.find(session) else { return self.spare_event(session, event) };
        let Some(win) = self.windows.get_mut(&id) else { return };
        let visible = i == win.active && win.tabs[i].visible().contains(&j);
        let cell = win.cell;
        let pane = &mut win.tabs[i].panes[j];
        let size = pane.grid.window_size(cell);
        let Some(event) = Self::answer(&pane.session, size, &self.config, event) else { return };
        match event {
            TermEvent::Wakeup if visible => win.window.request_redraw(),
            TermEvent::Title(title) => {
                pane.session.title = short_title(title);
                win.seen();
            }
            TermEvent::ResetTitle => {
                pane.session.title.clear();
                win.seen();
            }
            TermEvent::ClipboardStore(ClipboardType::Clipboard, text) => self.copy(text),
            TermEvent::Bell => self.call_user(session, "wants your attention"),
            TermEvent::ChildExit(_) | TermEvent::Exit => self.close_pane(event_loop, id, i, j),
            _ => {}
        }
    }

    fn shell_event(&mut self, session: u64, event: ShellEvent) {
        let Some((id, i, j)) = self.find(session) else {
            if let (Some(spare), ShellEvent::Prompt { folder, branch }) = (&mut self.spare, event)
                && spare.session.id == session
            {
                (spare.session.folder, spare.session.branch) = (Some(folder), branch);
                trace("spare shell ready");
            }
            return;
        };
        let Some(win) = self.windows.get_mut(&id) else { return };
        let pane = &mut win.tabs[i].panes[j];
        match event {
            ShellEvent::Prompt { folder, branch } => {
                (pane.session.folder, pane.session.branch) = (Some(folder), branch);
                win.seen();
                trace("prompt");
                if self.history.is_none() {
                    self.history = Some(History::load(Config::data_dir().map(|d| d.join("history.txt"))));
                }
                let (grid, cell) = (win.place(&self.config, 0, 1, self.config.boxed()).2, win.cell);
                self.warm_up(grid, cell);
            }
            ShellEvent::Done { command, took, failed } => {
                pane.session.took = Some(took);
                if let Some(history) = &mut self.history {
                    history.add(pane.session.folder.as_deref(), &command);
                }
                win.window.request_redraw();
                if took >= LONG {
                    let how = if failed { "failed" } else { "finished" };
                    let command: String = command.chars().filter(|c| !c.is_control()).take(80).collect();
                    self.call_user(session, &format!("{command} {how} after {}", blocks::time(took)));
                }
            }
            ShellEvent::Message(text) => self.call_user(session, &text),
        }
    }

    fn call_user(&mut self, session: u64, text: &str) {
        let Some((id, i, j)) = self.find(session) else { return };
        let Some(win) = self.windows.get_mut(&id) else { return };
        if win.focused && i == win.active && win.tabs[i].visible().contains(&j) {
            return;
        }
        let pane = &mut win.tabs[i].panes[j];
        pane.alert = true;
        let again = pane.messaged.is_some_and(|at| at.elapsed() < Duration::from_secs(2));
        if !win.focused && !again && self.config.notifications {
            pane.messaged = Some(Instant::now());
            platform::notify(&pane.session.label(), text);
            win.window.request_user_attention(Some(UserAttentionType::Informational));
        }
        win.window.request_redraw();
    }
}

fn notice<'a>(wrong: &'a Option<String>, news: &'a Option<String>) -> Option<(&'a str, bool)> {
    wrong.as_deref().map(|text| (text, true)).or(news.as_deref().map(|text| (text, false)))
}

fn suggestions(session: &Session, typed: &str, history: &History) -> Vec<Item> {
    let slash = if matches!(session.shell.as_str(), "bash" | "zsh" | "fish") { '/' } else { std::path::MAIN_SEPARATOR };
    complete::items(typed, session.folder.as_deref(), history, slash)
}

/// Puts the output above the input box and the text of both on their lines. Returns the two frames.
fn arrange(rows: &mut [Row], first: usize, area: Rect, at: (f32, f32), cell: Cell, pad: f32, scale: f32) -> [Rect; 2] {
    let u = |v: f32| (v * scale).round();
    let (x, width) = (area[0] + pad, area[2] - 2.0 * pad);
    let inside = u(ui::BOX_INSIDE);
    let tall = (rows.len() - first).max(1) as f32 * cell.h + 2.0 * inside;
    let input = [x, area[1] + area[3] - pad - tall, width, tall];
    let top = at.1 - inside;
    let output = [x, top, width, (input[1] - u(ui::BOX_GAP) - top).max(0.0)];
    let end = output[1] + output[3] - inside - at.1;
    for (i, row) in rows.iter_mut().enumerate() {
        row.y = if i < first {
            end - (first - i) as f32 * cell.h
        } else {
            input[1] + inside - at.1 + (i - first) as f32 * cell.h
        };
    }
    [output, input]
}

fn pressed(key: &Key, mods: ModifiersState) -> Pressed {
    let plain = !mods.control_key() && !mods.alt_key() && !mods.super_key();
    match key {
        Key::Named(NamedKey::Enter) if plain => Pressed::Enter,
        Key::Named(NamedKey::Backspace | NamedKey::Delete) => Pressed::Delete,
        Key::Named(NamedKey::Tab) => Pressed::Tab,
        Key::Named(NamedKey::ArrowUp | NamedKey::ArrowDown) if plain => Pressed::Vertical,
        Key::Named(NamedKey::Space) if plain => Pressed::Text(' '),
        // Ctrl+Alt is AltGr.
        Key::Character(c) if plain || (mods.control_key() && mods.alt_key()) => {
            c.chars().next().map_or(Pressed::Other, Pressed::Text)
        }
        _ => Pressed::Other,
    }
}

fn short_title(title: String) -> String {
    let name = title.rsplit(['\\', '/']).next().and_then(|name| name.strip_suffix(".exe"));
    name.map(str::to_owned).unwrap_or(title)
}

fn watch_config(proxy: EventLoopProxy<UserEvent>) -> Option<notify::RecommendedWatcher> {
    let path = Config::path()?;
    let dir = path.parent()?;
    std::fs::create_dir_all(dir).ok()?;
    let file = path.file_name()?.to_owned();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event.is_ok_and(|e| !e.kind.is_access() && e.paths.iter().any(|p| p.file_name() == Some(&file))) {
            // Editors truncate before writing, so wait a moment.
            std::thread::sleep(Duration::from_millis(50));
            let _ = proxy.send_event(UserEvent::ConfigChanged);
        }
    })
    .ok()?;
    watcher.watch(dir, notify::RecursiveMode::NonRecursive).ok()?;
    Some(watcher)
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(dir) = self.first_dir.take() {
            self.start_gpu(event_loop);
            self.open_window(event_loop, &dir, HashMap::new());
        }
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.saving.drain(..).for_each(|thread| drop(thread.join()));
    }

    fn new_events(&mut self, _: &ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. }) {
            let due = |w: &&Win| w.focused || w.next_frame.is_some_and(|at| at <= Instant::now());
            self.windows.values().filter(due).for_each(|w| w.window.request_redraw());
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let next = self.windows.values().filter(|w| w.blinking(&self.config)).map(|w| {
            let blinks = w.typed.elapsed().as_millis() / BLINK.as_millis();
            w.typed + BLINK * (blinks as u32 + 1)
        });
        let next = next.chain(self.windows.values().filter(|w| !w.hidden).filter_map(|w| w.next_frame));
        event_loop.set_control_flow(next.min().map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Term(session, event) => self.term_event(event_loop, session, event),
            UserEvent::Shell(session, event) => self.shell_event(session, event),
            UserEvent::GpuReady(Ok(gpu)) => {
                for win in self.windows.values_mut() {
                    if let Err(e) = win.attach(&gpu) {
                        self.notice = Some(e);
                    }
                }
                self.gpu = Some(gpu);
                self.load_effects();
                let ids: Vec<WindowId> = self.windows.keys().copied().collect();
                ids.into_iter().for_each(|id| self.show(id));
                self.load_wallpaper();
                self.update_tray();
            }
            UserEvent::Spare(spare) => {
                let early = self.warming.take().map_or(Vec::new(), |w| w.1);
                match spare {
                    Ok(spare) => {
                        let id = spare.session.id;
                        self.spare = Some(spare);
                        early.into_iter().for_each(|event| self.spare_event(id, event));
                    }
                    Err(e) => eprintln!("ffs: no spare shell: {e}"),
                }
            }
            UserEvent::GpuReady(Err(e)) => {
                eprintln!("ffs: {e}");
                platform::notify("ffs cannot draw", &e);
            }
            UserEvent::GpuLost => self.lose_gpu(event_loop),
            UserEvent::ConfigChanged => self.reload_config(),
            UserEvent::Wallpaper(wallpaper, picture)
                if (&wallpaper.image, wallpaper.style)
                    == (&self.config.wallpaper.image, self.config.wallpaper.style) =>
            {
                let picture = picture.inspect_err(|e| self.notice = Some(e.clone())).ok();
                if let Some(gpu) = &mut self.gpu {
                    gpu.set_wallpaper(picture);
                }
                self.redraw_all();
            }
            UserEvent::Wallpaper(..) => {}
            UserEvent::Recorded(Ok(path)) => self.say(&format!("Saved {}", path.display())),
            UserEvent::Recorded(Err(e)) => self.complain(&e),
            UserEvent::Picture(path) => self.set("wallpaper", &path.to_string_lossy(), true),
            UserEvent::Request(Request::Open(dir)) => self.open_window(event_loop, &dir, platform::current_env()),
            UserEvent::Request(Request::Quit) => {
                (self.spare, self.tray) = (None, None);
                self.stop_recording();
                self.windows.drain().for_each(|(_, win)| platform::hide(&win.window));
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(win) = self.windows.get_mut(&id) else { return };
        match event {
            WindowEvent::CloseRequested => self.close_window(event_loop, id),
            WindowEvent::Resized(size) => {
                win.size = size;
                if size.width == 0 || size.height == 0 {
                    return;
                }
                if let (Some(gpu), Some((surface, config))) = (&self.gpu, &mut win.surface) {
                    (config.width, config.height) = (size.width, size.height);
                    surface.configure(&gpu.device, config);
                }
                win.layout(&self.config, &self.fonts);
                if self.recorder.as_ref().is_some_and(|r| r.window == id && !r.fits((size.width, size.height))) {
                    self.stop_recording();
                }
            }
            WindowEvent::ScaleFactorChanged { .. } => win.layout(&self.config, &self.fonts),
            WindowEvent::Occluded(hidden) => {
                win.hidden = hidden;
                win.window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                win.fit_boxes(&self.config, &self.fonts);
                let Some(gpu) = &mut self.gpu else { return };
                let notice = notice(&self.notice, &self.news);
                win.render(gpu, &mut self.fonts, &self.config, notice, self.history.as_ref(), &mut self.recorder);
                if let Some(at) = win.key_at.take() {
                    trace(&format!("key to frame {:.2} ms, at", at.elapsed().as_secs_f64() * 1e3));
                }
            }
            WindowEvent::Focused(focused) => {
                win.focused = focused;
                win.typed = Instant::now();
                if let Some(pane) = win.pane_mut()
                    && pane.session.term.lock().mode().contains(TermMode::FOCUS_IN_OUT)
                {
                    pane.session.write(if focused { b"\x1b[I".to_vec() } else { b"\x1b[O".to_vec() });
                }
                win.seen();
            }
            WindowEvent::ModifiersChanged(mods) => win.mods = mods.state(),
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && win.preedit.is_empty() =>
            {
                self.key(event_loop, id, event);
            }
            WindowEvent::Ime(Ime::Preedit(text, _)) => {
                if let Some(pane) = win.pane() {
                    let size = PhysicalSize::new(win.cell.w, win.cell.h);
                    win.window.set_ime_cursor_area(PhysicalPosition::new(pane.cursor.0, pane.cursor.1), size);
                }
                win.preedit = text;
                win.window.request_redraw();
            }
            WindowEvent::Ime(Ime::Commit(text)) => {
                win.preedit.clear();
                if let Some(palette) = &mut win.palette {
                    palette.query.push_str(&text);
                    palette.selected = 0;
                } else if let Some(pane) = win.pane() {
                    pane.session.write(text.into_bytes());
                }
                win.window.request_redraw();
            }
            WindowEvent::CursorMoved { position, .. } => self.mouse_moved(id, position),
            WindowEvent::CursorLeft { .. } => {
                win.mouse_inside = false;
                win.hover = None;
                win.window.request_redraw();
            }
            WindowEvent::MouseInput { state, button, .. } => {
                self.mouse_button(event_loop, id, button, state == ElementState::Pressed);
            }
            WindowEvent::MouseWheel { delta, .. } => self.wheel(id, delta),
            WindowEvent::DroppedFile(path) if win.panel.is_some() && path.extension().is_some_and(|e| e == "zip") => {
                match packs::add(&path.to_string_lossy()) {
                    Ok(added) => self.say(added.lines().next().unwrap_or_default()),
                    Err(e) => self.complain(&e),
                }
            }
            WindowEvent::DroppedFile(path) => {
                let path = path.to_string_lossy();
                let text = if path.contains(' ') { format!("\"{path}\" ") } else { format!("{path} ") };
                self.paste(id, &text);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles() {
        assert_eq!(short_title(r"C:\Program Files\PowerShell\pwsh.exe".into()), "pwsh");
        assert_eq!(short_title("vim src/main.rs".into()), "vim src/main.rs");
    }
}
