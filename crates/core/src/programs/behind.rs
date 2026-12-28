//! Keeps what a chat's programs open off the owner's screen: a new window of theirs goes behind all
//! others, a command window down to the taskbar, and one that takes the front gives it back to the
//! window the owner was in. The owner can still bring it up at any time.
//!
//! Windows tells of a window only once it is there, so it can be seen for a moment.
//!
//! With Windows Terminal as the default terminal a command window is Terminal's, whose process no
//! chat started. The hidden window that each console has there belongs to the program inside, and is
//! tied to Terminal's window only a moment after that one took the front.
//!
//! Terminal can also be set to open a new console as a tab in a window it has, and then brings that
//! one to the front. It may be the owner's, so only the front is given back.
//!
//! What a chat's program has Windows start, through Explorer, WMI or a task, comes from Windows.
//! Nothing says who asked for it, so it is taken for the chat's when one of its programs has just
//! asked Windows for one, or was gone too soon to tell, and the owner was not where they open
//! programs themselves.

use std::cell::{Cell, RefCell};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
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
    FindWindowExW, GA_ROOT, GA_ROOTOWNER, GetAncestor, GetClassNameW, GetCursorPos,
    GetForegroundWindow, GetShellWindow, GetWindowThreadProcessId, HWND_BOTTOM, IsHungAppWindow,
    IsIconic, IsWindow, IsWindowVisible, MSG, MsgWaitForMultipleObjects, OBJID_WINDOW, PM_REMOVE,
    PeekMessageW, QS_ALLINPUT, SMTO_ABORTIFHUNG, SMTO_BLOCK, SW_SHOWMINNOACTIVE,
    SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SendMessageTimeoutW,
    SetForegroundWindow, SetWindowPos, ShowWindowAsync, SwitchToThisWindow, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_NULL, WindowFromPoint,
};

use super::follow::{CONSOLE, Follower};
use super::port;
use super::words;
use crate::load::{Key, Process, Tree, clock};

/// How long a new window is kept behind. After that a program may bring its window up, as one that
/// the owner allowed to does.
/// A busy machine takes longer than that over a test.
const KEPT_FOR: Duration = Duration::from_secs(if cfg!(test) { 60 } else { 10 });
/// Nobody can have seen and picked a window sooner than this.
const PICKED_AFTER: Duration = Duration::from_millis(300);
/// Some programs take the front again without Windows telling of it.
const LOOK_EVERY: Duration = Duration::from_millis(250);
/// They do so mostly while they start.
const STARTS_FOR: Duration = Duration::from_secs(3);
const STARTING_LOOK: Duration = Duration::from_millis(10);
/// Windows switches to another window a moment after it is asked to.
const SWITCHES_WITHIN: Duration = Duration::from_millis(4);
const ANSWERS_WITHIN: Duration = Duration::from_millis(50);
const TIDY_EVERY: Duration = Duration::from_secs(30);
/// How long Terminal's new window may take to be tied to the program in it.
const UNCLEAR_FOR: Duration = Duration::from_secs(3);
/// How long before Terminal's window the console in it can have started.
const CONSOLE_BEFORE: Duration = Duration::from_secs(5);
const TERMINAL: &str = "CASCADIA_HOSTING_WINDOW_CLASS";
const CLASSIC_CONSOLE: &str = "ConsoleWindowClass";
/// Terminal's own console program, which the hidden window names when it was quicker than the
/// program inside.
const TERMINALS_CONSOLE: &str = "openconsole";
const TERMINALS_OWN: &str = "windowsterminal";
const HIDDEN: &str = "PseudoConsoleWindow";
/// What starts the programs the owner opens.
const DESKTOP: &str = "explorer";
/// These start what somebody else asks for.
const FOR_OTHERS: [&str; 3] = [DESKTOP, "svchost", "wmiprvse"];
/// The desktop, folders, the taskbar, Start and its search.
const OPENS_FOR_OWNER: [&str; 4] = [
    DESKTOP,
    "startmenuexperiencehost",
    "searchhost",
    "searchapp",
];
/// How long a program the owner opened there may take to start.
/// A test takes the front from the desktop itself, and does not wait that long.
const OPENED_WITHIN: Duration = Duration::from_millis(if cfg!(test) { 500 } else { 5000 });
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
    chats: Vec<Weak<Follower>>,
    running: bool,
    /// Windows tells of windows by now.
    #[cfg(test)]
    hears: bool,
    /// How often the front was given back from a chat's tab.
    #[cfg(test)]
    from_tabs: u32,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    chats: Vec::new(),
    running: false,
    #[cfg(test)]
    hears: false,
    #[cfg(test)]
    from_tabs: 0,
});

fn shared() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// From here on, for as long as the chat's agent runs.
pub(super) fn keep(chat: &Arc<Follower>) {
    let mut shared = shared();
    shared.chats.push(Arc::downgrade(chat));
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
        .chats
        .retain(|it| it.upgrade().is_some_and(|it| !it.family().ended()));
    shared.running = !shared.chats.is_empty();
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
    is_console: bool,
    since: Instant,
    /// The owner has it, or it was there before.
    free: bool,
    /// When it was last sent down to the taskbar.
    minimised: Option<Instant>,
}

impl Window {
    fn kept(&self) -> bool {
        !self.free && self.since.elapsed() < KEPT_FOR
    }

    fn put_away(&mut self, window: HWND) {
        // SAFETY: any number may be asked about.
        if !self.is_console || unsafe { IsWindowVisible(window) } == 0 {
            put_behind(window);
            return;
        }
        // Its program may be too busy to have done so yet.
        if self.minimised.is_none_or(|it| it.elapsed() >= LOOK_EVERY) {
            self.minimised = Some(Instant::now());
            minimise(window);
        }
    }
}

/// A new window of Terminal's that is not tied to a program yet.
struct Unclear {
    since: Instant,
    /// The front was taken from it.
    sent_back: bool,
}

/// A window of Terminal's that came to the front by itself, perhaps for a chat's new tab.
struct Risen {
    window: HWND,
    /// Where the owner was.
    from: HWND,
    at: u64,
    since: Instant,
}

enum Inside {
    /// The chat's program in it.
    Chats(u32),
    Others,
    Unclear,
}

struct Guard {
    /// The chats' own, and all that were there at the start.
    windows: HashMap<HWND, Window>,
    unclear: HashMap<HWND, Unclear>,
    risen: Option<Risen>,
    /// Programs with a window that are no chat's. What is found out about a chat later would else
    /// take one from the owner that they are in by then.
    others: HashSet<Key>,
    /// The hidden windows of the chats' tabs that the front was taken back from, and since when.
    tabs: HashMap<HWND, Instant>,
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
            is_console: false,
            since: Instant::now(),
            free: true,
            minimised: None,
        };
        Guard {
            windows: all_shown()
                .into_iter()
                .map(|it| (it, old(process_of(it))))
                .collect(),
            unclear: HashMap::new(),
            risen: None,
            others: HashSet::new(),
            tabs: HashMap::new(),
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
            let class = class_of(window);
            let inside = match class == TERMINAL {
                true => inside_of(window),
                false if class == HIDDEN => Inside::Others,
                false if self.is_chats(process) => Inside::Chats(process),
                false => Inside::Others,
            };
            let program = match inside {
                Inside::Chats(program) => program,
                Inside::Others => {
                    if class == TERMINAL {
                        self.set_free(window);
                    }
                    return None;
                }
                Inside::Unclear => {
                    self.unclear.entry(window).or_insert_with(|| Unclear {
                        since: Instant::now(),
                        sent_back: false,
                    });
                    return None;
                }
            };
            // What was pressed until now is not for it.
            was_pressed();
            tell_whose(program);
            self.windows.insert(
                window,
                Window {
                    process,
                    is_console: class == TERMINAL || class == CLASSIC_CONSOLE,
                    since: Instant::now(),
                    // All of Terminal's windows are of one process, the owner's too.
                    free: class != TERMINAL && process == process_of(self.home),
                    minimised: None,
                },
            );
        }
        self.windows.get_mut(&window)
    }

    fn is_chats(&mut self, process: u32) -> bool {
        let Some(process) = Process::open(process) else {
            return false;
        };
        let key = process.key();
        if self.others.contains(&key) {
            return false;
        }
        let is_chats = chat_of(process).is_some();
        if !is_chats {
            self.others.insert(key);
        }
        is_chats
    }

    fn shown(&mut self, window: HWND) {
        if let Some(it) = self.known(window)
            && it.kept()
        {
            it.put_away(window);
        }
    }

    fn came_to_front(&mut self, window: HWND) {
        let (before, home) = (self.before, self.home);
        if let Some(it) = self.known(window)
            && it.kept()
        {
            let look = Look {
                age: it.since.elapsed(),
                from_its_own: !it.is_console && it.process == process_of(home),
                from_switcher: is_switcher(before),
                clicked: was_pressed() && is_under_mouse(window),
                switching: is_down(&[VK_MENU, VK_LWIN, VK_RWIN]),
            };
            if !picked(look) {
                let process = it.process;
                self.before = home;
                let given = bring_to_front(home_or_desktop(home));
                if let Some(it) = self.windows.get_mut(&window) {
                    it.put_away(window);
                }
                tracing::info!(process, given, "a chat's program took the front");
                return;
            }
            it.free = true;
        }
        if let Some(it) = self.unclear.get_mut(&window) {
            // A chat's more likely than not. The owner gets it back should it be theirs.
            if it.sent_back || before == home && has_new_console() {
                it.sent_back = true;
                bring_to_front(home_or_desktop(home));
                put_behind(window);
            }
            return;
        }
        if !is_whole_and_shown(window) {
            return;
        }
        // Seen in front already before Windows told of it.
        if self.risen.as_ref().is_none_or(|it| it.window != window) {
            self.risen = self.may_be_for_a_tab(window).then(|| Risen {
                window,
                from: home,
                at: clock(),
                since: Instant::now(),
            });
        }
        if self.risen.is_none() {
            self.leave_to_owner(window);
        }
        self.before = window;
        if !is_switcher(window) {
            self.home = window;
        }
    }

    /// One that a chat opened a while ago, and that is in front for no chat now.
    fn leave_to_owner(&mut self, window: HWND) {
        if let Some(it) = self.windows.get_mut(&window) {
            it.free = true;
        }
    }

    fn may_be_for_a_tab(&self, window: HWND) -> bool {
        if window == self.home || class_of(window) != TERMINAL {
            return false;
        }
        let look = Look {
            age: PICKED_AFTER,
            from_its_own: false,
            from_switcher: is_switcher(self.before),
            // An earlier press was for the window the owner was in, which this one now covers.
            clicked: is_down(&[VK_LBUTTON, VK_RBUTTON, VK_MBUTTON]) && is_under_mouse(window),
            switching: is_down(&[VK_MENU, VK_LWIN, VK_RWIN]),
        };
        !picked(look) && (self.has_kept_tab(window) || has_new_console())
    }

    /// Terminal can bring its window up for the same tab again seconds later.
    fn has_kept_tab(&self, window: HWND) -> bool {
        self.tabs.values().any(|it| it.elapsed() < KEPT_FOR)
            && consoles_in(window)
                .iter()
                .any(|it| self.tabs.contains_key(it))
    }

    fn give_back_from_tab(&mut self) {
        let Some(&Risen {
            window,
            from,
            at,
            since,
        }) = self.risen.as_ref()
        else {
            return;
        };
        if since.elapsed() >= UNCLEAR_FOR {
            self.risen = None;
            self.leave_to_owner(window);
            return;
        }
        // SAFETY: takes nothing.
        if unsafe { GetForegroundWindow() } != window {
            return;
        }
        let mut tabs = consoles_in(window);
        tabs.retain(|it| self.tabs.contains_key(it) || is_new_tab(*it, at));
        if tabs.is_empty() {
            return;
        }
        self.risen = None;
        let mut rises = false;
        for tab in tabs {
            let since = self.tabs.entry(tab).or_insert_with(Instant::now);
            rises |= since.elapsed() < KEPT_FOR;
        }
        if !rises {
            self.leave_to_owner(window);
            return;
        }
        self.before = from;
        self.home = from;
        match self.windows.get_mut(&window) {
            Some(it) if !it.free => {
                it.since = Instant::now();
                self.came_to_front(window);
            }
            _ => {
                let given = bring_to_front(home_or_desktop(from));
                #[cfg(test)]
                {
                    shared().from_tabs += 1;
                }
                tracing::info!(given, "a chat's tab brought up a window of Terminal's");
            }
        }
    }

    fn look(&mut self) {
        self.clear_up();
        self.give_back_from_tab();
        // SAFETY: takes nothing.
        let front = unsafe { GetForegroundWindow() };
        // The owner may have gone to another window just before this one came up. Were that one told
        // of last, the front would go back to where they were earlier.
        take_messages();
        if has_told_of_front() {
            return;
        }
        if self.windows.get(&front).is_some_and(Window::kept)
            || self.unclear.get(&front).is_some_and(|it| it.sent_back)
            // One that took the front before it showed.
            || front != self.before && is_whole_and_shown(front)
        {
            self.came_to_front(front);
        }
        // One can come up again by itself while it starts.
        for (window, it) in &mut self.windows {
            // SAFETY: any number may be asked about.
            let is_up = unsafe { IsWindowVisible(*window) != 0 && IsIconic(*window) == 0 };
            if it.kept() && it.is_console && is_up {
                it.put_away(*window);
            }
        }
    }

    /// Terminal's windows that are tied to a program by now.
    fn clear_up(&mut self) {
        let all: Vec<HWND> = self.unclear.keys().copied().collect();
        for window in all {
            // SAFETY: any number may be asked about.
            if unsafe { IsWindow(window) } == 0 {
                self.unclear.remove(&window);
                continue;
            }
            let late = self.unclear[&window].since.elapsed() >= UNCLEAR_FOR;
            let inside = inside_of(window);
            if matches!(inside, Inside::Unclear) && !late {
                continue;
            }
            let sent_back = self.unclear.remove(&window).is_some_and(|it| it.sent_back);
            // SAFETY: takes nothing.
            let front = unsafe { GetForegroundWindow() };
            match inside {
                Inside::Chats(_) => {}
                Inside::Unclear if sent_back => continue,
                Inside::Unclear => self.set_free(window),
                Inside::Others => {
                    self.set_free(window);
                    // Unless the owner went elsewhere meanwhile.
                    if sent_back && front == home_or_desktop(self.home) {
                        bring_to_front(window);
                    }
                }
            }
            // SAFETY: takes nothing.
            match unsafe { GetForegroundWindow() } == window {
                true => self.came_to_front(window),
                false => self.shown(window),
            }
        }
    }

    /// One of the owner's, also once nothing runs in it any more.
    fn set_free(&mut self, window: HWND) {
        self.windows.insert(
            window,
            Window {
                process: process_of(window),
                is_console: true,
                since: Instant::now(),
                free: true,
                minimised: None,
            },
        );
    }

    fn tidy(&mut self) {
        // SAFETY: any number may be asked about.
        self.windows.retain(|it, _| unsafe { IsWindow(*it) } != 0);
        // SAFETY: as above.
        self.tabs.retain(|it, _| unsafe { IsWindow(*it) } != 0);
        self.others
            .retain(|key| Process::open(key.0).is_some_and(|it| it.key() == *key));
    }
}

thread_local! {
    /// Told by Windows and not looked at yet. What is done about one can bring the next.
    static TOLD: RefCell<Vec<(u32, HWND)>> = const { RefCell::new(Vec::new()) };
    /// When the owner was last where they open programs, in ticks of 100 ns.
    static OPENING: Cell<u64> = const { Cell::new(0) };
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

/// This is where Windows calls `told`.
fn take_messages() {
    let mut message = MSG::default();
    // SAFETY: `message` is live, and only this thread's own are taken.
    while unsafe { PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
        // SAFETY: as above.
        unsafe { DispatchMessageW(&message) };
    }
}

fn has_told_of_front() -> bool {
    let is_front = |(event, _): &(u32, HWND)| *event == EVENT_SYSTEM_FOREGROUND;
    TOLD.with_borrow(|it| it.iter().any(is_front))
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
        let starts = |it: &Window| it.kept() && it.since.elapsed() < STARTS_FOR;
        let is_unclear = !guard.unclear.is_empty() || guard.risen.is_some();
        let newest_tab = guard.tabs.values().map(Instant::elapsed).min();
        let has_tab = |within| newest_tab.is_some_and(|it| it < within);
        let wait = if has_told_of_front() {
            Duration::ZERO
        } else if is_unclear || has_tab(STARTS_FOR) || guard.windows.values().any(starts) {
            STARTING_LOOK
        } else if has_tab(KEPT_FOR) || guard.windows.values().any(Window::kept) {
            LOOK_EVERY
        } else {
            TIDY_EVERY
        };
        // SAFETY: waits for no handles, only for this thread's messages.
        unsafe {
            MsgWaitForMultipleObjects(0, ptr::null(), 0, wait.as_millis() as u32, QS_ALLINPUT);
        }
        take_messages();
        if owner_may_open(guard.before) {
            OPENING.set(clock());
        }
        for (event, window) in TOLD.take() {
            match event {
                // A console takes the front, and the keys, a moment before it shows.
                EVENT_SYSTEM_FOREGROUND if is_whole(window) => {
                    guard.came_to_front(window);
                    // What they open there can be the next one told of.
                    if owner_may_open(guard.before) {
                        OPENING.set(clock());
                    }
                }
                EVENT_OBJECT_SHOW if is_whole_and_shown(window) => guard.shown(window),
                _ => {}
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

fn chats() -> Vec<Arc<Follower>> {
    shared().chats.iter().filter_map(Weak::upgrade).collect()
}

fn is_of_a_chat(process: u32) -> bool {
    Process::open(process).and_then(chat_of).is_some()
}

/// The chat a program comes from, also when it is not in the chat's job.
fn chat_of(mut process: Process) -> Option<Arc<Follower>> {
    let chats = chats();
    loop {
        let is_its = |chat: &&Arc<Follower>| {
            let family = chat.family();
            family.holds(&process) || family.agent() == process.key()
        };
        if let Some(chat) = chats.iter().find(is_its) {
            return Some(chat.clone());
        }
        let by = process.parent()?;
        match Process::open(by) {
            // The id of its parent has passed to another one.
            Some(parent) if parent.started > process.started => return None,
            Some(parent) if FOR_OTHERS.iter().any(|it| is_named(&parent, it)) => break,
            Some(parent) => process = parent,
            None => {
                // Windows' own services run and may not be looked at.
                let tree = Tree::read().ok()?;
                if !tree.ids().any(|it| it == by) {
                    return None;
                }
                break;
            }
        }
    }
    // Terminal is one program for all its windows, whoever had it start.
    if [TERMINALS_OWN, TERMINALS_CONSOLE]
        .iter()
        .any(|it| is_named(&process, it))
    {
        return None;
    }
    let opened_within = OPENED_WITHIN.as_nanos() as u64 / 100;
    if process.started <= OPENING.get() + opened_within {
        return None;
    }
    let at = process.started;
    let asked = || chats.iter().find(|it| it.asked_windows(at).is_some());
    let asked = asked().or_else(|| {
        // The one that asked can have come and gone before it was heard of.
        port::catch_up();
        asked().or_else(|| chats.iter().find(|it| it.may_have_asked(at)))
    });
    asked.cloned()
}

/// Whether the owner may be opening a program, which Windows starts for them too.
fn owner_may_open(before: HWND) -> bool {
    // SAFETY: takes a key's number only. Each is asked, as asking is what forgets a press.
    let keys = [VK_LWIN, VK_RWIN].map(|it| unsafe { GetAsyncKeyState(it.into()) } != 0);
    let front = Process::open(process_of(before));
    keys != [false; 2]
        || front.is_some_and(|it| OPENS_FOR_OWNER.iter().any(|name| is_named(&it, name)))
        || is_switcher(under_mouse())
}

/// So that the owner can find out which command opened a window.
fn tell_whose(program: u32) {
    let Some(process) = Process::open(program) else {
        return;
    };
    let line = words::short(&process.command_line().unwrap_or_default());
    let started = process.started;
    if let Some(chat) = chat_of(process) {
        let command = chat.command_of(program);
        let command = command.or_else(|| chat.asked_windows(started));
        let folder = chat.folder();
        tracing::info!(process = program, %line, ?command, folder, "a chat's program opened a window");
    }
}

/// Whose programs are in a window of Terminal's.
fn inside_of(window: HWND) -> Inside {
    let mut chats = None;
    for hidden in consoles_in(window) {
        // One that has just ended is not somebody else's for that.
        let Some(process) = Process::open(process_of(hidden)) else {
            continue;
        };
        match chats_program(&process) {
            Some(program) => chats = Some(program),
            None => return Inside::Others,
        }
    }
    chats.map_or(Inside::Unclear, Inside::Chats)
}

/// Whether the hidden window of a console is for a chat's tab that was new at `at`.
fn is_new_tab(hidden: HWND, at: u64) -> bool {
    let from = at.saturating_sub(CONSOLE_BEFORE.as_nanos() as u64 / 100);
    let process = Process::open(process_of(hidden));
    process.is_some_and(|it| it.started >= from && chats_program(&it).is_some())
}

/// The chats' program that a hidden window of a console, which names this process, is for.
fn chats_program(named: &Process) -> Option<u32> {
    match is_of_a_chat(named.id) {
        true => Some(named.id),
        false => handed_over_to(named),
    }
}

/// The chats' program whose console went to this one of Terminal's. Nothing in Windows names it, so
/// it is the last that got a console before this one started, unless the owner opened one since.
fn handed_over_to(terminals: &Process) -> Option<u32> {
    let from = terminals.parent().and_then(Process::open);
    // One that Terminal started itself is for a tab the owner opened.
    if !is_named(terminals, TERMINALS_CONSOLE)
        || from.is_some_and(|it| is_named(&it, TERMINALS_OWN))
    {
        return None;
    }
    let by_owner = |program: u32| {
        let from = Process::open(program).and_then(|it| Process::open(it.parent()?));
        from.is_some_and(|it| is_named(&it, DESKTOP))
    };
    let all = Tree::read().ok()?;
    let mut programs = consoles_before(terminals.started, all.ids());
    let program = programs.find(|it| is_of_a_chat(*it) || by_owner(*it))?;
    is_of_a_chat(program).then_some(program)
}

/// The hidden windows of the consoles in a window of Terminal's.
fn consoles_in(window: HWND) -> Vec<HWND> {
    let class: Vec<u16> = HIDDEN.encode_utf16().chain([0]).collect();
    // SAFETY: the class ends with a null; one that is gone meanwhile ends the walk.
    let next = |after| unsafe {
        let found = FindWindowExW(ptr::null_mut(), after, class.as_ptr(), ptr::null());
        (!found.is_null()).then_some(found)
    };
    std::iter::successors(next(ptr::null_mut()), |it| next(*it))
        // SAFETY: any number may be asked about.
        .filter(|it| unsafe { GetAncestor(*it, GA_ROOTOWNER) } == window)
        .collect()
}

/// Whether one of the chats' programs has just got a console.
fn has_new_console() -> bool {
    let chats = chats().into_iter();
    let ids = chats.flat_map(|it| it.family().ids().unwrap_or_default());
    consoles_before(clock(), ids).next().is_some()
}

/// The programs that got a console of their own shortly before `at`, the last one first. `among` are
/// the processes to look through.
fn consoles_before(at: u64, among: impl Iterator<Item = u32>) -> impl Iterator<Item = u32> {
    let from = at.saturating_sub(CONSOLE_BEFORE.as_nanos() as u64 / 100);
    let mut consoles: Vec<Process> = among
        .filter_map(Process::open)
        .filter(|it| (from..=at).contains(&it.started) && is_named(it, CONSOLE))
        .collect();
    consoles.sort_unstable_by_key(|it| Reverse(it.started));
    consoles.into_iter().filter_map(|it| it.parent())
}

fn is_named(process: &Process, name: &str) -> bool {
    let file = process.file().unwrap_or_default();
    words::stem(&file).eq_ignore_ascii_case(name)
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
fn is_whole(window: HWND) -> bool {
    // SAFETY: any number may be asked about.
    unsafe { GetAncestor(window, GA_ROOT) == window }
}

fn is_whole_and_shown(window: HWND) -> bool {
    // SAFETY: any number may be asked about.
    is_whole(window) && unsafe { IsWindowVisible(window) } != 0
}

/// 0 when the window is gone.
fn process_of(window: HWND) -> u32 {
    let mut process = 0;
    // SAFETY: the out pointer is live; any number may be asked about.
    unsafe { GetWindowThreadProcessId(window, &mut process) };
    process
}

fn class_of(window: HWND) -> String {
    let mut name = [0; 64];
    // SAFETY: `name` is given with its length.
    let length = unsafe { GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) };
    String::from_utf16_lossy(&name[..length.max(0) as usize])
}

fn is_switcher(window: HWND) -> bool {
    SWITCHERS.contains(&class_of(window).as_str())
}

fn is_under_mouse(window: HWND) -> bool {
    let under = under_mouse();
    under == window || is_switcher(under)
}

/// Null when there is none.
fn under_mouse() -> HWND {
    let mut at = POINT::default();
    // SAFETY: the out pointer is live, and the found window may be none.
    unsafe {
        match GetCursorPos(&mut at) {
            0 => ptr::null_mut(),
            _ => GetAncestor(WindowFromPoint(at), GA_ROOT),
        }
    }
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

fn bring_to_front(window: HWND) -> bool {
    // SAFETY: the window may be gone, which changes nothing.
    unsafe { SwitchToThisWindow(window, 1) };
    let asked = Instant::now();
    // SAFETY: takes nothing.
    while unsafe { GetForegroundWindow() } != window {
        if asked.elapsed() >= SWITCHES_WITHIN {
            return force_to_front(window);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    true
}

/// Windows lets only the program in front give the front away, so this thread joins that one's
/// input for the moment. That waits for both programs, which a starting one makes long.
fn force_to_front(window: HWND) -> bool {
    if !answers(window) {
        return false;
    }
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

/// Whether its program takes messages; to wait for one that does not could take for ever.
fn answers(window: HWND) -> bool {
    let how = SMTO_ABORTIFHUNG | SMTO_BLOCK;
    let within = ANSWERS_WITHIN.as_millis() as u32;
    // SAFETY: the message has no content, and nobody asks for the answer.
    unsafe { SendMessageTimeoutW(window, WM_NULL, 0, 0, how, within, ptr::null_mut()) != 0 }
}

/// Without waiting for its program, which may be busy starting.
fn put_behind(window: HWND) {
    let how = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
    // SAFETY: the window may be gone, which is an error that changes nothing.
    unsafe { SetWindowPos(window, HWND_BOTTOM, 0, 0, 0, 0, how) };
}

/// Down to the taskbar, without waiting either.
fn minimise(window: HWND) {
    // SAFETY: the window may be gone, which is an error that changes nothing.
    unsafe { ShowWindowAsync(window, SW_SHOWMINNOACTIVE) };
}

#[cfg(test)]
pub(super) mod tests;
