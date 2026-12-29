//! The window of an older program whose pages go on after an update: it lies over the new window, owned by it and cut
//! down to where a page shows. That older program calls most of this; other windows Feresa takes in are cut and
//! hidden the same way.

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
    CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, HRGN, RGN_DIFF, SetWindowRgn,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, GW_HWNDPREV, GW_OWNER, GWLP_HWNDPARENT, GetClientRect, GetWindow,
    IsIconic, IsWindowVisible, SW_SHOWNOACTIVATE, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, ShowWindow,
};

use crate::app_window::{corner_of, hwnd, part_input, rect_of};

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

/// Where a window's program draws, on the screen.
unsafe fn drawn(window: HWND) -> Hole {
    // SAFETY: plain calls with structs of plain data; Windows checks the handle.
    unsafe {
        let mut inner: RECT = std::mem::zeroed();
        let corner = corner_of(window);
        GetClientRect(window, &mut inner);
        Hole {
            x: corner.x,
            y: corner.y,
            width: inner.right,
            height: inner.bottom,
            radius: 0,
        }
    }
}

/// The region of a hole that is counted from `from`.
pub(crate) unsafe fn rounded(from: POINT, hole: &Hole) -> HRGN {
    let (x, y, across) = (from.x + hole.x, from.y + hole.y, 2 * hole.radius);
    // Its right and bottom edges are left out of a round one.
    let (right, bottom) = (x + hole.width + 1, y + hole.height + 1);
    // SAFETY: a plain call.
    unsafe { CreateRoundRectRgn(x, y, right, bottom, across, across) }
}

/// Leaves only `shows` of a window, without the `holes`, which are counted from `from`. Takes the region over.
pub(crate) unsafe fn shape(
    window: HWND,
    shows: HRGN,
    from: POINT,
    holes: &[Hole],
    is_wiped: bool,
) -> bool {
    // SAFETY: Windows owns the region it takes, and the others are deleted.
    unsafe {
        for hole in holes {
            let one = rounded(from, hole);
            CombineRgn(shows, shows, one, RGN_DIFF);
            DeleteObject(one);
        }
        let is_cut = SetWindowRgn(window, shows, is_wiped.into()) != 0;
        if !is_cut {
            DeleteObject(shows);
        }
        is_cut
    }
}

/// Leaves only `area` of a window, without the `holes`. What it shows more of than before is not wiped first, which
/// would be a white flash.
pub fn cut(window: isize, area: Hole, holes: &[Hole]) -> bool {
    let window = hwnd(window);
    // SAFETY: plain calls; the region is made here.
    unsafe {
        let (at, inner) = (rect_of(window), drawn(window));
        let from = POINT {
            x: inner.x - at.left,
            y: inner.y - at.top,
        };
        let (x, y) = (from.x + area.x, from.y + area.y);
        let shows = CreateRectRgn(x, y, x + area.width, y + area.height);
        shape(window, shows, from, holes, false)
    }
}

pub(crate) fn dress(window: HWND, attribute: i32, value: i32) -> bool {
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
/// above its owner only when one of the two moves, not when it is given that owner. It also places none beside that of a
/// program run as administrator; then `window` goes below `under`, and `under` below it.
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
            if SetWindowPos(window, next, 0, 0, 0, 0, how) != 0 {
                continue;
            }
            if SetWindowPos(window, under, 0, 0, 0, 0, how) != 0 {
                // It is another program's, which can be busy.
                SetWindowPos(under, window, 0, 0, 0, 0, how | SWP_ASYNCWINDOWPOS);
                return;
            }
        }
    }
}

/// `window`, one of this program, stays above `owner`, goes to the tray with it and never holds up its keyboard.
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
        part_input(owner, window);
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
            let (to, is, at) = (drawn(under), drawn(window), rect_of(window));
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
    use std::process::Command;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_BOTTOM, HWND_TOP, MSG, PM_NOREMOVE, PeekMessageW,
        WS_EX_NOACTIVATE, WS_POPUP,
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

    #[test]
    fn a_page_waits_for_no_new_window_that_is_busy() {
        let page = Window::new();
        let at = page.0 as isize;
        let (made, is_made) = channel();
        let (go, goes) = channel();
        let busy = std::thread::spawn(move || {
            let new = Window::new();
            new.goes(HWND_TOP);
            made.send(new.0 as isize).unwrap();
            let had_not_to_wait = goes.recv_timeout(Duration::from_secs(10)).is_ok();
            // SAFETY: a plain call; Windows does what was asked of this thread's windows in it.
            unsafe {
                let mut message: MSG = std::mem::zeroed();
                PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
            }
            (had_not_to_wait, is_above(hwnd(at), new.0))
        });
        let new = is_made.recv().unwrap();
        page.goes(HWND_BOTTOM);
        own(at, new).unwrap();
        let _ = go.send(());
        assert_eq!(busy.join().unwrap(), (true, true));
    }

    /// To a program with low rights every other one is what a program run as administrator is to Feresa.
    #[test]
    fn a_page_comes_over_the_new_window_beside_a_program_with_more_rights() {
        let folder = feresa_testing::tempdir().unwrap();
        let low = folder.path().join("low.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &low).unwrap();
        let label = Command::new("icacls")
            .arg(&low)
            .args(["/setintegritylevel", "low"])
            .output()
            .unwrap();
        assert!(label.status.success(), "{label:?}");
        let ran = Command::new(&low)
            .args([
                "--exact",
                "--test-threads=1",
                "page_window::tests::a_page_waits_for_no_new_window_that_is_busy",
                "page_window::tests::a_page_that_fell_behind_the_new_window_lies_over_it_once_it_is_owned",
                "page_window::tests::a_page_that_falls_behind_later_comes_back_as_it_follows",
            ])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&ran.stdout);
        assert!(ran.status.success(), "{said}");
        assert!(said.contains("3 passed"), "{said}");
    }
}
