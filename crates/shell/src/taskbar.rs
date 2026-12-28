//! The buttons that windows have on the taskbar, those of other programs too.

use std::sync::LazyLock;
use std::sync::mpsc::{Sender, channel};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};

use crate::app_window::exists;

static ASKED: LazyLock<Sender<(isize, bool)>> = LazyLock::new(|| {
    let (ask, asked) = channel();
    std::thread::spawn(move || {
        // SAFETY: this thread's own, for as long as it runs.
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        for (window, has_button) in asked {
            if exists(window) {
                let _ = set(window, has_button);
            }
        }
    });
    ask
});

/// Gives a window a button or takes it away, in the order asked for. Waits for neither the window's program nor the
/// taskbar.
pub(crate) fn ask(window: isize, has_button: bool) {
    let _ = ASKED.send((window, has_button));
}

fn set(window: isize, has_button: bool) -> windows::core::Result<()> {
    let window = HWND(window as *mut _);
    // SAFETY: plain calls in a thread that is ready for them; the taskbar checks the handle.
    unsafe {
        // Made anew each time, as one from before the taskbar began again reaches nothing.
        let bar: ITaskbarList = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
        bar.HrInit()?;
        match has_button {
            true => bar.AddTab(window),
            false => bar.DeleteTab(window),
        }
    }
}
