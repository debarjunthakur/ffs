use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use winit::window::WindowId;

use crate::gpu::{Gpu, Layers};

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Gif,
    Mp4,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Recording {
    pub format: Format,
    pub folder: String,
}

impl Default for Recording {
    fn default() -> Self {
        Self { format: Format::Gif, folder: String::new() }
    }
}

const RATE: u32 = 30;
pub const FRAME: Duration = Duration::from_nanos(1_000_000_000 / RATE as u64);
const MOST: usize = 8;

struct Shot {
    at: Duration,
    buffer: wgpu::Buffer,
}

pub struct Recorder {
    pub window: WindowId,
    pub started: Instant,
    size: (u32, u32),
    stride: u32,
    texture: wgpu::Texture,
    tx: Sender<Shot>,
    free: Receiver<wgpu::Buffer>,
    buffers: usize,
    last: Option<Instant>,
    worker: JoinHandle<Result<PathBuf, String>>,
}

impl Recorder {
    pub fn start(gpu: &Gpu, window: WindowId, size: (u32, u32), config: &Recording) -> Result<Self, String> {
        let folder = match config.folder.strip_prefix('~') {
            _ if config.folder.is_empty() => dirs::video_dir().or_else(dirs::home_dir).unwrap_or_default(),
            Some(rest) => dirs::home_dir().unwrap_or_default().join(rest.trim_start_matches(['/', '\\'])),
            None => PathBuf::from(&config.folder),
        };
        let folder: PathBuf = folder.components().collect();
        let mut file = Output::new(config.format, &folder, size)?;
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("recording"),
            size: wgpu::Extent3d { width: size.0, height: size.1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: gpu.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let stride = (size.0 * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let (tx, shots) = channel::<Shot>();
        let (give_back, free) = channel();
        let started = Instant::now();
        let worker = std::thread::spawn(move || {
            let mut trouble = Ok(());
            for Shot { at, buffer } in shots {
                if trouble.is_ok() {
                    let rows = buffer.slice(..).get_mapped_range();
                    let rows = rows.map_err(|e| e.to_string())?;
                    let width = size.0 as usize * 4;
                    let pixels: Vec<u8> = rows.chunks(stride as usize).flat_map(|row| &row[..width]).copied().collect();
                    trouble = file.add(at, pixels);
                }
                buffer.unmap();
                let _ = give_back.send(buffer);
            }
            file.finish(started.elapsed(), trouble)
        });
        Ok(Self { window, started, size, stride, texture, tx, free, buffers: 0, last: None, worker })
    }

    pub fn fits(&self, size: (u32, u32)) -> bool {
        self.size == size
    }

    pub fn capture(&mut self, gpu: &Gpu, layers: &Layers, vertices: &wgpu::Buffer) {
        if self.last.is_some_and(|at| at.elapsed() + Duration::from_millis(4) < FRAME) {
            return;
        }
        let buffer = match self.free.try_recv() {
            Ok(buffer) => buffer,
            Err(_) if self.buffers < MOST => {
                self.buffers += 1;
                gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("recorded frame"),
                    size: self.stride as u64 * self.size.1 as u64,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                })
            }
            Err(_) => return,
        };
        self.last = Some(Instant::now());
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        gpu.draw(&mut encoder, &self.texture.create_view(&Default::default()), vertices, layers, layers.private);
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.stride),
                    rows_per_image: None,
                },
            },
            self.texture.size(),
        );
        gpu.queue.submit(Some(encoder.finish()));
        let (tx, at) = (self.tx.clone(), self.started.elapsed());
        let sent = buffer.clone();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |ready| {
            if ready.is_ok() {
                let _ = tx.send(Shot { at, buffer: sent });
            }
        });
    }

    pub fn stop(self, gpu: Option<&Gpu>) -> JoinHandle<Result<PathBuf, String>> {
        if let Some(gpu) = gpu {
            let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
        }
        self.worker
    }
}

fn free_name(folder: &Path, end: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(folder).map_err(|e| format!("Cannot record to {}: {e}", folder.display()))?;
    (1..100_000)
        .map(|i| folder.join(format!("ffs-{i}.{end}")))
        .find(|path| !path.exists())
        .ok_or_else(|| format!("Too many recordings in {}", folder.display()))
}

struct Output {
    path: PathBuf,
    size: (u32, u32),
    last: Option<(Duration, Vec<u8>)>,
    to: To,
}

enum To {
    Gif { encoder: gif::Encoder<BufWriter<File>>, before: Option<Vec<u8>>, written: u64 },
    Mp4 { ffmpeg: Child, written: u64 },
}

impl Output {
    fn new(format: Format, folder: &Path, size: (u32, u32)) -> Result<Self, String> {
        let trouble = |e: &dyn std::fmt::Display| format!("Could not start recording: {e}");
        let (path, to) = match format {
            Format::Gif => {
                let (Ok(width), Ok(height)) = (u16::try_from(size.0), u16::try_from(size.1)) else {
                    return Err("This window is too large for a GIF.".into());
                };
                let path = free_name(folder, "gif")?;
                let file = BufWriter::new(File::create_new(&path).map_err(|e| trouble(&e))?);
                let mut encoder = gif::Encoder::new(file, width, height, &[]).map_err(|e| trouble(&e))?;
                encoder.set_repeat(gif::Repeat::Infinite).map_err(|e| trouble(&e))?;
                (path, To::Gif { encoder, before: None, written: 0 })
            }
            Format::Mp4 => {
                let path = free_name(folder, "mp4")?;
                let mut command = Command::new("ffmpeg");
                command.args(["-loglevel", "error", "-f", "rawvideo", "-pixel_format", "bgra", "-video_size"]);
                command.arg(format!("{}x{}", size.0, size.1)).args(["-framerate", &RATE.to_string(), "-i", "-"]);
                command.args(["-vf", "crop=trunc(iw/2)*2:trunc(ih/2)*2,scale=out_color_matrix=bt709:out_range=tv"]);
                command.args(["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"]);
                command.args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "18", "-pix_fmt", "yuv420p"]);
                command.args(["-movflags", "+faststart"]).arg(&path);
                command.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
                crate::platform::no_window(&mut command);
                let ffmpeg = command.spawn().map_err(|e| match e.kind() {
                    io::ErrorKind::NotFound => {
                        "MP4 needs the program ffmpeg, which is not installed. `ffs recording gif` does without.".into()
                    }
                    _ => trouble(&e),
                })?;
                (path, To::Mp4 { ffmpeg, written: 0 })
            }
        };
        Ok(Self { path, size, last: None, to })
    }

    fn add(&mut self, at: Duration, pixels: Vec<u8>) -> Result<(), String> {
        if self.last.as_ref().is_some_and(|last| last.1 == pixels) {
            return Ok(());
        }
        self.write_last(at)?;
        self.last = Some((at, pixels));
        Ok(())
    }

    fn write_last(&mut self, until: Duration) -> Result<(), String> {
        let Some((_, pixels)) = self.last.take() else { return Ok(()) };
        match &mut self.to {
            To::Gif { encoder, before, written } => {
                let end = (until.as_millis() / 10) as u64;
                // Browsers clamp delays below 20ms.
                let delay = end.saturating_sub(*written).clamp(2, u16::MAX as u64);
                *written += delay;
                let [left, top, width, height] = match before {
                    Some(before) => changed(before, &pixels, self.size),
                    None => [0, 0, self.size.0, self.size.1],
                };
                let mut part = Vec::with_capacity((width * height * 4) as usize);
                for y in top..top + height {
                    let row = ((y * self.size.0 + left) * 4) as usize;
                    let row = &pixels[row..row + width as usize * 4];
                    part.extend(row.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0], 255]));
                }
                let speed = if part.len() > 1_200_000 { 30 } else { 10 };
                let mut frame = gif::Frame::from_rgba_speed(width as u16, height as u16, &mut part, speed);
                (frame.left, frame.top, frame.delay) = (left as u16, top as u16, delay as u16);
                frame.dispose = gif::DisposalMethod::Keep;
                *before = Some(pixels);
                encoder.write_frame(&frame).map_err(|e| e.to_string())
            }
            To::Mp4 { ffmpeg, written } => {
                let end = (until.as_secs_f64() * RATE as f64).round() as u64;
                let input = ffmpeg.stdin.as_mut().expect("piped");
                while *written < end {
                    input.write_all(&pixels).map_err(|e| e.to_string())?;
                    *written += 1;
                }
                Ok(())
            }
        }
    }

    fn finish(mut self, at: Duration, trouble: Result<(), String>) -> Result<PathBuf, String> {
        let done = trouble.and_then(|()| self.write_last(at));
        let done = match self.to {
            To::Gif { encoder, .. } => done
                .and_then(|()| encoder.into_inner().map_err(|e| e.to_string()))
                .and_then(|mut file| file.flush().map_err(|e| e.to_string())),
            To::Mp4 { mut ffmpeg, .. } => {
                drop(ffmpeg.stdin.take());
                let mut said = String::new();
                let _ = ffmpeg.stderr.take().map(|mut e| e.read_to_string(&mut said));
                match ffmpeg.wait() {
                    Ok(status) if status.success() => done,
                    _ => Err(said.lines().next().unwrap_or("ffmpeg failed").to_owned()),
                }
            }
        };
        match done {
            Ok(()) => Ok(self.path),
            Err(e) => {
                let _ = std::fs::remove_file(&self.path);
                Err(format!("The recording failed: {e}"))
            }
        }
    }
}

fn changed(before: &[u8], after: &[u8], (width, _): (u32, u32)) -> [u32; 4] {
    let row = width as usize * 4;
    let (mut top, mut bottom, mut left, mut right) = (u32::MAX, 0, width - 1, 0);
    for (y, (a, b)) in before.chunks_exact(row).zip(after.chunks_exact(row)).enumerate() {
        if a == b {
            continue;
        }
        (top, bottom) = (top.min(y as u32), y as u32);
        let differs = |x: &usize| a[x * 4..x * 4 + 4] != b[x * 4..x * 4 + 4];
        let all = 0..width as usize;
        left = left.min(all.clone().find(differs).unwrap_or(0) as u32);
        right = right.max(all.rev().find(differs).unwrap_or(0) as u32);
    }
    if top == u32::MAX { [0, 0, 1, 1] } else { [left, top, right - left + 1, bottom - top + 1] }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (40, 30);

    fn picture(dot: Option<(u32, u32)>) -> Vec<u8> {
        let mut pixels = [200, 100, 50, 255].repeat((SIZE.0 * SIZE.1) as usize);
        if let Some((x, y)) = dot {
            let at = ((y * SIZE.0 + x) * 4) as usize;
            pixels[at..at + 4].copy_from_slice(&[0, 0, 255, 255]);
        }
        pixels
    }

    #[test]
    fn only_what_changed_is_found() {
        assert_eq!(changed(&picture(None), &picture(Some((7, 9))), SIZE), [7, 9, 1, 1]);
        assert_eq!(changed(&picture(Some((3, 20))), &picture(Some((7, 9))), SIZE), [3, 9, 5, 12]);
        assert_eq!(changed(&picture(None), &picture(None), SIZE), [0, 0, 1, 1]);
    }

    #[test]
    fn a_gif_has_the_right_pictures_and_times() {
        let folder = std::env::temp_dir().join(format!("ffs-record-{}", std::process::id()));
        let mut out = Output::new(Format::Gif, &folder, SIZE).unwrap();
        for (ms, dot) in [(0, None), (33, None), (500, Some((7, 9))), (530, Some((7, 9))), (1000, None)] {
            out.add(Duration::from_millis(ms), picture(dot)).unwrap();
        }
        let path = out.finish(Duration::from_millis(1500), Ok(())).unwrap();
        assert_eq!(path.file_name().unwrap(), "ffs-1.gif");
        assert_eq!(free_name(&folder, "gif").unwrap().file_name().unwrap(), "ffs-2.gif");

        let mut options = gif::DecodeOptions::new();
        options.set_color_output(gif::ColorOutput::RGBA);
        let mut gif = options.read_info(File::open(&path).unwrap()).unwrap();
        let mut frames = Vec::new();
        while let Some(f) = gif.read_next_frame().unwrap() {
            frames.push((f.delay, f.left, f.top, f.width, f.buffer[..3].to_vec()));
        }
        assert_eq!(frames[0], (50, 0, 0, 40, vec![50, 100, 200]));
        assert_eq!(frames[1], (50, 7, 9, 1, vec![255, 0, 0]));
        assert_eq!((frames.len(), frames[2].0), (3, 50));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
