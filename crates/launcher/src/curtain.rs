//! A picture of the window that an update replaces, in that window's place. Two windows cannot share
//! the files Chromium keeps, so the old one is gone before the new one starts; this covers the
//! change. It stands on screen just as the old window did, so the new one takes over from it by the
//! same rules (`feresa_shell::takeover`).

use std::cell::Cell;
use std::time::{Duration, Instant};
use std::{io, mem, ptr};

use feresa_shell::takeover::{self, Shown};
use windows_sys::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, RECT, WAIT_OBJECT_0, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, EndPaint, GetDC, HDC,
    PAINTSTRUCT, ReleaseDC, SRCCOPY, SelectObject,
};
use windows_sys::Win32::Storage::Xps::PrintWindow;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::INFINITE;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWL_STYLE, GetWindowLongW,
    GetWindowRect, HWND_TOP, IsZoomed, LoadIconW, MSG, MsgWaitForMultipleObjects, PM_REMOVE,
    PW_RENDERFULLCONTENT, PeekMessageW, QS_ALLINPUT, RegisterClassW, SW_SHOWMINNOACTIVE,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowLongW, SetWindowPos, ShowWindow,
    WM_CLOSE, WM_PAINT, WNDCLASSW, WS_EX_APPWINDOW, WS_MAXIMIZE, WS_POPUP,
};

/// The icon `build.rs` puts into the program.
const ICON: u16 = 1;

thread_local! {
    static PICTURE: Cell<HDC> = const { Cell::new(ptr::null_mut()) };
}

pub struct Curtain(HWND);

impl Curtain {
    /// Puts it where `old` is, straight above it when that is in front and straight below it when
    /// it is not.
    pub fn over(old: isize) -> io::Result<Self> {
        // SAFETY: plain calls on this thread's own window and drawing surfaces, and reads of the old
        // window, whose handle Windows checks.
        unsafe {
            SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let old_window = old as HWND;
            let mut at: RECT = mem::zeroed();
            GetWindowRect(old_window, &mut at);
            let (width, height) = (at.right - at.left, at.bottom - at.top);
            let state = takeover::state_of(old);
            if matches!(state, Shown::Front | Shown::Behind) {
                PICTURE.set(picture_of(old_window, width, height));
            }

            let class: Vec<u16> = "FeresaUpdating\0".encode_utf16().collect();
            let program = GetModuleHandleW(ptr::null());
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(answer),
                hInstance: program,
                hIcon: LoadIconW(program, ICON as usize as *const u16),
                lpszClassName: class.as_ptr(),
                ..mem::zeroed()
            });
            let title: Vec<u16> = feresa_shell::places::app_name()
                .encode_utf16()
                .chain(Some(0))
                .collect();
            let window = CreateWindowExW(
                WS_EX_APPWINDOW,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                at.left,
                at.top,
                width,
                height,
                ptr::null_mut(),
                ptr::null_mut(),
                program,
                ptr::null(),
            );
            if window.is_null() {
                return Err(io::Error::last_os_error());
            }
            let curtain = Self(window);
            takeover::copy_place(window as isize, old);
            if IsZoomed(old_window) != 0 {
                // Only marks it: Windows would lay a frameless window over the taskbar.
                let style = GetWindowLongW(window, GWL_STYLE) | WS_MAXIMIZE as i32;
                SetWindowLongW(window, GWL_STYLE, style);
            }
            let show = |after: HWND, how| {
                SetWindowPos(
                    window,
                    after,
                    at.left,
                    at.top,
                    width,
                    height,
                    how | SWP_SHOWWINDOW,
                );
            };
            match state {
                Shown::Hidden => {}
                Shown::Minimized => {
                    ShowWindow(window, SW_SHOWMINNOACTIVE);
                }
                Shown::Behind => show(old_window, SWP_NOACTIVATE),
                Shown::Front => {
                    show(HWND_TOP, 0);
                    SetForegroundWindow(window);
                }
            }
            curtain.wait_for(&[], Duration::ZERO);
            Ok(curtain)
        }
    }

    pub fn handle(&self) -> isize {
        self.0 as isize
    }

    /// Keeps it drawn until one of `ends`, and says which.
    pub fn wait_for(&self, ends: &[HANDLE], at_most: Duration) -> Option<usize> {
        let until = Instant::now() + at_most;
        loop {
            // SAFETY: the handles stay open for the call, and the message is this thread's own.
            unsafe {
                let mut message: MSG = mem::zeroed();
                while PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&message);
                }
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return None;
                }
                let millis = u32::try_from(left.as_millis() + 1).unwrap_or(INFINITE - 1);
                let count = ends.len() as u32;
                let woke = MsgWaitForMultipleObjects(count, ends.as_ptr(), 0, millis, QS_ALLINPUT);
                if woke < WAIT_OBJECT_0 + count {
                    return Some((woke - WAIT_OBJECT_0) as usize);
                }
            }
        }
    }
}

impl Drop for Curtain {
    fn drop(&mut self) {
        // SAFETY: this thread's own window.
        unsafe { DestroyWindow(self.0) };
    }
}

unsafe fn picture_of(window: HWND, width: i32, height: i32) -> HDC {
    unsafe {
        let screen = GetDC(ptr::null_mut());
        let picture = CreateCompatibleDC(screen);
        SelectObject(picture, CreateCompatibleBitmap(screen, width, height));
        ReleaseDC(ptr::null_mut(), screen);
        PrintWindow(window, picture, PW_RENDERFULLCONTENT);
        picture
    }
}

unsafe extern "system" fn answer(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_PAINT => {
            // SAFETY: Windows gives a valid window of this class, and the picture lives as long as
            // the program.
            unsafe {
                let mut paint: PAINTSTRUCT = mem::zeroed();
                let to = BeginPaint(window, &mut paint);
                let mut at: RECT = mem::zeroed();
                GetWindowRect(window, &mut at);
                let (width, height) = (at.right - at.left, at.bottom - at.top);
                BitBlt(to, 0, 0, width, height, PICTURE.get(), 0, 0, SRCCOPY);
                EndPaint(window, &paint);
            }
            0
        }
        // It goes by itself in a moment, and the update must not be cut short.
        WM_CLOSE => 0,
        _ => unsafe { DefWindowProcW(window, message, w, l) },
    }
}
