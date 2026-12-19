use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::Line;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config as TermConfig, Term, TermMode};
use alacritty_terminal::tty;
use winit::event_loop::EventLoopProxy;

use crate::UserEvent;
use crate::blocks::Blocks;
use crate::config::Config;
use crate::font::Cell;
use crate::marks::Mark;
use crate::pty::{self, Msg};
use crate::shell::{self, Launch};

#[derive(Debug)]
pub enum ShellEvent {
    Prompt { folder: PathBuf, branch: Option<String> },
    Done { command: String, took: Duration, failed: bool },
    Message(String),
}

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
    blocks: Arc<Mutex<Blocks>>,
    pty: pty::Handle,
    pub shell: String,
    pub marked: bool,
    pub title: String,
    pub folder: Option<PathBuf>,
    pub branch: Option<String>,
    pub took: Option<Duration>,
}

impl Session {
    pub fn start(
        id: u64,
        config: &Config,
        dir: &Path,
        size: GridSize,
        cell: Cell,
        mut env: HashMap<String, String>,
        proxy: EventLoopProxy<UserEvent>,
    ) -> Result<Self, String> {
        let launch = Launch::new(config);
        let (name, has_marks) = (launch.name(), launch.marked);
        env.insert("TERM_PROGRAM".into(), "ffs".into());
        env.insert("TERM_PROGRAM_VERSION".into(), env!("CARGO_PKG_VERSION").into());
        env.insert("COLORTERM".into(), "truecolor".into());
        if cfg!(unix) {
            env.insert("TERM".into(), "xterm-256color".into());
        }
        env.extend(launch.env);
        if let Ok(exe) = std::env::current_exe() {
            let name = env.keys().find(|k| k.eq_ignore_ascii_case("PATH")).cloned().unwrap_or("PATH".into());
            let path = env.get(&name).cloned().or_else(|| std::env::var("PATH").ok()).unwrap_or_default();
            let folders = std::env::split_paths(&path).chain(exe.parent().map(Path::to_owned));
            if let Ok(path) = std::env::join_paths(folders) {
                env.insert(name, path.to_string_lossy().into_owned());
            }
            env.insert("FFS_EXE".into(), exe.to_string_lossy().into_owned());
        }
        let options = tty::Options {
            shell: Some(tty::Shell::new(launch.program, launch.args)),
            working_directory: dir.is_dir().then(|| dir.to_owned()),
            env,
            #[cfg(windows)]
            escape_args: true,
            ..Default::default()
        };
        let listener = Listener { id, proxy: proxy.clone() };
        let term = Arc::new(FairMutex::new(Term::new(term_config(config), &size, listener.clone())));
        let pty = tty::new(&options, size.window_size(cell), id).map_err(|e| format!("Could not start {name}: {e}"))?;

        let blocks = Arc::new(Mutex::new(Blocks::default()));
        let marked = blocks.clone();
        let send = move |event| drop(proxy.send_event(UserEvent::Shell(id, event)));
        let send_prompt = send.clone();
        let mut folder: Option<PathBuf> = None;
        let at_prompt = Arc::new(Mutex::new(None));
        let prompted = at_prompt.clone();
        let on_mark = move |mark: Mark, term: &mut Term<Listener>| {
            if let Some(block) = lock(&marked).apply(&mark, term) {
                let (command, took) = (block.command.clone(), block.took.unwrap_or_default());
                send(ShellEvent::Done { command, took, failed: block.failed() });
            }
            match mark {
                Mark::Folder(path) => folder = Some(path),
                Mark::Prompt => *lock(&at_prompt) = folder.clone(),
                Mark::Message(text) => send(ShellEvent::Message(text)),
                _ => {}
            }
        };
        let (printed, printed_term) = (blocks.clone(), term.clone());
        let after_turn = move || {
            let restoring = lock(&printed).restoring();
            if restoring {
                let mut term = printed_term.lock();
                lock(&printed).restore(&mut term);
            }
            let folder = lock(&prompted).take();
            if let Some(folder) = folder {
                let branch = shell::branch(&folder);
                send_prompt(ShellEvent::Prompt { folder, branch });
            }
        };
        let pty = pty::spawn(pty, term.clone(), listener, on_mark, after_turn)
            .map_err(|e| format!("Could not read from {name}: {e}"))?;
        Ok(Self {
            id,
            term,
            blocks,
            pty,
            shell: name,
            marked: has_marks,
            title: String::new(),
            folder: None,
            branch: None,
            took: None,
        })
    }

    pub fn blocks(&self) -> MutexGuard<'_, Blocks> {
        lock(&self.blocks)
    }

    pub fn write(&self, bytes: Vec<u8>) {
        self.pty.send(Msg::Input(bytes));
    }

    pub fn resize(&self, size: GridSize, cell: Cell) {
        let mut term = self.term.lock();
        let history = term.history_size();
        term.resize(size);
        // ConPTY adds new lines at the bottom and then repaints. Lines from the scrollback would be overwritten.
        let pulled = history.saturating_sub(term.history_size());
        if cfg!(windows) && pulled > 0 && !term.mode().contains(TermMode::ALT_SCREEN) {
            let screen = Line(0)..Line(size.lines as i32);
            term.grid_mut().scroll_up(&screen, pulled);
            term.grid_mut().cursor.point.line -= pulled;
        }
        self.blocks().keep(&mut term);
        drop(term);
        self.pty.send(Msg::Resize(size.window_size(cell)));
    }

    pub fn configure(&self, config: &Config) {
        self.term.lock().set_options(term_config(config));
    }

    pub fn label(&self) -> String {
        let titled = !self.title.is_empty() && self.title != self.shell;
        if titled && (self.folder.is_none() || self.blocks().running()) {
            return self.title.clone();
        }
        let Some(folder) = &self.folder else { return self.shell.clone() };
        let name = match folder.file_name() {
            _ if Some(folder) == dirs::home_dir().as_ref() => "~".into(),
            Some(name) => name.to_string_lossy(),
            None => folder.to_string_lossy(),
        };
        format!("{name} · {}", self.shell)
    }

    pub fn place(&self) -> String {
        let Some(folder) = &self.folder else { return self.label() };
        let path = match dirs::home_dir().and_then(|home| Some(folder.strip_prefix(home).ok()?.to_owned())) {
            Some(rest) if rest.as_os_str().is_empty() => "~".into(),
            Some(rest) => Path::new("~").join(rest),
            None => folder.clone(),
        };
        let path = path.display().to_string();
        format!("{} · {}", self.shell, if cfg!(windows) { path.replace('/', "\\") } else { path })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.pty.send(Msg::Stop);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn term_config(config: &Config) -> TermConfig {
    TermConfig { scrolling_history: config.scrollback, ..Default::default() }
}

pub fn start_dir() -> PathBuf {
    let home = dirs::home_dir().unwrap_or_default();
    let Ok(dir) = std::env::current_dir() else { return home };
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_owned));
    let windows = std::env::var_os("SystemRoot").map(PathBuf::from);
    let from_launcher =
        dir.parent().is_none() || Some(&dir) == exe_dir.as_ref() || windows.is_some_and(|w| dir.starts_with(w));
    if from_launcher { home } else { dir }
}
