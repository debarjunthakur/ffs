use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{PoisonError, RwLock};
use std::time::SystemTime;

use serde::Deserialize;
use wgpu::naga;

use crate::config::Config;
use crate::fx;
use crate::theme::{Rgb, THEMES, Theme};

const LARGEST: u64 = 10 * 1024 * 1024;
const LARGEST_EFFECT: usize = 64 * 1024;

pub const SHADER: &str = include_str!("shader.wgsl");
pub const ENTRY: &str = "
@fragment
fn custom(in: Pixel) -> @location(0) vec4<f32> {
    let letter = Letter((in.uv - in.bounds.xy) / (in.bounds.zw - in.bounds.xy), in.shape.xy, in.shape.z, in.shape.w,
        in.color.rgb, in.bounds);
    return clamp(effect(letter), vec4<f32>(0.0), vec4<f32>(1.0));
}
";

pub struct Effect {
    pub name: &'static str,
    pub source: &'static str,
}

struct Pack {
    name: String,
    about: String,
    themes: Vec<&'static Theme>,
    effects: Vec<&'static Effect>,
}

#[derive(Default)]
struct Loaded {
    packs: Vec<Pack>,
    files: Vec<(PathBuf, u64, Option<SystemTime>)>,
}

static LOADED: RwLock<Loaded> = RwLock::new(Loaded { packs: Vec::new(), files: Vec::new() });

#[derive(Deserialize)]
struct About {
    name: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    about: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Colors {
    bg: String,
    fg: String,
    dim: String,
    selection: String,
    accent: String,
    ansi: [String; 8],
}

fn folder() -> Option<PathBuf> {
    Some(Config::path()?.parent()?.join("packs"))
}

// Reloading leaks a few KB, only when a pack changes.
pub fn load() {
    let Some(folder) = folder() else { return };
    let mut files = Vec::new();
    for pack in fs::read_dir(&folder).into_iter().flatten().flatten() {
        for file in fs::read_dir(pack.path()).into_iter().flatten().flatten() {
            if let Ok(meta) = file.metadata().map(|m| (m.len(), m.modified().ok())) {
                files.push((file.path(), meta.0, meta.1));
            }
        }
    }
    files.sort();
    if LOADED.read().unwrap_or_else(PoisonError::into_inner).files == files {
        return;
    }
    let mut contents: HashMap<PathBuf, Files> = HashMap::new();
    for (path, size, _) in &files {
        if *size <= LARGEST
            && let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
            && let Ok(text) = fs::read_to_string(path)
        {
            contents.entry(dir.to_owned()).or_default().insert(name.to_owned(), text);
        }
    }
    let mut packs = Vec::new();
    for (dir, texts) in contents {
        if dir.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) {
            continue;
        }
        match parse(&texts) {
            Ok(pack) => packs.push(pack),
            Err(e) => eprintln!("ffs: the pack in {} is broken: {e}", dir.display()),
        }
    }
    packs.sort_by(|a, b| a.name.cmp(&b.name));
    *LOADED.write().unwrap_or_else(PoisonError::into_inner) = Loaded { packs, files };
}

pub fn themes() -> Vec<&'static Theme> {
    let loaded = LOADED.read().unwrap_or_else(PoisonError::into_inner);
    loaded.packs.iter().flat_map(|p| p.themes.iter().copied()).collect()
}

pub fn effects() -> Vec<&'static Effect> {
    let loaded = LOADED.read().unwrap_or_else(PoisonError::into_inner);
    loaded.packs.iter().flat_map(|p| p.effects.iter().copied()).collect()
}

pub fn effect(name: &str) -> Option<&'static Effect> {
    effects().into_iter().find(|e| e.name == name)
}

type Files = HashMap<String, String>;

fn parse(files: &Files) -> Result<Pack, String> {
    let about: About = toml::from_str(files.get("pack.toml").ok_or("there is no pack.toml")?)
        .map_err(|e| format!("pack.toml: {}", e.message()))?;
    check_name(&about.name)?;
    let mut pack =
        Pack { name: about.name, about: [about.about, about.author].join(" by "), themes: vec![], effects: vec![] };
    pack.about = pack.about.trim_end_matches(" by ").chars().filter(|c| !c.is_control()).take(200).collect();
    let mut names: Vec<&String> = files.keys().collect();
    names.sort();
    for file in names {
        let text = &files[file];
        match file.rsplit_once('.') {
            _ if file == "pack.toml" => {}
            Some((name, "toml")) => {
                check_name(name)?;
                let colors: Colors = toml::from_str(text).map_err(|e| format!("{file}: {}", e.message()))?;
                let theme = theme(name, &colors).map_err(|e| format!("{file}: {e}"))?;
                pack.themes.push(Box::leak(Box::new(theme)));
            }
            Some((name, "wgsl")) => {
                check_name(name)?;
                let effect = Effect { name: name.to_owned().leak(), source: text.clone().leak() };
                pack.effects.push(Box::leak(Box::new(effect)));
            }
            _ => {}
        }
    }
    if pack.themes.is_empty() && pack.effects.is_empty() {
        return Err("it has no theme and no effect".into());
    }
    Ok(pack)
}

fn check_name(name: &str) -> Result<(), String> {
    let fine = (1..=40).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !name.starts_with('-')
        // Reserved on Windows.
        && !["con", "nul", "aux", "prn"].contains(&name);
    if fine { Ok(()) } else { Err(format!("\"{name}\" is not a name. Use a to z, 0 to 9 and -")) }
}

fn theme(name: &str, colors: &Colors) -> Result<Theme, String> {
    let color = |text: &String| -> Result<Rgb, String> {
        let hex = text.strip_prefix('#').filter(|h| h.len() == 6).and_then(|h| u32::from_str_radix(h, 16).ok());
        let [_, r, g, b] = hex.ok_or_else(|| format!("\"{text}\" is not a color like #1a2b3c"))?.to_be_bytes();
        Ok([r, g, b])
    };
    let mut ansi = [[0; 3]; 8];
    for (to, from) in ansi.iter_mut().zip(&colors.ansi) {
        *to = color(from)?;
    }
    Ok(Theme {
        name: name.to_owned().leak(),
        bg: color(&colors.bg)?,
        fg: color(&colors.fg)?,
        dim: color(&colors.dim)?,
        selection: color(&colors.selection)?,
        accent: color(&colors.accent)?,
        ansi,
    })
}

pub fn check_effect(source: &str) -> Result<(), String> {
    const LONGEST: usize = 20_000;
    if source.len() > LARGEST_EFFECT {
        return Err("it is longer than 64 KB".into());
    }
    if !source.contains("fn effect") {
        return Err("it has no function named effect".into());
    }
    let ours = naga::front::wgsl::parse_str(SHADER).expect("our own shader");
    let before = format!("{SHADER}{ENTRY}");
    let all = format!("{before}{source}");
    let module = naga::front::wgsl::parse_str(&all).map_err(|e| {
        let line = e.location(&all).map_or(0, |at| at.line_number as usize);
        format!("line {}: {}", line.saturating_sub(before.matches('\n').count()), e.message())
    })?;
    if module.global_variables.len() != ours.global_variables.len()
        || module.entry_points.len() != ours.entry_points.len() + 1
        || !module.overrides.is_empty()
    {
        return Err("it may only have functions, constants and structs".into());
    }
    let known: Vec<_> = ours.functions.iter().filter_map(|(_, f)| f.name.as_deref()).collect();
    // Callees come first.
    let mut costs = HashMap::new();
    for (handle, function) in module.functions.iter() {
        let own = !function.name.as_deref().is_some_and(|name| known.contains(&name));
        let cost = cost(&function.body, &costs, own)?.saturating_add(function.expressions.len());
        if cost > LONGEST {
            return Err("it does too much for each pixel".into());
        }
        costs.insert(handle, cost);
    }
    let mut validator = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), Default::default());
    validator.validate(&module).map_err(|e| e.as_inner().to_string())?;
    Ok(())
}

fn cost(block: &naga::Block, costs: &HashMap<naga::Handle<naga::Function>, usize>, own: bool) -> Result<usize, String> {
    use naga::Statement;
    let mut sum = 0_usize;
    for statement in block {
        sum = sum.saturating_add(match statement {
            Statement::Loop { .. } if own => return Err("it may not have loops".into()),
            Statement::Loop { .. } => 2000,
            Statement::Call { function, .. } => costs.get(function).copied().unwrap_or(0),
            Statement::Block(inner) => cost(inner, costs, own)?,
            Statement::If { accept, reject, .. } => cost(accept, costs, own)?.saturating_add(cost(reject, costs, own)?),
            Statement::Switch { cases, .. } => {
                let mut all = 0_usize;
                for case in cases {
                    all = all.saturating_add(cost(&case.body, costs, own)?);
                }
                all
            }
            _ => 1,
        });
    }
    Ok(sum)
}

fn unzip(bytes: &[u8]) -> Result<Files, String> {
    let broken = |e: &dyn std::fmt::Display| format!("it is not a working zip file: {e}");
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| broken(&e))?;
    if zip.len() > 1000 {
        return Err("it has more than 1000 files".into());
    }
    let mut paths = Vec::new();
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(|e| broken(&e))?;
        let path = entry.enclosed_name().ok_or("it has a file whose name is not a safe file name")?;
        if entry.is_file() {
            paths.push((i, path));
        }
    }
    let root = paths.iter().filter(|(_, p)| p.file_name().is_some_and(|n| n == "pack.toml"));
    let root = root.min_by_key(|(_, p)| p.components().count()).ok_or("there is no pack.toml in it")?;
    let root = root.1.parent().unwrap_or(Path::new("")).to_owned();
    let (mut files, mut left) = (Files::new(), LARGEST);
    for (i, path) in paths {
        let Ok(inside) = path.strip_prefix(&root) else { continue };
        let wanted = path.extension().is_some_and(|e| e == "toml" || e == "wgsl");
        let Some(name) = inside.file_name().and_then(|n| n.to_str()).filter(|_| wanted) else { continue };
        let mut text = String::new();
        let entry = zip.by_index(i).map_err(|e| broken(&e))?;
        // Never trust the size in the header.
        entry.take(left + 1).read_to_string(&mut text).map_err(|e| format!("{name}: {e}"))?;
        left = left.checked_sub(text.len() as u64).ok_or("it is larger than 10 MB")?;
        if files.insert(name.to_owned(), text).is_some() {
            return Err(format!("it has two files named {name}"));
        }
    }
    Ok(files)
}

pub fn install(bytes: &[u8]) -> Result<String, String> {
    let wrong = |e: String| format!("This pack cannot be used: {e}");
    if bytes.len() as u64 > LARGEST {
        return Err(wrong("it is larger than 10 MB".into()));
    }
    let files = unzip(bytes).map_err(wrong)?;
    let pack = parse(&files).map_err(wrong)?;
    load();
    let loaded = LOADED.read().unwrap_or_else(PoisonError::into_inner);
    let others = || loaded.packs.iter().filter(|p| p.name != pack.name);
    for theme in &pack.themes {
        let taken = others().flat_map(|p| &p.themes).copied().chain(THEMES.iter()).any(|t| t.name == theme.name);
        if taken {
            return Err(wrong(format!("there already is a theme named {}", theme.name)));
        }
    }
    for effect in &pack.effects {
        check_effect(effect.source).map_err(|e| wrong(format!("{}.wgsl: {e}", effect.name)))?;
        if fx::is_own(effect.name) || others().flat_map(|p| &p.effects).any(|e| e.name == effect.name) {
            return Err(wrong(format!("there already is an effect named {}", effect.name)));
        }
    }
    drop(loaded);

    let packs = folder().ok_or("There is no folder for packs.")?;
    let (next, place) = (packs.join(format!(".{}-{}", pack.name, std::process::id())), packs.join(&pack.name));
    let write = || -> std::io::Result<()> {
        fs::create_dir_all(&next)?;
        for (name, text) in &files {
            fs::write(next.join(name), text)?;
        }
        if place.exists() {
            fs::remove_dir_all(&place)?;
        }
        fs::rename(&next, &place)
    };
    write().map_err(|e| {
        let _ = fs::remove_dir_all(&next);
        format!("Could not save the pack: {e}")
    })?;
    load();
    Ok(describe(&pack))
}

fn describe(pack: &Pack) -> String {
    let mut lines = vec![format!("{}: {}", pack.name, pack.about).trim_end_matches([' ', ':']).to_owned()];
    lines.extend(pack.themes.iter().map(|t| format!("  ffs theme {}", t.name)));
    lines.extend(
        pack.effects.iter().map(|e| format!("  ffs typing {0}   (also for backspace, completion, history)", e.name)),
    );
    lines.join("\n")
}

pub fn add(from: &str) -> Result<String, String> {
    let bytes = if from.starts_with("https://") {
        download(from)?
    } else if from.contains("://") {
        return Err("Packs have to come from an https:// address or a file.".into());
    } else {
        let file = fs::File::open(from).map_err(|e| format!("{from}: {e}"))?;
        let mut bytes = Vec::new();
        file.take(LARGEST + 1).read_to_end(&mut bytes).map_err(|e| format!("{from}: {e}"))?;
        bytes
    };
    install(&bytes).map(|about| format!("Added {about}"))
}

fn download(url: &str) -> Result<Vec<u8>, String> {
    let mut command = Command::new("curl");
    command.args(["-q", "--globoff", "--fail", "--silent", "--show-error", "--location", "--max-time", "60"]);
    command.args(["--proto", "=https", "--proto-redir", "=https", "--url", url]);
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    crate::platform::no_window(&mut command);
    let mut curl = command.spawn().map_err(|e| format!("Downloading needs the program curl: {e}"))?;
    let mut bytes = Vec::new();
    let read = curl.stdout.take().expect("piped").take(LARGEST + 1).read_to_end(&mut bytes);
    if bytes.len() as u64 > LARGEST {
        let _ = curl.kill();
        let _ = curl.wait();
        return Err("This pack cannot be used: it is larger than 10 MB".into());
    }
    let done = curl.wait_with_output().map_err(|e| e.to_string())?;
    if !done.status.success() || read.is_err() {
        return Err(format!("Could not download it. {}", String::from_utf8_lossy(&done.stderr).trim()));
    }
    Ok(bytes)
}

pub fn list() -> String {
    load();
    let loaded = LOADED.read().unwrap_or_else(PoisonError::into_inner);
    if loaded.packs.is_empty() {
        return "No packs yet. Add one with: ffs add <https address or zip file>".into();
    }
    loaded.packs.iter().map(describe).collect::<Vec<_>>().join("\n")
}

pub fn remove(name: &str) -> Result<String, String> {
    let config = Config::load();
    let loaded = LOADED.read().unwrap_or_else(PoisonError::into_inner);
    let pack = loaded.packs.iter().find(|p| p.name == name).ok_or_else(|| format!("There is no pack named {name}."))?;
    if let Ok(config) = config {
        let moves = &config.animations;
        let used = [moves.typing, moves.backspace, moves.completion, moves.history].map(|s| s.name());
        let names = pack.themes.iter().map(|t| t.name).chain(pack.effects.iter().map(|e| e.name));
        if let Some(used) = names.into_iter().find(|n| *n == config.theme || used.iter().any(|u| u == n)) {
            return Err(format!("You are using {used} from this pack. Choose another one first."));
        }
    }
    let place = folder().ok_or("There is no folder for packs.")?.join(&pack.name);
    fs::remove_dir_all(&place).map_err(|e| format!("Could not remove {}: {e}", place.display()))?;
    Ok(format!("Removed {name}."))
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    const FADE: &str = "fn effect(l: Letter) -> vec4<f32> { return vec4<f32>(l.color, glyph(l, l.at) * l.progress); }";

    fn zip(files: &[(&str, &str)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn colors(bg: &str) -> String {
        let ansi = ["\"#010203\""; 8].join(", ");
        format!(
            "bg = \"{bg}\"\nfg = \"#ffffff\"\ndim = \"#888888\"\nselection = \"#444444\"\naccent = \"#ff8800\"\nansi = [{ansi}]"
        )
    }

    #[test]
    fn a_pack_is_read() {
        let files = unzip(&zip(&[
            ("my-pack-main/pack.toml", "name = \"mine\"\nabout = \"Warm\"\nauthor = \"me\""),
            ("my-pack-main/themes/dusk.toml", &colors("#102030")),
            ("my-pack-main/effects/fade.wgsl", FADE),
            ("my-pack-main/README.md", "hello"),
        ]));
        let files = files.unwrap();
        assert_eq!(files.len(), 3);
        let pack = parse(&files).unwrap();
        assert_eq!((pack.name.as_str(), pack.about.as_str()), ("mine", "Warm by me"));
        assert_eq!((pack.themes[0].name, pack.themes[0].bg), ("dusk", [16, 32, 48]));
        assert_eq!(pack.effects[0].name, "fade");
    }

    #[test]
    fn bad_packs_are_refused() {
        let about = ("pack.toml", "name = \"mine\"");
        let e = |files: &[(&str, &str)]| match unzip(&zip(files)).and_then(|f| parse(&f)) {
            Ok(_) => panic!("{files:?} was accepted"),
            Err(e) => e,
        };
        assert!(e(&[about, ("../../evil.toml", "")]).contains("not a safe file name"));
        assert!(e(&[("x.toml", "")]).contains("no pack.toml"));
        assert!(e(&[about]).contains("no theme and no effect"));
        assert!(e(&[("pack.toml", "name = \"../up\"")]).contains("not a name"));
        assert!(e(&[about, ("a.toml", &colors("red"))]).contains("not a color"));
        assert!(e(&[about, ("a/x.wgsl", FADE), ("b/x.wgsl", FADE)]).contains("two files named"));
        assert!(e(&[about, ("big.wgsl", &" ".repeat(LARGEST as usize + 5))]).contains("10 MB"));
        assert!(unzip(b"hello").unwrap_err().contains("not a working zip"));
    }

    #[test]
    fn effects_are_checked() {
        check_effect(FADE).unwrap();
        let readme = include_str!("../README.md").replace('\r', "");
        check_effect(readme.split("```wgsl\n").nth(1).unwrap().split("```").next().unwrap()).unwrap();
        for (source, want) in [
            ("fn other() {}", "no function named effect"),
            ("\nfn effect(l: Letter) -> vec4<f32> { return nope; }", "line 2"),
            ("fn effect(l: Letter) -> vec4<f32> { loop {} return vec4<f32>(); }", "loops"),
            ("fn effect(l: Letter) -> vec4<f32> { while true {} return vec4<f32>(); }", "loops"),
            (
                "@group(1) @binding(0) var<uniform> x: f32;\nfn effect(l: Letter) -> vec4<f32> { return vec4<f32>(x); }",
                "only have",
            ),
            (
                "@compute @workgroup_size(1) fn c() {}\nfn effect(l: Letter) -> vec4<f32> { return vec4<f32>(); }",
                "only have",
            ),
            ("fn effect(l: Letter) -> f32 { return 1.0; }", ""),
        ] {
            let e = check_effect(source).unwrap_err();
            assert!(e.contains(want), "{source}: {e}");
        }
        let mut bomb = "fn g0() -> f32 { return 1.0; }\n".to_owned();
        (1..40).for_each(|i| bomb += &format!("fn g{i}() -> f32 {{ return g{0}() + g{0}(); }}\n", i - 1));
        bomb += "fn effect(l: Letter) -> vec4<f32> { return vec4<f32>(g39()); }";
        assert_eq!(check_effect(&bomb).unwrap_err(), "it does too much for each pixel");
    }
}
