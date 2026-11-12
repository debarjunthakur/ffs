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

pub fn notify(title: &str, text: &str) {
    let mut message = notify_rust::Notification::new();
    message.summary(title).body(text).appname("ffs");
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

pub fn blur_behind(window: &winit::window::Window, on: bool) {
    #[cfg(windows)]
    {
        use winit::platform::windows::{BackdropType, WindowExtWindows};
        window.set_system_backdrop(if on { BackdropType::TransientWindow } else { BackdropType::None });
    }
    #[cfg(not(windows))]
    window.set_blur(on);
}

pub fn fill(window: &winit::window::Window, color: crate::theme::Rgb) {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, FillRect, GetDC, ReleaseDC};
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

        let Ok(RawWindowHandle::Win32(handle)) = window.window_handle().map(|h| h.as_raw()) else { return };
        let hwnd = handle.hwnd.get() as *mut std::ffi::c_void;
        let size = window.inner_size();
        let area = RECT { left: 0, top: 0, right: size.width as i32, bottom: size.height as i32 };
        let brush = CreateSolidBrush(u32::from_le_bytes([color[0], color[1], color[2], 0]));
        let dc = GetDC(hwnd);
        FillRect(dc, &area, brush);
        ReleaseDC(hwnd, dc);
        DeleteObject(brush);
    }
    #[cfg(not(windows))]
    let _ = (window, color);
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
