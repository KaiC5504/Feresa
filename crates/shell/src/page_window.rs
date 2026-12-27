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
    AllowSetForegroundWindow, GW_HWNDPREV, GW_OWNER, GWLP_HWNDPARENT, GetClientRect, GetWindow,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW,
    SetWindowPos, ShowWindow,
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

fn is_above(window: HWND, under: HWND) -> bool {
    // The windows can change places meanwhile, and this would then go round and round.
    const AT_MOST: usize = 10_000;
    // SAFETY: a plain call; one that is gone has none above it.
    let above = |it: &HWND| Some(unsafe { GetWindow(*it, GW_HWNDPREV) }).filter(|it| !it.is_null());
    std::iter::successors(above(&under), above)
        .take(AT_MOST)
        .any(|it| it == window)
}

/// Puts `window` straight above `under` if it is below, and changes no other window's place. Windows keeps a window
/// above its owner only when one of the two moves, not when it is given that owner.
fn raise_over(window: HWND, under: HWND) {
    const TRIES: usize = 3;
    for _ in 0..TRIES {
        if is_above(window, under) {
            return;
        }
        // SAFETY: plain calls; Windows checks the handles.
        unsafe {
            let next = GetWindow(under, GW_HWNDPREV);
            let how = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
            SetWindowPos(window, next, 0, 0, 0, 0, how);
        }
    }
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
    raise_over(window, owner);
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
        raise_over(window, under);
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

#[cfg(test)]
mod tests {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_BOTTOM, WS_EX_NOACTIVATE, WS_POPUP,
    };
    use windows_sys::w;

    use super::*;

    const ONLY_ORDER: u32 = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;

    /// Beyond every screen, and hidden.
    struct Window(HWND);

    impl Window {
        fn new() -> Self {
            let none = std::ptr::null_mut();
            // SAFETY: a plain window of a class Windows has; the names are NUL-terminated.
            let made = unsafe {
                CreateWindowExW(
                    WS_EX_NOACTIVATE,
                    w!("Static"),
                    w!(""),
                    WS_POPUP,
                    -20_000,
                    100,
                    400,
                    300,
                    none,
                    none,
                    none,
                    std::ptr::null(),
                )
            };
            assert!(!made.is_null());
            Self(made)
        }

        fn goes(&self, after: HWND) {
            // SAFETY: a plain call on a window of this thread.
            assert!(unsafe { SetWindowPos(self.0, after, 0, 0, 0, 0, ONLY_ORDER) } != 0);
        }
    }

    impl Drop for Window {
        fn drop(&mut self) {
            // SAFETY: a window of this thread.
            unsafe { DestroyWindow(self.0) };
        }
    }

    #[test]
    fn a_page_that_fell_behind_the_new_window_lies_over_it_once_it_is_owned() {
        let (page, new) = (Window::new(), Window::new());
        page.goes(HWND_BOTTOM);
        assert!(!is_above(page.0, new.0));
        own(page.0 as isize, new.0 as isize).unwrap();
        assert!(is_above(page.0, new.0));
    }

    #[test]
    fn a_page_that_falls_behind_later_comes_back_as_it_follows() {
        let (page, new) = (Window::new(), Window::new());
        own(page.0 as isize, new.0 as isize).unwrap();
        page.goes(HWND_BOTTOM);
        assert!(!is_above(page.0, new.0));
        follow(page.0 as isize, new.0 as isize);
        assert!(is_above(page.0, new.0));
    }

    #[test]
    fn a_page_comes_no_higher_than_the_new_window_has_to_be() {
        let (page, new, other) = (Window::new(), Window::new(), Window::new());
        new.goes(other.0);
        page.goes(HWND_BOTTOM);
        own(page.0 as isize, new.0 as isize).unwrap();
        assert!(is_above(page.0, new.0));
        assert!(is_above(other.0, page.0));
    }
}
