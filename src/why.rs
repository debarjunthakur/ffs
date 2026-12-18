use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::shell::Launch;

const LONGEST: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq)]
struct Part {
    place: String,
    text: String,
    ms: f64,
}

pub fn report() -> Result<String, String> {
    let config = Config::load()?;
    let launch = Launch::new(&config);
    let (program, name) = (launch.program.as_str(), launch.name());
    let login = config.shell.iter().any(|s| s.args.iter().any(|a| a == "-l" || a == "--login"));
    let run = |args: &[&str], envs: &[(&str, &str)]| timed(program, args, envs);

    let bash_login = ["--login", "-i", "-c", "exit"];
    let (bare, full): (&[&str], &[&str]) = match name.as_str() {
        "pwsh" | "powershell" => (&["-NoLogo", "-NoProfile", "-Command", "exit"], &["-NoLogo", "-Command", "exit"]),
        "bash" if login => (&["--norc", "--noprofile", "-i", "-c", "exit"], &bash_login),
        "bash" => (&["--norc", "--noprofile", "-i", "-c", "exit"], &["-i", "-c", "exit"]),
        "zsh" if login => (&["-f", "-i", "-c", "exit"], &["-l", "-i", "-c", "exit"]),
        "zsh" => (&["-f", "-i", "-c", "exit"], &["-i", "-c", "exit"]),
        "fish" => (&["--no-config", "-i", "-c", "exit"], &["-i", "-c", "exit"]),
        _ => return Err(format!("ffs can look into PowerShell, bash, zsh and fish, but not into {name}.")),
    };
    run(full, &[])?;
    let middle = |args: &[&str]| -> Result<f64, String> {
        let mut times = (0..3).map(|_| run(args, &[]).map(|t| t.0)).collect::<Result<Vec<_>, _>>()?;
        times.sort();
        Ok(times[1].as_secs_f64() * 1e3)
    };
    let (bare, full_ms) = (middle(bare)?, middle(full)?);

    let mut parts = match name.as_str() {
        "pwsh" | "powershell" => {
            powershell(&run(&["-NoLogo", "-NoProfile", "-Command", include_str!("../assets/shell/why.ps1")], &[])?.1)
        }
        "fish" => {
            let file = std::env::temp_dir().join(format!("ffs-why-{}.fish", std::process::id()));
            let path = file.to_string_lossy().into_owned();
            run(&["--profile-startup", &path, "-i", "-c", "exit"], &[])?;
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            let _ = std::fs::remove_file(file);
            fish(&text)
        }
        shell => {
            let mark = if shell == "bash" {
                "+\u{1f}$EPOCHREALTIME\u{1f}$BASH_SOURCE\u{1f}$LINENO\u{1f}"
            } else {
                "+\u{1f}%D{%s.%6.}\u{1f}%x\u{1f}%I\u{1f}"
            };
            let args: Vec<&str> =
                if login { vec!["-l", "-x", "-i", "-c", "exit"] } else { vec!["-x", "-i", "-c", "exit"] };
            trace(&run(&args, &[("PS4", mark)])?.1)
        }
    };
    parts.sort_by(|a, b| b.ms.total_cmp(&a.ms));
    Ok(write(&name, bare, full_ms, &parts, config.prewarm))
}

fn write(name: &str, bare: f64, full: f64, parts: &[Part], prewarm: bool) -> String {
    let yours = (full - bare).max(0.0);
    let mut lines = vec![format!(
        "{name} starts in {full:.0} ms: {bare:.0} ms for {name} itself and {yours:.0} ms for your startup files."
    )];
    let slow: Vec<&Part> = parts.iter().filter(|p| p.ms >= 5.0).take(10).collect();
    lines.push(String::new());
    if slow.is_empty() {
        lines.push("No line of your startup files takes 5 ms or more.".into());
    } else {
        lines.push("The slowest parts:".into());
        for part in slow {
            let text: String = part.text.chars().filter(|c| !c.is_control()).take(60).collect();
            lines.push(format!("{:>6.0} ms  {text:<60}  {}", part.ms, part.place).trim_end().to_owned());
        }
    }
    lines.push(String::new());
    lines.push(if prewarm {
        "ffs keeps a shell ready, so after the first one you do not wait for this.".into()
    } else {
        "`ffs prewarm on` keeps a shell ready, so that you do not wait for this.".into()
    });
    lines.join("\n")
}

fn timed(program: &str, args: &[&str], envs: &[(&str, &str)]) -> Result<(Duration, String), String> {
    // Background processes would keep a pipe open.
    let path = std::env::temp_dir().join(format!("ffs-why-{}.txt", std::process::id()));
    let file = File::create(&path).map_err(|e| e.to_string())?;
    let both = file.try_clone().map_err(|e| e.to_string())?;
    let mut command = Command::new(program);
    command.args(args).envs(envs.iter().copied()).stdin(Stdio::null()).stdout(both).stderr(file);
    crate::platform::no_window(&mut command);
    let start = Instant::now();
    let mut child = command.spawn().map_err(|e| format!("Could not start {program}: {e}"))?;
    let took = loop {
        match child.try_wait() {
            Ok(Some(_)) => break Ok(start.elapsed()),
            Ok(None) if start.elapsed() > LONGEST => {
                let _ = child.kill();
                break Err(format!("{program} has not started after a minute. A startup file may wait for an answer."));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(1)),
            Err(e) => break Err(e.to_string()),
        }
    };
    let text = std::fs::read(&path).unwrap_or_default();
    let _ = std::fs::remove_file(path);
    Ok((took?, String::from_utf8_lossy(&text).into_owned()))
}

fn powershell(text: &str) -> Vec<Part> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.strip_prefix("ffs-time\t")?.splitn(4, '\t');
            let (file, line, ms, text) = (fields.next()?, fields.next()?, fields.next()?, fields.next()?);
            let place = if file.is_empty() { String::new() } else { format!("{}:{line}", short(file)) };
            Some(Part { place, text: text.to_owned(), ms: ms.parse().ok()? })
        })
        .collect()
}

fn trace(text: &str) -> Vec<Part> {
    let steps: Vec<(f64, &str, &str, &str)> = text
        .lines()
        .filter_map(|line| {
            let mut fields =
                line.strip_prefix('+')?.trim_start_matches('+').strip_prefix('\u{1f}')?.splitn(4, '\u{1f}');
            let (at, file, number, text) = (fields.next()?, fields.next()?, fields.next()?, fields.next()?);
            Some((at.replace(',', ".").parse().ok()?, file, number, text))
        })
        .collect();
    let mut parts: HashMap<(&str, &str), Part> = HashMap::new();
    for pair in steps.windows(2) {
        let (at, file, number, text) = pair[0];
        let part = parts.entry((file, number)).or_insert_with(|| Part {
            place: format!("{}:{number}", short(file)),
            text: text.to_owned(),
            ms: 0.0,
        });
        part.ms += (pair[1].0 - at) * 1e3;
    }
    parts.into_values().collect()
}

fn fish(text: &str) -> Vec<Part> {
    text.lines()
        .filter_map(|line| {
            let (_, rest) = line.trim_start().split_once(char::is_whitespace)?;
            let (all, command) = rest.trim_start().split_once(char::is_whitespace)?;
            let text = command.trim_start().strip_prefix("> ")?;
            Some(Part { place: String::new(), text: text.to_owned(), ms: all.parse::<f64>().ok()? / 1e3 })
        })
        .collect()
}

fn short(file: &str) -> String {
    let path = PathBuf::from(file);
    path.file_name().unwrap_or(Path::new(file).as_os_str()).to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(place: &str, text: &str, ms: f64) -> Part {
        Part { place: place.into(), text: text.into(), ms }
    }

    #[test]
    fn powershell_times() {
        let text =
            "Welcome!\nffs-time\tC:\\me\\profile.ps1\t3\t12.5\tImport-Module x\nffs-time\t\t0\t40\tthe first prompt";
        let want = [part("profile.ps1:3", "Import-Module x", 12.5), part("", "the first prompt", 40.0)];
        assert_eq!(powershell(text), want);
    }

    #[test]
    fn traces_of_bash_and_zsh() {
        let line = |plus: &str, at: &str, n: u32, text: &str| {
            format!("{plus}\u{1f}{at}\u{1f}/home/me/.rc\u{1f}{n}\u{1f}{text}")
        };
        let text = [
            line("+", "100.000", 1, "fast"),
            line("++", "100.001", 4, "slow"),
            "some output".into(),
            line("+", "100,051", 4, "slow"),
            line("+", "100.061", 9, "exit"),
        ];
        let mut parts = trace(&text.join("\n"));
        parts.sort_by(|a, b| b.ms.total_cmp(&a.ms));
        assert_eq!(parts.len(), 2);
        assert_eq!((parts[0].place.as_str(), parts[0].ms.round()), (".rc:4", 60.0));
    }

    #[test]
    fn fish_times() {
        let text = "Time\tSum\tCommand\n    10\t 90000\t> source config.fish\n    80\t    80\t-> set x 1\n";
        assert_eq!(fish(text), [part("", "source config.fish", 90.0)]);
    }

    #[test]
    fn the_report_lists_what_is_slow() {
        let text = write("pwsh", 200.0, 500.4, &[part("p.ps1:1", "slow", 280.0), part("p.ps1:2", "fast", 1.0)], true);
        assert!(text.starts_with("pwsh starts in 500 ms: 200 ms for pwsh itself and 300 ms for your startup files."));
        assert!(text.contains("280 ms  slow") && !text.contains("fast"), "{text}");
    }
}
