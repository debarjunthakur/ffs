use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use swash::scale::image::{Content, Image};

use crate::font::{Cell, Fonts, UiFont, Variant};
use crate::theme::Rgb;

const ATLAS: u32 = 2048;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Quad {
    rect: [f32; 4],
    uv: [f32; 4],
    color: [u8; 4],
    kind: u32,
    shape: [f32; 4],
}

pub type Rect = [f32; 4];

#[derive(Clone, Copy)]
struct Glyph {
    left: f32,
    top: f32,
    w: f32,
    h: f32,
    uv: [f32; 4],
    kind: u32,
}

#[derive(PartialEq, Eq, Hash)]
enum GlyphKey {
    Text {
        c: char,
        variant: Variant,
        px: u32,
        cell: (u32, u32),
        span: u32,
    },
    Ui {
        c: char,
        font: UiFont,
        px: u32,
    },
}

pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub format: wgpu::TextureFormat,
    pub pipeline: wgpu::RenderPipeline,
    pub atlas_group: wgpu::BindGroup,
    atlas: wgpu::Texture,
    glyphs: HashMap<GlyphKey, Option<Glyph>>,
    next: (u32, u32),
    row: u32,
    pub full: bool,
}

impl Gpu {
    pub fn new(descriptor: wgpu::InstanceDescriptor, on_lost: impl Fn() + Send + 'static) -> Result<Self, String> {
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            // Prefer the integrated GPU.
            power_preference: wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::LowPower),
            ..Default::default()
        }))
        .map_err(|e| format!("No usable GPU: {e}"))?;
        crate::trace("adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..Default::default()
        }))
        .map_err(|e| format!("The GPU did not start: {e}"))?;
        device.set_device_lost_callback(move |reason, message| {
            if reason != wgpu::DeviceLostReason::Destroyed {
                eprintln!("ffs: GPU lost: {message}");
                on_lost();
            }
        });
        crate::trace("device");

        // Supported by every DX12, Metal and desktop Vulkan surface.
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let shader = device.create_shader_module(wgpu::include_wgsl!("shader.wgsl"));
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("quads"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: size_of::<Quad>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Unorm8x4, 3 => Uint32, 4 => Float32x4],
                })],
            },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glyphs"),
            size: wgpu::Extent3d { width: ATLAS, height: ATLAS, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let atlas_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&atlas.create_view(&Default::default())),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&device.create_sampler(&wgpu::SamplerDescriptor {
                        mag_filter: wgpu::FilterMode::Linear,
                        min_filter: wgpu::FilterMode::Linear,
                        ..Default::default()
                    })),
                },
            ],
        });
        crate::trace("pipeline");
        Ok(Self {
            instance,
            adapter,
            device,
            queue,
            format,
            pipeline,
            atlas_group,
            atlas,
            glyphs: HashMap::new(),
            next: (0, 0),
            row: 0,
            full: false,
        })
    }

    pub fn clear_glyphs(&mut self) {
        self.glyphs.clear();
        self.next = (0, 0);
        self.row = 0;
        self.full = false;
    }

    fn glyph(&mut self, fonts: &mut Fonts, c: char, variant: Variant, px: f32, cell: Cell, span: u32) -> Option<Glyph> {
        let key = GlyphKey::Text { c, variant, px: px.to_bits(), cell: (cell.w as u32, cell.h as u32), span };
        if let Some(glyph) = self.glyphs.get(&key) {
            return *glyph;
        }
        let image = fonts.raster(c, variant, px, cell, span);
        self.store(key, image)
    }

    fn ui_glyph(&mut self, fonts: &mut Fonts, c: char, font: UiFont, px: f32) -> Option<Glyph> {
        let key = GlyphKey::Ui { c, font, px: px.to_bits() };
        if let Some(glyph) = self.glyphs.get(&key) {
            return *glyph;
        }
        let image = fonts.ui_raster(c, font, px);
        self.store(key, image)
    }

    fn store(&mut self, key: GlyphKey, image: Option<Image>) -> Option<Glyph> {
        let glyph = image.filter(|i| i.placement.width > 0 && i.placement.height > 0).and_then(|image| {
            let (w, h) = (image.placement.width, image.placement.height);
            // 1px gap against sampling bleed.
            if self.next.0 + w + 1 > ATLAS {
                self.next = (0, self.next.1 + self.row);
                self.row = 0;
            }
            if w + 1 > ATLAS || self.next.1 + h + 1 > ATLAS {
                self.full = true;
                return None;
            }
            let (x, y) = self.next;
            self.next.0 += w + 1;
            self.row = self.row.max(h + 1);
            let (kind, data) = match image.content {
                Content::Mask => (1, image.data.iter().flat_map(|&a| [255, 255, 255, a]).collect()),
                _ => (2, image.data),
            };
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.atlas,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                &data,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * w), rows_per_image: None },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            );
            let size = ATLAS as f32;
            Some(Glyph {
                left: image.placement.left as f32,
                top: -image.placement.top as f32,
                w: w as f32,
                h: h as f32,
                uv: [x as f32 / size, y as f32 / size, (x + w) as f32 / size, (y + h) as f32 / size],
                kind,
            })
        });
        if !self.full {
            self.glyphs.insert(key, glyph);
        }
        glyph
    }
}

pub struct Frame<'a> {
    pub gpu: &'a mut Gpu,
    pub fonts: &'a mut Fonts,
    pub cell: Cell,
    pub px: f32,
    pub size: (f32, f32),
    under: Vec<Quad>,
    over: Vec<Quad>,
}

impl<'a> Frame<'a> {
    pub fn new(gpu: &'a mut Gpu, fonts: &'a mut Fonts, cell: Cell, px: f32, size: (f32, f32)) -> Self {
        Self { gpu, fonts, cell, px, size, under: Vec::new(), over: Vec::new() }
    }

    fn quad(&self, [x, y, w, h]: Rect, uv: [f32; 4], color: Rgb, kind: u32) -> Quad {
        let nx = |v: f32| v / self.size.0 * 2.0 - 1.0;
        let ny = |v: f32| 1.0 - v / self.size.1 * 2.0;
        Quad {
            rect: [nx(x), ny(y), nx(x + w), ny(y + h)],
            uv,
            color: [color[0], color[1], color[2], 255],
            kind,
            shape: [w, h, 0.0, 0.0],
        }
    }

    pub fn background(&mut self, rect: Rect, color: Rgb) {
        let quad = self.quad(rect, [0.0; 4], color, 0);
        if let Some(last) = self.under.last_mut()
            && last.color == quad.color
            && last.rect[2] == quad.rect[0]
            && last.rect[1] == quad.rect[1]
            && last.rect[3] == quad.rect[3]
        {
            last.rect[2] = quad.rect[2];
            last.shape[0] += rect[2];
        } else {
            self.under.push(quad);
        }
    }

    pub fn fill(&mut self, rect: Rect, radius: f32, color: Rgb) {
        self.fade(rect, radius, 0.0, color, 255);
    }

    pub fn fade(&mut self, [x, y, w, h]: Rect, radius: f32, soft: f32, color: Rgb, alpha: u8) {
        let mut quad = self.quad([x - soft, y - soft, w + 2.0 * soft, h + 2.0 * soft], [0.0; 4], color, 0);
        quad.shape = [w, h, radius, soft];
        quad.color[3] = alpha;
        self.over.push(quad);
    }

    pub fn icon(&mut self, icon: char, x: f32, y: f32, px: f32, color: Rgb) {
        if let Some(g) = self.gpu.ui_glyph(self.fonts, icon, UiFont::Icons, px) {
            let rect = [(x - g.w / 2.0).round(), (y - g.h / 2.0).round(), g.w, g.h];
            let quad = self.quad(rect, g.uv, color, g.kind);
            self.over.push(quad);
        }
    }

    pub fn label_width(&self, text: &str, font: UiFont, px: f32) -> f32 {
        text.chars().map(|c| self.advance(c, font, px)).sum()
    }

    fn advance(&self, c: char, font: UiFont, px: f32) -> f32 {
        self.fonts.ui_advance(c, font, px).unwrap_or_else(|| self.fonts.cell(px, 1.0).w * wide(c) as f32)
    }

    pub fn label(&mut self, text: &str, (x, y): (f32, f32), font: UiFont, px: f32, color: Rgb, room: f32) -> f32 {
        let fits = self.label_width(text, font, px) <= room;
        let end = if fits { f32::MAX } else { x + room - self.advance('…', font, px) };
        let baseline = (y + px * 0.35).round();
        let mut at = x;
        for c in text.chars() {
            let next = at + self.advance(c, font, px);
            if next > end {
                return self.label("…", (at, y), font, px, color, f32::MAX);
            }
            let glyph = if self.fonts.ui_advance(c, font, px).is_some() {
                self.gpu.ui_glyph(self.fonts, c, font, px)
            } else {
                let cell = self.fonts.cell(px, 1.0);
                self.gpu.glyph(self.fonts, c, Variant { bold: false, italic: false }, px, cell, wide(c))
            };
            if let Some(g) = glyph {
                let quad = self.quad([(at + g.left).round(), baseline + g.top, g.w, g.h], g.uv, color, g.kind);
                self.over.push(quad);
            }
            at = next;
        }
        at
    }

    pub fn char(&mut self, c: char, x: f32, y: f32, color: Rgb, variant: Variant, span: u32) {
        if c == ' ' || c == '\0' {
            return;
        }
        if let Some(g) = self.gpu.glyph(self.fonts, c, variant, self.px, self.cell, span) {
            let quad = self.quad([x + g.left, y + self.cell.baseline + g.top, g.w, g.h], g.uv, color, g.kind);
            self.over.push(quad);
        }
    }

    pub fn mark(&mut self, c: char, x: f32, y: f32, color: Rgb, variant: Variant, span: u32) {
        if let Some(g) = self.gpu.glyph(self.fonts, c, variant, self.px, self.cell, 1) {
            // Combining marks often have a negative offset.
            let left = if g.left < 0.0 { g.left + self.cell.w * span as f32 } else { g.left };
            let quad = self.quad([x + left, y + self.cell.baseline + g.top, g.w, g.h], g.uv, color, g.kind);
            self.over.push(quad);
        }
    }

    pub fn finish(mut self) -> Vec<Quad> {
        self.under.append(&mut self.over);
        self.under
    }
}

// Rough, only used outside the grid.
pub fn wide(c: char) -> u32 {
    if c < '\u{1100}' || ('\u{2000}'..'\u{2e80}').contains(&c) { 1 } else { 2 }
}
