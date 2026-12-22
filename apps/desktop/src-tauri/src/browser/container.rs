//! The window wry puts a page in. It leaves it behind, hidden, when the page could not be made.

use std::cell::RefCell;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, FindWindowExW};
use windows::core::w;
use wry::{WebView, WebViewExtWindows};

thread_local! {
    /// For each page being made: the windows of those that were made meanwhile. Making one runs the
    /// window's messages, and a pop-up can be among them.
    static MEANWHILE: RefCell<Vec<Vec<HWND>>> = const { RefCell::new(Vec::new()) };
}

/// Runs `make` and destroys the container of a page that did not come. WebView2 then gives up on it
/// too, if it still tries.
pub fn cleared<E>(parent: HWND, make: impl FnOnce() -> Result<WebView, E>) -> Result<WebView, E> {
    let before = all(parent);
    MEANWHILE.with_borrow_mut(|making| making.push(Vec::new()));
    let made = make();
    MEANWHILE.with_borrow_mut(|making| {
        let mut meanwhile = making.pop().unwrap_or_default();
        match &made {
            Ok(view) => meanwhile.push(view.hwnd()),
            Err(_) => {
                for window in all(parent) {
                    if !before.contains(&window) && !meanwhile.contains(&window) {
                        // SAFETY: a window of this thread that belongs to no page.
                        let _ = unsafe { DestroyWindow(window) };
                    }
                }
            }
        }
        if let Some(outer) = making.last_mut() {
            outer.extend(meanwhile);
        }
    });
    made
}

pub fn all(parent: HWND) -> Vec<HWND> {
    let mut all = Vec::new();
    // SAFETY: only looks for the next window after the last one found.
    while let Ok(next) =
        unsafe { FindWindowExW(Some(parent), all.last().copied(), w!("WRY_WEBVIEW"), None) }
    {
        all.push(next);
    }
    all
}
