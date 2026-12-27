//! Another app's own window, laid over a tab of Feresa's window. It stays the app's: Feresa only owns it, places it and
//! cuts it, and passes on what a chat's Claude does in it.

use std::collections::HashSet;
use std::io;
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{
    CloseHandle, HWND, INVALID_HANDLE_VALUE, LPARAM, POINT, RECT, WAIT_OBJECT_0, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, ClientToScreen, CombineRgn, CreateCompatibleBitmap,
    CreateCompatibleDC, CreateRoundRectRgn, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC,
    GetDIBits, RGN_DIFF, ReleaseDC, SelectObject, SetWindowRgn,
};
use windows_sys::Win32::Storage::Xps::{PW_CLIENTONLY, PrintWindow};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MAPVK_VK_TO_VSC, MapVirtualKeyW, SetKeyboardState, VK_CONTROL, VK_LCONTROL, VK_LMENU,
    VK_LSHIFT, VK_MENU, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_STYLE, GWLP_HWNDPARENT, GetClassNameW, GetClientRect, GetWindow,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow,
    IsWindowVisible, IsZoomed, LSFW_LOCK, LSFW_UNLOCK, LockSetForegroundWindow, PostMessageW,
    SMTO_ABORTIFHUNG, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOOWNERZORDER,
    SWP_NOZORDER, SendMessageTimeoutW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    ShowWindowAsync, WM_CHAR, WM_CLOSE, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NULL, WM_RBUTTONDOWN, WM_RBUTTONUP, WS_BORDER,
    WS_CAPTION, WS_MAXIMIZE, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};

use crate::page_window::Hole;

/// Not in the bindings.
const PW_RENDERFULLCONTENT: u32 = 2;
/// Beyond every screen, where a window is still drawn; a hidden one is not.
const OUT_OF_SIGHT: i32 = -20_000;
const HUNG: u32 = 3_000;
const STEP: Duration = Duration::from_millis(15);
const PRESS: Duration = Duration::from_millis(60);
const DRAG_STEPS: i32 = 12;
const NOTCH: i32 = 120;

fn hwnd(raw: isize) -> HWND {
    raw as HWND
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    pub window: i64,
    pub pid: u32,
    /// The one of the asked for programs that it comes from.
    pub from: u32,
    pub title: String,
    pub class: String,
    pub program: String,
    /// Where it is, counted from the corner of what the owner draws.
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// Whether it is as `park` leaves it. Windows hides those of a minimised window, and hidden ones give no picture.
    pub is_parked: bool,
    /// Whether it has got a frame again.
    pub is_framed: bool,
}

const FRAME: u32 = WS_CAPTION | WS_THICKFRAME;

unsafe fn corner_of(window: HWND) -> POINT {
    let mut corner = POINT { x: 0, y: 0 };
    // SAFETY: Windows checks the handle.
    unsafe { ClientToScreen(window, &mut corner) };
    corner
}

unsafe fn rect_of(window: HWND) -> RECT {
    // SAFETY: a struct of plain data that Windows fills in.
    unsafe {
        let mut at: RECT = std::mem::zeroed();
        GetWindowRect(window, &mut at);
        at
    }
}

pub fn exists(window: isize) -> bool {
    // SAFETY: a plain call.
    unsafe { IsWindow(hwnd(window)) != 0 }
}

fn text(read: impl FnOnce(*mut u16, i32) -> i32) -> String {
    let mut text = [0u16; 512];
    let long = read(text.as_mut_ptr(), text.len() as i32).max(0) as usize;
    String::from_utf16_lossy(&text[..long.min(text.len())])
}

/// Every process with the one that started it.
fn parents() -> Vec<(u32, u32)> {
    let mut all = Vec::new();
    // SAFETY: the entry says its own size, and the snapshot is closed once.
    unsafe {
        let shot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if shot == INVALID_HANDLE_VALUE {
            return all;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(shot, &mut entry);
        while more != 0 {
            all.push((entry.th32ProcessID, entry.th32ParentProcessID));
            more = Process32NextW(shot, &mut entry);
        }
        CloseHandle(shot);
    }
    all
}

fn program_of(pid: u32) -> String {
    // SAFETY: the handle is closed once, and the length is that of the buffer.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return String::new();
        }
        let mut path = [0u16; 1024];
        let mut long = path.len() as u32;
        let read =
            QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, path.as_mut_ptr(), &mut long);
        CloseHandle(process);
        match read {
            0 => String::new(),
            _ => String::from_utf16_lossy(&path[..long as usize]),
        }
    }
}

/// The main windows of these programs and of all they started: those in view that belong to no window, and those of
/// `owner`.
pub fn windows_of(pids: &[u32], owner: isize) -> Vec<Found> {
    let parents = parents();
    let from = |pid: u32| {
        let mut seen = HashSet::new();
        let mut at = pid;
        while seen.insert(at) {
            if pids.contains(&at) {
                return Some(at);
            }
            at = parents.iter().find(|(it, _)| *it == at)?.1;
        }
        None
    };
    unsafe extern "system" fn each(window: HWND, all: LPARAM) -> i32 {
        // SAFETY: `all` is the list below, which outlives the call.
        unsafe { (*(all as *mut Vec<HWND>)).push(window) };
        1
    }
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: `each` is only called until this returns.
    unsafe { EnumWindows(Some(each), &raw mut all as LPARAM) };
    all.into_iter()
        .filter_map(|window| {
            // SAFETY: plain calls; Windows checks the handle, whose window may be gone by now.
            unsafe {
                let above = GetWindow(window, GW_OWNER);
                let is_visible = IsWindowVisible(window) != 0;
                let is_owned = !above.is_null() && above == hwnd(owner);
                if !(is_owned || above.is_null() && is_visible) {
                    return None;
                }
                let (at, corner) = (rect_of(window), corner_of(hwnd(owner)));
                let is_away = (at.left, at.top) == (OUT_OF_SIGHT, OUT_OF_SIGHT);
                let mut pid = 0;
                GetWindowThreadProcessId(window, &mut pid);
                Some(Found {
                    window: window as i64,
                    pid,
                    from: from(pid)?,
                    title: text(|into, long| GetWindowTextW(window, into, long)),
                    class: text(|into, long| GetClassNameW(window, into, long)),
                    program: program_of(pid),
                    x: at.left - corner.x,
                    y: at.top - corner.y,
                    width: at.right - at.left,
                    height: at.bottom - at.top,
                    is_parked: is_away && is_visible,
                    is_framed: GetWindowLongPtrW(window, GWL_STYLE) as u32 & FRAME != 0,
                })
            }
        })
        .collect()
}

/// While `is_kept`, no other program can bring its window to the front by itself. Only for the program in front.
pub fn keep_front(is_kept: bool) {
    // SAFETY: a plain call.
    unsafe { LockSetForegroundWindow(if is_kept { LSFW_LOCK } else { LSFW_UNLOCK }) };
}

/// Makes `window` one of `owner` and takes its frame off. Not for the thread of `owner`: the app answers only once it
/// has started, and may wait for that thread meanwhile.
pub fn take(window: isize, owner: isize) -> io::Result<()> {
    let (at, to) = (hwnd(window), hwnd(owner));
    // SAFETY: plain calls; Windows checks the handles.
    unsafe {
        // One that fills the screen would go back to that size when it is shown again.
        if IsZoomed(at) != 0 || IsIconic(at) != 0 {
            ShowWindowAsync(at, SW_SHOWNOACTIVATE);
        }
        let framed = FRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX;
        let style = GetWindowLongPtrW(at, GWL_STYLE) as u32;
        let bare = (style & !(framed | WS_BORDER | WS_MAXIMIZE)) | WS_POPUP;
        SetWindowLongPtrW(at, GWL_STYLE, bare as isize);
        SetWindowLongPtrW(at, GWLP_HWNDPARENT, owner);
        if GetWindow(at, GW_OWNER) != to {
            return Err(io::Error::last_os_error());
        }
        // Windows joins the input of two threads whose windows own one another, and one that hangs would hold up both.
        let thread = |of: HWND| GetWindowThreadProcessId(of, std::ptr::null_mut());
        AttachThreadInput(thread(to), thread(at), 0);
    }
    Ok(())
}

/// Lets go of a window that lives on without Feresa's, which would take it along as it closes.
pub fn release(window: isize) {
    // SAFETY: a plain call.
    unsafe { SetWindowLongPtrW(hwnd(window), GWLP_HWNDPARENT, 0) };
}

/// Hands it the keyboard, which only the program in front can do.
pub fn front(window: isize) {
    // SAFETY: a plain call.
    unsafe { SetForegroundWindow(hwnd(window)) };
}

unsafe fn place(window: HWND, at: Hole) {
    // Asked for and not waited for: one that hangs would hold up Feresa.
    const ASYNC: u32 = 0x4000;
    let flags = SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER | ASYNC;
    // SAFETY: Windows checks the handle.
    unsafe {
        SetWindowPos(
            window,
            std::ptr::null_mut(),
            at.x,
            at.y,
            at.width,
            at.height,
            flags,
        )
    };
}

/// Lays it over `area` of what `owner` draws, open at the `holes`, which are counted from the same corner.
pub fn lay(window: isize, owner: isize, area: Hole, holes: &[Hole]) {
    let window = hwnd(window);
    // SAFETY: the regions are made here; Windows owns the one it takes, and the others are deleted.
    unsafe {
        let corner = corner_of(hwnd(owner));
        let round = |hole: &Hole| {
            let (x, y, across) = (hole.x - area.x, hole.y - area.y, 2 * hole.radius);
            // Its right and bottom edges are left out of a round one.
            CreateRoundRectRgn(
                x,
                y,
                x + hole.width + 1,
                y + hole.height + 1,
                across,
                across,
            )
        };
        let shows = round(&area);
        for hole in holes {
            let one = round(hole);
            CombineRgn(shows, shows, one, RGN_DIFF);
            DeleteObject(one);
        }
        if SetWindowRgn(window, shows, 1) == 0 {
            DeleteObject(shows);
        }
        let at = Hole {
            x: corner.x + area.x,
            y: corner.y + area.y,
            ..area
        };
        place(window, at);
    }
}

/// Out of the owner's sight, where it goes on as before.
pub fn park(window: isize) {
    let window = hwnd(window);
    // SAFETY: plain calls.
    unsafe {
        let at = rect_of(window);
        let (width, height) = (at.right - at.left, at.bottom - at.top);
        let away = Hole {
            x: OUT_OF_SIGHT,
            y: OUT_OF_SIGHT,
            width,
            height,
            radius: 0,
        };
        place(window, away);
        SetWindowRgn(window, std::ptr::null_mut(), 1);
        if IsWindowVisible(window) == 0 {
            ShowWindowAsync(window, SW_SHOWNOACTIVATE);
        }
    }
}

/// Asks it to close, as its cross does. It may ask something first.
pub fn close(window: isize) {
    // SAFETY: a plain call.
    unsafe { PostMessageW(hwnd(window), WM_CLOSE, 0, 0) };
}

/// Asks the windows to close, and ends those of the programs that still run after `within`.
pub fn end(windows: &[isize], pids: &[u32], within: Duration) {
    let may = PROCESS_SYNCHRONIZE | PROCESS_TERMINATE;
    // Opened first, as a number can become another program's once this one has ended.
    // SAFETY: a plain call; each handle is closed below.
    let programs = pids.iter().map(|pid| unsafe { OpenProcess(may, 0, *pid) });
    let programs: Vec<_> = programs.filter(|it| !it.is_null()).collect();
    windows.iter().for_each(|window| close(*window));
    let until = Instant::now() + within;
    for program in programs {
        let left = until.saturating_duration_since(Instant::now());
        // SAFETY: the handle is open and closed once.
        unsafe {
            if WaitForSingleObject(program, left.as_millis() as u32) != WAIT_OBJECT_0 {
                TerminateProcess(program, 1);
            }
            CloseHandle(program);
        }
    }
}

pub struct Picture {
    pub width: i32,
    pub height: i32,
    /// Four bytes a pixel: blue, green, red and one unused.
    pub pixels: Vec<u8>,
}

/// What it shows now, wherever it is.
pub fn picture(window: isize) -> io::Result<Picture> {
    if !answers(window) {
        return Err(io::Error::other("The app does not answer."));
    }
    let window = hwnd(window);
    // SAFETY: all that is made here is let go of here, and the buffer has room for the lines asked for.
    unsafe {
        let mut inner: RECT = std::mem::zeroed();
        GetClientRect(window, &mut inner);
        let (width, height) = (inner.right, inner.bottom);
        if width <= 0 || height <= 0 {
            return Err(io::Error::other("The app's window has no size."));
        }
        let screen = GetDC(std::ptr::null_mut());
        let drawn = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let before = SelectObject(drawn, bitmap);
        let is_drawn = PrintWindow(window, drawn, PW_CLIENTONLY | PW_RENDERFULLCONTENT) != 0;
        SelectObject(drawn, before);
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // Upside down otherwise.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        let lines = GetDIBits(
            drawn,
            bitmap,
            0,
            height as u32,
            pixels.as_mut_ptr().cast(),
            &mut info,
            DIB_RGB_COLORS,
        );
        DeleteObject(bitmap);
        DeleteDC(drawn);
        ReleaseDC(std::ptr::null_mut(), screen);
        match is_drawn && lines == height {
            true => Ok(Picture {
                width,
                height,
                pixels,
            }),
            false => Err(io::Error::other("The app gave no picture.")),
        }
    }
}

/// Whether it answers, once it has taken all that was sent before.
pub fn answers(window: isize) -> bool {
    // SAFETY: a plain call that gives up on a window that hangs.
    unsafe {
        SendMessageTimeoutW(
            hwnd(window),
            WM_NULL,
            0,
            0,
            SMTO_ABORTIFHUNG,
            HUNG,
            std::ptr::null_mut(),
        ) != 0
    }
}

/// Places are counted from the corner of what the app draws.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Deed {
    Press {
        x: i32,
        y: i32,
        #[serde(default)]
        right: bool,
        #[serde(default)]
        twice: bool,
        ms: Option<u32>,
    },
    Drag {
        x: i32,
        y: i32,
        to_x: i32,
        to_y: i32,
        ms: Option<u32>,
    },
    Hover {
        x: i32,
        y: i32,
    },
    /// In notches of the wheel, up or down.
    Scroll {
        x: i32,
        y: i32,
        notches: i32,
    },
    Type {
        text: String,
    },
    /// Windows' number of a key.
    Key {
        key: u16,
        #[serde(default)]
        ctrl: bool,
        #[serde(default)]
        shift: bool,
        #[serde(default)]
        alt: bool,
        ms: Option<u32>,
    },
}

const HELD_LEFT: WPARAM = 1;
const HELD_RIGHT: WPARAM = 2;

fn post(window: isize, message: u32, with: WPARAM, at: LPARAM) -> io::Result<()> {
    // SAFETY: a plain call; the message carries no pointers.
    match unsafe { PostMessageW(hwnd(window), message, with, at) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

fn spot(x: i32, y: i32) -> LPARAM {
    ((y as u16 as u32) << 16 | x as u16 as u32) as i32 as LPARAM
}

fn held_for(ms: Option<u32>) -> Duration {
    ms.map_or(PRESS, |ms| Duration::from_millis(ms.into()))
}

/// Does it in the window as if by hand, without the owner's mouse or keyboard and wherever the window is.
pub fn act(window: isize, deed: &Deed) -> io::Result<()> {
    match *deed {
        Deed::Press {
            x,
            y,
            right,
            twice,
            ms,
        } => {
            let (down, up, held) = match right {
                true => (WM_RBUTTONDOWN, WM_RBUTTONUP, HELD_RIGHT),
                false => (WM_LBUTTONDOWN, WM_LBUTTONUP, HELD_LEFT),
            };
            post(window, WM_MOUSEMOVE, 0, spot(x, y))?;
            sleep(STEP);
            post(window, down, held, spot(x, y))?;
            sleep(held_for(ms));
            post(window, up, 0, spot(x, y))?;
            if twice {
                sleep(STEP);
                post(window, WM_LBUTTONDBLCLK, HELD_LEFT, spot(x, y))?;
                sleep(PRESS);
                post(window, WM_LBUTTONUP, 0, spot(x, y))?;
            }
        }
        Deed::Drag {
            x,
            y,
            to_x,
            to_y,
            ms,
        } => {
            post(window, WM_MOUSEMOVE, 0, spot(x, y))?;
            sleep(STEP);
            post(window, WM_LBUTTONDOWN, HELD_LEFT, spot(x, y))?;
            let pause = held_for(ms).max(STEP * DRAG_STEPS as u32) / DRAG_STEPS as u32;
            for step in 1..=DRAG_STEPS {
                sleep(pause);
                let part = |from: i32, to: i32| from + (to - from) * step / DRAG_STEPS;
                post(
                    window,
                    WM_MOUSEMOVE,
                    HELD_LEFT,
                    spot(part(x, to_x), part(y, to_y)),
                )?;
            }
            sleep(PRESS);
            post(window, WM_LBUTTONUP, 0, spot(to_x, to_y))?;
        }
        Deed::Hover { x, y } => post(window, WM_MOUSEMOVE, 0, spot(x, y))?,
        Deed::Scroll { x, y, notches } => {
            post(window, WM_MOUSEMOVE, 0, spot(x, y))?;
            // SAFETY: a plain call. The wheel's place is counted from the screen's corner.
            let corner = unsafe { corner_of(hwnd(window)) };
            let at = spot(corner.x + x, corner.y + y);
            for _ in 0..notches.unsigned_abs() {
                let turned = (NOTCH * notches.signum()) as i16 as u16;
                post(window, WM_MOUSEWHEEL, (turned as WPARAM) << 16, at)?;
                sleep(STEP);
            }
        }
        Deed::Type { ref text } => {
            for unit in text.encode_utf16() {
                post(window, WM_CHAR, unit.into(), 1)?;
            }
        }
        Deed::Key {
            key,
            ctrl,
            shift,
            alt,
            ms,
        } => {
            let with = [
                (ctrl, VK_CONTROL, VK_LCONTROL),
                (shift, VK_SHIFT, VK_LSHIFT),
                (alt, VK_MENU, VK_LMENU),
            ];
            let with: Vec<_> = with.into_iter().filter(|(held, ..)| *held).collect();
            // An app asks Windows whether Ctrl is down, which a message does not change.
            let _held = Held::new(window, with.iter().flat_map(|(_, one, left)| [*one, *left]));
            for (_, one, _) in &with {
                stroke(window, *one, true)?;
            }
            stroke(window, key, true)?;
            sleep(held_for(ms));
            stroke(window, key, false)?;
            for (_, one, _) in with.iter().rev() {
                stroke(window, *one, false)?;
            }
            answers(window);
        }
    }
    match answers(window) {
        true => Ok(()),
        false => Err(io::Error::other("The app does not answer.")),
    }
}

fn stroke(window: isize, key: u16, is_down: bool) -> io::Result<()> {
    // Arrows, Insert to Delete and the like stand twice on a keyboard, and these are the ones beside the numbers.
    const BESIDE: std::ops::RangeInclusive<u16> = 0x21..=0x2e;
    // SAFETY: a plain call.
    let scan = unsafe { MapVirtualKeyW(key.into(), MAPVK_VK_TO_VSC) };
    let beside = u32::from(BESIDE.contains(&key)) << 24;
    let (message, up) = match is_down {
        true => (WM_KEYDOWN, 0),
        false => (WM_KEYUP, 0xc000_0000),
    };
    let how = 1 | scan << 16 | beside | up;
    post(window, message, key.into(), how as i32 as LPARAM)
}

/// Keys that count as down for one app's window, for as long as this is there.
struct Held(Option<(u32, u32)>);

impl Held {
    fn new(window: isize, keys: impl Iterator<Item = u16>) -> Held {
        let mut down = [0u8; 256];
        for key in keys {
            down[usize::from(key)] = 0x80;
        }
        if down.iter().all(|it| *it == 0) {
            return Held(None);
        }
        // SAFETY: plain calls; the array has the 256 places Windows reads.
        unsafe {
            let me = GetCurrentThreadId();
            let its = GetWindowThreadProcessId(hwnd(window), std::ptr::null_mut());
            if AttachThreadInput(me, its, 1) == 0 {
                return Held(None);
            }
            SetKeyboardState(down.as_ptr());
            Held(Some((me, its)))
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let Some((me, its)) = self.0 else { return };
        // SAFETY: as above.
        unsafe {
            SetKeyboardState([0u8; 256].as_ptr());
            AttachThreadInput(me, its, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Sender, channel};
    use std::sync::{Mutex, OnceLock};

    use feresa_testing::until_blocking;
    use windows_sys::Win32::Foundation::LRESULT;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, MSG, PostQuitMessage,
        RegisterClassW, SW_HIDE, ShowWindow, TranslateMessage, WM_DESTROY, WNDCLASSW,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
    };

    use super::*;

    const APP: &str = "FeresaTestApp";
    static HEARD: OnceLock<Mutex<Sender<(u32, WPARAM, LPARAM)>>> = OnceLock::new();

    unsafe extern "system" fn hears(at: HWND, what: u32, with: WPARAM, more: LPARAM) -> LRESULT {
        if matches!(what, WM_LBUTTONDOWN | WM_CHAR | WM_DESTROY) {
            let heard = HEARD.get().unwrap().lock().unwrap();
            let _ = heard.send((what, with, more));
        }
        // SAFETY: what Windows gave is passed on.
        unsafe {
            if what == WM_DESTROY {
                PostQuitMessage(0);
            }
            DefWindowProcW(at, what, with, more)
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// Beyond every screen, and never in front.
    fn window(class: &str, style: u32) -> isize {
        let class = wide(class);
        let quiet = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let none = std::ptr::null_mut();
        let at = OUT_OF_SIGHT - 5_000;
        // SAFETY: the class name outlives the call.
        let made = unsafe {
            CreateWindowExW(
                quiet,
                class.as_ptr(),
                class.as_ptr(),
                style,
                at,
                at,
                640,
                480,
                none,
                none,
                GetModuleHandleW(std::ptr::null()),
                std::ptr::null(),
            )
        };
        assert!(!made.is_null(), "{}", io::Error::last_os_error());
        made as isize
    }

    /// A window in a thread of its own that takes its messages, as another program's is.
    fn in_a_thread(make: fn() -> isize) -> isize {
        let (made, is_made) = channel();
        std::thread::spawn(move || {
            made.send(make()).unwrap();
            // SAFETY: the loop ends with the window.
            unsafe {
                let mut message: MSG = std::mem::zeroed();
                while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        });
        is_made.recv().unwrap()
    }

    fn app() -> isize {
        let name = wide(APP);
        // SAFETY: the name outlives the registration.
        unsafe {
            let mut kind: WNDCLASSW = std::mem::zeroed();
            kind.lpfnWndProc = Some(hears);
            kind.hInstance = GetModuleHandleW(std::ptr::null());
            kind.lpszClassName = name.as_ptr();
            assert_ne!(RegisterClassW(&kind), 0);
        }
        window(APP, WS_OVERLAPPEDWINDOW | WS_VISIBLE)
    }

    fn place_of(window: isize) -> (i32, i32, i32, i32) {
        // SAFETY: a plain call.
        let at = unsafe { rect_of(hwnd(window)) };
        (at.left, at.top, at.right - at.left, at.bottom - at.top)
    }

    #[test]
    fn an_apps_window_is_taken_laid_worked_in_and_closed() {
        let (hear, heard) = channel();
        assert!(HEARD.set(Mutex::new(hear)).is_ok());
        let app = in_a_thread(app);
        let owner = in_a_thread(|| window("Static", WS_POPUP));
        let me = std::process::id();
        let found = || {
            let found = windows_of(&[me], owner);
            found.into_iter().find(|it| it.window == app as i64)
        };
        assert_eq!(found().unwrap().class, APP);
        assert!(found().unwrap().is_framed);
        assert!(windows_of(&[], owner).is_empty());

        take(app, owner).unwrap();
        // SAFETY: a plain call.
        let style = unsafe { GetWindowLongPtrW(hwnd(app), GWL_STYLE) } as u32;
        assert_eq!(style & (WS_CAPTION | WS_THICKFRAME), 0);
        assert!(!found().unwrap().is_framed);
        assert!(
            windows_of(&[me], 0)
                .iter()
                .all(|it| it.window != app as i64)
        );

        let (left, top, ..) = place_of(owner);
        let area = Hole {
            x: 40,
            y: 30,
            width: 500,
            height: 300,
            radius: 0,
        };
        lay(app, owner, area, &[]);
        let laid = (left + 40, top + 30, 500, 300);
        until_blocking("it to be laid", || place_of(app) == laid);
        let at = found().unwrap();
        assert_eq!((at.x, at.y, at.is_parked), (40, 30, false));

        let press = Deed::Press {
            x: 12,
            y: 7,
            right: false,
            twice: false,
            ms: Some(1),
        };
        act(app, &press).unwrap();
        assert_eq!(
            heard.recv().unwrap(),
            (WM_LBUTTONDOWN, HELD_LEFT, spot(12, 7))
        );
        act(app, &Deed::Type { text: "米".into() }).unwrap();
        assert_eq!(heard.recv().unwrap().1, 0x7c73);

        park(app);
        let parked = (OUT_OF_SIGHT, OUT_OF_SIGHT, 500, 300);
        until_blocking("it to be parked", || place_of(app) == parked);
        assert!(found().unwrap().is_parked);

        // As Windows does to what belongs to a window that is minimised.
        // SAFETY: a plain call.
        unsafe { ShowWindow(hwnd(app), SW_HIDE) };
        assert!(!found().unwrap().is_parked);
        park(app);
        until_blocking("it to be drawn again", || found().unwrap().is_parked);

        close(app);
        assert_eq!(heard.recv().unwrap().0, WM_DESTROY);
    }

    #[test]
    fn a_program_that_does_not_close_is_ended_and_one_that_ended_is_let_be() {
        let start = || {
            let mut waits = std::process::Command::new("findstr");
            let waits = waits.arg("x").stdin(std::process::Stdio::piped());
            waits.stdout(std::process::Stdio::null()).spawn().unwrap()
        };
        let mut stays = start();
        end(&[], &[stays.id()], Duration::ZERO);
        assert_eq!(stays.wait().unwrap().code(), Some(1));

        let mut ends = start();
        // Without input it finds nothing, which it says with 1; ended from outside it could not say so in time.
        drop(ends.stdin.take());
        let code = ends.wait().unwrap().code();
        end(&[], &[ends.id()], Duration::ZERO);
        assert_eq!(ends.wait().unwrap().code(), code);
    }
}
