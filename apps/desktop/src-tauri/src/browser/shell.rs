//! Hands files and addresses to Windows, which picks the program and asks about files from the web.

use std::path::Path;

#[cfg(not(test))]
pub use real::{ask_about_held, open, show};
#[cfg(test)]
pub use recorded::{ask_about_held, open, show, take};

#[cfg_attr(test, expect(dead_code))]
mod real {
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null_mut;

    use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2, ICoreWebView2_9};
    use windows::core::Interface;
    use windows_sys::Win32::Foundation::{ERROR_CANCELLED, ERROR_NO_ASSOCIATION};
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    use super::Path;

    /// Can wait for the owner to answer Windows, so never on the main thread.
    pub fn open(what: &Path) -> Result<(), String> {
        let file: Vec<u16> = what.as_os_str().encode_wide().chain([0]).collect();
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            // This thread ends right after, and some handlers need it until they have started.
            fMask: SEE_MASK_NOASYNC,
            lpFile: file.as_ptr(),
            nShow: SW_SHOWNORMAL,
            hwnd: null_mut(),
            ..Default::default()
        };
        // SAFETY: the text ends with a zero and outlives the call, and COM is closed only when it
        // was opened here.
        let failed = unsafe {
            let flags = COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE;
            let is_ready = CoInitializeEx(null_mut(), flags as u32) >= 0;
            let opened = ShellExecuteExW(&mut info) != 0;
            let failed = (!opened).then(io::Error::last_os_error);
            if is_ready {
                CoUninitialize();
            }
            failed
        };
        let Some(err) = failed else { return Ok(()) };
        match err.raw_os_error().unwrap_or_default() as u32 {
            // The owner said no to Windows' own warning.
            ERROR_CANCELLED => Ok(()),
            ERROR_NO_ASSOCIATION => Err("No program on this computer opens it.".into()),
            _ => Err(format!("It could not be opened: {err}")),
        }
    }

    /// WebView2's own window, the only place to keep or delete a program Windows does not know.
    pub fn ask_about_held(page: &ICoreWebView2) {
        if let Ok(page) = page.cast::<ICoreWebView2_9>() {
            // SAFETY: a live page, called on the main thread.
            let _ = unsafe { page.OpenDefaultDownloadDialog() };
        }
    }

    pub fn show(file: &Path) -> Result<(), String> {
        tauri_plugin_opener::reveal_item_in_dir(file)
            .map_err(|err| format!("It could not be shown: {err}"))
    }
}

/// A test never starts a program or opens a window over the owner's work.
#[cfg(test)]
mod recorded {
    use std::sync::Mutex;

    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2;

    use super::Path;

    static CALLS: Mutex<Vec<(&'static str, String)>> = Mutex::new(Vec::new());

    pub fn open(what: &Path) -> Result<(), String> {
        record("open", what)
    }

    pub fn show(file: &Path) -> Result<(), String> {
        record("show", file)
    }

    pub fn ask_about_held(_: &ICoreWebView2) {
        CALLS.lock().unwrap().push(("ask", String::new()));
    }

    fn record(call: &'static str, what: &Path) -> Result<(), String> {
        let what = what.to_string_lossy().into();
        CALLS.lock().unwrap().push((call, what));
        Ok(())
    }

    pub fn take() -> Vec<(&'static str, String)> {
        std::mem::take(&mut CALLS.lock().unwrap())
    }
}
