//! Keeps what a chat's programs open off the owner's screen: a new window of theirs goes behind all
//! others, and one that takes the front gives it back to the window the owner was in. The owner can
//! still bring it up at any time.
//!
//! Windows tells of a window only once it is there, so it can be seen for a moment.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT};
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_LBUTTON, VK_LWIN, VK_MBUTTON, VK_MENU, VK_RBUTTON, VK_RWIN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, DispatchMessageW, EVENT_OBJECT_SHOW, EVENT_SYSTEM_FOREGROUND, EnumWindows,
    GA_ROOT, GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow, GetShellWindow,
    GetWindowThreadProcessId, HWND_BOTTOM, IsHungAppWindow, IsIconic, IsWindow, IsWindowVisible,
    MSG, MsgWaitForMultipleObjects, OBJID_WINDOW, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
    SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetForegroundWindow, SetWindowPos,
    WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WindowFromPoint,
};

use crate::load::Family;
use crate::load::tree::Process;

/// How long a new window is kept behind. After that a program may bring its window up, as one that
/// the owner allowed to does.
/// A busy machine takes longer than that over a test.
const KEPT_FOR: Duration = Duration::from_secs(if cfg!(test) { 60 } else { 10 });
/// Nobody can have seen and picked a window sooner than this.
const PICKED_AFTER: Duration = Duration::from_millis(300);
/// Some programs take the front again without Windows telling of it.
const LOOK_EVERY: Duration = Duration::from_millis(250);
const TIDY_EVERY: Duration = Duration::from_secs(30);
/// The taskbar, its previews and what Alt+Tab shows, of Windows 10 and 11.
const SWITCHERS: [&str; 9] = [
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "TaskListThumbnailWnd",
    "TaskSwitcherWnd",
    "MultitaskingViewFrame",
    "ForegroundStaging",
    "XamlExplorerHostIslandWindow",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
];

#[derive(Default)]
struct Shared {
    families: Vec<Weak<Family>>,
    running: bool,
    /// Windows tells of windows by now.
    #[cfg(test)]
    hears: bool,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    families: Vec::new(),
    running: false,
    #[cfg(test)]
    hears: false,
});

fn shared() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// From here on, for as long as the family's agent runs.
pub(super) fn keep(family: &Arc<Family>) {
    let mut shared = shared();
    shared.families.push(Arc::downgrade(family));
    if shared.running {
        return;
    }
    #[cfg(test)]
    {
        shared.hears = false;
    }
    let thread = std::thread::Builder::new().name("windows".into());
    match thread.spawn(hear) {
        Ok(_) => shared.running = true,
        Err(err) => tracing::warn!("windows of programs may take the front: {err}"),
    }
}

/// Whether an agent is left; if not, the next `keep` starts a new thread.
fn goes_on() -> bool {
    let mut shared = shared();
    shared
        .families
        .retain(|it| it.upgrade().is_some_and(|it| !it.ended()));
    shared.running = !shared.families.is_empty();
    shared.running
}

/// What the owner did when a window came to the front.
#[derive(Clone, Copy)]
struct Look {
    /// Since the window was first seen.
    age: Duration,
    /// The owner was in another window of the same program.
    from_its_own: bool,
    /// The front was the taskbar or Alt+Tab.
    from_switcher: bool,
    /// The mouse is over this window or the taskbar, and was pressed since the window was there.
    clicked: bool,
    /// Alt or the Windows key is down.
    switching: bool,
}

/// Whether it was the owner who brought the window up.
fn picked(look: Look) -> bool {
    look.from_its_own
        || (look.age >= PICKED_AFTER && (look.from_switcher || look.clicked || look.switching))
}

struct Window {
    process: u32,
    since: Instant,
    /// The owner has it, or it was there before.
    free: bool,
}

impl Window {
    fn kept(&self) -> bool {
        !self.free && self.since.elapsed() < KEPT_FOR
    }
}

struct Guard {
    /// The chats' own, and all that were there at the start.
    windows: HashMap<HWND, Window>,
    /// The last in front, but for the ones sent back.
    before: HWND,
    /// The same without the taskbar and Alt+Tab: where the owner was.
    home: HWND,
}

impl Guard {
    fn new() -> Guard {
        // SAFETY: takes nothing.
        let front = unsafe { GetForegroundWindow() };
        let old = |process| Window {
            process,
            since: Instant::now(),
            free: true,
        };
        Guard {
            windows: all_shown()
                .into_iter()
                .map(|it| (it, old(process_of(it))))
                .collect(),
            before: front,
            home: front,
        }
    }

    /// The window, if it is a chat's.
    fn known(&mut self, window: HWND) -> Option<&mut Window> {
        let process = process_of(window);
        // A window's number can pass to another one.
        let known = |it: &Window| it.process == process;
        if !self.windows.get(&window).is_some_and(known) {
            self.windows.remove(&window);
            if !is_of_a_chat(process) {
                return None;
            }
            // What was pressed until now is not for it.
            was_pressed();
            self.windows.insert(
                window,
                Window {
                    process,
                    since: Instant::now(),
                    free: process == process_of(self.home),
                },
            );
        }
        self.windows.get_mut(&window)
    }

    fn shown(&mut self, window: HWND) {
        if self.known(window).is_some_and(|it| it.kept()) {
            put_behind(window);
        }
    }

    fn came_to_front(&mut self, window: HWND) {
        let (before, home) = (self.before, self.home);
        if let Some(it) = self.known(window)
            && it.kept()
        {
            let look = Look {
                age: it.since.elapsed(),
                from_its_own: it.process == process_of(home),
                from_switcher: is_switcher(before),
                clicked: was_pressed() && is_under_mouse(window),
                switching: is_down(&[VK_MENU, VK_LWIN, VK_RWIN]),
            };
            if !picked(look) {
                let process = it.process;
                self.before = home;
                let to = home_or_desktop(home);
                let given = bring_to_front(to);
                put_behind(window);
                tracing::info!(process, given, "a chat's program took the front");
                return;
            }
            it.free = true;
        }
        self.before = window;
        if !is_switcher(window) {
            self.home = window;
        }
    }

    fn look(&mut self) {
        // SAFETY: takes nothing.
        let front = unsafe { GetForegroundWindow() };
        if self.windows.get(&front).is_some_and(Window::kept) {
            self.came_to_front(front);
        }
    }

    fn tidy(&mut self) {
        // SAFETY: any number may be asked about.
        self.windows.retain(|it, _| unsafe { IsWindow(*it) } != 0);
    }
}

thread_local! {
    /// Told by Windows and not looked at yet. What is done about one can bring the next.
    static TOLD: RefCell<Vec<(u32, HWND)>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "system" fn told(
    _: HWINEVENTHOOK,
    event: u32,
    window: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if object == OBJID_WINDOW && child == CHILDID_SELF as i32 && !window.is_null() {
        TOLD.with_borrow_mut(|it| it.push((event, window)));
    }
}

fn hear() {
    let listen = |event| {
        let how = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        // SAFETY: `told` lives as long as the program, and is called on this thread only.
        unsafe { SetWinEventHook(event, event, ptr::null_mut(), Some(told), 0, 0, how) }
    };
    let hooks = [EVENT_OBJECT_SHOW, EVENT_SYSTEM_FOREGROUND].map(listen);
    if hooks.iter().any(|it| it.is_null()) {
        tracing::warn!("windows of programs may take the front: Windows does not tell of them");
    }
    let mut guard = Guard::new();
    #[cfg(test)]
    {
        shared().hears = true;
    }
    let mut tidied = Instant::now();
    loop {
        let wait = match guard.windows.values().any(Window::kept) {
            true => LOOK_EVERY,
            false => TIDY_EVERY,
        };
        // SAFETY: waits for no handles, only for this thread's messages.
        unsafe {
            MsgWaitForMultipleObjects(0, ptr::null(), 0, wait.as_millis() as u32, QS_ALLINPUT);
        }
        let mut message = MSG::default();
        // SAFETY: `message` is live; this is where Windows calls `told`.
        while unsafe { PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
            // SAFETY: as above.
            unsafe { DispatchMessageW(&message) };
        }
        for (event, window) in TOLD.take() {
            if !is_whole_and_shown(window) {
                continue;
            }
            match event {
                EVENT_SYSTEM_FOREGROUND => guard.came_to_front(window),
                _ => guard.shown(window),
            }
        }
        guard.look();
        if tidied.elapsed() >= TIDY_EVERY {
            tidied = Instant::now();
            guard.tidy();
            if !goes_on() {
                break;
            }
        }
    }
    for hook in hooks {
        // SAFETY: made on this thread; Windows takes a null for one that is not there.
        unsafe { UnhookWinEvent(hook) };
    }
}

fn is_of_a_chat(process: u32) -> bool {
    let Some(process) = Process::open(process) else {
        return false;
    };
    let shared = shared();
    let mut families = shared.families.iter().filter_map(Weak::upgrade);
    families.any(|it| it.holds(&process))
}

fn all_shown() -> Vec<HWND> {
    unsafe extern "system" fn add(window: HWND, to: LPARAM) -> i32 {
        // SAFETY: `to` is the list below, which lives through the call.
        let list = unsafe { &mut *(to as *mut Vec<HWND>) };
        list.push(window);
        1
    }
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: `add` runs only during the call, with this list.
    unsafe { EnumWindows(Some(add), &raw mut all as LPARAM) };
    all.retain(|it| is_whole_and_shown(*it));
    all
}

/// Not a part of another window, such as a button.
fn is_whole_and_shown(window: HWND) -> bool {
    // SAFETY: any number may be asked about.
    unsafe { GetAncestor(window, GA_ROOT) == window && IsWindowVisible(window) != 0 }
}

/// 0 when the window is gone.
fn process_of(window: HWND) -> u32 {
    let mut process = 0;
    // SAFETY: the out pointer is live; any number may be asked about.
    unsafe { GetWindowThreadProcessId(window, &mut process) };
    process
}

fn is_switcher(window: HWND) -> bool {
    let mut name = [0; 64];
    // SAFETY: `name` is given with its length.
    let length = unsafe { GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) };
    let name = String::from_utf16_lossy(&name[..length.max(0) as usize]);
    SWITCHERS.contains(&name.as_str())
}

fn is_under_mouse(window: HWND) -> bool {
    let mut at = POINT::default();
    // SAFETY: the out pointer is live, and the found window may be none.
    let under = unsafe {
        if GetCursorPos(&mut at) == 0 {
            return false;
        }
        GetAncestor(WindowFromPoint(at), GA_ROOT)
    };
    under == window || is_switcher(under)
}

/// Whether a mouse button is down, or was since this was last asked.
fn was_pressed() -> bool {
    let buttons = [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON];
    // SAFETY: takes a key's number only. Each is asked, as asking is what forgets a press.
    buttons.map(|it| unsafe { GetAsyncKeyState(it.into()) } != 0) != [false; 3]
}

fn is_down(keys: &[u16]) -> bool {
    // SAFETY: takes a key's number only.
    keys.iter()
        .any(|it| unsafe { GetAsyncKeyState((*it).into()) } < 0)
}

fn home_or_desktop(home: HWND) -> HWND {
    // SAFETY: any number may be asked about.
    unsafe {
        if IsWindowVisible(home) != 0 && IsIconic(home) == 0 {
            home
        } else {
            GetShellWindow()
        }
    }
}

/// Windows lets only the program in front give the front away, so this thread joins that one's
/// input for the moment.
fn bring_to_front(window: HWND) -> bool {
    // SAFETY: the windows may be gone, which these answer with 0; what is joined is taken apart.
    unsafe {
        let own = GetCurrentThreadId();
        let front = GetForegroundWindow();
        let other = GetWindowThreadProcessId(front, ptr::null_mut());
        // One that hangs would hold this thread too.
        let joined = other != 0
            && other != own
            && IsHungAppWindow(front) == 0
            && AttachThreadInput(own, other, 1) != 0;
        let done = SetForegroundWindow(window) != 0;
        if joined {
            AttachThreadInput(own, other, 0);
        }
        done
    }
}

/// Without waiting for its program, which may be busy starting.
fn put_behind(window: HWND) {
    let how = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
    // SAFETY: the window may be gone, which is an error that changes nothing.
    unsafe { SetWindowPos(window, HWND_BOTTOM, 0, 0, 0, 0, how) };
}

#[cfg(test)]
mod tests;
