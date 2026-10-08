use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::event::Event as TermEvent;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{ClipboardType, TermMode, viewport_to_point};
use alacritty_terminal::vte::ansi::{NamedColor, Rgb as TermRgb};
use notify::Watcher;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Window, WindowId};

use crate::config::Config;
use crate::font::{Cell, Fonts};
use crate::gpu::{Frame, Gpu, Quad};
use crate::resident::Request;
use crate::session::{GridSize, Session};
use crate::{UserEvent, draw, keys, platform, trace};

pub struct App {
    proxy: EventLoopProxy<UserEvent>,
    config: Config,
    fonts: Fonts,
    gpu: Option<Box<Gpu>>,
    windows: HashMap<WindowId, Win>,
    next_session: u64,
    notice: Option<String>,
    clipboard: Option<arboard::Clipboard>,
    first_dir: Option<PathBuf>,
    resident: bool,
    _watcher: Option<notify::RecommendedWatcher>,
}

struct Win {
    // Declared before `window`, so it is dropped first.
    surface: Option<(wgpu::Surface<'static>, wgpu::SurfaceConfiguration)>,
    vertices: Option<wgpu::Buffer>,
    window: Arc<Window>,
    tabs: Vec<Session>,
    active: usize,
    size: PhysicalSize<u32>,
    grid: GridSize,
    cell: Cell,
    px: f32,
    zoom: f32,
    focused: bool,
    hidden: bool,
    mods: ModifiersState,
    preedit: String,
    mouse: PhysicalPosition<f64>,
    reported: Option<u8>,
    selecting: bool,
    last_click: Option<(Instant, Point, u8)>,
    wheel: f32,
    key_at: Option<Instant>,
    opened: Instant,
    drawn: bool,
}

enum Shortcut {
    NewWindow,
    NewTab,
    CloseTab,
    NextTab,
    PreviousTab,
    Copy,
    Paste,
    Zoom(f32),
    Scroll(Scroll),
}

fn shortcut(key: &Key, mods: ModifiersState) -> Option<Shortcut> {
    let mac = cfg!(target_os = "macos");
    let (ctrl, shift, alt) = (mods.control_key(), mods.shift_key(), mods.alt_key());
    let letters = if mac { mods.super_key() } else { ctrl && shift && !alt };
    let zoom = if mac { mods.super_key() } else { ctrl && !alt };
    Some(match key {
        Key::Named(NamedKey::Tab) if ctrl && shift => Shortcut::PreviousTab,
        Key::Named(NamedKey::Tab) if ctrl => Shortcut::NextTab,
        Key::Named(NamedKey::PageUp) if shift => Shortcut::Scroll(Scroll::PageUp),
        Key::Named(NamedKey::PageDown) if shift => Shortcut::Scroll(Scroll::PageDown),
        Key::Named(NamedKey::Home) if ctrl && shift => Shortcut::Scroll(Scroll::Top),
        Key::Named(NamedKey::End) if ctrl && shift => Shortcut::Scroll(Scroll::Bottom),
        Key::Named(NamedKey::Insert) if shift => Shortcut::Paste,
        Key::Character(c) => match c.to_lowercase().as_str() {
            "n" if letters => Shortcut::NewWindow,
            "t" if letters => Shortcut::NewTab,
            "w" if letters => Shortcut::CloseTab,
            "c" if letters => Shortcut::Copy,
            "v" if letters => Shortcut::Paste,
            "+" | "=" if zoom => Shortcut::Zoom(1.0),
            "-" if zoom => Shortcut::Zoom(-1.0),
            "0" if zoom => Shortcut::Zoom(0.0),
            _ => return None,
        },
        _ => return None,
    })
}

impl Win {
    fn tab(&self) -> Option<&Session> {
        self.tabs.get(self.active)
    }

    fn bar_height(&self) -> f32 {
        if self.tabs.len() > 1 { self.cell.h + 8.0 } else { 0.0 }
    }

    fn tab_width(&self) -> f32 {
        (self.size.width as f32 / self.tabs.len().max(1) as f32).min(self.cell.w * 26.0)
    }

    fn padding(&self, config: &Config) -> f32 {
        (config.padding * self.window.scale_factor() as f32).round()
    }

    fn layout(&mut self, config: &Config, fonts: &Fonts) {
        self.px = ((config.font.size + self.zoom) * self.window.scale_factor() as f32).clamp(6.0, 200.0);
        let before = (self.grid, self.cell);
        self.cell = fonts.cell(self.px, config.font.line_height);
        let pad = 2.0 * self.padding(config);
        self.grid = GridSize {
            cols: ((self.size.width as f32 - pad) / self.cell.w).max(2.0) as usize,
            lines: ((self.size.height as f32 - pad - self.bar_height()) / self.cell.h).max(1.0) as usize,
        };
        if before != (self.grid, self.cell) {
            for tab in &self.tabs {
                tab.resize(self.grid, self.cell);
            }
        }
        self.window.request_redraw();
    }

    fn select_tab(&mut self, i: usize) {
        self.active = i;
        self.preedit.clear();
        self.update_title();
        self.window.request_redraw();
    }

    fn update_title(&self) {
        self.window.set_title(self.tab().map(|t| t.title.as_str()).filter(|t| !t.is_empty()).unwrap_or("ffs"));
    }

    fn mouse_cell(&self, config: &Config) -> (Point<usize>, Side) {
        let pad = self.padding(config);
        let x = ((self.mouse.x as f32 - pad) / self.cell.w).max(0.0);
        let y = ((self.mouse.y as f32 - pad - self.bar_height()) / self.cell.h).max(0.0);
        let side = if x.fract() < 0.5 && (x as usize) < self.grid.cols { Side::Left } else { Side::Right };
        (Point::new((y as usize).min(self.grid.lines - 1), Column((x as usize).min(self.grid.cols - 1))), side)
    }

    fn attach(&mut self, gpu: &Gpu) -> Result<(), String> {
        let surface = gpu.instance.create_surface(self.window.clone()).map_err(|e| e.to_string())?;
        let caps = surface.get_capabilities(&gpu.adapter);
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
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: vec![],
            desired_maximum_frame_latency: 1,
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&gpu.device, &config);
        self.surface = Some((surface, config));
        self.window.request_redraw();
        Ok(())
    }

    fn render(&mut self, gpu: &mut Gpu, fonts: &mut Fonts, config: &Config, notice: Option<&str>) {
        if self.hidden || self.size.width == 0 || self.size.height == 0 || self.surface.is_none() {
            return;
        }
        let mut quads = self.quads(gpu, fonts, config, notice);
        if gpu.full {
            gpu.clear_glyphs();
            quads = self.quads(gpu, fonts, config, notice);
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

        let bytes: &[u8] = bytemuck::cast_slice(&quads);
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

        let [r, g, b] = config.theme().bg.map(|v| v as f64 / 255.0);
        let view = frame.texture.create_view(&Default::default());
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&gpu.pipeline);
            pass.set_bind_group(0, &gpu.atlas_group, &[]);
            pass.set_vertex_buffer(0, vertices.slice(..));
            pass.draw(0..4, 0..quads.len() as u32);
        }
        self.vertices = Some(vertices);
        gpu.queue.submit(Some(encoder.finish()));
        self.window.pre_present_notify();
        gpu.queue.present(frame);

        trace("frame");
        if !self.drawn {
            self.drawn = true;
            trace(&format!("window opened {:.1} ms before its first frame, at", self.opened.elapsed().as_secs_f64() * 1e3));
        }
    }

    fn quads(&self, gpu: &mut Gpu, fonts: &mut Fonts, config: &Config, notice: Option<&str>) -> Vec<Quad> {
        let theme = config.theme();
        let size = (self.size.width as f32, self.size.height as f32);
        let mut frame = Frame::new(gpu, fonts, self.cell, self.px, size);
        let (bar, pad) = (self.bar_height(), self.padding(config));
        if let Some(tab) = self.tab() {
            let term = tab.term.lock();
            draw::terminal(&mut frame, &term, theme, (pad, bar + pad), self.focused, &self.preedit);
        }
        if bar > 0.0 {
            let titles: Vec<&str> =
                self.tabs.iter().map(|t| if t.title.is_empty() { "shell" } else { t.title.as_str() }).collect();
            draw::tabs(&mut frame, &titles, self.active, self.tab_width(), bar, theme);
        }
        if let Some(text) = notice {
            draw::notice(&mut frame, text, theme);
        }
        frame.finish()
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
            fonts,
            gpu: None,
            windows: HashMap::new(),
            next_session: 0,
            notice: config_error.or(font_error),
            clipboard: None,
            first_dir: Some(first_dir),
            resident,
        }
    }

    fn start_gpu(&self, event_loop: &ActiveEventLoop) {
        let display = event_loop.owned_display_handle();
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let start = |backends: wgpu::Backends| {
                let mut descriptor = wgpu::InstanceDescriptor::new_with_display_handle(Box::new(display.clone()));
                descriptor.backends = wgpu::Backends::from_env().unwrap_or(backends);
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
        let font = &self.config.font;
        let cell = self.fonts.cell(font.size, font.line_height);
        let pad = 2.0 * self.config.padding;
        let attributes = Window::default_attributes()
            .with_title("ffs")
            .with_inner_size(LogicalSize::new(100.0 * cell.w + pad, 30.0 * cell.h + pad));
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(e) => return eprintln!("ffs: could not open a window: {e}"),
        };
        window.set_ime_allowed(true);
        trace("window");
        let mut win = Win {
            surface: None,
            vertices: None,
            size: window.inner_size(),
            window,
            tabs: Vec::new(),
            active: 0,
            grid: GridSize { cols: 80, lines: 24 },
            cell,
            px: font.size,
            zoom: 0.0,
            focused: true,
            hidden: false,
            mods: ModifiersState::empty(),
            preedit: String::new(),
            mouse: PhysicalPosition::default(),
            reported: None,
            selecting: false,
            last_click: None,
            wheel: 0.0,
            key_at: None,
            opened,
            drawn: false,
        };
        win.layout(&self.config, &self.fonts);
        let id = win.window.id();
        self.windows.insert(id, win);
        self.open_tab(id, dir, env);
        trace("shell started");
        if let Some(win) = self.windows.get_mut(&id) {
            if let Some(gpu) = &self.gpu
                && let Err(e) = win.attach(gpu)
            {
                self.notice = Some(e);
            }
            win.window.focus_window();
        }
    }

    fn open_tab(&mut self, id: WindowId, dir: &Path, env: HashMap<String, String>) {
        let Some(win) = self.windows.get_mut(&id) else { return };
        self.next_session += 1;
        match Session::start(self.next_session, &self.config, dir, win.grid, win.cell, env, self.proxy.clone()) {
            Ok(session) => {
                win.tabs.push(session);
                win.layout(&self.config, &self.fonts);
                win.select_tab(win.tabs.len() - 1);
            }
            Err(e) => {
                self.notice = Some(e);
                win.window.request_redraw();
            }
        }
    }

    fn close_tab(&mut self, event_loop: &ActiveEventLoop, id: WindowId, i: usize) {
        let Some(win) = self.windows.get_mut(&id) else { return };
        if i < win.tabs.len() {
            win.tabs.remove(i);
        }
        if win.tabs.is_empty() {
            return self.close_window(event_loop, id);
        }
        let active = if i < win.active { win.active - 1 } else { win.active.min(win.tabs.len() - 1) };
        win.layout(&self.config, &self.fonts);
        win.select_tab(active);
    }

    fn close_window(&mut self, event_loop: &ActiveEventLoop, id: WindowId) {
        self.windows.remove(&id);
        if self.windows.is_empty() && !(self.resident && self.config.background) {
            event_loop.exit();
        }
    }

    fn reload_config(&mut self) {
        let config = match Config::load() {
            Ok(config) => config,
            Err(e) => {
                self.notice = Some(e);
                return self.redraw_all();
            }
        };
        self.notice = None;
        if config != self.config {
            if config.font.family != self.config.font.family {
                (self.fonts, self.notice) = Fonts::new(&config.font.family);
                if let Some(gpu) = &mut self.gpu {
                    gpu.clear_glyphs();
                }
            }
            self.config = config;
            for win in self.windows.values_mut() {
                win.layout(&self.config, &self.fonts);
                win.tabs.iter().for_each(|t| t.configure(&self.config));
            }
        }
        self.redraw_all();
    }

    fn redraw_all(&self) {
        self.windows.values().for_each(|w| w.window.request_redraw());
    }

    fn clipboard(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.clipboard.is_none() {
            self.clipboard = arboard::Clipboard::new().ok();
        }
        self.clipboard.as_mut()
    }

    fn copy(&mut self, text: String) {
        if let Some(Err(e)) = self.clipboard().map(|c| c.set_text(text)) {
            self.notice = Some(format!("Could not copy: {e}"));
            self.redraw_all();
        }
    }

    fn paste(&mut self, id: WindowId, text: &str) {
        let Some(tab) = self.windows.get(&id).and_then(Win::tab) else { return };
        let mut term = tab.term.lock();
        let bytes = keys::paste(text, *term.mode());
        term.scroll_display(Scroll::Bottom);
        drop(term);
        tab.write(bytes);
    }

    fn run(&mut self, event_loop: &ActiveEventLoop, id: WindowId, shortcut: Shortcut) {
        let home = dirs::home_dir().unwrap_or_default();
        let Some(win) = self.windows.get_mut(&id) else { return };
        match shortcut {
            Shortcut::NewWindow => self.open_window(event_loop, &home, platform::current_env()),
            Shortcut::NewTab => self.open_tab(id, &home, platform::current_env()),
            Shortcut::CloseTab => {
                let active = win.active;
                self.close_tab(event_loop, id, active);
            }
            Shortcut::NextTab | Shortcut::PreviousTab => {
                let n = win.tabs.len().max(1);
                let step = if matches!(shortcut, Shortcut::NextTab) { 1 } else { n - 1 };
                win.select_tab((win.active + step) % n);
            }
            Shortcut::Copy => {
                let text = win.tab().and_then(|t| t.term.lock().selection_to_string());
                if let Some(text) = text.filter(|t| !t.is_empty()) {
                    self.copy(text);
                }
            }
            Shortcut::Paste => {
                if let Some(text) = self.clipboard().and_then(|c| c.get_text().ok()) {
                    self.paste(id, &text);
                }
            }
            Shortcut::Zoom(step) => {
                win.zoom = if step == 0.0 { 0.0 } else { (win.zoom + step).clamp(-10.0, 60.0) };
                win.layout(&self.config, &self.fonts);
            }
            Shortcut::Scroll(scroll) => {
                if let Some(tab) = win.tab() {
                    tab.term.lock().scroll_display(scroll);
                }
                win.window.request_redraw();
            }
        }
    }

    fn key(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: KeyEvent) {
        let Some(win) = self.windows.get_mut(&id) else { return };
        let mods = win.mods;
        if let Some(shortcut) = shortcut(&event.logical_key, mods) {
            return self.run(event_loop, id, shortcut);
        }
        let Some(tab) = win.tab() else { return };
        let mut term = tab.term.lock();
        let Some(bytes) = keys::encode(&event.logical_key, event.text.as_deref(), mods, *term.mode()) else { return };
        term.selection = None;
        term.scroll_display(Scroll::Bottom);
        drop(term);
        tab.write(bytes);
        win.key_at = Some(Instant::now());
        if self.notice.take().is_some() {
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
        if pressed && (win.mouse.y as f32) < win.bar_height() {
            let i = (win.mouse.x as f32 / win.tab_width()) as usize;
            match button {
                MouseButton::Left if i < win.tabs.len() => win.select_tab(i),
                MouseButton::Middle if i < win.tabs.len() => self.close_tab(event_loop, id, i),
                _ => {}
            }
            return;
        }
        let (cell, side) = win.mouse_cell(&self.config);
        let Some(tab) = win.tabs.get(win.active) else { return };
        let mut term = tab.term.lock();
        let mode = *term.mode();

        // Shift selects text even when the program uses the mouse.
        let report = if pressed {
            mode.intersects(TermMode::MOUSE_MODE) && !win.mods.shift_key()
        } else {
            win.reported.take().is_some()
        };
        if report {
            drop(term);
            if pressed {
                win.reported = Some(code);
            }
            if let Some(bytes) = keys::mouse(code, pressed, false, cell.column.0, cell.line, win.mods, mode) {
                tab.write(bytes);
            }
            return;
        }
        if button != MouseButton::Left {
            return;
        }
        if pressed {
            let point = viewport_to_point(term.grid().display_offset(), cell);
            let count = match win.last_click {
                Some((at, p, n)) if p == point && at.elapsed() < Duration::from_millis(400) => n % 3 + 1,
                _ => 1,
            };
            win.last_click = Some((Instant::now(), point, count));
            let kind = match count {
                1 => SelectionType::Simple,
                2 => SelectionType::Semantic,
                _ => SelectionType::Lines,
            };
            term.selection = Some(Selection::new(kind, point, side));
            win.selecting = true;
        } else {
            win.selecting = false;
            if term.selection.as_ref().is_some_and(Selection::is_empty) {
                term.selection = None;
            }
        }
        win.window.request_redraw();
    }

    fn mouse_moved(&mut self, id: WindowId, position: PhysicalPosition<f64>) {
        let Some(win) = self.windows.get_mut(&id) else { return };
        let before = win.mouse_cell(&self.config);
        win.mouse = position;
        let (cell, side) = win.mouse_cell(&self.config);
        let Some(tab) = win.tab() else { return };
        let mut term = tab.term.lock();
        if win.selecting {
            if position.y < win.bar_height() as f64 {
                term.scroll_display(Scroll::Delta(1));
            } else if position.y > win.size.height as f64 {
                term.scroll_display(Scroll::Delta(-1));
            }
            let point = viewport_to_point(term.grid().display_offset(), cell);
            if let Some(selection) = &mut term.selection {
                selection.update(point, side);
            }
            win.window.request_redraw();
            return;
        }
        let mode = *term.mode();
        drop(term);
        let wanted = mode.contains(TermMode::MOUSE_MOTION)
            || (mode.contains(TermMode::MOUSE_DRAG) && win.reported.is_some());
        let button = win.reported.unwrap_or(3);
        if wanted
            && before.0 != cell
            && let Some(bytes) = keys::mouse(button, true, true, cell.column.0, cell.line, win.mods, mode)
        {
            tab.write(bytes);
        }
    }

    fn wheel(&mut self, id: WindowId, delta: MouseScrollDelta) {
        let Some(win) = self.windows.get_mut(&id) else { return };
        win.wheel += match delta {
            MouseScrollDelta::LineDelta(_, y) => y * 3.0,
            MouseScrollDelta::PixelDelta(p) => p.y as f32 / win.cell.h,
        };
        let lines = win.wheel.trunc() as i32;
        win.wheel -= lines as f32;
        if lines == 0 {
            return;
        }
        let (cell, _) = win.mouse_cell(&self.config);
        let Some(tab) = win.tab() else { return };
        let mut term = tab.term.lock();
        let mode = *term.mode();
        let times = lines.unsigned_abs() as usize;
        if mode.intersects(TermMode::MOUSE_MODE) && !win.mods.shift_key() {
            drop(term);
            let button = if lines > 0 { 64 } else { 65 };
            if let Some(bytes) = keys::mouse(button, true, false, cell.column.0, cell.line, win.mods, mode) {
                tab.write(bytes.repeat(times));
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            drop(term);
            let key = Key::Named(if lines > 0 { NamedKey::ArrowUp } else { NamedKey::ArrowDown });
            if let Some(bytes) = keys::encode(&key, None, ModifiersState::empty(), mode) {
                tab.write(bytes.repeat(times));
            }
        } else {
            term.scroll_display(Scroll::Delta(lines));
            drop(term);
            win.window.request_redraw();
        }
    }

    fn term_event(&mut self, event_loop: &ActiveEventLoop, session: u64, event: TermEvent) {
        let found = self.windows.iter().find_map(|(id, w)| Some((*id, w.tabs.iter().position(|t| t.id == session)?)));
        let Some((id, i)) = found else { return };
        let Some(win) = self.windows.get_mut(&id) else { return };
        match event {
            TermEvent::Wakeup if i == win.active => win.window.request_redraw(),
            TermEvent::PtyWrite(text) => win.tabs[i].write(text.into_bytes()),
            TermEvent::Title(title) => {
                win.tabs[i].title = short_title(title);
                win.update_title();
                win.window.request_redraw();
            }
            TermEvent::ResetTitle => {
                win.tabs[i].title.clear();
                win.update_title();
                win.window.request_redraw();
            }
            TermEvent::ColorRequest(index, reply) => {
                let tab = &win.tabs[i];
                let [r, g, b] = draw::table_color(index, tab.term.lock().colors(), self.config.theme());
                tab.write(reply(TermRgb { r, g, b }).into_bytes());
            }
            TermEvent::TextAreaSizeRequest(reply) => {
                win.tabs[i].write(reply(win.grid.window_size(win.cell)).into_bytes());
            }
            TermEvent::ClipboardStore(ClipboardType::Clipboard, text) => self.copy(text),
            TermEvent::ChildExit(_) | TermEvent::Exit => self.close_tab(event_loop, id, i),
            _ => {}
        }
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

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Term(session, event) => self.term_event(event_loop, session, event),
            UserEvent::GpuReady(Ok(gpu)) => {
                for win in self.windows.values_mut() {
                    if let Err(e) = win.attach(&gpu) {
                        self.notice = Some(e);
                    }
                }
                self.gpu = Some(gpu);
            }
            UserEvent::GpuReady(Err(e)) => {
                eprintln!("ffs: {e}");
                self.windows.values().for_each(|w| w.window.set_title(&format!("ffs: {e}")));
            }
            UserEvent::GpuLost => {
                for win in self.windows.values_mut() {
                    win.surface = None;
                    win.vertices = None;
                }
                self.gpu = None;
                self.start_gpu(event_loop);
            }
            UserEvent::ConfigChanged => self.reload_config(),
            UserEvent::Request(Request::Open(dir)) => self.open_window(event_loop, &dir, platform::current_env()),
            UserEvent::Request(Request::Quit) => {
                self.windows.clear();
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
            }
            WindowEvent::ScaleFactorChanged { .. } => win.layout(&self.config, &self.fonts),
            WindowEvent::Occluded(hidden) => {
                win.hidden = hidden;
                win.window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                let Some(gpu) = &mut self.gpu else { return platform::fill(&win.window, self.config.theme().bg) };
                win.render(gpu, &mut self.fonts, &self.config, self.notice.as_deref());
                if let Some(at) = win.key_at.take() {
                    trace(&format!("key to frame {:.2} ms, at", at.elapsed().as_secs_f64() * 1e3));
                }
            }
            WindowEvent::Focused(focused) => {
                win.focused = focused;
                if let Some(tab) = win.tab()
                    && tab.term.lock().mode().contains(TermMode::FOCUS_IN_OUT)
                {
                    tab.write(if focused { b"\x1b[I".to_vec() } else { b"\x1b[O".to_vec() });
                }
                win.window.request_redraw();
            }
            WindowEvent::ModifiersChanged(mods) => win.mods = mods.state(),
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && win.preedit.is_empty() =>
            {
                self.key(event_loop, id, event);
            }
            WindowEvent::Ime(Ime::Preedit(text, _)) => {
                if let Some(tab) = win.tab() {
                    let point = tab.term.lock().grid().cursor.point;
                    let pad = win.padding(&self.config);
                    let x = pad + point.column.0 as f32 * win.cell.w;
                    let y = pad + win.bar_height() + point.line.0 as f32 * win.cell.h;
                    let size = PhysicalSize::new(win.cell.w, win.cell.h);
                    win.window.set_ime_cursor_area(PhysicalPosition::new(x, y), size);
                }
                win.preedit = text;
                win.window.request_redraw();
            }
            WindowEvent::Ime(Ime::Commit(text)) => {
                win.preedit.clear();
                if let Some(tab) = win.tab() {
                    tab.write(text.into_bytes());
                }
            }
            WindowEvent::CursorMoved { position, .. } => self.mouse_moved(id, position),
            WindowEvent::MouseInput { state, button, .. } => {
                self.mouse_button(event_loop, id, button, state == ElementState::Pressed);
            }
            WindowEvent::MouseWheel { delta, .. } => self.wheel(id, delta),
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

    #[test]
    fn shortcuts_leave_the_shell_its_keys() {
        let key = |c: &str| Key::Character(c.into());
        let ctrl_shift = ModifiersState::CONTROL | ModifiersState::SHIFT;
        if !cfg!(target_os = "macos") {
            assert!(matches!(shortcut(&key("T"), ctrl_shift), Some(Shortcut::NewTab)));
            assert!(matches!(shortcut(&key("C"), ctrl_shift), Some(Shortcut::Copy)));
        }
        for c in ["c", "t", "w", "v", "n"] {
            assert!(shortcut(&key(c), ModifiersState::CONTROL).is_none(), "Ctrl+{c}");
        }
        assert!(shortcut(&Key::Named(NamedKey::Tab), ModifiersState::SHIFT).is_none());
    }
}
