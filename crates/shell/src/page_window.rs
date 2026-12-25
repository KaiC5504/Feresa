//! The window of an older program whose pages go on after an update: it lies over the new window, owned by it and cut
//! down to where a page shows. All of this is called by that older program.

use std::io;

use serde::Deserialize;
use windows_sys::Win32::Foundation::{
    ERROR_SUCCESS, GetLastError, HWND, POINT, RECT, SetLastError,
};
use windows_sys::Win32::Graphics::Dwm::{
    DWMNCRP_DISABLED, DWMSBT_NONE, DWMWA_BORDER_COLOR, DWMWA_CLOAK, DWMWA_COLOR_NONE,
    DWMWA_NCRENDERING_POLICY, DWMWA_SYSTEMBACKDROP_TYPE, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, RGN_DIFF,
    SetWindowRgn,
};
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, GW_OWNER, GWLP_HWNDPARENT, GetClientRect, GetWindow, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOOWNERZORDER, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, ShowWindow,
};

/// In the screen's pixels, counted from the corner of what the window's program draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Hole {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// Of its corners.
    #[serde(default)]
    pub radius: i32,
}

fn hwnd(raw: isize) -> HWND {
    raw as HWND
}

/// Where a window's program draws, on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Drawn {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

fn drawn(window: HWND) -> Drawn {
    // SAFETY: plain calls with structs of plain data; Windows checks the handle.
    unsafe {
        let mut inner: RECT = std::mem::zeroed();
        let mut corner = POINT { x: 0, y: 0 };
        GetClientRect(window, &mut inner);
        ClientToScreen(window, &mut corner);
        Drawn {
            x: corner.x,
            y: corner.y,
            width: inner.right,
            height: inner.bottom,
        }
    }
}

fn whole(window: HWND) -> RECT {
    // SAFETY: as above.
    unsafe {
        let mut at: RECT = std::mem::zeroed();
        GetWindowRect(window, &mut at);
        at
    }
}

/// Leaves only `area` of a window, without the `holes`. What it shows more of than before is not wiped first, which
/// would be a white flash.
pub fn cut(window: isize, area: Hole, holes: &[Hole]) -> bool {
    let window = hwnd(window);
    let (at, inner) = (whole(window), drawn(window));
    let (left, top) = (inner.x - at.left, inner.y - at.top);
    // SAFETY: the regions are made here; Windows owns the one it takes, and the others are deleted.
    unsafe {
        let (x, y) = (left + area.x, top + area.y);
        let shows = CreateRectRgn(x, y, x + area.width, y + area.height);
        for hole in holes {
            let (x, y) = (left + hole.x, top + hole.y);
            // Its right and bottom edges are left out of a round one.
            let one = CreateRoundRectRgn(
                x,
                y,
                x + hole.width + 1,
                y + hole.height + 1,
                2 * hole.radius,
                2 * hole.radius,
            );
            CombineRgn(shows, shows, one, RGN_DIFF);
            DeleteObject(one);
        }
        let is_cut = SetWindowRgn(window, shows, 0) != 0;
        if !is_cut {
            DeleteObject(shows);
        }
        is_cut
    }
}

fn dress(window: HWND, attribute: i32, value: i32) -> bool {
    // SAFETY: the value is of the size these attributes have and outlives the call.
    unsafe {
        DwmSetWindowAttribute(
            window,
            attribute as u32,
            (&raw const value).cast(),
            size_of::<i32>() as u32,
        ) == 0
    }
}

/// Takes a window of this program from the screen as it is drawn, and brings it back so. A hidden one turns white for a
/// moment.
pub fn cloak(window: isize, is_cloaked: bool) -> bool {
    dress(hwnd(window), DWMWA_CLOAK, i32::from(is_cloaked))
}

/// `window` stays above `owner`, a window of this thread, goes to the tray with it and never holds up its keyboard.
pub fn own(window: isize, owner: isize) -> io::Result<()> {
    let (window, owner) = (hwnd(window), hwnd(owner));
    // Windows paints one of its own under every window, which would show as white where `cut` leaves nothing.
    dress(window, DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_NONE);
    // Its outline and shadow would stay around the whole window, as a second pair beside the owner's.
    dress(window, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE as i32);
    dress(window, DWMWA_NCRENDERING_POLICY, DWMNCRP_DISABLED);
    // SAFETY: plain calls; Windows checks both handles, which may be another program's.
    unsafe {
        SetLastError(ERROR_SUCCESS);
        SetWindowLongPtrW(window, GWLP_HWNDPARENT, owner as isize);
        if GetWindow(window, GW_OWNER) != owner {
            return Err(io::Error::from_raw_os_error(GetLastError() as i32));
        }
        // Windows joins the input of two threads whose windows own one another, and one that hangs would hold up both.
        let other = GetWindowThreadProcessId(window, std::ptr::null_mut());
        AttachThreadInput(GetCurrentThreadId(), other, 0);
    }
    Ok(())
}

/// Lays `window` over `under`, so that both draw at the same place, and shows it where it was hidden or minimised.
pub fn follow(window: isize, under: isize) {
    const TRIES: usize = 3;
    let (window, under) = (hwnd(window), hwnd(under));
    // SAFETY: plain calls; Windows checks the handles.
    unsafe {
        if IsWindowVisible(window) == 0 || IsIconic(window) != 0 {
            ShowWindow(window, SW_SHOWNOACTIVATE);
        }
        // A window's edge gets its size on the screen it comes to.
        for _ in 0..TRIES {
            let (to, is, at) = (drawn(under), drawn(window), whole(window));
            if to == is {
                return;
            }
            SetWindowPos(
                window,
                std::ptr::null_mut(),
                at.left + to.x - is.x,
                at.top + to.y - is.y,
                at.right - at.left + to.width - is.width,
                at.bottom - at.top + to.height - is.height,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
            );
        }
    }
}

/// While this program is in front, `pid` may bring its window there.
pub fn let_front(pid: u32) {
    // SAFETY: a plain call with a pid.
    unsafe { AllowSetForegroundWindow(pid) };
}
