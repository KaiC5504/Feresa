//! Another app's own window, laid over a tab of Feresa's window. It stays the app's: Feresa only places it, cuts it and
//! keeps it above its own, and passes on what a chat's Claude does in it.
//!
//! Feresa's window must never own it, not even out of sight: Windows tells what a window owns whenever that comes to
//! the front, is minimised, hidden or shown again, and Feresa would stop until the app has answered. It also joins the
//! input of the two, and an app that starts could then take the keyboard from Feresa while the owner types.

use std::cell::Cell;
use std::collections::HashSet;
use std::io;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{
    CloseHandle, HWND, INVALID_HANDLE_VALUE, LPARAM, LRESULT, POINT, RECT, WAIT_OBJECT_0, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAK, DWMWA_CLOAKED, DwmGetWindowAttribute, DwmSetWindowAttribute,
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
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetLastInputInfo, INPUT, INPUT_MOUSE, LASTINPUTINFO, MAPVK_VK_TO_VSC, MapVirtualKeyW,
    SendInput, SetKeyboardState, VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_MENU, VK_SHIFT,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, CreateWindowExW, DestroyWindow, DispatchMessageW, EVENT_OBJECT_CREATE,
    EVENT_OBJECT_SHOW, EVENT_SYSTEM_FOREGROUND, EnumWindows, GW_HWNDPREV, GW_OWNER, GWL_EXSTYLE,
    GWL_STYLE, GWLP_HWNDPARENT, GetClassNameW, GetClientRect, GetForegroundWindow, GetMessageW,
    GetShellWindow, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, IsZoomed, KillTimer, LSFW_LOCK,
    LSFW_UNLOCK, LockSetForegroundWindow, MSG, OBJID_WINDOW, PM_NOREMOVE, PeekMessageW,
    PostMessageW, PostThreadMessageW, SMTO_ABORTIFHUNG, SW_SHOWNOACTIVATE, SWP_ASYNCWINDOWPOS,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSENDCHANGING,
    SWP_NOSIZE, SWP_NOZORDER, SendMessageTimeoutW, SetForegroundWindow, SetTimer,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, ShowWindowAsync, SwitchToThisWindow, WINDOWPOS,
    WINEVENT_OUTOFCONTEXT, WM_APP, WM_CHAR, WM_CLOSE, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NULL, WM_QUIT, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_TIMER, WM_WINDOWPOSCHANGED, WM_WINDOWPOSCHANGING, WS_BORDER, WS_CAPTION,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MAXIMIZE, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
    WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};

use crate::page_window::Hole;
use crate::taskbar;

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

/// The one of `pids` that `pid` is or comes from.
fn from(pid: u32, pids: &[u32], parents: &[(u32, u32)]) -> Option<u32> {
    let mut seen = HashSet::new();
    let mut at = pid;
    while seen.insert(at) {
        if pids.contains(&at) {
            return Some(at);
        }
        at = parents.iter().find(|(it, _)| *it == at)?.1;
    }
    None
}

fn class_of(window: HWND) -> String {
    // SAFETY: the length is that of the buffer.
    text(|into, long| unsafe { GetClassNameW(window, into, long) })
}

fn pid_of(window: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: a plain call.
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    pid
}

fn all_windows() -> Vec<HWND> {
    unsafe extern "system" fn each(window: HWND, all: LPARAM) -> i32 {
        // SAFETY: `all` is the list below, which outlives the call.
        unsafe { (*(all as *mut Vec<HWND>)).push(window) };
        1
    }
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: `each` is only called until this returns.
    unsafe { EnumWindows(Some(each), &raw mut all as LPARAM) };
    all
}

/// The main windows of these programs and of all they started: those they show that belong to no window or are hidden by
/// `hide_new`, and those taken in, which a Feresa from before made ones of `owner`.
pub fn windows_of(pids: &[u32], owner: isize) -> Vec<Found> {
    let parents = parents();
    all_windows()
        .into_iter()
        .filter_map(|window| {
            // SAFETY: plain calls; Windows checks the handle, whose window may be gone by now.
            unsafe {
                let (above, kept) = {
                    // One that is being hidden has its keeper for an owner before that is listed.
                    let all = held(&KEPT);
                    let above = GetWindow(window, GW_OWNER);
                    let its = all.iter().find(|it| it.window == window as isize).copied();
                    (above, its.filter(|it| it.keeper == above as isize))
                };
                let is_visible = IsWindowVisible(window) != 0;
                let is_new = above.is_null() || kept.is_some();
                let is_taken =
                    kept.is_some_and(|it| it.is_taken) || !above.is_null() && above == hwnd(owner);
                if !(is_taken || is_new && is_visible) {
                    return None;
                }
                let (at, corner) = (rect_of(window), corner_of(hwnd(owner)));
                let is_away = (at.left, at.top) == (OUT_OF_SIGHT, OUT_OF_SIGHT);
                let pid = pid_of(window);
                Some(Found {
                    window: window as i64,
                    pid,
                    from: from(pid, pids, &parents)?,
                    title: text(|into, long| GetWindowTextW(window, into, long)),
                    class: class_of(window),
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

/// What the thread that hides new windows looks for.
struct Watch {
    pids: Vec<u32>,
    classes: Vec<String>,
    /// Those that are tabs already, also when a module from before this one made them so.
    tabs: Vec<isize>,
    /// 0 while there is none.
    thread: u32,
}

static WATCH: Mutex<Watch> = Mutex::new(Watch {
    pids: Vec::new(),
    classes: Vec::new(),
    tabs: Vec::new(),
    thread: 0,
});
/// A window with its keeper: one of Feresa's that owns it, in a thread that does nothing else. While Windows draws the
/// keeper nowhere it draws nothing that belongs to it either. An app can do as it likes with its window meanwhile, and
/// needs not answer.
#[derive(Clone, Copy)]
struct Kept {
    window: isize,
    keeper: isize,
    is_hidden: bool,
    /// Whether it is a tab's, which stays one also while its program is not among those looked for.
    is_taken: bool,
    /// Feresa's window, from when it is laid over that until it is hidden.
    over: Option<isize>,
}

static KEPT: Mutex<Vec<Kept>> = Mutex::new(Vec::new());
/// The window that is laid, and Feresa's that it is laid over.
#[derive(Clone, Copy)]
struct Laid {
    window: isize,
    keeper: isize,
    over: isize,
}

/// What the tab in front shows. Feresa's own thread reads it, so it is never held for longer than that takes.
struct Tab {
    /// The window that was asked for last, which can be another by the time its app has answered.
    wanted: Option<isize>,
    laid: Option<Laid>,
}

static TAB: Mutex<Tab> = Mutex::new(Tab {
    wanted: None,
    laid: None,
});
/// The windows that wait to be put above Feresa's.
static SWAPS: Mutex<Vec<isize>> = Mutex::new(Vec::new());
/// Asks the thread to look for windows that were there before it was told of their programs.
const LOOK: u32 = WM_APP;
/// Asks the thread to keep those of `ASKED`: a keeper needs a thread that takes its messages.
const KEEP: u32 = WM_APP + 1;
/// The windows to keep, whether to hide them, and who waits for it.
static ASKED: Mutex<Vec<(isize, bool, Sender<()>)>> = Mutex::new(Vec::new());
/// More than a desktop has.
const MOST_WINDOWS: usize = 10_000;
/// Windows does not tell of every program that takes the front again. In milliseconds, shorter than between two keys.
const LOOKS_EVERY: u32 = 15;
/// The key or button that asks for something is let go of only after that.
const LETS_GO_WITHIN: Duration = Duration::from_millis(200);
const RESTS_WITHIN: Duration = Duration::from_millis(200);

thread_local! {
    /// What the owner was in last, for the thread that hides new windows.
    static FRONT: Cell<HWND> = const { Cell::new(std::ptr::null_mut()) };
}

fn held<T>(of: &'static Mutex<T>) -> MutexGuard<'static, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Hides each window of these classes that these programs, or what they start, have or open, until it is laid. Those of
/// `tabs` are laid or parked by themselves.
/// One of a program that is no longer among them is let go of, unless it is taken in.
pub fn hide_new(pids: &[u32], classes: &[String], tabs: &[isize]) {
    let mut watch = held(&WATCH);
    watch.pids = pids.to_vec();
    watch.classes = classes.to_vec();
    watch.tabs = tabs.to_vec();
    if watch.thread == 0 && !pids.is_empty() {
        let (begins, begun) = channel();
        std::thread::spawn(move || {
            keep_hiding(|me| {
                let _ = begins.send(me);
            });
        });
        watch.thread = begun.recv().unwrap_or(0);
    }
    let thread = watch.thread;
    // The thread asks for it while it holds the others.
    drop(watch);
    let parents = parents();
    let is_idle = {
        let mut kept = held(&KEPT);
        kept.retain(|it| {
            let stays = it.is_taken && exists(it.window)
                || from(pid_of(hwnd(it.window)), pids, &parents).is_some();
            if !stays {
                show_again(it);
                taskbar::ask(it.window, true);
            }
            stays
        });
        pids.is_empty() && kept.is_empty()
    };
    if is_idle {
        stop_hiding();
    } else if thread != 0 {
        // SAFETY: a plain call; the thread has its queue before its number is known.
        unsafe { PostThreadMessageW(thread, LOOK, 0, 0) };
    }
}

fn stop_hiding() {
    let thread = std::mem::take(&mut held(&WATCH).thread);
    if thread != 0 {
        // SAFETY: a plain call.
        unsafe { PostThreadMessageW(thread, WM_QUIT, 0, 0) };
    }
}

/// Leaves the windows to the next copy of this module, which keeps them again. Until then the hidden ones are far away.
/// For the thread of Feresa's window.
pub fn rest() {
    let hidden = held(&KEPT).clone().into_iter().filter(|it| it.is_hidden);
    let hidden: Vec<isize> = hidden.map(|it| it.window).collect();
    for window in hidden.iter().copied() {
        std::thread::spawn(move || hide(window));
    }
    let until = Instant::now() + RESTS_WITHIN;
    // SAFETY: a plain call.
    let is_there = |window: &isize| unsafe { rect_of(hwnd(*window)) }.left != OUT_OF_SIGHT;
    while hidden.iter().any(|it| exists(*it) && is_there(it)) && Instant::now() < until {
        sleep(Duration::from_millis(1));
    }
    if let Some(over) = STOOD_BY.take() {
        // SAFETY: a plain call from the thread that `stand_by` was called in.
        unsafe { RemoveWindowSubclass(hwnd(over), Some(stands_by), 0) };
    }
    *held(&TAB) = Tab {
        wanted: None,
        laid: None,
    };
    // Nothing is kept from here on, as a keeper would end with its thread and take its window along.
    let thread = std::mem::take(&mut held(&WATCH).thread);
    held(&KEPT).drain(..).for_each(|it| show_again(&it));
    if thread != 0 {
        // SAFETY: a plain call.
        unsafe { PostThreadMessageW(thread, WM_QUIT, 0, 0) };
    }
}

fn keep_hiding(begun: impl FnOnce(u32)) {
    // SAFETY: `heard` lives as long as the program and is called by the messages of this thread, which takes the hooks
    // off once WM_QUIT ends the loop.
    unsafe {
        let mut message: MSG = std::mem::zeroed();
        // Makes the queue that this thread is written to.
        PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_NOREMOVE);
        // Whoever waits for this holds what `heard` needs, and a hook can call it from the next message on.
        begun(GetCurrentThreadId());
        FRONT.set(GetForegroundWindow());
        let hooks = [
            EVENT_OBJECT_CREATE,
            EVENT_OBJECT_SHOW,
            EVENT_SYSTEM_FOREGROUND,
        ]
        .map(|event| {
            let (none, how) = (std::ptr::null_mut(), WINEVENT_OUTOFCONTEXT);
            SetWinEventHook(event, event, none, Some(heard), 0, 0, how)
        });
        let looks = SetTimer(std::ptr::null_mut(), 0, LOOKS_EVERY, None);
        while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
            if message.hwnd.is_null() && message.message == WM_TIMER {
                let front = GetForegroundWindow();
                if is_unseen(front) {
                    leave_front(front);
                } else if !front.is_null() {
                    FRONT.set(front);
                }
            } else if message.hwnd.is_null() && message.message == LOOK {
                all_windows().into_iter().for_each(hide_if_new);
            } else if message.hwnd.is_null() && message.message == KEEP {
                let asked = std::mem::take(&mut *held(&ASKED));
                for (window, hides, done) in asked {
                    keep_taken(window, hides);
                    let _ = done.send(());
                }
            } else {
                DispatchMessageW(&message);
            }
        }
        KillTimer(std::ptr::null_mut(), looks);
        for hook in hooks {
            UnhookWinEvent(hook);
        }
    }
}

unsafe extern "system" fn heard(
    _: HWINEVENTHOOK,
    event: u32,
    window: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if object != OBJID_WINDOW || child != CHILDID_SELF as i32 {
        return;
    }
    if event == EVENT_OBJECT_CREATE {
        return hide_if_new(window);
    }
    if kept(window as isize).is_some_and(|it| it.is_hidden) {
        // It gets a button when it is shown and when it comes to the front, though nothing of it is drawn.
        taskbar::ask(window as isize, false);
    }
    if event == EVENT_OBJECT_SHOW {
        return;
    }
    if is_unseen(window) {
        leave_front(window);
    } else {
        FRONT.set(window);
        follow(window);
    }
}

fn hide_if_new(window: HWND) {
    // SAFETY: a plain call.
    if !unsafe { GetWindow(window, GW_OWNER) }.is_null() {
        return;
    }
    let mut kept = held(&KEPT);
    if kept.iter().any(|it| it.window == window as isize) {
        return;
    }
    let pids = {
        let watch = held(&WATCH);
        let is_tab = watch.tabs.contains(&(window as isize));
        if is_tab || !is_mine(&watch) || !watch.classes.contains(&class_of(window)) {
            return;
        }
        watch.pids.clone()
    };
    let pid = pid_of(window);
    // Reading all processes takes longer than a window needs to be seen.
    if !pids.contains(&pid) && from(pid, &pids, &parents()).is_none() {
        return;
    }
    let Some(keeper) = new_keeper(true) else {
        return;
    };
    // It can have been taken meanwhile.
    // SAFETY: plain calls; the keeper is this thread's.
    unsafe {
        if !GetWindow(window, GW_OWNER).is_null() {
            DestroyWindow(hwnd(keeper));
            return;
        }
    }
    belong(window as isize, keeper);
    kept.push(Kept {
        window: window as isize,
        keeper,
        is_hidden: true,
        is_taken: false,
        over: None,
    });
    drop(kept);
    taskbar::ask(window as isize, false);
    leave_front(window);
}

/// Whether this thread is still the one that hides windows.
fn is_mine(watch: &Watch) -> bool {
    // SAFETY: a plain call.
    watch.thread == unsafe { GetCurrentThreadId() }
}

/// Keeps a tab's window, whoever had it, and hides it if asked to.
fn keep_taken(window: isize, hides: bool) {
    let mut all = held(&KEPT);
    if !is_mine(&held(&WATCH)) {
        return;
    }
    let at = all.iter().position(|it| it.window == window);
    let at = match at {
        Some(at) => at,
        None => {
            let Some(keeper) = new_keeper(hides) else {
                return;
            };
            belong(window, keeper);
            all.push(Kept {
                window,
                keeper,
                is_hidden: hides,
                is_taken: true,
                over: None,
            });
            all.len() - 1
        }
    };
    let its = &mut all[at];
    its.is_taken = true;
    if !is_its(its) {
        belong(window, its.keeper);
    }
    if !hides {
        return;
    }
    if !its.is_hidden {
        // SAFETY: a plain call.
        unsafe { cloak(hwnd(its.keeper), true) };
        belong(window, its.keeper);
        its.is_hidden = true;
    }
    taskbar::ask(window, false);
    // SAFETY: a plain call.
    let front = unsafe { GetForegroundWindow() };
    let has = |it: HWND| is_from(it, its.keeper);
    if let Some(over) = its.over.take().filter(|_| has(front) || has(FRONT.get())) {
        FRONT.set(hwnd(over));
    }
    let is_in_front = has(front);
    // Feresa's own thread can wait for these while the front goes to its window.
    drop(all);
    if is_in_front {
        leave_front(front);
    }
}

/// For the thread that hides windows, which takes its messages.
fn new_keeper(is_hidden: bool) -> Option<isize> {
    let class: Vec<u16> = "Static\0".encode_utf16().collect();
    let (quiet, none) = (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, std::ptr::null_mut());
    // SAFETY: the class name outlives the call.
    unsafe {
        let name = class.as_ptr();
        let empty = std::ptr::null();
        let keeper = CreateWindowExW(
            quiet,
            name,
            empty,
            WS_POPUP,
            0,
            0,
            0,
            0,
            none,
            none,
            none,
            empty.cast(),
        );
        if keeper.is_null() {
            return None;
        }
        cloak(keeper, is_hidden);
        Some(keeper as isize)
    }
}

/// Makes `window` one of `keeper`, and drawn or not as that is. Does not wait for its app.
fn belong(window: isize, keeper: isize) {
    // SAFETY: plain calls; Windows checks the handles.
    unsafe {
        SetWindowLongPtrW(hwnd(window), GWLP_HWNDPARENT, keeper);
        part_input(hwnd(keeper), hwnd(window));
    }
}

/// Gives the front back when a hidden window has taken it: what the owner types would go where they see nothing.
fn leave_front(window: HWND) {
    let front = FRONT.get();
    // SAFETY: plain calls; Windows checks the handles.
    unsafe {
        if GetForegroundWindow() != window || front == window {
            return;
        }
        let is_there = IsWindowVisible(front) != 0 && IsIconic(front) == 0;
        let to = if is_there { front } else { GetShellWindow() };
        // `SetForegroundWindow` is refused to a program that is not in front itself.
        SwitchToThisWindow(to, 1);
        if GetForegroundWindow() == window {
            // So is this while the last input was the window's. An empty one of Feresa's own, which neither moves the
            // mouse nor clicks, makes that the last.
            let mut nothing: INPUT = std::mem::zeroed();
            nothing.r#type = INPUT_MOUSE;
            SendInput(1, &nothing, size_of::<INPUT>() as i32);
            SwitchToThisWindow(to, 1);
        }
    }
}

/// Whether Windows draws it, and what it owns.
unsafe fn cloak(window: HWND, is_on: bool) {
    let is_on = i32::from(is_on);
    let long = size_of::<i32>() as u32;
    // SAFETY: the value is as long as it says.
    unsafe { DwmSetWindowAttribute(window, DWMWA_CLOAK as u32, (&raw const is_on).cast(), long) };
}

/// Lets go of a window, drawn again and nobody's.
fn show_again(it: &Kept) {
    let (at, keeper) = (hwnd(it.window), hwnd(it.keeper));
    // SAFETY: plain calls. What a window owns goes along when it closes, so it closes last.
    unsafe {
        // It is only drawn again with the window that owns it.
        SetWindowLongPtrW(at, GWLP_HWNDPARENT, it.keeper);
        cloak(keeper, false);
        SetWindowLongPtrW(at, GWLP_HWNDPARENT, 0);
        PostMessageW(keeper, WM_CLOSE, 0, 0);
    }
}

/// Whether the keeper still has it: a module from before this one can have made it Feresa's own meanwhile.
fn is_its(it: &Kept) -> bool {
    // SAFETY: a plain call.
    unsafe { GetWindow(hwnd(it.window), GW_OWNER) as isize == it.keeper }
}

fn kept(window: isize) -> Option<Kept> {
    let all = held(&KEPT);
    all.iter().find(|it| it.window == window).copied()
}

/// Whether it is hidden, or one that its app opened over a hidden one.
fn is_unseen(window: HWND) -> bool {
    let all = held(&KEPT);
    let mut at = window;
    while !at.is_null() {
        if all.iter().any(|it| it.is_hidden && hwnd(it.window) == at) {
            return true;
        }
        // SAFETY: a plain call.
        at = unsafe { GetWindow(at, GW_OWNER) };
    }
    false
}

/// Has a tab's window kept, and drawn nowhere if `hides`, also once it places itself. Not waited for: its app.
fn keep(window: isize, hides: bool) -> Option<Kept> {
    let is_so = |it: &Kept| it.is_taken && (it.is_hidden || !hides) && is_its(it);
    if let Some(it) = kept(window).filter(is_so) {
        return Some(it);
    }
    let (done, is_done) = channel();
    {
        // The thread is asked to end only after this is let go of, and so gets to it.
        let watch = held(&WATCH);
        if watch.thread == 0 {
            return None;
        }
        held(&ASKED).push((window, hides, done));
        // SAFETY: a plain call.
        if unsafe { PostThreadMessageW(watch.thread, KEEP, 0, 0) } == 0 {
            held(&ASKED).retain(|(it, ..)| *it != window);
        }
    }
    let _ = is_done.recv();
    kept(window)
}

/// Says whether a window is the one to be laid, for `lay` and `park`, which come to it only once its app has answered.
pub fn want(window: isize, is_wanted: bool) {
    let mut tab = held(&TAB);
    if is_wanted {
        tab.wanted = Some(window);
        return;
    }
    tab.wanted.take_if(|it| *it == window);
    tab.laid.take_if(|it| it.window == window);
}

fn is_wanted(window: isize) -> bool {
    held(&TAB).wanted == Some(window)
}

/// Ends the hiding of the wanted window, out of the owner's sight, to be laid `over` Feresa's if that is given.
fn uncover(window: isize, over: Option<isize>) -> Option<Kept> {
    if keep(window, false)?.is_hidden {
        hide(window);
    }
    let mut all = held(&KEPT);
    let its = all.iter_mut().find(|it| it.window == window)?;
    if !is_wanted(window) {
        return None;
    }
    if its.is_hidden {
        // SAFETY: a plain call.
        unsafe { cloak(hwnd(its.keeper), false) };
        belong(window, its.keeper);
        its.is_hidden = false;
        taskbar::ask(window, true);
    }
    its.over = over.or(its.over);
    Some(*its)
}

fn is_always_on_top(window: HWND) -> bool {
    // SAFETY: a plain call.
    unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0 }
}

/// The nearest window above this one that is drawn, if any that is not always on top.
fn above(window: HWND) -> Option<HWND> {
    let mut at = window;
    // Windows can change places meanwhile, and the walk then go round.
    for _ in 0..MOST_WINDOWS {
        // SAFETY: plain calls; the value is as long as it says.
        unsafe {
            at = GetWindow(at, GW_HWNDPREV);
            if at.is_null() || is_always_on_top(at) {
                return None;
            }
            let mut cloaked = 0u32;
            let (into, long) = ((&raw mut cloaked).cast(), size_of::<u32>() as u32);
            DwmGetWindowAttribute(at, DWMWA_CLOAKED as u32, into, long);
            if IsWindowVisible(at) != 0 && cloaked == 0 {
                return Some(at);
            }
        }
    }
    None
}

/// Whether it is the laid window, or one that its app opened over it.
fn is_of(laid: &Laid, window: HWND) -> bool {
    is_from(window, laid.keeper)
}

/// Whether it is the window of this keeper, or one that its app opened over it.
fn is_from(window: HWND, keeper: isize) -> bool {
    let mut at = window;
    while !at.is_null() {
        if at == hwnd(keeper) {
            return true;
        }
        // SAFETY: a plain call.
        at = unsafe { GetWindow(at, GW_OWNER) };
    }
    false
}

/// Places `window` right under `under`, or on top. Asked for and not waited for.
fn stack(window: isize, under: HWND) -> bool {
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
    // SAFETY: Windows checks the handles.
    unsafe { SetWindowPos(hwnd(window), under, 0, 0, 0, 0, flags) != 0 }
}

fn is_over(laid: &Laid, next: Option<HWND>) -> bool {
    is_always_on_top(hwnd(laid.window)) || next.is_some_and(|it| is_of(laid, it))
}

/// Puts the laid window right above Feresa's.
fn raise(laid: &Laid) {
    let next = above(hwnd(laid.over));
    if !is_over(laid, next) && !stack(laid.window, next.unwrap_or(std::ptr::null_mut())) {
        swap(*laid);
    }
}

/// The same without naming any other window: Windows places none beside that of a program run as administrator, and one
/// can move or close before the app comes to it. Waits for the app, so it has a thread of its own.
fn swap(laid: Laid) {
    {
        let mut waiting = held(&SWAPS);
        if waiting.contains(&laid.window) {
            return;
        }
        waiting.push(laid.window);
    }
    std::thread::spawn(move || {
        let (app, over) = (hwnd(laid.window), hwnd(laid.over));
        answers(laid.window);
        let is_laid = || held(&TAB).laid.is_some_and(|it| it.window == laid.window);
        if is_laid() && !is_over(&laid, above(over)) {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            // SAFETY: Windows checks the handles.
            let is_under = unsafe { SetWindowPos(app, over, 0, 0, 0, 0, flags) != 0 };
            if is_under && is_laid() {
                stack(laid.over, app);
            }
        }
        held(&SWAPS).retain(|it| *it != laid.window);
    });
}

/// Puts what is laid above Feresa's window again, should it not be.
pub fn mend() {
    let laid = held(&TAB).laid;
    if let Some(laid) = laid.filter(|it| !is_over(it, above(hwnd(it.over)))) {
        swap(laid);
    }
}

/// Takes Feresa's window along when the owner goes to the app laid over it.
fn follow(front: HWND) {
    let laid = held(&TAB).laid;
    let Some(laid) = laid.filter(|it| is_of(it, front)) else {
        return;
    };
    if !is_over(&laid, above(hwnd(laid.over))) {
        stack(laid.over, hwnd(laid.window));
    }
}

thread_local! {
    /// Feresa's window, once `stand_by` was called for it.
    static STOOD_BY: Cell<Option<isize>> = const { Cell::new(None) };
}

/// Keeps what is laid over Feresa's window above it from now on. For that window's own thread.
pub fn stand_by(over: isize) {
    if STOOD_BY.get() == Some(over) {
        return;
    }
    // SAFETY: `stands_by` lives as long as the program.
    if unsafe { SetWindowSubclass(hwnd(over), Some(stands_by), 0, 0) } != 0 {
        STOOD_BY.set(Some(over));
    }
}

unsafe extern "system" fn stands_by(
    over: HWND,
    what: u32,
    with: WPARAM,
    more: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    let laid = match what {
        WM_WINDOWPOSCHANGING | WM_WINDOWPOSCHANGED => held(&TAB).laid,
        _ => None,
    };
    let laid = laid.filter(|it| hwnd(it.over) == over);
    // SAFETY: with these messages Windows gives a `WINDOWPOS` that may be changed before the first is answered.
    unsafe {
        if let Some(laid) = laid.filter(|_| what == WM_WINDOWPOSCHANGING) {
            let to = &mut *(more as *mut WINDOWPOS);
            // It would stand over the app for a moment, although nothing else covers either.
            if to.flags & SWP_NOZORDER == 0 && to.hwndInsertAfter.is_null() && is_in_front(&laid) {
                to.flags |= SWP_NOZORDER;
            }
        }
        let answer = DefSubclassProc(over, what, with, more);
        if let Some(laid) = laid.filter(|_| what == WM_WINDOWPOSCHANGED) {
            raise(&laid);
        }
        answer
    }
}

/// Whether nothing but the app's own windows stands above Feresa's.
fn is_in_front(laid: &Laid) -> bool {
    let Some(mut at) = above(hwnd(laid.over)) else {
        return false;
    };
    while is_of(laid, at) {
        match above(at) {
            Some(next) => at = next,
            None => return true,
        }
    }
    false
}

/// Windows joins the input of two threads whose windows own one another, and one that hangs would hold up both.
pub(crate) unsafe fn part_input(owner: HWND, window: HWND) {
    // SAFETY: plain calls.
    unsafe {
        let thread = |of: HWND| GetWindowThreadProcessId(of, std::ptr::null_mut());
        AttachThreadInput(thread(owner), thread(window), 0);
    }
}

/// While `is_kept`, no other program can bring its window to the front by itself. Only for the program in front.
pub fn keep_front(is_kept: bool) {
    // SAFETY: a plain call.
    unsafe { LockSetForegroundWindow(if is_kept { LSFW_LOCK } else { LSFW_UNLOCK }) };
}

/// Takes a window in, out of sight and without its frame. Not for the thread of Feresa's window: the app answers only
/// once it has started, and may wait for that thread meanwhile.
pub fn take(window: isize) -> io::Result<()> {
    let at = hwnd(window);
    // SAFETY: plain calls; Windows checks the handle.
    unsafe {
        // One that fills the screen would go back to that size when it is shown again.
        if IsZoomed(at) != 0 || IsIconic(at) != 0 {
            ShowWindow(at, SW_SHOWNOACTIVATE);
        }
        let framed = FRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX;
        let style = GetWindowLongPtrW(at, GWL_STYLE) as u32;
        let bare = (style & !(framed | WS_BORDER | WS_MAXIMIZE)) | WS_POPUP;
        SetWindowLongPtrW(at, GWL_STYLE, bare as isize);
        let keeper = keep(window, true).map(|it| hwnd(it.keeper));
        if keeper.is_none_or(|it| GetWindow(at, GW_OWNER) != it) {
            return Err(io::Error::other("it cannot be kept"));
        }
    }
    Ok(())
}

/// Lets go of a window that lives on without Feresa, whose end would take it along. Does not wait for its app.
pub fn release(window: isize) {
    want(window, false);
    let mut all = held(&KEPT);
    if let Some(at) = all.iter().position(|it| it.window == window) {
        show_again(&all.swap_remove(at));
        taskbar::ask(window, true);
    }
}

/// Whether the owner is in it, or in one that its app opened over it.
pub fn has_front(window: isize) -> bool {
    // SAFETY: a plain call.
    let front = unsafe { GetForegroundWindow() };
    kept(window).is_some_and(|it| is_from(front, it.keeper))
}

/// Whether the owner has typed, clicked or moved the mouse well after something was asked for `waited` ago.
fn went_on(waited: Duration, since_input: Duration) -> bool {
    waited.saturating_sub(LETS_GO_WITHIN) > since_input
}

fn since_input() -> Duration {
    // SAFETY: plain calls; the value says how long it is.
    unsafe {
        let mut last: LASTINPUTINFO = std::mem::zeroed();
        last.cbSize = size_of::<LASTINPUTINFO>() as u32;
        GetLastInputInfo(&mut last);
        Duration::from_millis(GetTickCount().wrapping_sub(last.dwTime).into())
    }
}

/// Hands it the keyboard, which only the program in front can do. An app that was busy since this was `asked` for does
/// not get it once the owner has gone on: they may be typing.
pub fn front(window: isize, asked: Instant) {
    if uncover(window, None).is_some() && !went_on(asked.elapsed(), since_input()) {
        // SAFETY: a plain call.
        unsafe { SetForegroundWindow(hwnd(window)) };
    }
}

unsafe fn place(window: HWND, at: Hole) {
    let quiet = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER;
    // Asked for and not waited for: one that hangs would hold up Feresa.
    let flags = SWP_FRAMECHANGED | quiet | SWP_ASYNCWINDOWPOS;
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

/// Lays it over `area` of what `owner` draws, open at the `holes`, which are counted from the same corner. Nothing
/// is done with one that is no longer wanted.
pub fn lay(window: isize, owner: isize, area: Hole, holes: &[Hole]) {
    let Some(its) = uncover(window, Some(owner)) else {
        return;
    };
    let laid = Laid {
        window,
        keeper: its.keeper,
        over: owner,
    };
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
        // The region was waited for.
        let mut tab = held(&TAB);
        if tab.wanted != Some(laid.window) {
            return;
        }
        tab.laid = Some(laid);
        place(window, at);
    }
    raise(&laid);
}

/// Out of the owner's sight, where it goes on as before.
pub fn park(window: isize) {
    keep(window, true);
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

/// What `park` does that needs no answer from the app. Returns once the app has heard of it.
pub fn park_hanging(window: isize) {
    keep(window, true);
    hide(window);
}

/// Moves it out of the owner's sight at once, also while its app hangs. Returns once the app has heard of it.
fn hide(window: isize) {
    // Windows moves it before it tells the app, as long as it need not ask it first.
    let unasked = SWP_NOSENDCHANGING | SWP_NOSIZE;
    let flags = unasked | SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER;
    let (x, y) = (OUT_OF_SIGHT, OUT_OF_SIGHT);
    // SAFETY: a plain call.
    unsafe { SetWindowPos(hwnd(window), std::ptr::null_mut(), x, y, 0, 0, flags) };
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
    use std::io::{BufRead, BufReader, Lines, Write};
    use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
    use std::sync::{Mutex, OnceLock};

    use feresa_testing::{pause_blocking, until_blocking};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        INPUT_KEYBOARD, KEYEVENTF_KEYUP, SetActiveWindow,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, HWND_BOTTOM, HWND_TOP, PM_REMOVE, PostQuitMessage, RegisterClassW, SW_HIDE,
        SW_SHOWMINNOACTIVE, SW_SHOWNA, TranslateMessage, WM_DESTROY, WM_SETFOCUS, WNDCLASSW,
        WS_OVERLAPPEDWINDOW, WS_VISIBLE,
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
        window_of(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, class, style)
    }

    fn window_of(more: u32, class: &str, style: u32) -> isize {
        let class = wide(class);
        let none = std::ptr::null_mut();
        let at = OUT_OF_SIGHT - 5_000;
        // SAFETY: the class name outlives the call.
        let made = unsafe {
            CreateWindowExW(
                more,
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

    /// Windows has one front and one order for all, and the thread that hides is one too.
    static ALONE: Mutex<()> = Mutex::new(());
    const DO: u32 = WM_APP + 7;
    type Job = Box<dyn FnOnce(HWND) + Send>;

    unsafe extern "system" fn does(at: HWND, what: u32, with: WPARAM, more: LPARAM) -> LRESULT {
        if what == DO {
            // SAFETY: only `ask` sends it, with a job that nobody else has.
            let job = unsafe { Box::from_raw(with as *mut Job) };
            job(at);
            return 0;
        }
        // SAFETY: what Windows gave is passed on.
        unsafe { DefWindowProcW(at, what, with, more) }
    }

    /// Has the thread of a window made by `doer` do `job` in its turn; what comes back hears of its end.
    fn ask(window: isize, job: impl FnOnce(HWND) + Send + 'static) -> Receiver<()> {
        let (done, is_done) = channel();
        let job: Job = Box::new(move |at| {
            job(at);
            let _ = done.send(());
        });
        let job = Box::into_raw(Box::new(job));
        // SAFETY: `does` takes the job over.
        assert_ne!(
            unsafe { PostMessageW(hwnd(window), DO, job as WPARAM, 0) },
            0
        );
        is_done
    }

    fn doer() -> isize {
        const DOER: &str = "FeresaDoer";
        let name = wide(DOER);
        // SAFETY: the name outlives the registration.
        unsafe {
            let mut kind: WNDCLASSW = std::mem::zeroed();
            kind.lpfnWndProc = Some(does);
            kind.hInstance = GetModuleHandleW(std::ptr::null());
            kind.lpszClassName = name.as_ptr();
            RegisterClassW(&kind);
        }
        window(DOER, WS_OVERLAPPEDWINDOW | WS_VISIBLE)
    }

    /// Whatever Windows does to Feresa's window, it must not wait for the app that is laid over it or hidden.
    #[test]
    fn feresas_window_never_waits_for_an_app_that_hangs() {
        let _alone = held(&ALONE);
        fn to(window: HWND, under: HWND) {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            // SAFETY: a plain call.
            unsafe { SetWindowPos(window, under, 0, 0, 0, 0, flags) };
        }
        fn show(window: HWND, how: i32) {
            // SAFETY: a plain call.
            unsafe { ShowWindow(window, how) };
        }
        fn activate(window: HWND) {
            // SAFETY: a plain call; another program stays in front.
            unsafe { SetActiveWindow(window) };
        }
        type Deed = (&'static str, fn(HWND));
        let deeds: [Deed; 7] = [
            ("lowered", |it| to(it, HWND_BOTTOM)),
            ("raised", |it| to(it, HWND_TOP)),
            ("activated", activate),
            ("minimised", |it| show(it, SW_SHOWMINNOACTIVE)),
            ("restored", |it| show(it, SW_SHOWNOACTIVATE)),
            ("hidden", |it| show(it, SW_HIDE)),
            ("shown", |it| show(it, SW_SHOWNA)),
        ];
        let me = std::process::id();
        let (feresa, app) = (in_a_thread(doer), in_a_thread(doer));
        hide_new(&[me], &[], &[]);
        take(app).unwrap();
        let area = Hole {
            x: 0,
            y: 0,
            width: 300,
            height: 200,
            radius: 0,
        };
        let over = feresa;
        ask(feresa, move |_| stand_by(over)).recv().unwrap();
        let is_over = || {
            mend();
            let next = above(hwnd(feresa));
            next.is_some_and(|next| next == hwnd(app))
        };
        want(app, true);
        for is_laid in [true, false] {
            match is_laid {
                true => lay(app, feresa, area, &[]),
                false => park(app),
            }
            for (what, deed) in deeds {
                if is_laid {
                    until_blocking("the app to be over Feresa", is_over);
                }
                let (goes_on, waits) = channel::<()>();
                let (hangs, is_hanging) = channel();
                let held_up = ask(app, move |_| {
                    hangs.send(()).unwrap();
                    let _ = waits.recv();
                });
                is_hanging.recv().unwrap();
                let done = ask(feresa, deed);
                let answer = done.recv_timeout(Duration::from_secs(10));
                assert!(
                    answer.is_ok(),
                    "being {what} waits for an app that hangs, laid: {is_laid}"
                );
                assert!(held_up.try_recv().is_err(), "the app hung meanwhile");
                drop(goes_on);
                held_up.recv().unwrap();
            }
        }

        // The app comes in front of all, and takes Feresa along from behind the others.
        lay(app, feresa, area, &[]);
        until_blocking("the app to be over Feresa", is_over);
        let other = in_a_thread(|| window("Static", WS_POPUP | WS_VISIBLE));
        let raised = ask(app, |it| to(it, HWND_TOP));
        raised.recv().unwrap();
        until_blocking("another to be between", || {
            stack(other, hwnd(app));
            above(hwnd(feresa)) != Some(hwnd(app))
        });
        until_blocking("Feresa to come along", || {
            follow(hwnd(app));
            above(hwnd(feresa)) == Some(hwnd(app))
        });

        // Another tab is asked for and left again before its app answers.
        let slow = in_a_thread(doer);
        take(slow).unwrap();
        park(slow);
        let (goes_on, waits) = channel::<()>();
        let (hangs, is_hanging) = channel();
        ask(slow, move |_| {
            hangs.send(()).unwrap();
            let _ = waits.recv();
        });
        is_hanging.recv().unwrap();
        want(slow, true);
        let late = std::thread::spawn(move || lay(slow, feresa, area, &[]));
        want(slow, false);
        want(app, true);
        lay(app, feresa, area, &[]);
        drop(goes_on);
        late.join().unwrap();
        let laid = held(&TAB).laid.map(|it| it.window);
        assert_eq!(laid, Some(app), "one that was left is not laid");
        assert!(kept(slow).unwrap().is_hidden);
        until_blocking("the app to be over Feresa still", is_over);

        // An older module leaves its windows to Feresa's own, and the next one keeps them again.
        let owner_of = |window| unsafe { GetWindow(hwnd(window), GW_OWNER) } as isize;
        rest();
        assert_eq!(owner_of(app), 0);
        // SAFETY: a plain call.
        unsafe { SetWindowLongPtrW(hwnd(app), GWLP_HWNDPARENT, feresa) };
        hide_new(&[me], &["FeresaDoer".into()], &[app, slow]);
        want(app, true);
        lay(app, feresa, area, &[]);
        let keeper = kept(app).unwrap().keeper;
        assert_eq!(owner_of(app), keeper);
        assert!(!kept(app).unwrap().is_hidden);
        // SAFETY: a plain call.
        unsafe { SetWindowLongPtrW(hwnd(app), GWLP_HWNDPARENT, feresa) };
        lay(app, feresa, area, &[]);
        assert_eq!(
            owner_of(app),
            keeper,
            "one that was taken back is kept again"
        );

        close(app);
        close(slow);
        until_blocking("the apps to be gone", || !exists(app) && !exists(slow));
        hide_new(&[], &[], &[]);
        close(feresa);
        close(other);
    }

    #[test]
    fn an_apps_window_is_taken_laid_worked_in_and_closed() {
        let _alone = held(&ALONE);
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

        hide_new(&[me], &[], &[]);
        take(app).unwrap();
        // SAFETY: a plain call.
        let style = unsafe { GetWindowLongPtrW(hwnd(app), GWL_STYLE) } as u32;
        assert_eq!(style & (WS_CAPTION | WS_THICKFRAME), 0);
        assert!(!found().unwrap().is_framed);
        let (left, top, ..) = place_of(owner);
        let area = Hole {
            x: 40,
            y: 30,
            width: 500,
            height: 300,
            radius: 0,
        };
        want(app, true);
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
        until_blocking("it to be gone", || !exists(app));
        hide_new(&[], &[], &[]);
    }

    #[test]
    fn a_window_that_is_new_or_hangs_is_hidden_before_its_app_answers() {
        let _alone = held(&ALONE);
        const NEW: &str = "FeresaNewApp";
        fn make() -> isize {
            let name = wide(NEW);
            // SAFETY: the name outlives the registration.
            unsafe {
                let mut kind: WNDCLASSW = std::mem::zeroed();
                kind.lpfnWndProc = Some(DefWindowProcW);
                kind.hInstance = GetModuleHandleW(std::ptr::null());
                kind.lpszClassName = name.as_ptr();
                RegisterClassW(&kind);
            }
            window(NEW, WS_POPUP | WS_VISIBLE)
        }
        let is_cloaked = |window| {
            let mut how = 0u32;
            let (at, long) = ((&raw mut how).cast(), size_of::<u32>() as u32);
            // SAFETY: the value is as long as it says.
            unsafe { DwmGetWindowAttribute(hwnd(window), DWMWA_CLOAKED as u32, at, long) };
            how != 0
        };
        // Neither takes a message before it is let go, as an app that starts or hangs.
        let hangs = |goes_on: std::sync::mpsc::Receiver<()>| {
            let (made, is_made) = channel();
            std::thread::spawn(move || {
                made.send(make()).unwrap();
                let _ = goes_on.recv();
                // SAFETY: the loop ends with the test.
                unsafe {
                    let mut message: MSG = std::mem::zeroed();
                    while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                        DispatchMessageW(&message);
                    }
                }
            });
            is_made.recv().unwrap()
        };
        let owned_by = |window| unsafe { GetWindow(hwnd(window), GW_OWNER) } as isize;
        let me = std::process::id();
        let owner = in_a_thread(|| window("Static", WS_POPUP));
        let ((goes_on, early_waits), (late_goes_on, late_waits)) = (channel(), channel());
        let early = hangs(early_waits);
        assert!(!is_cloaked(early));

        hide_new(&[me], &[NEW.into()], &[]);
        until_blocking("one that was there to be hidden", || is_cloaked(early));
        // Windows asks a window of this very program for its title.
        drop(goes_on);
        let found = windows_of(&[me], owner);
        assert!(found.iter().any(|it| it.window == early as i64));
        let late = hangs(late_waits);
        until_blocking("a new one to be hidden", || is_cloaked(late));
        assert!(!is_cloaked(owner), "one of another class is let be");

        let moves = std::thread::spawn(move || hide(late));
        let away = (OUT_OF_SIGHT, OUT_OF_SIGHT);
        let is_away = |window| (place_of(window).0, place_of(window).1) == away;
        until_blocking("one that hangs to be moved", || is_away(late));
        assert!(!moves.is_finished(), "it has not answered");

        take(early).unwrap();
        let keeper = owned_by(early);
        assert_ne!(keeper, owner);
        assert!(is_cloaked(early), "a taken one may still place itself");
        let area = Hole {
            x: 0,
            y: 0,
            width: 300,
            height: 200,
            radius: 0,
        };
        want(early, true);
        lay(early, owner, area, &[]);
        assert!(!is_cloaked(early));
        assert_eq!(owned_by(early), keeper);

        // What an app opens over its window goes out of sight and comes back with it.
        let popup = in_a_thread(|| window("Static", WS_POPUP | WS_VISIBLE));
        // SAFETY: a plain call.
        unsafe { SetWindowLongPtrW(hwnd(popup), GWLP_HWNDPARENT, early) };
        assert!(!is_cloaked(popup));
        for _ in 0..2 {
            park(early);
            assert!(is_cloaked(early), "it may place itself behind another tab");
            assert!(is_cloaked(popup));
            assert!(is_unseen(hwnd(popup)), "it may not have the keyboard");
            assert_eq!(owned_by(early), keeper);
            lay(early, owner, area, &[]);
            assert!(!is_cloaked(early));
            assert!(!is_unseen(hwnd(popup)));
            assert!(!is_cloaked(popup));
            assert_eq!(owned_by(early), keeper);
        }

        park(early);
        hide_new(&[], &[], &[]);
        assert!(!is_cloaked(late));
        assert_eq!(owned_by(late), 0);
        assert!(
            is_cloaked(early),
            "a tab's stays while its program is not told of"
        );
        release(early);
        assert!(!is_cloaked(early));
        assert_eq!(owned_by(early), 0);
        hide_new(&[], &[], &[]);
        drop(late_goes_on);
        moves.join().unwrap();
    }

    /// Set by CI. These windows would take the keyboard of whoever works at the PC.
    const MAY_SHOW: &str = "FERESA_TEST_WINDOWS";
    const IS_PROGRAM: &str = "FERESA_TEST_IS_APP";
    const FRONTS: &str = "FeresaFrontApp";

    /// Another program with a window beyond every screen, which takes the front at each line it reads.
    struct Program {
        child: Child,
        lines: ChildStdin,
        said: Lines<BufReader<ChildStdout>>,
    }

    impl Program {
        fn start() -> Program {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "--nocapture"])
                .arg("app_window::tests::the_program_that_takes_the_front")
                .env(IS_PROGRAM, "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            Program {
                lines: child.stdin.take().unwrap(),
                said: BufReader::new(child.stdout.take().unwrap()).lines(),
                child,
            }
        }

        fn asked(&mut self, what: &str) -> isize {
            writeln!(self.lines, "{what}").unwrap();
            let mut said = self.said.by_ref().map(Result::unwrap);
            let window = said.find_map(|line| line.strip_prefix("done: ").map(str::to_owned));
            window.expect("the program ended").parse().unwrap()
        }

        /// Its window, which was in front when this returns, however short.
        fn take_front(&mut self) -> isize {
            self.asked("front")
        }

        /// Presses a key that no keyboard has. From then on Windows lets hardly any other program take the front.
        fn types(&mut self) {
            self.asked("type");
        }
    }

    impl Drop for Program {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    static HAS_KEYBOARD: AtomicBool = AtomicBool::new(false);
    static TYPED: AtomicBool = AtomicBool::new(false);
    const NO_KEY: u16 = 0xe8;

    fn press(key: u16) {
        // SAFETY: plain data, given with its length.
        unsafe {
            for how in [0, KEYEVENTF_KEYUP] {
                let mut input: INPUT = std::mem::zeroed();
                input.r#type = INPUT_KEYBOARD;
                input.Anonymous.ki.wVk = key;
                input.Anonymous.ki.dwFlags = how;
                SendInput(1, &input, size_of::<INPUT>() as i32);
            }
        }
    }

    unsafe extern "system" fn notes(at: HWND, what: u32, with: WPARAM, more: LPARAM) -> LRESULT {
        if what == WM_SETFOCUS {
            HAS_KEYBOARD.store(true, Ordering::SeqCst);
        }
        if what == WM_KEYDOWN && with == usize::from(NO_KEY) {
            TYPED.store(true, Ordering::SeqCst);
        }
        // SAFETY: what Windows gave is passed on.
        unsafe { DefWindowProcW(at, what, with, more) }
    }

    fn is_front(window: isize) -> bool {
        // SAFETY: a plain call.
        unsafe { GetForegroundWindow() == hwnd(window) }
    }

    #[test]
    fn the_program_that_takes_the_front() {
        if std::env::var_os(IS_PROGRAM).is_none() {
            return;
        }
        let (send, asked) = channel();
        std::thread::spawn(move || {
            for line in io::stdin().lines() {
                let _ = send.send(line);
            }
        });
        let class = wide(FRONTS);
        let at = OUT_OF_SIGHT - 5_000;
        let none = std::ptr::null_mut();
        // SAFETY: the class name outlives the calls, and the window is this thread's.
        let window = unsafe {
            let mut kind: WNDCLASSW = std::mem::zeroed();
            kind.lpfnWndProc = Some(notes);
            kind.hInstance = GetModuleHandleW(std::ptr::null());
            kind.lpszClassName = class.as_ptr();
            assert_ne!(RegisterClassW(&kind), 0);
            CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                WS_OVERLAPPEDWINDOW,
                at,
                at,
                640,
                480,
                none,
                none,
                kind.hInstance,
                std::ptr::null(),
            )
        };
        let take_messages = || {
            // SAFETY: as above.
            unsafe {
                let mut message: MSG = std::mem::zeroed();
                while PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&message);
                }
            }
        };
        loop {
            match asked.recv_timeout(Duration::from_millis(5)) {
                Ok(line) => {
                    let line = line.unwrap();
                    if line == "hang" {
                        writeln!(io::stdout(), "\ndone: {}", window as isize).unwrap();
                        // Until it is asked for anything else.
                        let _ = asked.recv();
                        writeln!(io::stdout(), "\ndone: {}", window as isize).unwrap();
                        continue;
                    }
                    let types = line == "type";
                    until_blocking("the window to have the keyboard", || {
                        if types {
                            press(NO_KEY);
                            take_messages();
                            return TYPED.swap(false, Ordering::SeqCst);
                        }
                        take_messages();
                        // SAFETY: plain calls.
                        unsafe {
                            ShowWindow(window, SW_SHOWNA);
                            // Windows gives the front to one that shares the input of the program in front.
                            let front = GetForegroundWindow();
                            let its = GetWindowThreadProcessId(front, std::ptr::null_mut());
                            let me = GetCurrentThreadId();
                            let is_joined = AttachThreadInput(me, its, 1) != 0;
                            HAS_KEYBOARD.store(false, Ordering::SeqCst);
                            SetForegroundWindow(window);
                            if is_joined {
                                AttachThreadInput(me, its, 0);
                            }
                        }
                        // It can have lost it again by now.
                        HAS_KEYBOARD.load(Ordering::SeqCst)
                    });
                    // Past the capture of the test's output, whose own words may stand before it.
                    writeln!(io::stdout(), "\ndone: {}", window as isize).unwrap();
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            take_messages();
        }
    }

    fn may_take_front(test: &str) -> bool {
        let may = std::env::var_os(MAY_SHOW).is_some();
        if !may {
            assert!(std::env::var_os("CI").is_none(), "CI has to set {MAY_SHOW}");
            // Past the capture, which hides the words of a test that passes.
            let said = format!("NOT RUN: {test} takes the front");
            writeln!(io::stderr(), "{said}; only CI sets {MAY_SHOW}").unwrap();
        }
        may
    }

    #[test]
    fn a_hidden_window_never_keeps_the_keyboard() {
        if !may_take_front("a_hidden_window_never_keeps_the_keyboard") {
            return;
        }
        let _alone = held(&ALONE);
        let (mut owners, mut game) = (Program::start(), Program::start());
        let games = game.take_front();
        pause_blocking(
            Duration::from_millis(300),
            "nothing gives the front back yet, however long it takes",
        );
        assert!(is_front(games), "it does not take the front at all");

        let owners_window = owners.take_front();
        until_blocking("the owner's window in front", || is_front(owners_window));
        hide_new(&[game.child.id()], &[FRONTS.into()], &[]);
        until_blocking("the game to be hidden", || kept(games).is_some());
        // Again as games do, which Windows does not always tell of.
        for _ in 0..5 {
            owners.types();
            game.take_front();
            until_blocking("the front to be the owner's again", || {
                is_front(owners_window)
            });
        }
        hide_new(&[], &[], &[]);
    }

    #[test]
    fn a_window_that_leaves_its_tab_gives_the_keyboard_to_feresas() {
        if !may_take_front("a_window_that_leaves_its_tab_gives_the_keyboard_to_feresas") {
            return;
        }
        let _alone = held(&ALONE);
        let (mut others, mut game) = (Program::start(), Program::start());
        // Windows lets a program bring its own window to the front sooner than that of another.
        let over = in_a_thread(|| window_of(0, "Static", WS_OVERLAPPEDWINDOW | WS_VISIBLE));
        let games = game.take_front();
        hide_new(&[game.child.id()], &[FRONTS.into()], &[]);
        take(games).unwrap();
        let area = Hole {
            x: 0,
            y: 0,
            width: 300,
            height: 200,
            radius: 0,
        };
        for hangs in [false, true] {
            want(games, true);
            lay(games, over, area, &[]);
            // The owner comes to the game from another program, which is not to have the keyboard after it.
            let other = others.take_front();
            until_blocking("another program in front", || is_front(other));
            game.take_front();
            pause_blocking(
                Duration::from_millis(300),
                "a game in its tab keeps the front, however long it is looked at",
            );
            assert!(is_front(games) && has_front(games), "it lost the front");
            game.types();
            if hangs {
                game.asked("hang");
            }
            want(games, false);
            match hangs {
                // Returns only once the app has heard of it.
                true => drop(std::thread::spawn(move || park_hanging(games))),
                false => park(games),
            }
            until_blocking("the front to be Feresa's", || is_front(over));
            assert!(!has_front(games));
            if !hangs {
                want(games, true);
                lay(games, over, area, &[]);
                front(games, Instant::now());
                until_blocking("the game to have it back", || is_front(games));
            }
        }
        game.asked("go on");
        release(games);
        hide_new(&[], &[], &[]);
        close(over);
    }

    #[test]
    fn a_busy_app_gets_no_keyboard_once_the_owner_has_gone_on() {
        let ms = Duration::from_millis;
        assert!(!went_on(ms(5), ms(5)), "asked for by a click");
        assert!(!went_on(ms(90), ms(10)), "the key is let go of");
        assert!(!went_on(ms(2_000), ms(1_950)), "nothing was done since");
        assert!(went_on(ms(2_000), ms(100)), "typed meanwhile");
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
