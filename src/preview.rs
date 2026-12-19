// Files and web pages next to the terminal, or in a tab of their own.

use std::io::Read;
use std::path::{Path, PathBuf};

use image::RgbaImage;
use notify::Watcher;
use winit::event_loop::EventLoopProxy;
use winit::window::Window;

use crate::UserEvent;
use crate::font::{UiFont, Variant};
use crate::gpu::{Frame, Rect};
use crate::links::{self, Target};
use crate::page::{self, Back, Line, Page};
use crate::theme::{Theme, Ui, mix};
use crate::ui::{self, Action, Show, View, icon};
use crate::web::{self, Web};

const MOST_TEXT: u64 = 4 * 1024 * 1024;
const LARGEST: u32 = 4096;
const PICTURES: [&str; 7] = ["png", "jpg", "jpeg", "gif", "bmp", "webp", "ico"];
/// What the web view shows and we do not.
const WEB: [&str; 9] = ["html", "htm", "pdf", "svg", "mp4", "webm", "mp3", "wav", "ogg"];
pub const HEAD: f32 = 44.0;

pub enum Loaded {
    Page(Page, Vec<Option<RgbaImage>>),
    Picture(RgbaImage),
    Web(String),
}

struct Picture {
    image: RgbaImage,
    texture: Option<wgpu::BindGroup>,
}

impl Picture {
    fn new(image: RgbaImage) -> Self {
        Self { image, texture: None }
    }

    fn draw(&mut self, frame: &mut Frame, rect: Rect) {
        if self.texture.is_none() {
            let mut levels = vec![self.image.clone()];
            while let Some((w, h)) = levels.last().map(RgbaImage::dimensions).filter(|(w, h)| w.min(h) > &1) {
                levels.push(image::imageops::thumbnail(&levels[levels.len() - 1], w / 2, h / 2));
            }
            self.texture = Some(frame.gpu.upload(&levels));
        }
        if let Some(texture) = &self.texture {
            frame.show(texture, rect, (self.image.width() as f32 / rect[2]).log2());
        }
    }
}

enum Body {
    Loading,
    Page {
        page: Page,
        pictures: Vec<Option<Picture>>,
        lines: Vec<Line>,
        laid_out: Option<(usize, u32)>,
    },
    Picture(Picture),
    /// The web view is made when its place is known.
    Address(String),
    Web(Web),
    Broken(String),
}

pub struct Preview {
    pub id: u64,
    pub target: Target,
    pub title: String,
    body: Body,
    back: Vec<Target>,
    /// In lines of text, or pixels of a picture.
    scroll: f32,
    zoom: f32,
    /// The tallest the content can be scrolled.
    end: f32,
    go_to: Option<usize>,
    place: Rect,
    shown: bool,
    /// Being read, and whether the file has changed since that began.
    loading: bool,
    changed: bool,
    proxy: EventLoopProxy<UserEvent>,
    _watcher: Option<notify::RecommendedWatcher>,
}

fn extension(path: &Path) -> String {
    path.extension().unwrap_or_default().to_string_lossy().to_lowercase()
}

/// Things that may only be shown by another program.
pub fn needs_program(target: &Target) -> bool {
    let web = match target {
        Target::Web(_) => true,
        Target::File(path, _) => WEB.contains(&extension(path).as_str()),
    };
    web && !web::WORKS
}

/// Opening it shows it and does not run anything.
pub fn is_document(path: &Path) -> bool {
    let kind = extension(path);
    let kind = kind.as_str();
    PICTURES.contains(&kind) || WEB.contains(&kind) || matches!(kind, "md" | "markdown" | "txt" | "log" | "csv")
}

fn file_url(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    let mut url = String::from(if path.starts_with('/') { "file://" } else { "file:///" });
    for byte in path.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b':' | b'.' | b'-' | b'_' | b'~' => url.push(byte as char),
            _ => url += &format!("%{byte:02X}"),
        }
    }
    url
}

fn open_picture(path: &Path) -> Result<RgbaImage, String> {
    let reader = image::ImageReader::open(path).and_then(|r| r.with_guessed_format()).map_err(|e| e.to_string())?;
    let picture = reader.decode().map_err(|e| e.to_string())?;
    let large = picture.width().max(picture.height()) > LARGEST;
    let picture = if large { picture.thumbnail(LARGEST, LARGEST) } else { picture };
    let picture = picture.into_rgba8();
    if picture.width() == 0 || picture.height() == 0 { Err("it is empty".into()) } else { Ok(picture) }
}

pub fn load(target: &Target) -> Result<Loaded, String> {
    let path = match target {
        Target::Web(url) => return Ok(Loaded::Web(url.clone())),
        Target::File(path, _) => path,
    };
    let wrong = |e: &dyn std::fmt::Display| format!("{} cannot be shown: {e}", path.display());
    if path.is_dir() {
        let mut entries: Vec<(bool, String, PathBuf)> = std::fs::read_dir(path)
            .map_err(|e| wrong(&e))?
            .flatten()
            .map(|e| (!e.path().is_dir(), e.file_name().to_string_lossy().into_owned(), e.path()))
            .collect();
        entries.sort_by_key(|(file, name, _)| (*file, name.to_lowercase()));
        let up = path.parent().map(|up| ("../".to_owned(), up.to_string_lossy().into_owned()));
        let entry = |(file, name, path): (bool, String, PathBuf)| {
            (if file { name } else { name + "/" }, path.to_string_lossy().into_owned())
        };
        return Ok(Loaded::Page(page::folder(up.into_iter().chain(entries.into_iter().map(entry)).collect()), vec![]));
    }
    let kind = extension(path);
    if WEB.contains(&kind.as_str()) {
        return Ok(Loaded::Web(file_url(path)));
    }
    if PICTURES.contains(&kind.as_str()) {
        return open_picture(path).map(Loaded::Picture).map_err(|e| wrong(&e));
    }
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).map_err(|e| wrong(&e))?;
    let size = file.metadata().map_or(0, |m| m.len());
    file.take(MOST_TEXT).read_to_end(&mut bytes).map_err(|e| wrong(&e))?;
    if bytes.iter().take(8192).any(|&b| b == 0) {
        return Err(format!("{} is not a kind of file that ffs can show.", target.name()));
    }
    let mut text = String::from_utf8_lossy(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes)).into_owned();
    if size > MOST_TEXT {
        text += "\n\n... the rest of this file is not shown";
    }
    if !matches!(kind.as_str(), "md" | "markdown" | "mdx") {
        return Ok(Loaded::Page(page::text(&text), vec![]));
    }
    let page = page::markdown(&text);
    let folder = path.parent().unwrap_or(Path::new("."));
    let picture = |name: &String| match links::resolve(&crate::marks::percent_decode(name), Some(folder)) {
        Some(Target::File(path, _)) if PICTURES.contains(&extension(&path).as_str()) => open_picture(&path).ok(),
        _ => None,
    };
    let pictures = page.pictures.iter().map(picture).collect();
    Ok(Loaded::Page(page, pictures))
}

impl Preview {
    pub fn new(id: u64, target: Target, proxy: EventLoopProxy<UserEvent>) -> Self {
        let mut preview = Self {
            id,
            title: target.name(),
            target,
            body: Body::Loading,
            back: Vec::new(),
            scroll: 0.0,
            zoom: 1.0,
            end: 0.0,
            go_to: None,
            place: [0.0; 4],
            shown: true,
            loading: false,
            changed: false,
            proxy,
            _watcher: None,
        };
        preview.start();
        preview
    }

    fn start(&mut self) {
        self.title = self.target.name();
        self.go_to = if let Target::File(_, line) = &self.target { *line } else { None };
        self._watcher = self.watch();
        self.loading = false;
        self.refresh();
    }

    /// Reads the file again, the old text stays until that is done.
    pub fn refresh(&mut self) {
        self.changed = self.loading;
        if std::mem::replace(&mut self.loading, true) {
            return;
        }
        let (id, target, proxy) = (self.id, self.target.clone(), self.proxy.clone());
        std::thread::spawn(move || {
            let loaded = load(&target).map(Box::new);
            let _ = proxy.send_event(UserEvent::Preview(id, target, loaded));
        });
    }

    fn watch(&self) -> Option<notify::RecommendedWatcher> {
        let Target::File(path, _) = &self.target else { return None };
        let (id, proxy, name) = (self.id, self.proxy.clone(), path.file_name()?.to_owned());
        let folder = if path.is_dir() { path } else { path.parent()? };
        let any = path.is_dir();
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            let ours = |p: &PathBuf| any || p.file_name() == Some(&name);
            if event.is_ok_and(|e| !e.kind.is_access() && e.paths.iter().any(ours)) {
                let _ = proxy.send_event(UserEvent::PreviewChanged(id));
            }
        })
        .ok()?;
        watcher.watch(folder, notify::RecursiveMode::NonRecursive).ok()?;
        Some(watcher)
    }

    pub fn take(&mut self, loaded: Result<Box<Loaded>, String>) {
        self.loading = false;
        if self.changed {
            self.refresh();
        }
        self.body = match loaded.map(|loaded| *loaded) {
            Ok(Loaded::Page(page, pictures)) => {
                let pictures = pictures.into_iter().map(|p| p.map(Picture::new)).collect();
                Body::Page { page, pictures, lines: Vec::new(), laid_out: None }
            }
            Ok(Loaded::Picture(image)) => Body::Picture(Picture::new(image)),
            Ok(Loaded::Web(url)) => match std::mem::replace(&mut self.body, Body::Loading) {
                Body::Web(web) if web.url().as_ref() == Some(&url) || url.starts_with("file:") => {
                    web.go(&url);
                    Body::Web(web)
                }
                _ => Body::Address(url),
            },
            Err(e) => Body::Broken(e),
        };
    }

    pub fn open(&mut self, target: Target) {
        if target != self.target {
            let old = std::mem::replace(&mut self.target, target);
            self.back.push(old);
            self.scroll = 0.0;
        }
        self.start();
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty() || matches!(self.body, Body::Web(_))
    }

    pub fn go_back(&mut self) {
        if let Body::Web(web) = &self.body
            && web.back()
        {
            return;
        }
        if let Some(target) = self.back.pop() {
            (self.target, self.scroll) = (target, 0.0);
            self.start();
        }
    }

    pub fn reload(&mut self) {
        match &self.body {
            Body::Web(web) => web.reload(),
            _ => self.refresh(),
        }
    }

    /// What another program should open: the page shown now, not the first one.
    pub fn outside(&self) -> Target {
        match &self.body {
            Body::Web(web) => web.url().map_or(self.target.clone(), Target::Web),
            _ => self.target.clone(),
        }
    }

    pub fn link(&self, i: usize) -> Option<Target> {
        let Body::Page { page, .. } = &self.body else { return None };
        let folder = match &self.target {
            Target::File(path, _) => path.parent(),
            Target::Web(_) => None,
        };
        let link = page.links.get(i)?;
        let whole = links::resolve(link, folder);
        whole.or_else(|| links::resolve(&crate::marks::percent_decode(link.split('#').next()?), folder))
    }

    pub fn text(&self) -> Option<String> {
        match (&self.body, &self.target) {
            (Body::Page { .. }, Target::File(path, _)) => std::fs::read_to_string(path).ok(),
            _ => None,
        }
    }

    pub fn scroll(&mut self, lines: f32) {
        let step = if matches!(self.body, Body::Picture(_)) { 30.0 } else { 1.0 };
        self.scroll = (self.scroll + lines * step).clamp(0.0, self.end);
    }

    pub fn zoom(&mut self, step: f32) {
        self.zoom = if step == 0.0 { 1.0 } else { (self.zoom * 1.1f32.powf(step)).clamp(0.4, 5.0) };
        if let Body::Web(web) = &self.body {
            web.zoom(self.zoom);
        }
    }

    pub fn lose_gpu(&mut self) {
        match &mut self.body {
            Body::Picture(picture) => picture.texture = None,
            Body::Page { pictures, .. } => pictures.iter_mut().flatten().for_each(|p| p.texture = None),
            _ => {}
        }
    }

    /// Web pages are windows of their own and cover everything we draw.
    pub fn show(&mut self, on: bool) {
        if std::mem::replace(&mut self.shown, on) != on
            && let Body::Web(web) = &self.body
        {
            web.show(on);
        }
    }

    pub fn release(&self) {
        if let Body::Web(web) = &self.body {
            web.release();
        }
    }

    /// Puts the web page in its place, and makes it if needed.
    pub fn place(&mut self, window: &Window, area: Rect, scale: f32) {
        let head = (HEAD * scale).round();
        // Space to grab the edge of the window.
        let edge = (5.0 * scale).round();
        let place = [area[0] + edge, area[1] + head, area[2] - 2.0 * edge, area[3] - head - edge];
        let moved = std::mem::replace(&mut self.place, place) != place;
        match &self.body {
            Body::Web(web) if moved => web.place(place),
            Body::Address(url) => {
                self.body = match Web::open(window, place, url, self.id, &self.proxy) {
                    Ok(web) => {
                        web.show(self.shown);
                        if self.zoom != 1.0 {
                            web.zoom(self.zoom);
                        }
                        Body::Web(web)
                    }
                    Err(e) => Body::Broken(e),
                };
            }
            _ => {}
        }
    }

    pub fn draw(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        view: &View,
        alone: bool,
        theme: &Theme,
        hits: &mut Vec<(Rect, Action)>,
    ) {
        let (s, ui) = (view.scale, theme.ui());
        let u = |v: f32| (v * s).round();
        frame.base(area, theme.bg);
        hits.push((area, Action::Show(Show::Area)));
        self.draw_head(frame, area, view, alone, theme, &ui, hits);

        let inside = [area[0] + u(20.0), self.place[1], area[2] - u(40.0), self.place[3]];
        frame.clip = Some([area[0], self.place[1], area[2], self.place[3]]);
        match &mut self.body {
            Body::Loading | Body::Address(_) => message(frame, inside, "Opening...", &ui, s),
            Body::Broken(e) => message(frame, inside, e, &ui, s),
            Body::Web(_) if !self.shown => message(frame, inside, &self.title, &ui, s),
            Body::Web(_) => {}
            Body::Picture(picture) => {
                let (w, h) = (picture.image.width() as f32, picture.image.height() as f32);
                // Small pictures keep their size.
                let fit = (inside[2] / w).min(inside[3] / h).min(s.max(1.0)) * self.zoom;
                let (w, h) = ((w * fit).round().max(1.0), (h * fit).round().max(1.0));
                self.end = (h - inside[3]).max(0.0);
                self.scroll = self.scroll.min(self.end);
                let x = (inside[0] + (inside[2] - w) / 2.0).round();
                let y = inside[1] + ((inside[3] - h) / 2.0).max(0.0).round() - self.scroll;
                picture.draw(frame, [x, y, w, h]);
            }
            Body::Page { page, pictures, lines, laid_out } => {
                let cells = (frame.cell, frame.px);
                let px = (frame.px * self.zoom).clamp(6.0, 200.0);
                let cell = frame.fonts.cell(px, 1.6);
                let columns = ((inside[2] / cell.w) as usize).clamp(4, 110);
                if *laid_out != Some((columns, px.to_bits())) {
                    *laid_out = Some((columns, px.to_bits()));
                    let shape = |n: usize, room: usize| match pictures.get(n) {
                        Some(Some(Picture { image, .. })) => {
                            let room = room as f32 * cell.w;
                            let w = (image.width() as f32 * s.max(1.0)).min(room);
                            w * image.height() as f32 / image.width() as f32 / cell.h
                        }
                        _ => 0.0,
                    };
                    *lines = page::lay_out(page, columns, shape);
                    if let Some(line) = self.go_to
                        && let Some(line) = lines.iter().find(|l| l.item + 1 == line)
                    {
                        self.scroll = line.y - 3.0;
                    }
                }
                let tall = lines.last().map_or(0.0, |l| l.y + l.height) + 1.0;
                let screen = inside[3] / cell.h;
                self.end = (tall - screen).max(0.0);
                self.scroll = self.scroll.clamp(0.0, self.end);
                let first = lines.partition_point(|l| l.y + l.height < self.scroll);
                let seen = lines[first..].iter().take_while(|l| l.y < self.scroll + screen);
                for line in seen {
                    let y = (inside[1] + (line.y - self.scroll) * cell.h).round();
                    draw_line(frame, line, (inside[0], y), columns, (cell, px), theme, &ui, hits, self.go_to);
                    if let Back::Picture(n) = line.back
                        && let Some(Some(picture)) = pictures.get_mut(n)
                    {
                        let h = line.height * cell.h;
                        let w = h * picture.image.width() as f32 / picture.image.height() as f32;
                        picture.draw(frame, [inside[0] + line.indent as f32 * cell.w, y, w.round(), h.round()]);
                    }
                }
                (frame.cell, frame.px) = cells;
                if self.end > 0.0 {
                    let (size, at) = ((screen / tall).max(0.04), self.scroll / self.end);
                    let track = self.place[3];
                    let y = self.place[1] + (track - track * size) * at;
                    frame.fill([area[0] + area[2] - u(8.0), y, u(3.0), track * size], 1.5 * s, ui.pressed);
                }
            }
        }
        frame.clip = None;
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_head(
        &self,
        frame: &mut Frame,
        area: Rect,
        view: &View,
        alone: bool,
        theme: &Theme,
        ui: &Ui,
        hits: &mut Vec<(Rect, Action)>,
    ) {
        let s = view.scale;
        let u = |v: f32| (v * s).round();
        let mid = area[1] + u(HEAD / 2.0);
        let mut x = area[0] + area[2] - u(12.0);
        let buttons = [
            (Ok(icon::CLOSE), Show::Close, true),
            (Ok(if alone { icon::SPLIT } else { icon::TAB }), Show::Move, true),
            (Err("\u{f03cc}"), Show::Outside, true),
            (Err("\u{f0450}"), Show::Reload, true),
            (Err("\u{f004d}"), Show::Back, self.can_go_back()),
        ];
        for (icon, action, _) in
            buttons.into_iter().filter(|b| b.2 && (!alone || b.1 != Show::Move || view.tabs.len() > 1))
        {
            x -= u(28.0);
            let rect = [x, mid - u(14.0), u(28.0), u(28.0)];
            let hover = ui::contains(rect, view.mouse);
            if hover {
                frame.fill(rect, 8.0 * s, ui.hover);
            }
            let color = if hover { theme.fg } else { ui.muted };
            match icon {
                Ok(icon) => frame.icon(icon, x + u(14.0), mid, 16.0 * s, color),
                Err(icon) => {
                    let w = frame.label_width(icon, UiFont::Medium, 15.0 * s);
                    frame.label(icon, (x + u(14.0) - w / 2.0, mid), UiFont::Medium, 15.0 * s, color, f32::MAX);
                }
            }
            hits.push((rect, Action::Show(action)));
            x -= u(2.0);
        }
        let left = area[0] + u(20.0);
        frame.label(&self.title, (left, mid), UiFont::SemiBold, 13.0 * s, theme.fg, x - left - u(8.0));
        frame.fill([area[0], area[1] + u(HEAD) - 1.0, area[2], 1.0], 0.0, ui.line);
    }
}

fn message(frame: &mut Frame, inside: Rect, text: &str, ui: &Ui, s: f32) {
    let font = UiFont::Medium;
    let w = frame.label_width(text, font, 13.0 * s).min(inside[2]);
    let at = (inside[0] + (inside[2] - w) / 2.0, inside[1] + inside[3] / 2.0);
    frame.label(text, at, font, 13.0 * s, ui.muted, inside[2]);
}

#[allow(clippy::too_many_arguments)]
fn draw_line(
    frame: &mut Frame,
    line: &Line,
    (left, y): (f32, f32),
    columns: usize,
    (cell, px): (crate::font::Cell, f32),
    theme: &Theme,
    ui: &Ui,
    hits: &mut Vec<(Rect, Action)>,
    go_to: Option<usize>,
) {
    let x = left + line.indent as f32 * cell.w;
    let (w, h) = ((columns.saturating_sub(line.indent)) as f32 * cell.w, (line.height * cell.h).round());
    match line.back {
        Back::Code => frame.fill([x, y, w, h + 1.0], 0.0, ui.bar),
        Back::Rule => frame.fill([x, y + (h / 2.0).round(), w, 1.0], 0.0, ui.line),
        _ if go_to == Some(line.item + 1) => frame.fill([x, y, w, h], 0.0, theme.selection),
        _ => {}
    }
    for n in 0..line.quoted {
        frame.fill([left + (n as f32 * 2.0 + 0.5) * cell.w, y, 2.0, h + 1.0], 0.0, theme.accent);
    }
    frame.px = px * line.size;
    frame.cell = if line.size == 1.0 { cell } else { frame.fonts.cell(frame.px, 1.6) };
    let own = frame.cell;
    for run in &line.runs {
        let mut at = x + run.column as f32 * own.w;
        let start = at;
        let look = run.look;
        let color = match () {
            _ if look.link.is_some() => theme.accent,
            _ if look.code => mix(theme.fg, theme.ansi[3], 0.75),
            _ if look.muted => theme.dim,
            _ => theme.fg,
        };
        let variant = Variant { bold: look.bold, italic: look.italic };
        // Lines of code are closer together than the cells are tall.
        let top = y - ((own.h - h) / 2.0).round();
        for c in run.text.chars() {
            let span = crate::gpu::wide(c);
            frame.char(c, at, top, color, variant, span);
            at += own.w * span as f32;
        }
        let stroke = own.stroke;
        if look.strike {
            frame.fill([start, top + own.baseline - (own.glyph_h * 0.35).round(), at - start, stroke], 0.0, color);
        }
        if let Some(link) = look.link {
            frame.fill([start, top + own.baseline + 2.0 * stroke, at - start, stroke], 0.0, color);
            let clip = frame.clip.unwrap_or_default();
            if y >= clip[1] && y + h <= clip[1] + clip[3] {
                hits.push(([start, y, at - start, h], Action::Show(Show::Link(link))));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_become_what_they_are() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let load = |name: &str| load(&Target::File(here.join(name), None));
        assert!(matches!(load("README.md"), Ok(Loaded::Page(page, _)) if page.links.len() > 3));
        assert!(matches!(load("Cargo.toml"), Ok(Loaded::Page(page, _)) if page.links.is_empty()));
        assert!(matches!(load("src"), Ok(Loaded::Page(page, _)) if page.links.iter().any(|l| l.ends_with("app.rs"))));
        assert!(matches!(load("public/ffs-256.png"), Ok(Loaded::Picture(p)) if p.width() == 256));
        assert!(matches!(load("public/ffs.svg"), Ok(Loaded::Web(url)) if url.starts_with("file:///")));
        assert!(load("assets/fonts/InstrumentSans-Medium.ttf").err().unwrap().contains("not a kind"));
        assert!(load("no.txt").is_err());
    }

    #[test]
    fn paths_become_addresses() {
        assert_eq!(file_url(Path::new("C:\\my files\\ä#1.pdf")), "file:///C:/my%20files/%C3%A4%231.pdf");
        assert_eq!(file_url(Path::new("/home/me/a.pdf")), "file:///home/me/a.pdf");
    }
}
