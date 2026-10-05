use std::io::{self, Read};
use std::sync::Arc;

use alacritty_terminal::event::{OnResize, WindowSize};
use alacritty_terminal::tty::{ChildEvent, EventedPty, EventedReadWrite, PTY_READ_WRITE_TOKEN, Pty};
use polling::os::iocp::{CompletionPacket, PollerIocpExt};
use polling::{Event, PollMode, Poller};

const TURN: usize = u16::MAX as usize;

pub struct WakingPty {
    pty: Pty,
    poller: Option<Arc<Poller>>,
    read: usize,
}

impl WakingPty {
    pub fn new(pty: Pty) -> Self {
        Self { pty, poller: None, read: 0 }
    }
}

impl Read for WakingPty {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.pty.reader().read(buf)?;
        self.read = if n == 0 { 0 } else { self.read + n };
        if self.read >= TURN
            && let Some(poller) = &self.poller
        {
            poller.post(CompletionPacket::new(Event::readable(PTY_READ_WRITE_TOKEN)))?;
            self.read = 0;
        }
        Ok(n)
    }
}

impl EventedReadWrite for WakingPty {
    type Reader = Self;
    type Writer = <Pty as EventedReadWrite>::Writer;

    unsafe fn register(&mut self, poller: &Arc<Poller>, interest: Event, mode: PollMode) -> io::Result<()> {
        self.poller = Some(poller.clone());
        unsafe { self.pty.register(poller, interest, mode) }
    }

    fn reregister(&mut self, poller: &Arc<Poller>, interest: Event, mode: PollMode) -> io::Result<()> {
        self.pty.reregister(poller, interest, mode)
    }

    fn deregister(&mut self, poller: &Arc<Poller>) -> io::Result<()> {
        self.poller = None;
        self.pty.deregister(poller)
    }

    fn reader(&mut self) -> &mut Self {
        self
    }

    fn writer(&mut self) -> &mut Self::Writer {
        self.pty.writer()
    }
}

impl EventedPty for WakingPty {
    fn next_child_event(&mut self) -> Option<ChildEvent> {
        self.pty.next_child_event()
    }
}

impl OnResize for WakingPty {
    fn on_resize(&mut self, size: WindowSize) {
        self.pty.on_resize(size);
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::event_loop::EventLoop;
    use alacritty_terminal::index::{Column, Line, Point};
    use alacritty_terminal::sync::FairMutex;
    use alacritty_terminal::term::{Config, Term};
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
        let pty = WakingPty::new(tty::new(&options, window, 0).unwrap());
        let pty_loop = EventLoop::new(term.clone(), VoidListener, pty, false, false).unwrap();
        let sender = pty_loop.channel();

        std::thread::sleep(Duration::from_millis(1500));
        pty_loop.spawn();

        let screen = || {
            let term = term.lock();
            term.bounds_to_string(Point::new(Line(0), Column(0)), Point::new(Line(23), Column(79)))
        };
        let start = Instant::now();
        while !screen().contains("the end") && start.elapsed() < Duration::from_secs(15) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let last = screen();
        let _ = sender.send(alacritty_terminal::event_loop::Msg::Shutdown);
        let _ = std::fs::remove_file(file);
        assert!(last.contains("the end"), "output stopped early:\n{last}");
    }
}
