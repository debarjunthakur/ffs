#![cfg_attr(windows, windows_subsystem = "windows")]

mod agents;
mod app;
mod blocks;
mod boxdraw;
mod command;
mod complete;
mod config;
mod draw;
mod font;
mod fx;
mod gpu;
#[cfg(windows)]
mod handoff;
mod history;
mod keys;
mod links;
mod marks;
mod packs;
mod page;
mod panes;
mod platform;
mod preview;
mod pty;
mod record;
mod resident;
mod search;
mod session;
mod settings;
mod shell;
mod theme;
mod tray;
mod ui;
mod wallpaper;
mod warm;
mod web;
mod why;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::LazyLock;
use std::time::Instant;

use winit::event_loop::EventLoop;

pub enum UserEvent {
    Term(u64, alacritty_terminal::event::Event),
    Shell(u64, session::ShellEvent),
    Spare(Result<Box<warm::Spare>, String>),
    GpuReady(Result<Box<gpu::Gpu>, String>),
    GpuLost,
    ConfigChanged,
    Wallpaper(wallpaper::Wallpaper, Result<image::RgbaImage, String>),
    Recorded(Result<PathBuf, String>),
    Picture(PathBuf),
    Request(resident::Request),
    Preview(u64, links::Target, Result<Box<preview::Loaded>, String>),
    PreviewChanged(u64),
    PageTitle(u64, String),
    /// A page wants to open another one in a new window.
    PageOpens(u64, String),
    #[cfg(windows)]
    Guest(handoff::Guest),
}

static START: LazyLock<Instant> = LazyLock::new(Instant::now);
static TRACE: LazyLock<bool> = LazyLock::new(|| std::env::var_os("FFS_TRACE").is_some());

pub fn trace(label: &str) {
    if *TRACE {
        eprintln!("ffs: {label} {:.1} ms", START.elapsed().as_secs_f64() * 1e3);
    }
}

const HELP: &str = "ffs, a fast, animated terminal

  ffs            open a window
  ffs <folder>   open a window in that folder
  ffs quit       close every window and stop ffs

  ffs show <file or address>   look at it next to the shell: Markdown, PDF,
                               pictures, text, folders, HTML, web pages
  ffs show --tab <...>         in a tab of its own
  ffs show --close
  ffs agents on                tell Claude Code, Codex and Gemini CLI about that
  ffs default-terminal on      open programs and scripts in ffs (Windows 11)

  ffs settings               every setting and its value
  ffs theme dracula          change one, in all open windows too
  ffs theme                  what there is to choose from
  ffs wallpaper desktop ascii 60
  ffs typing blur

  ffs add <address or zip>   add a pack of themes and effects
  ffs packs                  the packs you have
  ffs remove <pack>

  ffs why-slow               what makes your shell start slowly

  ffs --version
  ffs --help";

fn main() -> ExitCode {
    LazyLock::force(&START);
    // SAFETY: no other thread is running yet.
    unsafe {
        std::env::remove_var("WT_SESSION");
        std::env::remove_var("WT_PROFILE_ID");
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if let Some(done) = settings::command_line(&args) {
        return say(done.as_ref().unwrap_or_else(|e| e), done.is_ok());
    }
    let say_result = |done: Result<String, String>| say(done.as_ref().unwrap_or_else(|e| e), done.is_ok());
    let dir = match args[..] {
        [] => session::start_dir(),
        ["show", "--close"] => {
            let sent = resident::send(&agents::hide());
            return if sent { ExitCode::SUCCESS } else { say("ffs is not running.", false) };
        }
        ["show", target] | ["show", "--tab", target] | ["show", target, "--tab"] => {
            return match agents::show(target, args.len() == 3) {
                Ok(request) => open(Some(session::start_dir()), Some(request)),
                Err(e) => say(&e, false),
            };
        }
        ["mcp"] => {
            agents::serve();
            return ExitCode::SUCCESS;
        }
        ["agents"] => return say_result(agents::command(None)),
        ["agents", value] => return say_result(agents::command(Some(value))),
        #[cfg(windows)]
        ["default-terminal"] => return say_result(handoff::command(None)),
        #[cfg(windows)]
        ["default-terminal", value] => return say_result(handoff::command(Some(value))),
        #[cfg(not(windows))]
        ["default-terminal", ..] => {
            return say("Choose the default terminal in the settings of your desktop.", false);
        }
        // Windows starts us like this when a program needs a terminal.
        ["-Embedding"] => return open(None, None),
        ["--help" | "-h"] => return say(HELP, true),
        ["--version" | "-V"] => return say(concat!("ffs ", env!("CARGO_PKG_VERSION")), true),
        ["why-slow"] => return say_result(why::report()),
        ["add", from] => return say_result(packs::add(from)),
        ["remove", name] => return say_result(packs::remove(name)),
        ["packs"] => return say(&packs::list(), true),
        ["quit"] => {
            let stopped = resident::send(&resident::Request::Quit);
            return say(if stopped { "ffs stopped." } else { "ffs is not running." }, true);
        }
        [dir] => match std::path::absolute(dir) {
            Ok(dir) if dir.is_dir() => dir,
            _ => return say(&format!("There is no folder named {dir}. See ffs --help."), false),
        },
        _ => return say(HELP, false),
    };
    open(Some(dir), None)
}

/// Asks the ffs that runs already, or starts with a window in this folder.
fn open(dir: Option<PathBuf>, request: Option<resident::Request>) -> ExitCode {
    platform::let_others_take_focus();
    let ask = request.clone().or(dir.clone().map(resident::Request::Open));
    if ask.is_some_and(|ask| resident::send(&ask)) {
        trace("handed to the running ffs");
        return ExitCode::SUCCESS;
    }
    font::warm_up();
    let event_loop = match EventLoop::<UserEvent>::with_user_event().build() {
        Ok(event_loop) => event_loop,
        Err(e) => return say(&format!("ffs cannot open windows here: {e}"), false),
    };
    let proxy = event_loop.create_proxy();
    let resident = resident::serve(move |request| {
        let _ = proxy.send_event(UserEvent::Request(request));
    });
    if let Err(e) = &resident {
        eprintln!("ffs: later windows will open on their own: {e}");
    }
    #[cfg(windows)]
    {
        let proxy = event_loop.create_proxy();
        handoff::listen(move |guest| drop(proxy.send_event(UserEvent::Guest(guest))));
    }
    let mut app = app::App::new(event_loop.create_proxy(), dir, request, resident.is_ok());
    match event_loop.run_app(&mut app) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => say(&format!("ffs stopped: {e}"), false),
    }
}

fn say(text: &str, ok: bool) -> ExitCode {
    platform::attach_console();
    if ok {
        println!("{text}");
        ExitCode::SUCCESS
    } else {
        eprintln!("{text}");
        ExitCode::FAILURE
    }
}
