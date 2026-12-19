use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use crate::config::Config;

const SCRIPTS: [(&str, &str); 4] = [
    ("ffs.ps1", include_str!("../assets/shell/ffs.ps1")),
    ("ffs.bash", include_str!("../assets/shell/ffs.bash")),
    ("ffs.fish", include_str!("../assets/shell/ffs.fish")),
    ("zsh/.zshenv", include_str!("../assets/shell/zsh/.zshenv")),
];

pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    /// It marks its prompts and commands.
    pub marked: bool,
}

impl Launch {
    pub fn new(config: &Config) -> Self {
        let (program, args) = match &config.shell {
            Some(shell) => (shell.program.clone(), shell.args.clone()),
            None => default_shell(),
        };
        let mut launch = Self { program, args, env: HashMap::new(), marked: false };
        if config.shell_integration {
            match write_scripts() {
                Ok(dir) => launch.add_scripts(&dir),
                Err(e) => eprintln!("ffs: no command blocks, the shell scripts could not be written: {e}"),
            }
        }
        launch
    }

    pub fn name(&self) -> String {
        let name = self.program.rsplit(['/', '\\']).next().unwrap_or_default().to_lowercase();
        name.strip_suffix(".exe").map(str::to_owned).unwrap_or(name)
    }

    fn add_scripts(&mut self, dir: &Path) {
        let path = |file: &str| dir.join(file).to_string_lossy().into_owned();
        let has = |options: &[&str]| self.args.iter().any(|a| options.contains(&a.to_lowercase().as_str()));
        match self.name().as_str() {
            "pwsh" | "powershell" => {
                if has(&["-c", "-command", "-f", "-file", "-e", "-encodedcommand", "-noninteractive"]) {
                    return;
                }
                // Works around the default execution policy.
                let file = path("ffs.ps1").replace('\'', "''");
                let load = format!(". ([ScriptBlock]::Create([IO.File]::ReadAllText('{file}')))");
                self.args.extend(["-NoExit".into(), "-Command".into(), load]);
                self.marked = true;
            }
            "bash" => {
                if self.args.iter().any(|a| a == "-c" || !a.starts_with('-')) {
                    return;
                }
                // --rcfile is ignored by login shells, the script sources the profile itself.
                let before = self.args.len();
                self.args.retain(|a| a != "-l" && a != "--login");
                if self.args.len() < before {
                    self.env.insert("FFS_LOGIN".into(), "1".into());
                }
                self.args.splice(0..0, ["--rcfile".into(), path("ffs.bash").replace('\\', "/")]);
                self.marked = true;
            }
            "zsh" => {
                if let Ok(dir) = std::env::var("ZDOTDIR") {
                    self.env.insert("FFS_ZDOTDIR".into(), dir);
                }
                self.env.insert("ZDOTDIR".into(), path("zsh"));
                self.marked = true;
            }
            "fish" if !has(&["-c", "--command"]) => {
                let file = path("ffs.fish").replace('\\', "/").replace('\'', "\\'");
                self.args.extend(["-C".into(), format!("source '{file}'")]);
                self.marked = true;
            }
            _ => {}
        }
    }
}

fn write_scripts() -> io::Result<PathBuf> {
    let dir = dirs::data_local_dir().ok_or_else(|| io::Error::other("no data folder"))?.join("ffs").join("shell");
    for (name, text) in SCRIPTS {
        let file = dir.join(name);
        if std::fs::read_to_string(&file).is_ok_and(|old| old == text) {
            continue;
        }
        std::fs::create_dir_all(file.parent().unwrap_or(&dir))?;
        std::fs::write(file, text)?;
    }
    Ok(dir)
}

fn default_shell() -> (String, Vec<String>) {
    if cfg!(windows) {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let pwsh = std::env::split_paths(&path).any(|d| d.join("pwsh.exe").symlink_metadata().is_ok());
        return (if pwsh { "pwsh" } else { "powershell" }.into(), vec!["-NoLogo".into()]);
    }
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
    // macOS sets up PATH in login shells.
    (shell, if cfg!(target_os = "macos") { vec!["-l".into()] } else { vec![] })
}

pub fn branch(folder: &Path) -> Option<String> {
    let git = folder.ancestors().map(|dir| dir.join(".git")).find(|git| git.exists())?;
    let git = if git.is_file() {
        let text = std::fs::read_to_string(&git).ok()?;
        git.parent()?.join(text.strip_prefix("gitdir:")?.trim())
    } else {
        git
    };
    let head = std::fs::read_to_string(git.join("HEAD")).ok()?;
    let head = head.trim();
    Some(match head.strip_prefix("ref: refs/heads/") {
        Some(branch) => branch.to_owned(),
        None => head.get(..7)?.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch(program: &str, args: &[&str]) -> Launch {
        let args = args.iter().map(|a| a.to_string()).collect();
        let mut launch = Launch { program: program.into(), args, env: HashMap::new(), marked: false };
        launch.add_scripts(Path::new("/it's"));
        launch
    }

    #[test]
    fn scripts_are_added_to_interactive_shells_only() {
        let pwsh = launch(r"C:\Program Files\PowerShell\7\pwsh.EXE", &["-NoLogo"]);
        assert_eq!(pwsh.args[..3], ["-NoLogo", "-NoExit", "-Command"]);
        assert!(pwsh.args[3].contains("it''s"), "{}", pwsh.args[3]);
        assert_eq!(launch("pwsh", &["-File", "x.ps1"]).args.len(), 2);

        let bash = launch("C:/Program Files/Git/bin/bash.exe", &["-l", "-i"]);
        assert_eq!((bash.args[0].as_str(), bash.args[2].as_str()), ("--rcfile", "-i"));
        assert_eq!(bash.env["FFS_LOGIN"], "1");
        assert_eq!(launch("bash", &["-c", "ls"]).args, ["-c", "ls"]);
        assert_eq!(launch("cmd.exe", &["/k"]).args, ["/k"]);
    }

    #[test]
    fn branches() {
        let root = std::env::temp_dir().join(format!("ffs-branch-{}", std::process::id()));
        let deep = root.join("repo/src/deep");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::create_dir_all(root.join("repo/.git/worktrees/w")).unwrap();
        std::fs::create_dir_all(root.join("tree")).unwrap();
        std::fs::write(root.join("repo/.git/HEAD"), "ref: refs/heads/feature/x\n").unwrap();
        std::fs::write(root.join("repo/.git/worktrees/w/HEAD"), "0123456789abcdef\n").unwrap();
        std::fs::write(root.join("tree/.git"), "gitdir: ../repo/.git/worktrees/w\n").unwrap();
        assert_eq!(branch(&deep).as_deref(), Some("feature/x"));
        assert_eq!(branch(&root.join("tree")).as_deref(), Some("0123456"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
