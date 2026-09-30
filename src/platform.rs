use std::collections::HashMap;

pub fn attach_console() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

pub fn let_others_take_focus() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
        AllowSetForegroundWindow(ASFW_ANY);
    }
}

#[cfg(windows)]
pub fn current_env() -> HashMap<String, String> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Security::TOKEN_QUERY;
    use windows_sys::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut env = HashMap::new();
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return env;
        }
        let mut block = std::ptr::null_mut();
        if CreateEnvironmentBlock(&mut block, token, 0) != 0 {
            let mut p = block as *const u16;
            while *p != 0 {
                let len = (0..).take_while(|&i| *p.add(i) != 0).count();
                let entry = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
                if let Some((name, value)) = entry.split_once('=').filter(|(n, _)| !n.is_empty()) {
                    env.insert(name.to_owned(), value.to_owned());
                }
                p = p.add(len + 1);
            }
            DestroyEnvironmentBlock(block);
        }
        CloseHandle(token);
    }
    env
}

// TODO: pass the environment of the caller.
#[cfg(not(windows))]
pub fn current_env() -> HashMap<String, String> {
    HashMap::new()
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn env_has_path() {
        let env = super::current_env();
        assert!(env.iter().any(|(k, v)| k.eq_ignore_ascii_case("path") && v.contains('\\')));
    }
}
