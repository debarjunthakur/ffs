use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::session::{GridSize, Session};

pub struct Spare {
    pub session: Session,
    pub grid: GridSize,
    pub env: HashMap<String, String>,
    pub started: SystemTime,
    pub go: PathBuf,
}

impl Spare {
    pub fn is_current(&self, env: &HashMap<String, String>) -> bool {
        self.env == *env && changed_after(&startup_files(), self.started).is_none()
    }

    pub fn go_to(&mut self, dir: &Path) -> bool {
        if self.session.folder.as_deref() == Some(dir) || (self.session.folder.is_none() && Some(dir) == home()) {
            return true;
        }
        let powershell = matches!(self.session.shell.as_str(), "pwsh" | "powershell");
        if !powershell || !dir.is_dir() || !self.session.blocks().at_prompt() {
            return false;
        }
        let Some(text) = dir.to_str() else { return false };
        if std::fs::write(&self.go, text).is_err() {
            return false;
        }
        // F20, bound in ffs.ps1. Windows needs the win32-input-mode encoding.
        let key: &[u8] = if cfg!(windows) { b"\x1b[131;0;0;1;0;1_\x1b[131;0;0;0;0;1_" } else { b"\x1b[34~" };
        self.session.write(key.to_vec());
        self.session.folder = Some(dir.to_owned());
        self.session.branch = crate::shell::branch(dir);
        true
    }
}

pub fn home() -> Option<&'static Path> {
    static HOME: std::sync::LazyLock<Option<PathBuf>> = std::sync::LazyLock::new(dirs::home_dir);
    HOME.as_deref()
}

// Files sourced by these are not tracked.
fn startup_files() -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Some(documents) = dirs::document_dir().filter(|_| cfg!(windows)) {
        for folder in ["PowerShell", "WindowsPowerShell"] {
            files.extend(["profile.ps1", "Microsoft.PowerShell_profile.ps1"].map(|f| documents.join(folder).join(f)));
        }
    }
    let names = [".bashrc", ".bash_profile", ".profile", ".zshrc", ".zshenv", ".zprofile"];
    files.extend(home().into_iter().flat_map(|home| names.map(|f| home.join(f))));
    let names = [".config/fish/config.fish", ".config/starship.toml", ".config/powershell/profile.ps1"];
    files.extend(home().into_iter().flat_map(|home| names.map(|f| home.join(f))));
    files
}

fn changed_after(files: &[PathBuf], then: SystemTime) -> Option<&PathBuf> {
    files.iter().find(|f| f.metadata().and_then(|m| m.modified()).is_ok_and(|at| at > then))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_startup_file_is_noticed() {
        let file = std::env::temp_dir().join(format!("ffs-warm-{}", std::process::id()));
        let files = [file.clone(), file.with_extension("missing")];
        let before = SystemTime::now() - std::time::Duration::from_secs(5);
        assert!(changed_after(&files, before).is_none());
        std::fs::write(&file, "x").unwrap();
        assert!(changed_after(&files, before).is_some());
        assert!(changed_after(&files, SystemTime::now() + std::time::Duration::from_secs(5)).is_none());
        std::fs::remove_file(file).unwrap();
    }
}
