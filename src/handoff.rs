// ffs as the default terminal of Windows: a program started without a console gets one of ours.
//
// Windows starts the console host named by DelegationConsole, which then asks the terminal named by
// DelegationTerminal for a window. The console host is the one of Windows Terminal, part of Windows 11.

// The interface is not ours to change.
#![allow(clippy::too_many_arguments)]

use std::ffi::c_void;
use std::fs::File;
use std::mem::ManuallyDrop;
use std::os::windows::io::FromRawHandle;

use windows::Win32::Foundation::{
    CLASS_E_NOAGGREGATION, DUPLICATE_SAME_ACCESS, DuplicateHandle, E_FAIL, E_POINTER, HANDLE, S_OK,
};
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoInitializeEx, CoRegisterClassObject, IClassFactory,
    IClassFactory_Impl, REGCLS_MULTIPLEUSE,
};
use windows::Win32::System::Pipes::CreatePipe;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegCloseKey, RegDeleteTreeW, RegGetValueW,
    RegOpenKeyW, RegSetKeyValueW,
};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::core::{
    BOOL, BSTR, GUID, HRESULT, HSTRING, IUnknown, IUnknown_Vtbl, Interface, Ref, implement, interface,
};

use crate::pty::Pipes;

const TERMINAL: GUID = GUID::from_u128(0x8d5e2c1a_7f43_4b0e_9a6d_51c3f0b7e284);
/// OpenConsole.exe of Windows Terminal.
const CONSOLE: &str = "{2EACA947-7F5F-4CFA-BA87-8F7FBEEFBE69}";
const NOBODY: &str = "{00000000-0000-0000-0000-000000000000}";
const STARTUP: &str = r"Console\%%Startup";

pub struct Guest {
    pub pipes: Pipes,
    pub title: String,
}

#[repr(C)]
pub struct StartupInfo {
    title: ManuallyDrop<BSTR>,
    icon: ManuallyDrop<BSTR>,
    icon_index: i32,
    numbers: [u32; 8],
    show: u16,
}

// From ITerminalHandoff.idl of Windows Terminal.
#[interface("6F23DA90-15C5-4203-9DB0-64E73F1B1B00")]
unsafe trait ITerminalHandoff3: IUnknown {
    fn establish_pty_handoff(
        &self,
        input: *mut HANDLE,
        output: *mut HANDLE,
        signal: HANDLE,
        reference: HANDLE,
        server: HANDLE,
        client: HANDLE,
        info: *const StartupInfo,
    ) -> HRESULT;
}

type Callback = std::sync::Arc<dyn Fn(Guest) + Send + Sync>;

#[implement(ITerminalHandoff3)]
struct Terminal(Callback);

impl ITerminalHandoff3_Impl for Terminal_Impl {
    unsafe fn establish_pty_handoff(
        &self,
        input: *mut HANDLE,
        output: *mut HANDLE,
        signal: HANDLE,
        _reference: HANDLE,
        _server: HANDLE,
        _client: HANDLE,
        info: *const StartupInfo,
    ) -> HRESULT {
        if input.is_null() || output.is_null() {
            return E_POINTER;
        }
        // SAFETY: COM checked the pointers, and closes its own handles after this returns.
        unsafe {
            let title = info.as_ref().map(|info| info.title.to_string()).unwrap_or_default();
            let Some(signal) = duplicate(signal) else { return E_FAIL };
            let (Some((their_input, our_input)), Some((our_output, their_output))) = (pipe(), pipe()) else {
                return E_FAIL;
            };
            // COM hands these two over and closes them here.
            (*input, *output) = (their_input, their_output);
            let (input, output) = (File::from_raw_handle(our_input.0), File::from_raw_handle(our_output.0));
            (self.0)(Guest { pipes: Pipes { input, output, signal }, title });
        }
        S_OK
    }
}

unsafe fn duplicate(handle: HANDLE) -> Option<File> {
    let mut copy = HANDLE::default();
    unsafe {
        let us = GetCurrentProcess();
        DuplicateHandle(us, handle, us, &mut copy, 0, false, DUPLICATE_SAME_ACCESS).ok()?;
        Some(File::from_raw_handle(copy.0))
    }
}

/// The end to read from, and the end to write to.
fn pipe() -> Option<(HANDLE, HANDLE)> {
    let (mut read, mut write) = (HANDLE::default(), HANDLE::default());
    unsafe { CreatePipe(&mut read, &mut write, None, 128 * 1024) }.ok()?;
    Some((read, write))
}

#[implement(IClassFactory)]
struct Factory(Callback);

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        id: *const GUID,
        out: *mut *mut c_void,
    ) -> windows::core::Result<()> {
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let terminal: IUnknown = Terminal(self.0.clone()).into();
        // SAFETY: COM passes a valid id and a place for the result.
        unsafe { terminal.query(id, out).ok() }
    }

    fn LockServer(&self, _: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Offers our windows to Windows for as long as ffs runs.
pub fn listen(on_guest: impl Fn(Guest) + Send + Sync + 'static) {
    std::thread::spawn(move || {
        let factory: IClassFactory = Factory(std::sync::Arc::new(on_guest)).into();
        // SAFETY: the thread and with it the registration live until ffs ends.
        let registered = unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .and_then(|()| CoRegisterClassObject(&TERMINAL, &factory, CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE))
        };
        match registered {
            Ok(_) => crate::trace("listening for programs"),
            Err(e) => eprintln!("ffs: cannot be the default terminal: {e}"),
        }
        loop {
            std::thread::park();
        }
    });
}

fn read(root: HKEY, path: &str, name: &str) -> Option<String> {
    let mut text = [0u16; 512];
    let mut size = size_of_val(&text) as u32;
    let (path, name) = (HSTRING::from(path), HSTRING::from(name));
    let done = unsafe {
        RegGetValueW(root, &path, &name, RRF_RT_REG_SZ, None, Some(text.as_mut_ptr().cast()), Some(&mut size))
    };
    done.ok().ok()?;
    Some(String::from_utf16_lossy(&text[..(size as usize / 2).saturating_sub(1)]))
}

fn write(path: &str, name: &str, value: &str) -> Result<(), String> {
    let text: Vec<u16> = value.encode_utf16().chain([0]).collect();
    let (path, name) = (HSTRING::from(path), HSTRING::from(name));
    let size = size_of_val(&text[..]) as u32;
    let done = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &path, &name, REG_SZ.0, Some(text.as_ptr().cast()), size) };
    done.ok().map_err(|e| format!("Windows did not save that: {e}"))
}

fn class() -> String {
    format!(r"Software\Classes\CLSID\{{{TERMINAL:?}}}")
}

pub fn is_default() -> bool {
    read(HKEY_CURRENT_USER, STARTUP, "DelegationTerminal")
        .is_some_and(|id| id.eq_ignore_ascii_case(&format!("{{{TERMINAL:?}}}")))
}

fn has_console() -> bool {
    let mut key = HKEY::default();
    let path = HSTRING::from(format!(r"PackagedCom\ClassIndex\{CONSOLE}"));
    unsafe {
        let found = RegOpenKeyW(HKEY_CLASSES_ROOT, &path, &mut key).is_ok();
        if found {
            let _ = RegCloseKey(key);
        }
        found
    }
}

pub fn command(value: Option<&str>) -> Result<String, String> {
    match value {
        None => Ok(format!("ffs is {}the default terminal.", if is_default() { "" } else { "not " })),
        Some("on") => {
            if !has_console() {
                return Err("This needs Windows Terminal to be installed, which comes with Windows 11. \
                            ffs uses its console host."
                    .into());
            }
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            write(&format!(r"{}\LocalServer32", class()), "", &format!("\"{}\"", exe.display()))?;
            write(STARTUP, "DelegationConsole", CONSOLE)?;
            write(STARTUP, "DelegationTerminal", &format!("{{{TERMINAL:?}}}"))?;
            Ok("ffs is the default terminal now. Programs and scripts that need one open in ffs.".into())
        }
        Some("off") => {
            if is_default() {
                write(STARTUP, "DelegationConsole", NOBODY)?;
                write(STARTUP, "DelegationTerminal", NOBODY)?;
            }
            let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(class())) };
            Ok("Windows chooses the default terminal again.".into())
        }
        Some(other) => Err(format!("It is either on or off, not \"{other}\".")),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::sync::mpsc::channel;

    use super::*;

    #[test]
    fn a_console_gets_its_pipes() {
        let (tx, rx) = channel();
        let tx = std::sync::Mutex::new(tx);
        let callback: Callback = std::sync::Arc::new(move |guest| drop(tx.lock().unwrap().send(guest)));
        let factory: IClassFactory = Factory(callback).into();
        let (signal_out, signal_in) = pipe().unwrap();
        let (mut input, mut output) = (HANDLE::default(), HANDLE::default());
        let info = StartupInfo {
            title: ManuallyDrop::new(BSTR::from("build")),
            icon: ManuallyDrop::new(BSTR::new()),
            icon_index: 0,
            numbers: [0; 8],
            show: 1,
        };
        unsafe {
            let terminal: ITerminalHandoff3 = factory.CreateInstance(None).unwrap();
            let none = HANDLE::default();
            terminal.establish_pty_handoff(&mut input, &mut output, signal_in, none, none, none, &info).unwrap();
        }
        let mut guest = rx.recv().unwrap();
        assert_eq!(guest.title, "build");

        let mut buffer = [0; 2];
        guest.pipes.input.write_all(b"hi").unwrap();
        unsafe { File::from_raw_handle(input.0) }.read_exact(&mut buffer).unwrap();
        assert_eq!(&buffer, b"hi");
        unsafe { File::from_raw_handle(output.0) }.write_all(b"ok").unwrap();
        guest.pipes.output.read_exact(&mut buffer).unwrap();
        assert_eq!(&buffer, b"ok");
        guest.pipes.signal.write_all(b"8!").unwrap();
        unsafe { File::from_raw_handle(signal_out.0) }.read_exact(&mut buffer).unwrap();
        assert_eq!(&buffer, b"8!");
    }
}
