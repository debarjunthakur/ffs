use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop as PtyLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config as TermConfig, Term};
use alacritty_terminal::tty;
use winit::event_loop::EventLoopProxy;

use crate::UserEvent;
use crate::config::Config;
use crate::font::Cell;

#[derive(Clone)]
pub struct Listener {
    id: u64,
    proxy: EventLoopProxy<UserEvent>,
}

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        let _ = self.proxy.send_event(UserEvent::Term(self.id, event));
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridSize {
    pub cols: usize,
    pub lines: usize,
}

impl GridSize {
    pub fn window_size(self, cell: Cell) -> WindowSize {
        WindowSize {
            num_lines: self.lines as u16,
            num_cols: self.cols as u16,
            cell_width: cell.w as u16,
            cell_height: cell.h as u16,
        }
    }
}

impl Dimensions for GridSize {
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

pub struct Session {
    pub id: u64,
    pub term: Arc<FairMutex<Term<Listener>>>,
    pub title: String,
    pty: EventLoopSender,
}

impl Session {
    pub fn start(id: u64, config: &Config, dir: &Path, size: GridSize, cell: Cell, env: HashMap<String, String>, proxy: EventLoopProxy<UserEvent>) -> Result<Self, String> {
        let shell = config.shell.as_ref().map(|s| (s.program.clone(), s.args.clone())).or_else(default_shell);
        let name = shell.as_ref().map_or("the shell".into(), |s| s.0.clone());
        let mut env = env;
        env.insert("TERM_PROGRAM".into(), "ffs".into());
        env.insert("TERM_PROGRAM_VERSION".into(), env!("CARGO_PKG_VERSION").into());
        env.insert("COLORTERM".into(), "truecolor".into());
        if cfg!(unix) {
            env.insert("TERM".into(), "xterm-256color".into());
        }
        let options = tty::Options {
            shell: shell.map(|(program, args)| tty::Shell::new(program, args)),
            working_directory: dir.is_dir().then(|| dir.to_owned()),
            env,
            #[cfg(windows)]
            escape_args: true,
            ..Default::default()
        };
        let listener = Listener { id, proxy };
        let term = Arc::new(FairMutex::new(Term::new(term_config(config), &size, listener.clone())));
        let pty = tty::new(&options, size.window_size(cell), id).map_err(|e| format!("Could not start {name}: {e}"))?;
        #[cfg(windows)]
        let pty = crate::pty::WakingPty::new(pty);
        let pty_loop = PtyLoop::new(term.clone(), listener, pty, false, false)
            .map_err(|e| format!("Could not read from {name}: {e}"))?;
        let pty = pty_loop.channel();
        pty_loop.spawn();
        Ok(Self { id, term, title: String::new(), pty })
    }

    pub fn write(&self, bytes: Vec<u8>) {
        let _ = self.pty.send(Msg::Input(bytes.into()));
    }

    pub fn resize(&self, size: GridSize, cell: Cell) {
        self.term.lock().resize(size);
        let _ = self.pty.send(Msg::Resize(size.window_size(cell)));
    }

    pub fn configure(&self, config: &Config) {
        self.term.lock().set_options(term_config(config));
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.pty.send(Msg::Shutdown);
    }
}

fn term_config(config: &Config) -> TermConfig {
    TermConfig { scrolling_history: config.scrollback, ..Default::default() }
}

fn default_shell() -> Option<(String, Vec<String>)> {
    let path = std::env::var_os("PATH")?;
    let pwsh = cfg!(windows) && std::env::split_paths(&path).any(|d| d.join("pwsh.exe").symlink_metadata().is_ok());
    pwsh.then(|| ("pwsh".into(), vec!["-NoLogo".into()]))
}

pub fn start_dir() -> PathBuf {
    let home = dirs::home_dir().unwrap_or_default();
    let Ok(dir) = std::env::current_dir() else { return home };
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_owned));
    let windows = std::env::var_os("SystemRoot").map(PathBuf::from);
    let from_launcher = dir.parent().is_none() || Some(&dir) == exe_dir.as_ref() || windows.is_some_and(|w| dir.starts_with(w));
    if from_launcher { home } else { dir }
}
