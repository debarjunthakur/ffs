use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq)]
pub enum Mark {
    Prompt,
    Input,
    Run(Option<String>),
    Done(Option<i32>),
    Folder(PathBuf),
    Message(String),
}

#[derive(Debug, PartialEq)]
pub enum Piece<'a> {
    Text(&'a [u8]),
    Mark(Mark),
}

const OURS: [&[u8]; 4] = [b"133;", b"7;", b"9;", b"777;"];
const LONGEST: usize = 64 * 1024;

#[derive(Default)]
pub struct Scanner {
    held: Vec<u8>,
}

impl Scanner {
    pub fn feed(&mut self, bytes: &[u8], mut out: impl FnMut(Piece)) {
        let joined;
        let data = if self.held.is_empty() {
            bytes
        } else {
            self.held.extend_from_slice(bytes);
            joined = std::mem::take(&mut self.held);
            &joined
        };
        let (mut sent, mut i) = (0, 0);
        let mut end = data.len();
        while let Some(at) = data[i..].iter().position(|&b| b == 0x1b).map(|p| p + i) {
            let rest = &data[at + 1..];
            let body = rest.strip_prefix(b"]");
            let maybe_ours = match body {
                Some(body) => OURS.iter().any(|o| body.starts_with(o) || o.starts_with(body)),
                None => rest.is_empty(),
            };
            if !maybe_ours {
                i = at + 1;
                continue;
            }
            let Some((len, close)) = body.and_then(terminator) else {
                if data.len() - at > LONGEST {
                    i = at + 1;
                    continue;
                }
                end = at;
                break;
            };
            let after = at + 2 + len + close;
            if close > 0
                && let Some(mark) = parse(&data[at + 2..at + 2 + len])
            {
                if at > sent {
                    out(Piece::Text(&data[sent..at]));
                }
                out(Piece::Mark(mark));
                sent = after;
            }
            i = after;
        }
        if end > sent {
            out(Piece::Text(&data[sent..end]));
        }
        self.held = data[end..].to_vec();
    }
}

fn terminator(body: &[u8]) -> Option<(usize, usize)> {
    let i = body.iter().position(|&b| b == 7 || b == 0x1b)?;
    match (body[i], body.get(i + 1)) {
        (7, _) => Some((i, 1)),
        (_, Some(b'\\')) => Some((i, 2)),
        (_, Some(_)) => Some((i, 0)),
        (_, None) => None,
    }
}

fn parse(body: &[u8]) -> Option<Mark> {
    let body = String::from_utf8_lossy(body);
    let (number, rest) = body.split_once(';')?;
    match number {
        "133" => {
            let mut fields = rest.split(';');
            match fields.next()? {
                "A" => Some(Mark::Prompt),
                "B" => Some(Mark::Input),
                "C" => {
                    let command = fields.find_map(|f| f.strip_prefix("cmdline_url="));
                    Some(Mark::Run(command.map(percent_decode).filter(|c| !c.trim().is_empty())))
                }
                "D" => Some(Mark::Done(fields.next().and_then(|code| code.parse().ok()))),
                _ => None,
            }
        }
        "7" => {
            // Ignore folders of remote hosts.
            let path = rest.strip_prefix("file://")?;
            let path = percent_decode(path.strip_prefix("localhost").unwrap_or(path));
            if !path.starts_with('/') {
                return None;
            }
            let drive = path.as_bytes().get(2) == Some(&b':');
            Some(Mark::Folder(if drive { path[1..].into() } else { path.into() }))
        }
        "9" => {
            // OSC 9;n is a ConEmu command, e.g. progress.
            let command = rest.split_once(';').is_some_and(|(n, _)| n.bytes().all(|b| b.is_ascii_digit()));
            if command { None } else { message(rest) }
        }
        "777" => message(&rest.strip_prefix("notify;")?.replacen(';', ": ", 1)),
        _ => None,
    }
}

fn message(text: &str) -> Option<Mark> {
    let text: String = text.chars().filter(|c| !c.is_control()).take(200).collect();
    (!text.trim().is_empty()).then_some(Mark::Message(text))
}

pub fn percent_decode(text: &str) -> String {
    let (bytes, mut out) = (text.as_bytes(), Vec::new());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |at: usize| bytes.get(at).and_then(|&b| (b as char).to_digit(16));
        match (bytes[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(a), Some(b)) => {
                out.push((a * 16 + b) as u8);
                i += 3;
            }
            (b, ..) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(chunks: &[&[u8]]) -> (Vec<u8>, Vec<Mark>) {
        let (mut scanner, mut text, mut marks) = (Scanner::default(), Vec::new(), Vec::new());
        for chunk in chunks {
            scanner.feed(chunk, |piece| match piece {
                Piece::Text(t) => text.extend_from_slice(t),
                Piece::Mark(m) => marks.push(m),
            });
        }
        (text, marks)
    }

    #[test]
    fn marks_are_found_wherever_the_output_is_cut() {
        let all = b"a\x1b[1mb\x1b]133;A\x07PS> \x1b]133;B\x1b\\\x1b]0;title\x07\x1b]133;C;cmdline_url=ls%20%C3%BC%3B\x07x\x1b]133;D;2\x07";
        let text = b"a\x1b[1mbPS> \x1b]0;title\x07x".to_vec();
        let marks = vec![Mark::Prompt, Mark::Input, Mark::Run(Some("ls ü;".into())), Mark::Done(Some(2))];
        for cut in 0..all.len() {
            assert_eq!(scan(&[&all[..cut], &all[cut..]]), (text.clone(), marks.clone()), "cut at {cut}");
        }
        let bytes: Vec<&[u8]> = all.chunks(1).collect();
        assert_eq!(scan(&bytes), (text, marks));
    }

    #[test]
    fn folders() {
        let folder = |s: &str| scan(&[format!("\x1b]7;{s}\x07").as_bytes()]).1.pop();
        assert_eq!(folder("file:///C:/my%20files"), Some(Mark::Folder("C:/my files".into())));
        assert_eq!(folder("file:///home/me"), Some(Mark::Folder("/home/me".into())));
        assert_eq!(folder("file://server/home/me"), None);
    }

    #[test]
    fn messages() {
        let message = |s: &str| scan(&[format!("\x1b]{s}\x07").as_bytes()]).1.pop();
        assert_eq!(message("9;Build needs you"), Some(Mark::Message("Build needs you".into())));
        assert_eq!(message("777;notify;Build;done; ok"), Some(Mark::Message("Build: done; ok".into())));
        assert_eq!(message("9;4;1;50"), None);
        assert_eq!(message("9;"), None);
    }

    #[test]
    fn unfinished_sequences_do_not_swallow_output() {
        let long = [b"\x1b]9;".as_slice(), &[b'x'; 70_000]].concat();
        assert_eq!(scan(&[&long]).0, long);
        assert_eq!(scan(&[b"\x1b]133;A\x1b[0mok"]), (b"\x1b]133;A\x1b[0mok".to_vec(), vec![]));
    }
}
