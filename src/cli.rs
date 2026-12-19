// Shipped as ffs.com on Windows. Shells prefer it over ffs.exe and wait for it, so answers come before the next prompt.

use std::path::Path;
use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let opens_window = args.is_empty() || args[0] == "-Embedding" || (args.len() == 1 && Path::new(&args[0]).is_dir());
    let exe = std::env::current_exe().unwrap_or_default().with_file_name("ffs.exe");
    let mut ffs = Command::new(&exe);
    ffs.args(args);
    let code = if opens_window { ffs.spawn().map(|_| 0) } else { ffs.status().map(|s| s.code().unwrap_or(1)) };
    match code {
        Ok(code) => ExitCode::from(code as u8),
        Err(e) => {
            eprintln!("Could not start {}: {e}", exe.display());
            ExitCode::FAILURE
        }
    }
}
