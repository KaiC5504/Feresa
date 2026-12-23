//! The fin is black on a light taskbar and white on a dark one. Windows keeps the taskbar's light
//! or dark mode apart from the apps' mode, and the taskbar's is the one the icons sit on.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::thread;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Black,
    White,
}

/// Each drawing as (size, black fin, white fin).
type Drawings = [(u32, &'static [u8], &'static [u8])];

macro_rules! drawn {
    ($($size:literal),*) => {
        &[$((
            $size,
            include_bytes!(concat!("../icons/fin-", stringify!($size), "-black.png")),
            include_bytes!(concat!("../icons/fin-", stringify!($size), "-white.png")),
        )),*]
    };
}

/// Windows blurs an icon it has to resize, so each is drawn at the exact size shown at display
/// scales 100, 125, 150, 175, 200, 225, 250, 300, 350 and 400 %. The tray and a window's small
/// icon are 16 px at 100 %.
const SMALL: &Drawings = drawn!(16, 20, 24, 28, 32, 36, 40, 48, 56, 64);
/// A taskbar button's icon is 24 px at 100 %.
const TASKBAR: &Drawings = drawn!(24, 30, 36, 42, 48, 54, 60, 72, 84, 96);

/// The drawing for a size `base` px at 100 %: the exact one, or the next larger at a scale between.
fn size_for(drawings: &Drawings, base: f64, scale: f64) -> u32 {
    let wanted = (base * scale).round();
    drawings
        .iter()
        .map(|(size, _, _)| *size)
        .find(|size| f64::from(*size) >= wanted)
        .unwrap_or_else(|| drawings[drawings.len() - 1].0)
}

fn drawing(drawings: &Drawings, size: u32, ink: Ink) -> &'static [u8] {
    let (_, black, white) = drawings
        .iter()
        .find(|(drawn, _, _)| *drawn == size)
        .expect("every size has a drawing");
    match ink {
        Ink::Black => black,
        Ink::White => white,
    }
}

const PERSONALIZE: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const TASKBAR_LIGHT: &str = "SystemUsesLightTheme";

pub fn taskbar_ink() -> Ink {
    ink_for(read_dword(PERSONALIZE, TASKBAR_LIGHT))
}

/// Windows from before the light taskbar has no value, and its taskbar is always dark.
fn ink_for(taskbar_light: Option<u32>) -> Ink {
    match taskbar_light {
        Some(light) if light != 0 => Ink::Black,
        _ => Ink::White,
    }
}

/// The tray icon as a PNG at a display scale: 16 px at 100 %, drawn for each scale.
pub fn tray(scale: f64, ink: Ink) -> &'static [u8] {
    drawing(SMALL, size_for(SMALL, 16.0, scale), ink)
}

/// How large Windows draws this window, 1 at 100 %.
pub fn scale_of(window: isize) -> f64 {
    // SAFETY: a handle of a window that is gone gives 0.
    let dpi = unsafe { GetDpiForWindow(window as HWND) };
    if dpi == 0 { 1.0 } else { f64::from(dpi) / 96.0 }
}

/// The sizes of a window's big and small icon. The big one is drawn at the taskbar's own size, so
/// the taskbar, which is on the main screen, never resizes it; the small one at the window's scale.
pub fn window_sizes(main_scale: f64, own_scale: f64) -> (u32, u32) {
    (
        size_for(TASKBAR, 24.0, main_scale),
        size_for(SMALL, 16.0, own_scale),
    )
}

/// Set by hand because window libraries put one picture on both icons, and Windows blurs it.
/// False when the icons could not be put on the window.
pub fn put_on_window(window: isize, (big, small): (u32, u32), ink: Ink) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        ICON_BIG, ICON_SMALL, SendMessageW, WM_SETICON,
    };

    let (Some(big_icon), Some(small_icon)) = (
        icon_handle(big, drawing(TASKBAR, big, ink)),
        icon_handle(small, drawing(SMALL, small, ink)),
    ) else {
        eprintln!("cannot make the window icon");
        return false;
    };
    // SAFETY: the window handle is the live main window's, and the icons are kept for the life of
    // the program, so the window never holds a destroyed icon.
    unsafe {
        SendMessageW(window as HWND, WM_SETICON, ICON_BIG as usize, big_icon);
        SendMessageW(window as HWND, WM_SETICON, ICON_SMALL as usize, small_icon);
    }
    true
}

/// Icons made once per drawing and never destroyed: a handful, and a window may still show any
/// of them.
fn icon_handle(size: u32, png: &'static [u8]) -> Option<isize> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateIconFromResourceEx, LR_DEFAULTCOLOR};

    static MADE: OnceLock<Mutex<HashMap<usize, isize>>> = OnceLock::new();
    let mut made = MADE.get_or_init(Mutex::default).lock().unwrap();
    if let Some(icon) = made.get(&(png.as_ptr() as usize)) {
        return Some(*icon);
    }
    let side = i32::try_from(size).ok()?;
    let length = u32::try_from(png.len()).ok()?;
    // SAFETY: the bytes are a whole PNG that lives for the program; 0x0003_0000 is the icon
    // format version Windows expects.
    let icon = unsafe {
        CreateIconFromResourceEx(
            png.as_ptr(),
            length,
            1,
            0x0003_0000,
            side,
            side,
            LR_DEFAULTCOLOR,
        )
    };
    if icon.is_null() {
        return None;
    }
    made.insert(png.as_ptr() as usize, icon as isize);
    Some(icon as isize)
}

/// The event that wakes the icon thread to redraw, once that thread runs.
static ASKED: OnceLock<isize> = OnceLock::new();

/// Asks the icon thread for a redraw; safe to call from inside any window message.
pub fn ask_redraw() {
    use windows_sys::Win32::System::Threading::SetEvent;

    if let Some(asked) = ASKED.get() {
        // SAFETY: the event is open for the life of the program.
        unsafe { SetEvent(*asked as _) };
    }
}

/// Asks for a redraw when the displays or system settings change, such as the main screen's scale
/// while the window is on another screen, which sends the window no scale change of its own.
pub fn follow_display_changes(window: isize) {
    use windows_sys::Win32::UI::Shell::SetWindowSubclass;

    // SAFETY: the window is live and the callback matches SUBCLASSPROC; it keeps no data.
    if unsafe { SetWindowSubclass(window as HWND, Some(on_window_message), SUBCLASS_ID, 0) } == 0 {
        eprintln!("cannot follow display changes");
    }
}

const SUBCLASS_ID: usize = 1;

unsafe extern "system" fn on_window_message(
    hwnd: HWND,
    message: u32,
    wparam: usize,
    lparam: isize,
    _id: usize,
    _data: usize,
) -> isize {
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        WM_DISPLAYCHANGE, WM_NCDESTROY, WM_SETTINGCHANGE,
    };

    match message {
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE => ask_redraw(),
        WM_NCDESTROY => {
            // SAFETY: removes this same subclass from the window being destroyed.
            unsafe { RemoveWindowSubclass(hwnd, Some(on_window_message), SUBCLASS_ID) };
        }
        _ => {}
    }
    // SAFETY: passes the message on unchanged to the next handler in the chain.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

/// The icon thread: calls `redraw` once at the start, in case the mode changed while the window was being
/// made, then whenever a value under the taskbar's theme key is written or a redraw is asked for.
pub fn watch(redraw: impl Fn() + Send + 'static) {
    use windows_sys::Win32::System::Threading::CreateEventW;

    // SAFETY: unnamed auto-reset events with default security; no pointers are kept.
    let asked = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
    let written = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
    if asked.is_null() || written.is_null() || ASKED.set(asked as isize).is_err() {
        eprintln!("cannot start the icon thread");
        return;
    }
    let (asked, written) = (asked as isize, written as isize);
    thread::spawn(move || {
        use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
        use windows_sys::Win32::System::Registry::{
            REG_NOTIFY_CHANGE_LAST_SET, RegNotifyChangeKeyValue,
        };
        use windows_sys::Win32::System::Threading::{INFINITE, WaitForMultipleObjects};

        let key = open_theme_key();
        let events = [asked as _, written as _];
        let mut armed = false;
        loop {
            if !armed && let Some(key) = key {
                // Armed before the redraw reads the mode, so a write at any moment after this
                // wakes the wait below.
                // SAFETY: the key and the event stay open for the life of the program.
                let status = unsafe {
                    RegNotifyChangeKeyValue(
                        key as _,
                        0,
                        REG_NOTIFY_CHANGE_LAST_SET,
                        written as _,
                        1,
                    )
                };
                armed = status == 0;
                if !armed {
                    eprintln!("cannot watch the taskbar's mode: error {status}");
                }
            }
            redraw();
            // SAFETY: both events stay open for the life of the program.
            let woke = unsafe { WaitForMultipleObjects(2, events.as_ptr(), 0, INFINITE) };
            match woke {
                w if w == WAIT_OBJECT_0 => {}
                w if w == WAIT_OBJECT_0 + 1 => armed = false,
                _ => {
                    eprintln!("the icon thread stopped");
                    return;
                }
            }
        }
    });
}

/// The taskbar's theme key, opened to be watched; without it, only asked-for redraws happen.
fn open_theme_key() -> Option<isize> {
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, KEY_NOTIFY, KEY_QUERY_VALUE, RegOpenKeyExW,
    };

    let path = wide(PERSONALIZE);
    let mut key = std::ptr::null_mut();
    // SAFETY: the path is a NUL-terminated UTF-16 buffer that outlives the call.
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            path.as_ptr(),
            0,
            KEY_NOTIFY | KEY_QUERY_VALUE,
            &raw mut key,
        )
    };
    if status != 0 {
        eprintln!("cannot watch the taskbar's mode: error {status}");
        return None;
    }
    Some(key as isize)
}

fn read_dword(key: &str, value: &str) -> Option<u32> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};

    let (key, value) = (wide(key), wide(value));
    let mut data = 0u32;
    let mut size = 4u32;
    // SAFETY: both names are NUL-terminated UTF-16 buffers, and the data buffer is the 4 bytes
    // the size says.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut data).cast(),
            &raw mut size,
        )
    };
    (status == 0).then_some(data)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the PNG's own header has it.
    fn size_of(png: &[u8]) -> (u32, u32) {
        let side = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
        (side(16), side(20))
    }

    #[test]
    fn a_light_taskbar_gets_the_black_fin() {
        assert_eq!(ink_for(Some(1)), Ink::Black);
        assert_eq!(ink_for(Some(0)), Ink::White);
        assert_eq!(ink_for(None), Ink::White);
    }

    #[test]
    fn the_taskbar_icon_is_drawn_for_each_display_scale() {
        for (scale, size) in [
            (1.0, 24),
            (1.25, 30),
            (1.5, 36),
            (1.75, 42),
            (2.0, 48),
            (2.25, 54),
            (2.5, 60),
            (3.0, 72),
            (3.5, 84),
            (4.0, 96),
            (1.1, 30),
            (5.0, 96),
        ] {
            assert_eq!(size_for(TASKBAR, 24.0, scale), size, "{scale}");
            for ink in [Ink::Black, Ink::White] {
                assert_eq!(size_of(drawing(TASKBAR, size, ink)), (size, size));
            }
        }
    }

    #[test]
    fn the_tray_icon_is_drawn_for_each_display_scale() {
        for (scale, size) in [
            (1.0, 16),
            (1.25, 20),
            (1.5, 24),
            (1.75, 28),
            (2.0, 32),
            (2.25, 36),
            (2.5, 40),
            (3.0, 48),
            (3.5, 56),
            (4.0, 64),
            (1.1, 20),
            (5.0, 64),
        ] {
            for ink in [Ink::Black, Ink::White] {
                assert_eq!(size_of(tray(scale, ink)), (size, size), "{scale} {ink:?}");
            }
        }
    }

    #[test]
    fn a_missing_value_reads_as_none() {
        assert!(read_dword(PERSONALIZE, "NoSuchValueFeresa").is_none());
    }
}
