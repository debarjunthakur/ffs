use std::collections::HashMap;

pub fn attach_console() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

pub fn no_window(_command: &mut std::process::Command) {
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(
        _command,
        windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
    );
}

pub fn let_others_take_focus() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
        AllowSetForegroundWindow(ASFW_ANY);
    }
}

// Written by the installer. Windows drops notifications of unknown ids.
#[cfg(windows)]
const APP_ID: &str = "debarjunthakur.ffs";

#[cfg(windows)]
fn installed() -> bool {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (key, value) = (wide(&format!("Software\\Classes\\AppUserModelId\\{APP_ID}")), wide("DisplayName"));
    let none = std::ptr::null_mut;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            none(),
            none().cast(),
            none().cast(),
        ) == 0
    }
}

pub fn notify(title: &str, text: &str) {
    let mut message = notify_rust::Notification::new();
    message.summary(title).body(text).appname("ffs");
    #[cfg(windows)]
    if installed() {
        message.app_id(APP_ID);
    }
    std::thread::spawn(move || {
        if let Err(e) = message.show() {
            eprintln!("ffs: could not show a notification: {e}");
        }
    });
}

pub fn desktop_picture() -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETDESKWALLPAPER, SystemParametersInfoW};
        let mut path = [0u16; 1024];
        let ok = unsafe { SystemParametersInfoW(SPI_GETDESKWALLPAPER, path.len() as u32, path.as_mut_ptr().cast(), 0) };
        let len = path.iter().position(|&c| c == 0)?;
        (ok != 0 && len > 0).then(|| String::from_utf16_lossy(&path[..len]).into())
    }
    #[cfg(not(windows))]
    None
}

pub fn reduced_motion() -> bool {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};
        let mut on: i32 = 1;
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) != 0 && on == 0
    }
    #[cfg(not(windows))]
    false
}

/// Opens an address in the browser and a document in its program. Other files could be programs themselves, so
/// only their folder is opened.
pub fn open(target: &crate::links::Target) {
    use std::process::Command;

    use crate::links::Target;

    let (what, direct) = match target {
        Target::Web(url) => (url.clone().into(), true),
        Target::File(path, _) => (path.clone(), path.is_dir() || crate::preview::is_document(path)),
    };
    std::thread::spawn(move || {
        #[cfg(windows)]
        let done = if direct {
            use windows_sys::Win32::UI::Shell::ShellExecuteW;
            use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
            let wide = |text: &std::ffi::OsStr| {
                std::os::windows::ffi::OsStrExt::encode_wide(text).chain([0]).collect::<Vec<u16>>()
            };
            let (verb, what, none) = (wide("open".as_ref()), wide(what.as_os_str()), std::ptr::null());
            // SAFETY: the strings end with a zero and live until the call returns.
            let done =
                unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), what.as_ptr(), none, none, SW_SHOWNORMAL) };
            if done as usize > 32 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
        } else {
            let mut explorer = Command::new("explorer.exe");
            std::os::windows::process::CommandExt::raw_arg(&mut explorer, format!("/select,\"{}\"", what.display()));
            explorer.spawn().map(drop)
        };
        #[cfg(target_os = "macos")]
        let done = Command::new("open").args((!direct).then_some("-R")).arg(&what).status().map(drop);
        #[cfg(not(any(windows, target_os = "macos")))]
        let done = {
            let what = if direct { what.as_path() } else { what.parent().unwrap_or(&what) };
            Command::new("xdg-open").arg(what).status().map(drop)
        };
        if let Err(e) = done {
            eprintln!("ffs: could not open it: {e}");
        }
    });
}

// Hiding a visible window blocks for 1s on Windows 11, minimizing it first does not.
pub fn hide(window: &winit::window::Window) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(RawWindowHandle::Win32(handle)) = window.window_handle().map(|h| h.as_raw()) {
            let on: i32 = 1;
            let what = DWMWA_TRANSITIONS_FORCEDISABLED as u32;
            // SAFETY: the window is alive and the attribute is a 4 byte BOOL.
            unsafe { DwmSetWindowAttribute(handle.hwnd.get() as _, what, (&raw const on).cast(), 4) };
        }
        window.set_minimized(true);
    }
    window.set_visible(false);
}

pub fn blur_behind(window: &winit::window::Window, on: bool) {
    #[cfg(windows)]
    {
        use winit::platform::windows::{BackdropType, WindowExtWindows};
        window.set_system_backdrop(if on { BackdropType::TransientWindow } else { BackdropType::None });
    }
    #[cfg(not(windows))]
    window.set_blur(on);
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
