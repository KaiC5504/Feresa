//! The browser's own process, and waits for it that end.

use std::cell::Cell;
use std::fmt::Display;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::time::{Duration, Instant};
use std::{fs, io};

use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    KillTimer, MSG, PM_REMOVE, PeekMessageW, PostQuitMessage, SetTimer, WM_QUIT,
};
use windows_sys::Win32::Foundation::{HANDLE, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

const COMES_WITHIN: Duration = Duration::from_secs(10);
const LOOK_EVERY_MS: u32 = 50;
const PROBE: &str = "feresa-writes.";

pub const NO_ANSWER: &str = "The browser did not answer.";

/// Where it cannot write, WebView2 shows a box of its own and answers only once that is closed.
pub fn can_live_in(folder: &Path) -> io::Result<()> {
    let own = folder.join("EBWebView");
    fs::create_dir_all(&own)?;
    // A name of its own, for another window or a virus scanner can hold an earlier one.
    fs::write(
        own.join(format!("{PROBE}{}.tmp", uuid::Uuid::now_v7())),
        "x",
    )?;
    for file in fs::read_dir(&own)?.flatten() {
        if file.file_name().to_string_lossy().starts_with(PROBE) {
            let _ = fs::remove_file(file.path());
        }
    }
    Ok(())
}

pub struct Process(OwnedHandle);

impl Process {
    pub fn of(view: &ICoreWebView2) -> Option<Self> {
        let mut id = 0;
        // SAFETY: a live page, called on the main thread; the handle is checked before it is owned.
        unsafe {
            view.BrowserProcessId(&mut id).ok()?;
            let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, id);
            (!process.is_null()).then(|| Self(OwnedHandle::from_raw_handle(process)))
        }
    }

    pub fn is_running(&self) -> bool {
        is_running(self.0.as_raw_handle())
    }

    /// Never on the main thread.
    pub fn wait_for_end(&self, within: Duration) {
        // SAFETY: the handle is open as long as `self`.
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), within.as_millis() as u32) };
    }
}

fn is_running(process: HANDLE) -> bool {
    // SAFETY: the handle is open as long as its `Process`.
    unsafe { WaitForSingleObject(process, 0) == WAIT_TIMEOUT }
}

thread_local! {
    static LIMIT: Cell<Option<(Instant, HANDLE)>> = const { Cell::new(None) };
}

/// Runs `make`, in which wry waits for WebView2 without any limit. That wait ends at a quit message
/// alone, so one is sent when the time is up or the browser is gone.
pub fn within_limit<T, E: Display>(
    browser: Option<&Process>,
    make: impl FnOnce() -> Result<T, E>,
) -> Result<T, String> {
    let process = browser.map_or(std::ptr::null_mut(), |it| it.0.as_raw_handle());
    let before = LIMIT.replace(Some((Instant::now() + COMES_WITHIN, process)));
    // SAFETY: a timer of this thread, and its own message queue.
    unsafe {
        let timer = SetTimer(None, 0, LOOK_EVERY_MS, Some(look));
        let made = make();
        let _ = KillTimer(None, timer);
        let was_ended = LIMIT.replace(before).is_none();
        // One that came too late would end Feresa.
        let _ = PeekMessageW(&mut MSG::default(), None, WM_QUIT, WM_QUIT, PM_REMOVE);
        made.map_err(|err| {
            if was_ended {
                NO_ANSWER.into()
            } else {
                err.to_string()
            }
        })
    }
}

unsafe extern "system" fn look(_window: HWND, _message: u32, _timer: usize, _now: u32) {
    if let Some((until, process)) = LIMIT.get()
        && (Instant::now() > until || (!process.is_null() && !is_running(process)))
    {
        LIMIT.set(None);
        // SAFETY: ends the wait of this thread that is running now.
        unsafe { PostQuitMessage(1) };
    }
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::os::windows::fs::OpenOptionsExt;

    use super::*;

    #[test]
    fn a_folder_is_not_refused_because_another_program_holds_an_earlier_probe() {
        let folder = tempfile::tempdir().unwrap();
        can_live_in(folder.path()).unwrap();
        let own = folder.path().join("EBWebView");
        let left = own.join("feresa-writes.tmp");
        fs::write(&left, "x").unwrap();
        let held = File::options()
            .read(true)
            .share_mode(1)
            .open(&left)
            .unwrap();
        can_live_in(folder.path()).unwrap();
        drop(held);
        can_live_in(folder.path()).unwrap();
        assert_eq!(fs::read_dir(&own).unwrap().count(), 0);
    }
}
