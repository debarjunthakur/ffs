// alacritty_terminal's own event loop hides OSC 133 and stalls on Windows after a large burst.

use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener, OnResize, WindowSize};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::Term;
use alacritty_terminal::tty::{ChildEvent, EventedPty, EventedReadWrite, Pty};
use alacritty_terminal::vte::ansi::Processor;
use polling::{Event as PollEvent, Events, PollMode, Poller};

use crate::marks::{Mark, Piece, Scanner};

const TURN: usize = 64 * 1024;

pub enum Msg {
    Input(Vec<u8>),
    Resize(WindowSize),
    Stop,
}

pub enum Source {
    Shell(Pty),
    #[cfg(windows)]
    Guest(Pipes),
}

/// The ends of a console that another process runs.
#[cfg(windows)]
pub struct Pipes {
    pub input: std::fs::File,
    pub output: std::fs::File,
    pub signal: std::fs::File,
}

pub struct Handle {
    tx: Sender<Msg>,
    poller: Arc<Poller>,
}

impl Handle {
    pub fn send(&self, msg: Msg) {
        let _ = self.tx.send(msg);
        let _ = self.poller.notify();
    }
}

pub fn spawn<T: EventListener + Send + 'static>(
    source: Source,
    term: Arc<FairMutex<Term<T>>>,
    listener: T,
    on_mark: impl FnMut(Mark, &mut Term<T>) + Send + 'static,
    after_turn: impl FnMut() + Send + 'static,
) -> io::Result<Handle> {
    let (tx, rx) = channel();
    let poller = Arc::new(Poller::new()?);
    let handle = Handle { tx, poller: poller.clone() };
    #[cfg_attr(not(windows), allow(clippy::infallible_destructuring_match))]
    let pty = match source {
        Source::Shell(pty) => pty,
        #[cfg(windows)]
        Source::Guest(pipes) => {
            serve_guest(pipes, rx, term, listener, on_mark, after_turn)?;
            return Ok(handle);
        }
    };
    let mut shell = Loop { pty, term, listener, poller, rx, unsent: VecDeque::new(), on_mark, after_turn };
    std::thread::Builder::new().name("shell".into()).spawn(move || {
        if let Err(e) = shell.run() {
            eprintln!("ffs: lost a shell: {e}");
        }
        let _ = shell.pty.deregister(&shell.poller);
    })?;
    Ok(handle)
}

#[cfg(windows)]
fn serve_guest<T: EventListener + Send + 'static>(
    mut pipes: Pipes,
    rx: Receiver<Msg>,
    term: Arc<FairMutex<Term<T>>>,
    listener: T,
    mut on_mark: impl FnMut(Mark, &mut Term<T>) + Send + 'static,
    mut after_turn: impl FnMut() + Send + 'static,
) -> io::Result<()> {
    std::thread::Builder::new().name("guest output".into()).spawn(move || {
        let (mut parser, mut scanner): (Processor, _) = (Processor::new(), Scanner::default());
        let mut buffer = vec![0; TURN];
        // shortcut: synchronized updates are not cut off after their time limit, they end with the next output.
        while let Ok(len @ 1..) = pipes.output.read(&mut buffer) {
            let mut term = term.lock();
            scanner.feed(&buffer[..len], |piece| match piece {
                Piece::Text(text) => parser.advance(&mut *term, text),
                Piece::Mark(mark) => on_mark(mark, &mut term),
            });
            drop(term);
            after_turn();
            listener.send_event(Event::Wakeup);
        }
        listener.send_event(Event::Exit);
    })?;
    std::thread::Builder::new().name("guest input".into()).spawn(move || {
        // Dropping the pipes closes the console.
        for msg in rx {
            let sent = match msg {
                Msg::Input(bytes) => pipes.input.write_all(&bytes),
                Msg::Resize(size) => pipes.signal.write_all(&resize_signal(size)),
                Msg::Stop => break,
            };
            if sent.is_err() {
                break;
            }
        }
    })?;
    Ok(())
}

/// What ConPTY reads from its signal pipe: the number of the request, the columns, the lines.
#[cfg(windows)]
fn resize_signal(size: WindowSize) -> Vec<u8> {
    [8, size.num_cols, size.num_lines].iter().flat_map(|n| n.to_le_bytes()).collect()
}

struct Loop<T: EventListener, M, A> {
    pty: Pty,
    term: Arc<FairMutex<Term<T>>>,
    listener: T,
    poller: Arc<Poller>,
    rx: Receiver<Msg>,
    unsent: VecDeque<u8>,
    on_mark: M,
    after_turn: A,
}

impl<T: EventListener, M: FnMut(Mark, &mut Term<T>), A: FnMut()> Loop<T, M, A> {
    fn run(&mut self) -> io::Result<()> {
        let mut interest = PollEvent::readable(0);
        // SAFETY: `spawn` deregisters the pty before dropping it.
        unsafe { self.pty.register(&self.poller, interest, PollMode::Level)? };
        let mut parser: Processor = Processor::new();
        let mut scanner = Scanner::default();
        let mut buffer = vec![0; TURN];
        let mut events = Events::new();
        let mut more = false;
        loop {
            let held_until = parser.sync_timeout().sync_timeout();
            let timeout = if more {
                Some(Duration::ZERO)
            } else {
                held_until.map(|at| at.saturating_duration_since(Instant::now()))
            };
            events.clear();
            match self.poller.wait(&mut events, timeout) {
                Err(e) if e.kind() != ErrorKind::Interrupted => return Err(e),
                _ => {}
            }
            if held_until.is_some_and(|at| at <= Instant::now()) {
                parser.stop_sync(&mut *self.term.lock());
                self.listener.send_event(Event::Wakeup);
            }

            loop {
                match self.rx.try_recv() {
                    Ok(Msg::Input(bytes)) => self.unsent.extend(bytes),
                    Ok(Msg::Resize(size)) => self.pty.on_resize(size),
                    Ok(Msg::Stop) | Err(TryRecvError::Disconnected) => return Ok(()),
                    Err(TryRecvError::Empty) => break,
                }
            }

            more = self.read(&mut buffer, &mut parser, &mut scanner)?;

            if let Some(ChildEvent::Exited(_)) = self.pty.next_child_event() {
                self.listener.send_event(Event::Exit);
                return Ok(());
            }

            self.write()?;
            let writable = !self.unsent.is_empty();
            if writable != interest.writable {
                interest.writable = writable;
                self.pty.reregister(&self.poller, interest, PollMode::Level)?;
            }
        }
    }

    fn read(&mut self, buffer: &mut [u8], parser: &mut Processor, scanner: &mut Scanner) -> io::Result<bool> {
        let mut len = 0;
        while len < buffer.len() {
            match self.pty.reader().read(&mut buffer[len..]) {
                Ok(0) => break,
                Ok(n) => len += n,
                Err(e) if matches!(e.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) => break,
                // Linux returns EIO when the shell exits.
                Err(_) if cfg!(target_os = "linux") => break,
                Err(e) => return Err(e),
            }
        }
        if len == 0 {
            return Ok(false);
        }
        let mut term = self.term.lock();
        scanner.feed(&buffer[..len], |piece| match piece {
            Piece::Text(text) => parser.advance(&mut *term, text),
            Piece::Mark(mark) => (self.on_mark)(mark, &mut term),
        });
        drop(term);
        (self.after_turn)();
        if parser.sync_bytes_count() < len {
            self.listener.send_event(Event::Wakeup);
        }
        Ok(len == buffer.len())
    }

    fn write(&mut self) -> io::Result<()> {
        while !self.unsent.is_empty() {
            let (bytes, _) = self.unsent.as_slices();
            match self.pty.writer().write(bytes) {
                Ok(0) => break,
                Ok(n) => drop(self.unsent.drain(..n)),
                Err(e) if matches!(e.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) => break,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::index::{Column, Line, Point};
    use alacritty_terminal::term::Config;
    use alacritty_terminal::tty;

    use super::*;
    use crate::session::GridSize;

    #[test]
    fn a_burst_of_output_does_not_freeze() {
        let file = std::env::temp_dir().join(format!("ffs-burst-{}.txt", std::process::id()));
        std::fs::write(&file, "a line of forty characters, more or less\r\n".repeat(60_000) + "the end").unwrap();

        let size = GridSize { cols: 80, lines: 24 };
        let window = WindowSize { num_cols: 80, num_lines: 24, cell_width: 10, cell_height: 20 };
        let options = tty::Options {
            shell: Some(tty::Shell::new("cmd".into(), vec!["/c".into(), format!("type {} & pause", file.display())])),
            ..Default::default()
        };
        let term = Arc::new(FairMutex::new(Term::new(Config::default(), &size, VoidListener)));
        let pty = tty::new(&options, window, 0).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        let handle = spawn(Source::Shell(pty), term.clone(), VoidListener, |_, _| {}, || {}).unwrap();

        let screen = || term.lock().bounds_to_string(Point::new(Line(0), Column(0)), Point::new(Line(23), Column(79)));
        let start = Instant::now();
        while !screen().contains("the end") && start.elapsed() < Duration::from_secs(15) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let last = screen();
        handle.send(Msg::Stop);
        let _ = std::fs::remove_file(file);
        assert!(last.contains("the end"), "output stopped early:\n{last}");
    }
}
