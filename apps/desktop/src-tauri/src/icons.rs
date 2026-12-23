//! Puts the drawings for the taskbar's mode on the tray and the window.

use std::sync::Mutex;

use feresa_shell::icons::{self, Ink};
use tauri::{AppHandle, Manager, WebviewWindow};

use crate::tray;

/// The taskbar is on the main screen, so its scale decides the tray's and the taskbar's icons.
pub fn main_screen_scale(app: &AppHandle) -> f64 {
    app.primary_monitor()
        .ok()
        .flatten()
        .map_or(1.0, |monitor| monitor.scale_factor())
}

fn sizes_for(window: &WebviewWindow, main: f64) -> (u32, u32) {
    icons::window_sizes(main, window.scale_factor().unwrap_or(main))
}

pub fn set_window_icon(window: &WebviewWindow, ink: Ink) {
    let sizes = sizes_for(window, main_screen_scale(window.app_handle()));
    put_window_icon(window, sizes, ink);
}

fn put_window_icon(window: &WebviewWindow, sizes: (u32, u32), ink: Ink) -> bool {
    window
        .hwnd()
        .is_ok_and(|hwnd| icons::put_on_window(hwnd.0 as isize, sizes, ink))
}

pub fn follow_display_changes(window: &WebviewWindow) {
    if let Ok(hwnd) = window.hwnd() {
        icons::follow_display_changes(hwnd.0 as isize);
    }
}

pub fn watch(app: AppHandle) {
    icons::watch(move || {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || redraw(&handle));
    });
}

/// The display scale of the main screen, the window's icon sizes, and the ink.
type Drawn = (f64, Option<(u32, u32)>, Ink);

/// What the icons were last drawn for.
static DRAWN: Mutex<Option<Drawn>> = Mutex::new(None);

/// Redraws the tray and window icons if the scales or the taskbar's mode changed since the last
/// time they were drawn. Only the icon thread queues it, so it never runs inside the main window's
/// own messages (a scale change, a settings broadcast) and never starts while another redraw is
/// still under way.
fn redraw(app: &AppHandle) {
    let ink = icons::taskbar_ink();
    let main = main_screen_scale(app);
    let window = app.get_webview_window("main");
    let sizes = window.as_ref().map(|window| sizes_for(window, main));
    let now = (main, sizes, ink);
    if *DRAWN.lock().unwrap() == Some(now) {
        return;
    }
    let tray_done = tray::show_icon(app, main, ink);
    let window_done = window
        .zip(sizes)
        .is_none_or(|(window, sizes)| put_window_icon(&window, sizes, ink));
    // Recorded only once drawn, so a failed draw is tried again at the next ask.
    if tray_done && window_done {
        *DRAWN.lock().unwrap() = Some(now);
    }
}
