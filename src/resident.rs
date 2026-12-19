use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::PathBuf;

use interprocess::local_socket::traits::{ListenerExt, Stream as _};
use interprocess::local_socket::{GenericFilePath, Listener, ListenerOptions, Stream, ToFsName};

#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    Open(PathBuf),
    Quit,
}

impl Request {
    fn to_line(&self) -> Option<String> {
        Some(match self {
            Request::Open(dir) => format!("open {}\n", dir.to_str().filter(|d| !d.contains('\n'))?),
            Request::Quit => "quit\n".into(),
        })
    }

    fn parse(line: &str) -> Option<Self> {
        let line = line.strip_suffix('\n')?;
        match line.strip_prefix("open ") {
            Some(dir) => Some(Request::Open(dir.into())),
            None => (line == "quit").then_some(Request::Quit),
        }
    }
}

fn address() -> io::Result<String> {
    // With the version, so a new ffs never hands its windows to an old one that still runs.
    let instance =
        concat!("-", env!("CARGO_PKG_VERSION")).to_owned() + &std::env::var("FFS_INSTANCE").unwrap_or_default();
    if cfg!(windows) {
        let user = std::env::var("USERNAME").unwrap_or_default();
        return Ok(format!(r"\\.\pipe\ffs-{user}{instance}"));
    }
    let dir = dirs::runtime_dir()
        .or_else(dirs::cache_dir)
        .ok_or_else(|| io::Error::other("no folder for the ffs socket"))?
        .join("ffs");
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    Ok(dir.join(format!("ffs{instance}.sock")).to_string_lossy().into_owned())
}

pub fn send(request: &Request) -> bool {
    let Some(line) = request.to_line() else { return false };
    let deliver = || -> io::Result<bool> {
        let mut stream = Stream::connect(address()?.to_fs_name::<GenericFilePath>()?)?;
        stream.write_all(line.as_bytes())?;
        let mut reply = [0; 3];
        stream.read_exact(&mut reply)?;
        Ok(&reply == b"ok\n")
    };
    deliver().unwrap_or(false)
}

pub fn serve(on_request: impl Fn(Request) + Send + 'static) -> io::Result<()> {
    let address = address()?;
    #[cfg(unix)]
    let _ = std::fs::remove_file(&address);
    let listener: Listener = ListenerOptions::new().name(address.to_fs_name::<GenericFilePath>()?).create_sync()?;
    std::thread::Builder::new().name("requests".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.take(64 * 1024));
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok()
                && let Some(request) = Request::parse(&line)
            {
                let _ = reader.into_inner().into_inner().write_all(b"ok\n");
                on_request(request);
            }
        }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_survive_the_trip() {
        for r in [Request::Open("C:/my projects/ünï".into()), Request::Quit] {
            assert_eq!(Request::parse(&r.to_line().unwrap()), Some(r));
        }
        assert_eq!(Request::parse("open C:/cut off"), None);
        assert_eq!(Request::parse("format\n"), None);
        assert_eq!(Request::Open("a\nquit".into()).to_line(), None);
    }
}
