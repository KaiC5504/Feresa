//! What has to be a window on the owner's desktop: the ear for its clipboard, and the small sign that says who is
//! looking while the device's own screen is on.

use std::cell::RefCell;
use std::sync::atomic::AtomicIsize;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feresa_protocol::ScreenTold;
use windows::Win32::Foundation::{COLORREF, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateRoundRectRgn,
    CreateSolidBrush, DEFAULT_CHARSET, DT_CALCRECT, DT_CENTER, DT_SINGLELINE, DT_VCENTER,
    DeleteObject, DrawTextW, EndPaint, FillRect, GetDC, HFONT, OUT_DEFAULT_PRECIS, PAINTSTRUCT,
    ReleaseDC, SelectObject, SetBkMode, SetTextColor, SetWindowRgn, TRANSPARENT,
};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, EmptyClipboard, GetClipboardData,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetMessageW,
    GetSystemMetrics, HWND_TOPMOST, IsWindowVisible, LWA_ALPHA, MSG, PostMessageW, RegisterClassW,
    SM_CXSCREEN, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetLayeredWindowAttributes,
    SetWindowDisplayAffinity, SetWindowPos, ShowWindow, WDA_EXCLUDEFROMCAPTURE, WM_APP,
    WM_CLIPBOARDUPDATE, WM_DISPLAYCHANGE, WM_PAINT, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{Result, w};

use super::agent::Shared;
use super::{text_of, wide};

/// More is no text to copy by hand.
const MOST_TEXT: usize = 1 << 20;
const PUT_TEXT: u32 = WM_APP;
const SHOW_SIGN: u32 = WM_APP + 1;
const OPEN_TRIES: u32 = 10;

/// What other threads ask of the windows.
#[derive(Default)]
pub(super) struct Desk {
    window: AtomicIsize,
    text: Mutex<Option<String>>,
}

impl Desk {
    fn post(&self, what: u32, with: usize) {
        let window = HWND(self.window.load(Relaxed) as *mut _);
        if !window.is_invalid() {
            // SAFETY: a window that is gone only makes it fail.
            let _ = unsafe { PostMessageW(Some(window), what, WPARAM(with), LPARAM(0)) };
        }
    }

    pub(super) fn put_text(&self, text: String) {
        *self.text.lock().unwrap() = Some(text);
        self.post(PUT_TEXT, 0);
    }

    pub(super) fn show_sign(&self, on: bool) {
        self.post(SHOW_SIGN, usize::from(on));
    }
}

struct Own {
    shared: Arc<Shared>,
    /// The text that came from the other device or went there last.
    last: Option<String>,
    sign: String,
}

thread_local! {
    static OWN: RefCell<Option<Own>> = const { RefCell::new(None) };
}

/// Keeps the windows, for as long as the process runs.
pub(super) fn run(shared: Arc<Shared>, from: &str) -> Result<()> {
    let all = shared.clone();
    OWN.set(Some(Own {
        shared,
        last: None,
        sign: format!("Viewed from {from}"),
    }));
    // SAFETY: the window belongs to this thread, which answers its messages.
    unsafe {
        let own = GetModuleHandleW(None)?.into();
        let class = w!("FeresaScreen");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(answer),
            hInstance: own,
            lpszClassName: class,
            ..Default::default()
        });
        let how =
            WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT;
        let title = w!("Feresa");
        let window = CreateWindowExW(
            how,
            class,
            title,
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(own),
            None,
        )?;
        SetLayeredWindowAttributes(window, COLORREF(0), 235, LWA_ALPHA)?;
        let _ = SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE);
        AddClipboardFormatListener(window)?;
        all.desk.window.store(window.0 as isize, Relaxed);
        all.desk.show_sign(all.own_screen.load(Relaxed));
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

unsafe extern "system" fn answer(window: HWND, what: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match what {
        WM_CLIPBOARDUPDATE => with_own(|own| heard(window, own)),
        PUT_TEXT => with_own(|own| put(window, own)),
        SHOW_SIGN => show(window, w.0 != 0),
        // SAFETY: a plain query on this thread's own window.
        WM_DISPLAYCHANGE if unsafe { IsWindowVisible(window) }.as_bool() => show(window, true),
        WM_PAINT => paint(window),
        // SAFETY: what Windows sent, passed on.
        _ => return unsafe { DefWindowProcW(window, what, w, l) },
    }
    LRESULT(0)
}

/// Not while `what` itself makes Windows send another message here.
fn with_own(what: impl FnOnce(&mut Own)) {
    OWN.with(|own| {
        if let Ok(mut own) = own.try_borrow_mut()
            && let Some(own) = own.as_mut()
        {
            what(own);
        }
    });
}

/// Another program may have it open for a moment.
fn open(window: HWND) -> bool {
    (0..OPEN_TRIES).any(|_| {
        // SAFETY: closed by whoever asked.
        let open = unsafe { OpenClipboard(Some(window)) }.is_ok();
        if !open {
            std::thread::sleep(Duration::from_millis(10));
        }
        open
    })
}

fn heard(window: HWND, own: &mut Own) {
    let Some(text) = read(window) else { return };
    if own.last.as_ref() == Some(&text) || !own.shared.watched.load(Relaxed) {
        return;
    }
    own.last = Some(text.clone());
    own.shared.out.told(&ScreenTold::Clipboard { text });
}

fn read(window: HWND) -> Option<String> {
    let plain = u32::from(CF_UNICODETEXT.0);
    // SAFETY: the memory is locked while it is read, and the clipboard is closed again.
    unsafe {
        // How password managers mark what is for nobody else.
        let secret = RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing"));
        if IsClipboardFormatAvailable(secret).is_ok()
            || IsClipboardFormatAvailable(plain).is_err()
            || !open(window)
        {
            return None;
        }
        let text = GetClipboardData(plain).ok().and_then(|data| {
            let data = HGLOBAL(data.0);
            let len = GlobalSize(data) / 2;
            let at = GlobalLock(data).cast::<u16>();
            if at.is_null() {
                return None;
            }
            let text = (len <= MOST_TEXT).then(|| text_of(std::slice::from_raw_parts(at, len)));
            let _ = GlobalUnlock(data);
            text
        });
        let _ = CloseClipboard();
        text.filter(|text| !text.is_empty())
    }
}

fn put(window: HWND, own: &mut Own) {
    let Some(text) = own.shared.desk.text.lock().unwrap().take() else {
        return;
    };
    if own.last.as_ref() == Some(&text) || !open(window) {
        return;
    }
    let units = wide(&text);
    // SAFETY: the memory is as long as the text, and Windows owns it once it took it.
    unsafe {
        let _ = EmptyClipboard();
        if let Ok(data) = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2) {
            let at = GlobalLock(data).cast::<u16>();
            if !at.is_null() {
                std::ptr::copy_nonoverlapping(units.as_ptr(), at, units.len());
                let _ = GlobalUnlock(data);
                let _ = SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(data.0)));
            }
        }
        let _ = CloseClipboard();
    }
    own.last = Some(text);
}

fn scaled(window: HWND, px: i32) -> i32 {
    // SAFETY: a plain query.
    px * unsafe { GetDpiForWindow(window) }.max(96) as i32 / 96
}

/// Deleted by whoever asked.
fn font(window: HWND) -> HFONT {
    // SAFETY: a plain call.
    unsafe {
        CreateFontW(
            -scaled(window, 13),
            0,
            0,
            0,
            500,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI Variable Text"),
        )
    }
}

fn sign() -> Vec<u16> {
    let text = OWN.with_borrow(|own| own.as_ref().map(|own| own.sign.clone()));
    text.unwrap_or_default().encode_utf16().collect()
}

/// At the top of the screen in the middle.
fn show(window: HWND, on: bool) {
    // SAFETY: plain calls on this thread's own window; the region is the window's once it is set.
    unsafe {
        if !on {
            let _ = ShowWindow(window, SW_HIDE);
            return;
        }
        let dc = GetDC(Some(window));
        let font = font(window);
        let before = SelectObject(dc, font.into());
        let mut text = RECT::default();
        DrawTextW(dc, &mut sign(), &mut text, DT_CALCRECT | DT_SINGLELINE);
        SelectObject(dc, before);
        ReleaseDC(Some(window), dc);
        let _ = DeleteObject(font.into());
        let (width, height) = (text.right + scaled(window, 28), scaled(window, 28));
        let round = CreateRoundRectRgn(0, 0, width + 1, height + 1, height, height);
        SetWindowRgn(window, Some(round), true);
        let left = (GetSystemMetrics(SM_CXSCREEN) - width) / 2;
        let top = scaled(window, 8);
        let on_top = Some(HWND_TOPMOST);
        let _ = SetWindowPos(window, on_top, left, top, width, height, SWP_NOACTIVATE);
        let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
    }
}

fn paint(window: HWND) {
    // SAFETY: everything made here is deleted here.
    unsafe {
        let mut paint = PAINTSTRUCT::default();
        let dc = BeginPaint(window, &mut paint);
        let mut all = RECT::default();
        let _ = GetClientRect(window, &mut all);
        let ground = CreateSolidBrush(COLORREF(0x0024_2424));
        FillRect(dc, &all, ground);
        let _ = DeleteObject(ground.into());
        let font = font(window);
        let before = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00ee_eeee));
        DrawTextW(
            dc,
            &mut sign(),
            &mut all,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        SelectObject(dc, before);
        let _ = DeleteObject(font.into());
        let _ = EndPaint(window, &paint);
    }
}
