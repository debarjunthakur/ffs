use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};
use swash::scale::image::{Content, Image};

use crate::font::{Cell, Fonts, UiFont, Variant};
use crate::fx::{self, Motion, Shown};
use crate::packs;
use crate::theme::{Rgb, mix};

const ATLAS: u32 = 2048;
const PACK: u32 = 16;
const PICTURE: u32 = 5;

// Supported by every DX12, Metal and desktop Vulkan surface.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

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
    Text { c: char, variant: Variant, px: u32, cell: (u32, u32), span: u32 },
    Ui { c: char, font: UiFont, px: u32 },
    Logo(u32),
}

pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub format: wgpu::TextureFormat,
    pipeline: wgpu::RenderPipeline,
    base_pipeline: wgpu::RenderPipeline,
    effects: Vec<(&'static packs::Effect, wgpu::RenderPipeline)>,
    pipeline_layout: wgpu::PipelineLayout,
    atlas_group: wgpu::BindGroup,
    pub wallpaper: Option<(wgpu::BindGroup, (f32, f32))>,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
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

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ffs"),
            source: wgpu::ShaderSource::Wgsl(packs::SHADER.into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let main_pipeline =
            pipeline(&device, &pipeline_layout, &shader, "fragment", Some(wgpu::BlendState::ALPHA_BLENDING));
        let base_pipeline = pipeline(&device, &pipeline_layout, &shader, "base", None);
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
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let atlas_group = bind(&device, &layout, &sampler, &atlas);
        crate::trace("pipeline");
        Ok(Self {
            instance,
            adapter,
            device,
            queue,
            format: FORMAT,
            pipeline: main_pipeline,
            base_pipeline,
            effects: Vec::new(),
            pipeline_layout,
            wallpaper: None,
            layout,
            sampler,
            atlas_group,
            atlas,
            glyphs: HashMap::new(),
            next: (0, 0),
            row: 0,
            full: false,
        })
    }

    pub fn load_effects(&mut self, wanted: &[fx::Style]) -> Result<(), String> {
        let wanted =
            wanted.iter().filter_map(|s| if let fx::Style::Pack(name) = s { packs::effect(name) } else { None });
        let mut effects: Vec<(&'static packs::Effect, wgpu::RenderPipeline)> = Vec::new();
        let mut trouble = Ok(());
        for effect in wanted {
            if effects.iter().any(|(e, _)| std::ptr::eq(*e, effect)) {
                continue;
            }
            if let Some(i) = self.effects.iter().position(|(e, _)| std::ptr::eq(*e, effect)) {
                effects.push(self.effects.swap_remove(i));
                continue;
            }
            if let Err(e) = packs::check_effect(effect.source) {
                trouble = Err(format!("The effect {} does not work: {e}", effect.name));
                continue;
            }
            let scope = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
            let shader = self.device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(effect.name),
                source: wgpu::ShaderSource::Wgsl(format!("{}{}{}", packs::SHADER, packs::ENTRY, effect.source).into()),
            });
            let blend = Some(wgpu::BlendState::ALPHA_BLENDING);
            let pipeline = pipeline(&self.device, &self.pipeline_layout, &shader, "custom", blend);
            match pollster::block_on(scope.pop()) {
                None => effects.push((effect, pipeline)),
                Some(e) => trouble = Err(format!("The effect {} does not work: {e}", effect.name)),
            }
        }
        self.effects = effects;
        trouble
    }

    pub fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        view: &wgpu::TextureView,
        vertices: &wgpu::Buffer,
        layers: &Layers,
        count: usize,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.set_bind_group(0, &self.atlas_group, &[]);
        pass.set_pipeline(&self.base_pipeline);
        pass.draw(0..4, 0..layers.base as u32);
        pass.set_pipeline(&self.pipeline);
        let mut next = layers.base;
        if let Some((picture, _)) = self.wallpaper.as_ref().filter(|_| layers.picture) {
            pass.set_bind_group(0, picture, &[]);
            pass.draw(0..4, next as u32..next as u32 + 1);
            pass.set_bind_group(0, &self.atlas_group, &[]);
            next += 1;
        }
        let special = |quad: &Quad| {
            let kind = quad.kind & 0xff;
            matches!(kind, PACK | PICTURE).then_some((kind, (quad.kind >> 16) as usize))
        };
        for run in layers.quads[next..count].chunk_by(|a, b| special(a) == special(b)) {
            let (effect, picture) = match special(&run[0]) {
                Some((PACK, i)) => (self.effects.get(i), None),
                Some((_, i)) => (None, layers.pictures.get(i)),
                None => (None, None),
            };
            pass.set_pipeline(effect.map_or(&self.pipeline, |e| &e.1));
            if let Some(picture) = picture {
                pass.set_bind_group(0, picture, &[]);
            }
            pass.draw(0..4, next as u32..(next + run.len()) as u32);
            if picture.is_some() {
                pass.set_bind_group(0, &self.atlas_group, &[]);
            }
            next += run.len();
        }
    }

    pub fn set_wallpaper(&mut self, picture: Option<image::RgbaImage>) {
        self.wallpaper = picture.map(|picture| {
            let (width, height) = picture.dimensions();
            (self.upload(&[picture]), (width as f32, height as f32))
        });
    }

    /// A texture from a picture and its smaller versions, each half the size of the one before.
    pub fn upload(&self, levels: &[image::RgbaImage]) -> wgpu::BindGroup {
        let (width, height) = levels[0].dimensions();
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("picture"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: levels.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (i, level) in levels.iter().enumerate() {
            let (width, height) = level.dimensions();
            let layout =
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * width), rows_per_image: None };
            let to = wgpu::TexelCopyTextureInfo { mip_level: i as u32, ..texture.as_image_copy() };
            let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
            self.queue.write_texture(to, level, layout, size);
        }
        bind(&self.device, &self.layout, &self.sampler, &texture)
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

    fn logo(&mut self, px: u32) -> Option<Glyph> {
        if let Some(glyph) = self.glyphs.get(&GlyphKey::Logo(px)) {
            return *glyph;
        }
        let data = crate::wallpaper::logo(px).into_raw();
        let mut image = Image { content: Content::Color, data, ..Image::default() };
        (image.placement.width, image.placement.height) = (px, px);
        self.store(GlyphKey::Logo(px), Some(image))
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

fn pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    entry: &str,
    blend: Option<wgpu::BlendState>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("quads"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<Quad>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x4, 1 => Float32x4, 2 => Unorm8x4, 3 => Uint32, 4 => Float32x4
                ],
            })],
        },
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState { format: FORMAT, blend, write_mask: wgpu::ColorWrites::ALL })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    texture: &wgpu::Texture,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&texture.create_view(&Default::default())),
            },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
        ],
    })
}

pub struct Frame<'a> {
    pub gpu: &'a mut Gpu,
    pub fonts: &'a mut Fonts,
    pub cell: Cell,
    pub px: f32,
    pub size: (f32, f32),
    pub opacity: f32,
    base: Vec<Quad>,
    picture: Option<Quad>,
    under: Vec<Quad>,
    over: Vec<Quad>,
    recorded: Option<usize>,
    /// Text, pictures and filled shapes end here.
    pub clip: Option<Rect>,
    pictures: Vec<wgpu::BindGroup>,
}

pub struct Layers {
    pictures: Vec<wgpu::BindGroup>,
    pub quads: Vec<Quad>,
    pub base: usize,
    pub picture: bool,
    pub private: usize,
}

impl<'a> Frame<'a> {
    pub fn new(gpu: &'a mut Gpu, fonts: &'a mut Fonts, cell: Cell, px: f32, size: (f32, f32)) -> Self {
        let (base, under, over, pictures) = Default::default();
        let (opacity, picture, recorded, clip) = (1.0, None, None, None);
        Self { gpu, fonts, cell, px, size, opacity, base, picture, under, over, recorded, clip, pictures }
    }

    fn cut(&self, rect: Rect, uv: [f32; 4]) -> (Rect, [f32; 4]) {
        let Some(clip) = self.clip else { return (rect, uv) };
        let [x, y, w, h] = overlap(rect, clip);
        let u = |at: f32| uv[0] + (uv[2] - uv[0]) * (at - rect[0]) / rect[2];
        let v = |at: f32| uv[1] + (uv[3] - uv[1]) * (at - rect[1]) / rect[3];
        ([x, y, w, h], [u(x), v(y), u(x + w), v(y + h)])
    }

    fn quad(&self, rect: Rect, uv: [f32; 4], color: Rgb, kind: u32) -> Quad {
        let ([x, y, w, h], uv) = if matches!(kind, 1 | 2) { self.cut(rect, uv) } else { (rect, uv) };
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

    pub fn only_on_screen(&mut self) {
        self.recorded = Some(self.over.len());
    }

    pub fn base(&mut self, rect: Rect, color: Rgb) {
        let mut quad = self.quad(rect, [0.0; 4], color, 0);
        quad.color[3] = (self.opacity * 255.0).round() as u8;
        self.base.push(quad);
    }

    pub fn picture(&mut self, rect: Rect, strength: f32) {
        let Some((_, (w, h))) = self.gpu.wallpaper else { return };
        let scale = (rect[2] / w).max(rect[3] / h);
        let (u, v) = (rect[2] / scale / w / 2.0, rect[3] / scale / h / 2.0);
        let mut quad = self.quad(rect, [0.5 - u, 0.5 - v, 0.5 + u, 0.5 + v], [0; 3], 2);
        quad.color[3] = (strength * 255.0).round() as u8;
        self.picture = Some(quad);
    }

    /// A picture from `upload`, `level` halvings smaller than it is.
    pub fn show(&mut self, picture: &wgpu::BindGroup, rect: Rect, level: f32) {
        let (rect, uv) = self.cut(rect, [0.0, 0.0, 1.0, 1.0]);
        let mut quad = self.quad(rect, uv, [255; 3], PICTURE | (self.pictures.len() as u32) << 16);
        quad.shape[2] = level.max(0.0);
        self.pictures.push(picture.clone());
        self.over.push(quad);
    }

    pub fn logo(&mut self, x: f32, y: f32, px: f32) {
        if let Some(g) = self.gpu.logo(px as u32) {
            let quad = self.quad([x, y, g.w, g.h], g.uv, [0; 3], g.kind);
            self.over.push(quad);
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

    pub fn glow(&mut self, x: f32, y: f32, radius: f32, color: Rgb, alpha: f32) {
        let mut quad = self.quad([x - 2.0 * radius, y - 2.0 * radius, 4.0 * radius, 4.0 * radius], [0.0; 4], color, 0);
        quad.shape = [0.0, 0.0, 0.0, 2.0 * radius];
        quad.color[3] = (alpha * 2.0 * 255.0).clamp(0.0, 255.0) as u8;
        self.under.push(quad);
    }

    /// The outline of a rounded rectangle, below the text.
    pub fn outline(&mut self, [x, y, w, h]: Rect, radius: f32, width: f32, color: Rgb) {
        let mut quad = self.quad([x - width, y - width, w + 2.0 * width, h + 2.0 * width], [0.0; 4], color, 4);
        quad.shape = [w, h, radius, width];
        self.under.push(quad);
    }

    pub fn shine(&mut self, rect: Rect, color: Rgb, alpha: f32) {
        let mut quad = self.quad(rect, [0.0; 4], color, 0);
        quad.color[3] = (alpha * 255.0) as u8;
        self.under.push(quad);
    }

    pub fn fade(&mut self, rect: Rect, radius: f32, soft: f32, color: Rgb, alpha: u8) {
        let [x, y, w, h] = self.clip.map_or(rect, |clip| overlap(rect, clip));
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
        self.fonts.ui_advance(c, font, px).unwrap_or_else(|| self.fonts.cell(px, 1.0).w * label_span(c) as f32)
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
                self.gpu.glyph(self.fonts, c, Variant { bold: false, italic: false }, px, cell, label_span(c))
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

    pub fn moved(&mut self, shown: Shown, (x, y): (f32, f32), motion: &Motion, accent: Rgb, scale: f32) {
        let Shown { color, variant, span, .. } = shown;
        let c = motion.instead.filter(|_| span == 1).unwrap_or(shown.c);
        let Some(g) = self.gpu.glyph(self.fonts, c, variant, self.px, self.cell, span) else { return };
        let color = mix(color, accent, motion.flash);
        let (left, top) = (x + g.left, y + self.cell.baseline + g.top);
        if let Some(dust) = motion.dust {
            return self.dust(&g, (left, top), color, dust, scale);
        }
        if let Some((name, progress)) = motion.pack {
            let effect = self.gpu.effects.iter().position(|(e, _)| e.name == name);
            let Some(effect) = effect.filter(|_| g.kind == 1) else {
                let faded = Motion { pack: None, alpha: progress, ..*motion };
                return self.moved(shown, (x, y), &faded, accent, scale);
            };
            let spread = (self.cell.h * 0.75).clamp(1.0, 255.0).round();
            let rect = [left - spread, top - spread, g.w + 2.0 * spread, g.h + 2.0 * spread];
            let mut quad = self.quad(rect, g.uv, color, PACK | (spread as u32) << 8 | (effect as u32) << 16);
            quad.shape = [g.w, g.h, progress, fx::hash(x, y)];
            return self.over.push(quad);
        }
        let (w, h) = (g.w * motion.scale, g.h * motion.scale);
        let center = (x + self.cell.w * span as f32 / 2.0, y + self.cell.h / 2.0);
        let left = center.0 + (left - center.0) * motion.scale + motion.dx * self.cell.w;
        let top = center.1 + (top - center.1) * motion.scale + motion.dy * self.cell.h;
        let (blur, split) = (motion.blur * scale, motion.split * scale);
        // Keep in sync with glyph_spread in shader.wgsl.
        let spread = if blur + split > 0.0 { blur * 1.4 + split + 1.0 } else { 0.0 };
        let rect = [left - spread, top - spread, w + 2.0 * spread, h + 2.0 * spread];
        let mut quad = self.quad(rect, g.uv, color, g.kind);
        quad.shape = [w, h, blur, split];
        quad.color[3] = (motion.alpha.clamp(0.0, 1.0) * 255.0) as u8;
        self.over.push(quad);
    }

    fn dust(&mut self, g: &Glyph, (left, top): (f32, f32), color: Rgb, t: f32, scale: f32) {
        let size = (2.0 * scale).floor().max(2.0);
        let (columns, rows) = ((g.w / size).ceil() as u32, (g.h / size).ceil() as u32);
        let (du, dv) = ((g.uv[2] - g.uv[0]) / g.w, (g.uv[3] - g.uv[1]) / g.h);
        for i in 0..columns * rows {
            let (tx, ty) = ((i % columns) as f32 * size, (i / columns) as f32 * size);
            let (w, h) = (size.min(g.w - tx), size.min(g.h - ty));
            let seed = (left + tx) * 0.37 + (top + ty) * 1.13;
            let (a, b, c) = (fx::hash(seed, 1.0), fx::hash(seed, 2.0), fx::hash(seed, 3.0));
            let local = ((t - c * 0.1) / 0.45).clamp(0.0, 1.0);
            let (u, v) = (g.uv[0] + tx * du, g.uv[1] + ty * dv);
            if local == 0.0 {
                let quad = self.quad([left + tx, top + ty, w, h], [u, v, u + w * du, v + h * dv], color, g.kind);
                self.over.push(quad);
                continue;
            }
            let fly = fx::ease_out(local);
            let x = left + tx + w / 2.0 + (-7.0 + 22.0 * a) * size * fly;
            let y = top + ty + h / 2.0 + (-18.0 + 24.0 * b) * size * fly;
            let radius = size * (0.8 + 0.5 * b) * (1.0 - 0.3 * fly);
            let reach = size * 2.5;
            let (u, v) = (u + w * du / 2.0, v + h * dv / 2.0);
            let mut quad = self.quad([x - reach, y - reach, 2.0 * reach, 2.0 * reach], [u, v, u, v], color, 3);
            quad.shape[2] = radius;
            quad.color[3] = ((1.0 - local * local) * 0.8 * 255.0) as u8;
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

    pub fn finish(mut self) -> Layers {
        let (base, picture) = (self.base.len(), self.picture.is_some());
        self.base.extend(self.picture);
        self.base.append(&mut self.under);
        let hidden = self.recorded.map_or(0, |n| self.over.len() - n);
        self.base.append(&mut self.over);
        Layers { private: self.base.len() - hidden, quads: self.base, base, picture, pictures: self.pictures }
    }
}

fn overlap([x, y, w, h]: Rect, clip: Rect) -> Rect {
    let (left, top) = (x.max(clip[0]), y.max(clip[1]));
    let (right, bottom) = ((x + w).min(clip[0] + clip[2]), (y + h).min(clip[1] + clip[3]));
    [left, top, (right - left).max(0.0), (bottom - top).max(0.0)]
}

// Icons are as large as in the grid only where they have to fit into it.
fn label_span(c: char) -> u32 {
    if c >= '\u{f0000}' { 2 } else { wide(c) }
}

// Rough, only used outside the grid.
pub fn wide(c: char) -> u32 {
    // The last two are for icons.
    if matches!(c, ..'\u{1100}' | '\u{2000}'..'\u{2e80}' | '\u{e000}'..'\u{f900}' | '\u{f0000}'..) { 1 } else { 2 }
}
