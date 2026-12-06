use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

const KEPT: usize = 10_000;

struct Entry {
    folder: Option<PathBuf>,
    command: String,
}

#[derive(Default)]
pub struct History {
    entries: Vec<Entry>,
    file: Option<PathBuf>,
}

impl History {
    pub fn load(file: Option<PathBuf>) -> Self {
        let mut entries = shell_histories();
        let text = file.as_ref().and_then(|f| fs::read(f).ok()).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        let mut lines: Vec<&str> = text.lines().collect();
        if let Some(file) = file.as_ref().filter(|_| lines.len() > 2 * KEPT) {
            lines.drain(..lines.len() - KEPT);
            let next = file.with_extension(format!("{}", std::process::id()));
            if write_private(&next, &(lines.join("\n") + "\n")).and_then(|()| fs::rename(&next, file)).is_err() {
                let _ = fs::remove_file(next);
            }
        }
        entries.extend(lines.iter().filter_map(|line| {
            let (folder, command) = line.split_once('\t')?;
            Some(Entry { folder: Some(folder.into()), command: command.to_owned() })
        }));
        Self { entries, file }
    }

    pub fn add(&mut self, folder: Option<&Path>, command: &str) {
        let Some(folder) = folder else { return };
        let again = |e: &Entry| e.command == command && e.folder.as_deref() == Some(folder);
        if !worth_keeping(command) || self.entries.last().is_some_and(again) {
            return;
        }
        let command = command.trim_end().to_owned();
        if let (Some(file), Some(name)) = (&self.file, folder.to_str().filter(|f| !f.contains(char::is_control)))
            && let Err(e) = write_private(file, &format!("{name}\t{command}\n"))
        {
            eprintln!("ffs: could not save the history: {e}");
        }
        self.entries.push(Entry { folder: Some(folder.to_owned()), command });
    }

    pub fn suggest(&self, start: &str, folder: Option<&Path>) -> Option<&str> {
        if start.trim().is_empty() {
            return None;
        }
        let mut elsewhere = None;
        for entry in self.entries.iter().rev() {
            if entry.command.len() > start.len() && entry.command.starts_with(start) {
                if entry.folder.as_deref() == folder {
                    return Some(&entry.command);
                }
                elsewhere = elsewhere.or(Some(entry.command.as_str()));
            }
        }
        elsewhere
    }

    pub fn search(&self, query: &str, folder: Option<&Path>, most: usize) -> Vec<&str> {
        let (lower, start) = (query.to_lowercase(), query.trim_start());
        let words: Vec<&str> = lower.split_whitespace().collect();
        let mut seen = HashSet::new();
        let mut found: Vec<(bool, bool, &str)> = Vec::new();
        for entry in self.entries.iter().rev() {
            let command = entry.command.as_str();
            let text = command.to_lowercase();
            if command != query.trim() && words.iter().all(|w| has_word(&text, w)) && seen.insert(command) {
                found.push((!command.starts_with(start), entry.folder.as_deref() != folder, command));
            }
        }
        found.sort_by_key(|f| (f.0, f.1));
        found.into_iter().take(most).map(|f| f.2).collect()
    }
}

fn has_word(text: &str, start: &str) -> bool {
    text.match_indices(start).any(|(i, _)| !text[..i].ends_with(char::is_alphanumeric))
}

fn worth_keeping(command: &str) -> bool {
    const SECRET: [&str; 8] = ["password", "passwd", "secret", "token", "apikey", "api_key", "api-key", "asplaintext"];
    let lower = command.to_lowercase();
    !command.trim().is_empty()
        && command.len() <= 2000
        && !command.starts_with(' ')
        && !command.contains(char::is_control)
        && !SECRET.iter().any(|word| lower.contains(word))
}

fn write_private(file: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut options = fs::OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(file)?.write_all(text.as_bytes())
}

fn shell_histories() -> Vec<Entry> {
    let in_home = |path: &str| dirs::home_dir().map(|home| home.join(path));
    let powershell = if cfg!(windows) {
        dirs::config_dir().map(|d| d.join("Microsoft/Windows/PowerShell/PSReadLine/ConsoleHost_history.txt"))
    } else {
        in_home(".local/share/powershell/PSReadLine/ConsoleHost_history.txt")
    };
    let files =
        [in_home(".local/share/fish/fish_history"), in_home(".zsh_history"), in_home(".bash_history"), powershell];
    let mut entries = Vec::new();
    for file in files.into_iter().flatten() {
        let text = fs::read(file).unwrap_or_default();
        entries.extend(commands(&String::from_utf8_lossy(&text)).map(|c| Entry { folder: None, command: c.into() }));
    }
    entries
}

fn commands(text: &str) -> impl Iterator<Item = &str> {
    let mut continued = false;
    text.lines().filter_map(move |line| {
        let more = line.ends_with(['`', '\\']);
        let part = std::mem::replace(&mut continued, more);
        let zsh = line.strip_prefix(": ").and_then(|l| Some(l.split_once(';')?.1));
        let command = zsh.or(line.strip_prefix("- cmd: ")).unwrap_or(line);
        let number = line.strip_prefix('#').is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()));
        (!part && !more && !number && worth_keeping(command)).then_some(command)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history(list: &[(&str, &str)]) -> History {
        let mut h = History::default();
        list.iter().for_each(|(folder, command)| h.add(Some(Path::new(folder)), command));
        h
    }

    #[test]
    fn the_folder_decides_between_commands() {
        let h = history(&[("/a", "git push"), ("/a", "git pull"), ("/b", "git status"), ("/b", "ls")]);
        assert_eq!(h.suggest("git ", Some(Path::new("/a"))), Some("git pull"));
        assert_eq!(h.suggest("git ", Some(Path::new("/c"))), Some("git status"));
        assert_eq!(h.suggest("git status", Some(Path::new("/b"))), None);
        assert_eq!(h.suggest(" ", Some(Path::new("/b"))), None);
    }

    #[test]
    fn search_ranks_starts_before_words_and_lists_each_once() {
        let h =
            history(&[("/a", "echo push"), ("/b", "push it"), ("/a", "ls"), ("/b", "git push"), ("/a", "echo push")]);
        assert_eq!(h.search("push", Some(Path::new("/b")), 9), ["push it", "git push", "echo push"]);
        assert_eq!(h.search("PUSH g", None, 9), ["git push"]);
        assert!(h.search("ush", None, 9).is_empty(), "not in the middle of a word");
        assert_eq!(h.search("", Some(Path::new("/a")), 2), ["echo push", "ls"]);
    }

    #[test]
    fn secrets_and_private_commands_are_not_kept() {
        let h = history(&[("/a", " ls"), ("/a", "curl -H 'X-Api-Key: 1'"), ("/a", "a\nb"), ("/a", "ok"), ("/a", "ok")]);
        assert_eq!(h.entries.len(), 1);
    }

    #[test]
    fn it_survives_a_restart() {
        let file = std::env::temp_dir().join(format!("ffs-history-{}/h.txt", std::process::id()));
        let mut h = History::load(Some(file.clone()));
        h.add(Some(Path::new("/my files")), "a command only this test runs");
        let again = History::load(Some(file.clone()));
        assert_eq!(
            again.suggest("a command only", Some(Path::new("/my files"))),
            Some("a command only this test runs")
        );
        fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn files_of_other_shells() {
        let text = "#1700000000\nls -l\n: 1700000000:0;git log\n- cmd: make\n  when: 1700000000\nfoo `\nbar\nend";
        let found: Vec<_> = commands(text).collect();
        assert_eq!(found, ["ls -l", "git log", "make", "end"]);
    }
}
