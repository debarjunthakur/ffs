use std::sync::Arc;
use std::time::Instant;

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop as PtyLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config as TermConfig, Term, TermMode};
use alacritty_terminal::tty;
use glyphon::{
    Attrs, Buffer, Cache, Color, Family, FontSystem, Metrics, Resolution, Shaping, SwashCache,
    TextArea, TextAtlas, TextBounds, TextRenderer, Viewport,
};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::window::{Window, WindowId};

const FONT_SIZE: f32 = 16.0;
const LINE_HEIGHT: f32 = 20.0;
const PAD: f32 = 6.0;

#[derive(Clone)]
struct Proxy(EventLoopProxy<TermEvent>);

impl EventListener for Proxy {
    fn send_event(&self, event: TermEvent) {
        let _ = self.0.send_event(event);
    }
}

struct Size {
    cols: usize,
    lines: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    fonts: FontSystem,
    swash: SwashCache,
    viewport: Viewport,
    atlas: TextAtlas,
    text: TextRenderer,
    buffer: Buffer,
    cell: (f32, f32),
    window: Arc<Window>,
}

struct App {
    proxy: EventLoopProxy<TermEvent>,
    gpu: Option<Gpu>,
    term: Option<Arc<FairMutex<Term<Proxy>>>>,
    pty: Option<EventLoopSender>,
    key_at: Option<Instant>,
    started: Instant,
    first_frame: bool,
}

fn grid_size(gpu: &Gpu) -> (usize, usize) {
    let cols = ((gpu.config.width as f32 - 2.0 * PAD) / gpu.cell.0).max(1.0) as usize;
    let lines = ((gpu.config.height as f32 - 2.0 * PAD) / gpu.cell.1).max(1.0) as usize;
    (cols, lines)
}

fn window_size(gpu: &Gpu, cols: usize, lines: usize) -> WindowSize {
    WindowSize {
        num_lines: lines as u16,
        num_cols: cols as u16,
        cell_width: gpu.cell.0 as u16,
        cell_height: gpu.cell.1 as u16,
    }
}

impl App {
    fn new_gpu(event_loop: &ActiveEventLoop) -> Gpu {
        let window = Arc::new(
            event_loop
                .create_window(Window::default_attributes().with_title("ffs"))
                .unwrap(),
        );
        let size = window.inner_size();
        let scale = window.scale_factor() as f32;

        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(event_loop.owned_display_handle()),
        ));
        let surface = instance.create_surface(window.clone()).unwrap();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .unwrap();
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();

        let caps = surface.get_capabilities(&adapter);
        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::Fifo
        };
        let format = caps.formats[0];
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode,
            alpha_mode: wgpu::CompositeAlphaMode::Opaque,
            view_formats: vec![],
            desired_maximum_frame_latency: 1,
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&device, &config);
        eprintln!("ffs: {:?}, {:?}, {:?}", adapter.get_info().backend, format, present_mode);

        let mut fonts = FontSystem::new();
        let cache = Cache::new(&device);
        let viewport = Viewport::new(&device, &cache);
        let mut atlas = TextAtlas::new(&device, &queue, &cache, format);
        let text = TextRenderer::new(&mut atlas, &device, wgpu::MultisampleState::default(), None);
        let mut buffer = Buffer::new(
            &mut fonts,
            Metrics::new(FONT_SIZE * scale, LINE_HEIGHT * scale),
        );

        buffer.set_text("M", &Attrs::new().family(Family::Monospace), Shaping::Basic, None);
        buffer.shape_until_scroll(&mut fonts, false);
        let w = buffer
            .layout_runs()
            .next()
            .and_then(|r| r.glyphs.first().map(|g| g.w))
            .unwrap_or(FONT_SIZE * scale * 0.6);

        Gpu {
            device,
            queue,
            surface,
            config,
            fonts,
            swash: SwashCache::new(),
            viewport,
            atlas,
            text,
            buffer,
            cell: (w, LINE_HEIGHT * scale),
            window,
        }
    }

    fn render(&mut self) {
        let (Some(gpu), Some(term)) = (&mut self.gpu, &self.term) else { return };

        let text = {
            let term = term.lock();
            let content = term.renderable_content();
            let mut rows = vec![String::new(); term.screen_lines()];
            let cursor = content.cursor.point;
            for item in content.display_iter {
                if item.cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                let row = (item.point.line.0 + content.display_offset as i32) as usize;
                if let Some(s) = rows.get_mut(row) {
                    s.push(if item.point == cursor { '█' } else { item.cell.c });
                }
            }
            rows.join("\n")
        };

        let w = gpu.config.width as f32;
        let h = gpu.config.height as f32;
        gpu.buffer.set_size(Some(w), Some(h));
        gpu.buffer.set_text(&text, &Attrs::new().family(Family::Monospace), Shaping::Basic, None);
        gpu.buffer.shape_until_scroll(&mut gpu.fonts, false);
        gpu.viewport.update(
            &gpu.queue,
            Resolution { width: gpu.config.width, height: gpu.config.height },
        );
        gpu.text
            .prepare(
                &gpu.device,
                &gpu.queue,
                &mut gpu.fonts,
                &mut gpu.atlas,
                &gpu.viewport,
                [TextArea {
                    buffer: &gpu.buffer,
                    left: PAD,
                    top: PAD,
                    scale: 1.0,
                    bounds: TextBounds { left: 0, top: 0, right: w as i32, bottom: h as i32 },
                    default_color: Color::rgb(220, 220, 220),
                    custom_glyphs: &[],
                }],
                &mut gpu.swash,
            )
            .unwrap();

        let frame = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) => f,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Suboptimal(_) => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                gpu.window.request_redraw();
                return;
            }
            _ => {
                gpu.window.request_redraw();
                return;
            }
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.03, g: 0.03, b: 0.05, a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            gpu.text.render(&gpu.atlas, &gpu.viewport, &mut pass).unwrap();
        }
        gpu.queue.submit(Some(enc.finish()));
        gpu.queue.present(frame);
        gpu.atlas.trim();

        if self.first_frame {
            self.first_frame = false;
            eprintln!("ffs: first frame {:.1} ms", self.started.elapsed().as_secs_f64() * 1e3);
        }
    }

    fn send(&self, bytes: impl Into<Vec<u8>>) {
        if let Some(pty) = &self.pty {
            let _ = pty.send(Msg::Input(bytes.into().into()));
        }
    }
}

impl ApplicationHandler<TermEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        let gpu = Self::new_gpu(event_loop);
        let (cols, lines) = grid_size(&gpu);

        let proxy = Proxy(self.proxy.clone());
        let term = Arc::new(FairMutex::new(Term::new(
            TermConfig::default(),
            &Size { cols, lines },
            proxy.clone(),
        )));
        let pty = tty::new(&tty::Options::default(), window_size(&gpu, cols, lines), 0)
            .expect("start shell");
        let pty_loop = PtyLoop::new(term.clone(), proxy, pty, false, false).unwrap();
        self.pty = Some(pty_loop.channel());
        pty_loop.spawn();

        self.term = Some(term);
        gpu.window.request_redraw();
        self.gpu = Some(gpu);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: TermEvent) {
        match event {
            TermEvent::Wakeup => {
                if let Some(gpu) = &self.gpu {
                    gpu.window.request_redraw();
                }
            }
            TermEvent::PtyWrite(s) => self.send(s),
            TermEvent::Title(t) => {
                if let Some(gpu) = &self.gpu {
                    gpu.window.set_title(&t);
                }
            }
            TermEvent::ChildExit(_) | TermEvent::Exit => event_loop.exit(),
            _ => {}
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                let Some(gpu) = &mut self.gpu else { return };
                gpu.config.width = size.width.max(1);
                gpu.config.height = size.height.max(1);
                gpu.surface.configure(&gpu.device, &gpu.config);
                let (cols, lines) = grid_size(gpu);
                let ws = window_size(gpu, cols, lines);
                if let Some(term) = &self.term {
                    term.lock().resize(Size { cols, lines });
                }
                if let Some(pty) = &self.pty {
                    let _ = pty.send(Msg::Resize(ws));
                }
                gpu.window.request_redraw();
            }
            WindowEvent::RedrawRequested => {
                self.render();
                if let Some(t) = self.key_at.take() {
                    eprintln!("ffs: key→present {:.2} ms", t.elapsed().as_secs_f64() * 1e3);
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let app_cursor = self
                    .term
                    .as_ref()
                    .is_some_and(|t| t.lock().mode().contains(TermMode::APP_CURSOR));
                let arrow = |c: char| {
                    if app_cursor { format!("\x1bO{c}") } else { format!("\x1b[{c}") }
                };
                let bytes: Option<String> = match &event.logical_key {
                    Key::Named(NamedKey::Enter) => Some("\r".into()),
                    Key::Named(NamedKey::Backspace) => Some("\x7f".into()),
                    Key::Named(NamedKey::Tab) => Some("\t".into()),
                    Key::Named(NamedKey::Escape) => Some("\x1b".into()),
                    Key::Named(NamedKey::ArrowUp) => Some(arrow('A')),
                    Key::Named(NamedKey::ArrowDown) => Some(arrow('B')),
                    Key::Named(NamedKey::ArrowRight) => Some(arrow('C')),
                    Key::Named(NamedKey::ArrowLeft) => Some(arrow('D')),
                    Key::Named(NamedKey::Home) => Some("\x1b[H".into()),
                    Key::Named(NamedKey::End) => Some("\x1b[F".into()),
                    Key::Named(NamedKey::Delete) => Some("\x1b[3~".into()),
                    _ => event.text_with_all_modifiers().map(|s| s.to_string()),
                };
                if let Some(b) = bytes {
                    self.key_at = Some(Instant::now());
                    self.send(b);
                }
            }
            _ => {}
        }
    }
}

fn main() {
    let started = Instant::now();
    let event_loop = EventLoop::<TermEvent>::with_user_event().build().unwrap();
    let mut app = App {
        proxy: event_loop.create_proxy(),
        gpu: None,
        term: None,
        pty: None,
        key_at: None,
        started,
        first_frame: true,
    };
    event_loop.run_app(&mut app).unwrap();
}
