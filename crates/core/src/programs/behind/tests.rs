use std::io::{self, BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};

use feresa_testing::{look_again_blocking, pause_blocking, until_blocking};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, mouse_event,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GW_HWNDNEXT, GetWindow, HWND_TOPMOST, PostMessageW,
    RegisterClassW, SWP_NOZORDER, SetCursorPos, WM_CLOSE, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_POPUP,
    WS_VISIBLE,
};

use super::*;
use crate::load::Family;
use crate::load::tree::tests::{Agent, WAIT};

const NOBODY: Look = Look {
    age: Duration::from_secs(2),
    from_its_own: false,
    from_switcher: false,
    clicked: false,
    switching: false,
};

#[test]
fn only_what_the_owner_does_brings_a_window_up() {
    assert!(!picked(NOBODY));
    let by_owner = [
        Look {
            from_switcher: true,
            ..NOBODY
        },
        Look {
            clicked: true,
            ..NOBODY
        },
        Look {
            switching: true,
            ..NOBODY
        },
    ];
    for look in by_owner {
        assert!(picked(look));
        // The mouse or Alt was for something else when the window came up under it.
        let at_once = Duration::from_millis(20);
        assert!(!picked(Look {
            age: at_once,
            ..look
        }));
    }
}

#[test]
fn a_program_the_owner_is_in_opens_its_dialogs_in_front() {
    assert!(picked(Look {
        age: Duration::ZERO,
        from_its_own: true,
        ..NOBODY
    }));
}

#[test]
fn a_window_is_let_go_of_after_a_while_or_once_the_owner_has_it() {
    let window = |since, free| Window {
        process: 1,
        is_console: false,
        is_hosted: false,
        since,
        free,
        minimised: None,
    };
    let now = Instant::now();
    assert!(window(now, false).kept());
    assert!(!window(now, true).kept());
    assert!(!window(now - KEPT_FOR, false).kept());
}

/// Set by CI. These windows would show on the screen of whoever works at the PC.
const MAY_SHOW: &str = "FERESA_TEST_WINDOWS";
const IS_PROGRAM: &str = "FERESA_TEST_IS_WINDOW";

/// A program with one window, which it opens in front, and brings there again, when it is told to.
struct Program {
    child: Child,
    lines: ChildStdin,
    said: io::Lines<BufReader<std::process::ChildStdout>>,
}

impl Program {
    fn start() -> Program {
        Program::with_window("STATIC")
    }

    fn with_window(class: &str) -> Program {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "--nocapture"])
            .arg("programs::behind::tests::the_program_with_a_window")
            .env(IS_PROGRAM, class)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut child = feresa_agents::spawn_alone_std(&mut command).unwrap();
        Program {
            lines: child.stdin.take().unwrap(),
            said: BufReader::new(child.stdout.take().unwrap()).lines(),
            child,
        }
    }

    /// The window, which was in front when this returns, however short.
    fn take_front(&mut self) -> HWND {
        self.ask("front")
    }

    /// As Terminal does it, which leaves it at that when the front is taken back at once. Windows
    /// may not let it.
    fn ask_for_front_once(&mut self) {
        self.ask("once more");
    }

    /// Has it start a program whose console is in that window of Terminal's, as far as the hidden
    /// window of a console tells.
    fn open_tab_in(&mut self, window: HWND) -> HWND {
        self.ask(&format!("tab {}", window.expose_provenance()))
    }

    fn ask(&mut self, line: &str) -> HWND {
        writeln!(self.lines, "{line}").unwrap();
        let line = self
            .said
            .by_ref()
            .map(Result::unwrap)
            .find_map(|line| line.strip_prefix("window: ").map(str::to_owned));
        window_of(&line.expect("the program ended"))
    }
}

fn window_of(number: &str) -> HWND {
    ptr::with_exposed_provenance_mut(number.parse().unwrap())
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn the_program_with_a_window() {
    let Ok(class) = std::env::var(IS_PROGRAM) else {
        return;
    };
    let (send, asked) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in io::stdin().lines() {
            let _ = send.send(line);
        }
    });
    let mut window: HWND = ptr::null_mut();
    let mut tabs = Vec::new();
    // Past the capture of the test's output, whose own words may stand before it.
    let answer = |it: HWND| {
        writeln!(io::stdout(), "\nwindow: {}", it.expose_provenance()).unwrap();
    };
    loop {
        match asked.recv_timeout(Duration::from_millis(10)) {
            Ok(line) => match line.unwrap().split_once(' ') {
                None => {
                    if window.is_null() {
                        window = open_window(&class, ptr::null_mut());
                    }
                    until_blocking("the window to take the front", || {
                        take_messages();
                        bring_to_front(window)
                    });
                    answer(window);
                }
                Some(("once", _)) => {
                    bring_to_front(window);
                    answer(window);
                }
                Some(("tab", terminal)) => {
                    let mut tab = Program::with_window(HIDDEN);
                    answer(tab.ask(&format!("hidden {terminal}")));
                    tabs.push(tab);
                }
                Some((_, terminal)) => answer(open_window(&class, window_of(terminal))),
            },
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => return,
        }
        take_messages();
    }
}

/// One with an owner stays hidden. Windows names the owner of a pop-up only.
fn open_window(class: &str, owner: HWND) -> HWND {
    let words = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
    let (name, title) = (words(class), words("Feresa test"));
    let style = match owner.is_null() {
        true => WS_OVERLAPPEDWINDOW | WS_VISIBLE,
        false => WS_POPUP,
    };
    let kind = WNDCLASSW {
        lpfnWndProc: Some(DefWindowProcW),
        lpszClassName: name.as_ptr(),
        ..Default::default()
    };
    // SAFETY: both texts end with a null and live through the calls. The class is one of Windows'
    // own or is made here, with Windows' own way to answer messages.
    let window = unsafe {
        if class != "STATIC" {
            RegisterClassW(&kind);
        }
        CreateWindowExW(
            0,
            name.as_ptr(),
            title.as_ptr(),
            style,
            100,
            100,
            400,
            300,
            owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null(),
        )
    };
    assert!(!window.is_null(), "{}", io::Error::last_os_error());
    window
}

fn is_front(window: HWND) -> bool {
    // SAFETY: takes nothing.
    unsafe { GetForegroundWindow() == window }
}

fn is_above(upper: HWND, lower: HWND) -> bool {
    // SAFETY: a window that is gone has none below it, which ends the walk.
    let mut below = std::iter::successors(Some(upper), |it| unsafe {
        Some(GetWindow(*it, GW_HWNDNEXT)).filter(|it| !it.is_null())
    });
    below.any(|it| it == lower)
}

/// Beside the others, where `tap` reaches it.
fn put_where_taps_come(window: HWND) {
    let how = SWP_NOZORDER | SWP_NOACTIVATE;
    // SAFETY: any number may be given.
    unsafe {
        SetWindowPos(window, ptr::null_mut(), 600, 100, 200, 200, how);
        // A run before can have left the mouse where the tap comes, which then moves nothing.
        assert!(SetCursorPos(50, 50) != 0);
    }
}

fn tap(window: HWND) {
    let at = POINT { x: 700, y: 200 };
    let how = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    // The guard can have put it behind a window of CI's own since.
    until_blocking("the window on top where the tap comes", || {
        // SAFETY: any number may be given.
        unsafe { SetWindowPos(window, HWND_TOPMOST, 0, 0, 0, 0, how) };
        window_at(at) == window
    });
    // SAFETY: these take numbers only.
    unsafe {
        assert!(SetCursorPos(at.x, at.y) != 0);
        mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
        mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
    }
}

/// Waits until no test needs the screen, and keeps it so. Also for a test that holds a chat's state:
/// the guard asks every chat, and sees no window while it waits for one. Before `only_one_asking`.
pub(in crate::programs) fn nobody_on_screen() -> MutexGuard<'static, ()> {
    static SCREEN: Mutex<()> = Mutex::new(());
    SCREEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The screen, for one test at a time; `None` when the test must not run here.
fn screen(test: &str) -> Option<MutexGuard<'static, ()>> {
    if std::env::var_os(MAY_SHOW).is_none() {
        assert!(std::env::var_os("CI").is_none(), "CI has to set {MAY_SHOW}");
        // Past the capture, which hides the words of a test that passes.
        let said = format!("NOT RUN: {test} opens windows; only CI sets {MAY_SHOW}");
        writeln!(io::stderr(), "{said}").unwrap();
        return None;
    }
    Some(nobody_on_screen())
}

#[test]
fn a_chats_window_stays_behind_the_one_the_owner_is_in() {
    let Some(_screen) = screen("a_chats_window_stays_behind_the_one_the_owner_is_in") else {
        return;
    };
    let mut owners = Program::start();
    let owners_window = owners.take_front();
    until_blocking("the owner's window in front", || is_front(owners_window));

    let mut free = Program::start();
    let free_window = free.take_front();
    pause_blocking(
        Duration::from_millis(500),
        "without the guard nothing gives the front back, however long it takes",
    );
    assert!(is_front(free_window), "it does not take the front at all");
    drop(free);

    let mut chats = Program::start();
    let _chat = Follower::of(chats.child.id(), "", &[], None).unwrap();
    until_blocking("Windows to tell of windows", || shared().hears);
    owners.take_front();
    until_blocking("the owner's window in front", || is_front(owners_window));
    // Again as programs do that insist.
    for _ in 0..2 {
        let window = chats.take_front();
        until_blocking("the owner's window in front again", || {
            is_front(owners_window) && is_above(owners_window, window)
        });
    }
}

/// The console and the terminal Windows opens a command window with, as its settings keep them.
const WITH_TERMINAL: [&str; 2] = [
    "{2EACA947-7F5F-4CFA-BA87-8F7FBEEFBE69}",
    "{E12CFF52-A866-4C77-9A90-F570A7AA2C6B}",
];
const WITH_CLASSIC: [&str; 2] = ["{B23D10C0-E52E-411E-9D5B-C09FDF709C7D}"; 2];

fn open_command_windows(with: [&str; 2]) {
    for (name, value) in ["DelegationConsole", "DelegationTerminal"].iter().zip(with) {
        let key = r"HKCU\Console\%%Startup";
        let mut reg = Command::new("reg");
        reg.args(["add", key, "/f", "/v", name, "/d", value])
            .creation_flags(CREATE_NO_WINDOW);
        let mut reg = feresa_agents::spawn_alone_std(&mut reg).unwrap();
        assert!(reg.wait().unwrap().success());
    }
}

/// A shell without a window, as Claude Code's are. It runs each line it is given.
struct Shell {
    child: Child,
    lines: ChildStdin,
}

impl Shell {
    fn start() -> Shell {
        let mut command = Command::new("cmd");
        command
            .args(["/d", "/q"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut child = feresa_agents::spawn_alone_std(&mut command).unwrap();
        Shell {
            lines: child.stdin.take().unwrap(),
            child,
        }
    }

    fn run(&mut self, line: &str) {
        writeln!(self.lines, "{line}").unwrap();
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The guard takes the front from a window it does not know yet, and gives it back once it does,
/// which must not come in the middle of what a test does next.
fn until_all_clear() {
    // One look can have begun before this.
    let enough = shared().all_clear + 2;
    until_blocking("the guard to know whose each window is", || {
        wake();
        let shared = shared();
        !shared.running || shared.all_clear >= enough
    });
}

fn is_command_window(window: HWND) -> bool {
    [TERMINAL, CLASSIC_CONSOLE].contains(&class_of(window).as_str())
}

#[test]
fn a_chats_command_windows_go_to_the_taskbar_with_either_terminal() {
    let test = "a_chats_command_windows_go_to_the_taskbar_with_either_terminal";
    let Some(_screen) = screen(test) else {
        return;
    };
    // `start` asks Windows too.
    let _asking = only_one_asking();
    let mut owners = Program::start();
    let owners_window = owners.take_front();
    // CI's own can be among them.
    let before = RefCell::new(all_shown());
    let opened = || {
        let mut new = all_shown();
        new.retain(|it| is_command_window(*it) && !before.borrow().contains(it));
        new.into_iter()
    };
    // SAFETY: any number may be asked about.
    let is_down = |window: &HWND| unsafe { IsIconic(*window) } != 0;
    let end = |family: &Family| {
        for it in family.ids().unwrap().into_iter().filter_map(Process::open) {
            if it.key() != family.agent() {
                let _ = it.terminate();
            }
        }
        // Terminal keeps the window of an ended program, and it has to: now and then all of Terminal
        // quits when its windows close quickly, and CI itself runs in one.
        before.replace(all_shown());
    };

    for (terminal, class) in [(WITH_TERMINAL, TERMINAL), (WITH_CLASSIC, CLASSIC_CONSOLE)] {
        open_command_windows(terminal);
        // New ones each time, as `end` takes the hidden console of these too.
        let mut shell = Shell::start();
        let chat = Follower::of(shell.child.id(), "", &[], None).unwrap();
        until_blocking("Windows to tell of windows", || shared().hears);
        loop {
            let mut free = Shell::start();
            let frees = Family::of(free.child.id()).unwrap();
            free.run("start \"\" ping -n 600 127.0.0.1");
            let in_front = || opened().any(|it| is_front(it) && class_of(it) == class);
            until_blocking("a command window that is no chat's", || {
                in_front() || opened().any(|it| is_down(&it))
            });
            until_all_clear();
            let done = in_front();
            // First, as Terminal brings up another of its windows when the one in front closes.
            owners.take_front();
            end(&frees);
            // Otherwise it was taken for one of a chat's, this test's or one beside it.
            if done {
                break;
            }
        }
        owners.take_front();
        until_blocking("the owner's window in front", || is_front(owners_window));

        let starts = [
            "start \"\" ping -n 600 127.0.0.1",
            "start \"\" cmd /c ping -n 600 127.0.0.1",
            "powershell -NoProfile -Command Start-Process ping -ArgumentList '-n 600 127.0.0.1'",
        ];
        for (count, line) in starts.iter().enumerate() {
            shell.run(line);
            until_blocking("one more command window in the taskbar", || {
                opened().filter(is_down).count() == count + 1 && is_front(owners_window)
            });
        }
        pause_blocking(
            Duration::from_millis(500),
            "without the guard the windows stay up, however long it takes",
        );
        // Terminal can bring one up again just now.
        until_blocking("the owner's window in front", || is_front(owners_window));
        end(chat.family());
        owners.take_front();
    }
}

#[test]
fn the_front_goes_back_to_a_command_window_of_the_owners() {
    let Some(_screen) = screen("the_front_goes_back_to_a_command_window_of_the_owners") else {
        return;
    };
    open_command_windows(WITH_CLASSIC);
    let mut chats = Program::start();
    let _chat = Follower::of(chats.child.id(), "", &[], None).unwrap();
    until_blocking("Windows to tell of windows", || shared().hears);
    let mut owners = Shell::start();
    let family = Family::of(owners.child.id()).unwrap();
    let before = all_shown();
    owners.run("start \"\" ping -n 600 127.0.0.1");
    let mut own = ptr::null_mut();
    until_blocking("the owner's command window in front", || {
        let new = all_shown().into_iter().filter(|it| !before.contains(it));
        own = { new }.find(|it| is_command_window(*it)).unwrap_or(own);
        !own.is_null() && is_front(own)
    });
    let window = chats.take_front();
    until_blocking("it to be in front again", || {
        is_front(own) && is_above(own, window)
    });
    for it in family.ids().unwrap().into_iter().filter_map(Process::open) {
        let _ = it.terminate();
    }
}

/// A line for `Shell` that has WMI start a program, which leaves the shell's job by that.
fn through_wmi(program: &str, show: u16) -> String {
    format!(
        "powershell -NoProfile -Command \"$how = New-CimInstance Win32_ProcessStartup -ClientOnly \
         -Property @{{ShowWindow=[uint16]{show}}}; Invoke-CimMethod Win32_Process Create \
         -Arguments @{{CommandLine='{program}'; ProcessStartupInformation=$how}}\""
    )
}

/// The programs with just this command line. They are in no job a test could end them by.
fn with_line(line: &str) -> Vec<Process> {
    let all = Tree::read().unwrap();
    let open = all.ids().filter_map(Process::open);
    open.filter(|it| it.command_line().is_some_and(|its| its.trim() == line))
        .collect()
}

/// Any chat that asked Windows for a program could have asked for this one, so only one test at a
/// time has such a chat.
pub(in crate::programs) fn only_one_asking() -> MutexGuard<'static, ()> {
    static ASKING: Mutex<()> = Mutex::new(());
    ASKING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A program that waits, with a command line only this run of the tests has: one that a run before
/// left behind would be taken for it.
fn own_line(count: u16) -> String {
    format!("ping -n {count} -w {} 127.0.0.1", std::process::id())
}

struct Ends(String);

impl Drop for Ends {
    fn drop(&mut self) {
        for it in with_line(&self.0) {
            let _ = it.terminate();
        }
    }
}

#[test]
fn a_program_that_windows_starts_for_a_chat_is_the_chats_unless_the_owner_may_have_opened_it() {
    let _asking = only_one_asking();
    const HIDDEN: u16 = 0;
    let line = own_line(601);
    let _ends = Ends(line.clone());
    let only = || with_line(&line).pop().unwrap();
    let start = |shell: &mut Shell| {
        shell.run(&through_wmi(&line, HIDDEN));
        until_blocking("the program that WMI starts", || {
            !with_line(&line).is_empty()
        });
    };

    let mut shell = Shell::start();
    let chat = Follower::of(shell.child.id(), "", &[], None).unwrap();
    start(&mut shell);
    assert!(!chat.family().holds(&only()), "it did not leave the job");
    let its = chat_of(only()).expect("it is no chat's");
    assert!(Arc::ptr_eq(&its, &chat));

    // Where the owner was is kept for each thread, so this is not seen by the guard.
    OPENING.set(only().started);
    assert!(chat_of(only()).is_none());
    OPENING.set(0);
    assert!(chat_of(only()).is_some());
    drop((its, chat));
    // A thread that tells of programs can hold the chat a moment longer.
    until_blocking("no chat to be left that asked", || {
        chat_of(only()).is_none()
    });
}

#[test]
fn what_an_agent_started_before_it_was_followed_is_its_too() {
    let agent = Agent::run(WAIT);
    let key = Process::open(agent.id()).unwrap().key();
    let ping = || {
        let under = Tree::read().unwrap().under(key);
        under.into_iter().find(|it| is_named(it, "ping"))
    };
    until_blocking("the command", || ping().is_some());
    assert!(chat_of(ping().unwrap()).is_none());
    let chat = Follower::of(agent.id(), "", &[], None).unwrap();
    assert!(!chat.family().holds(&ping().unwrap()));
    assert!(chat_of(ping().unwrap()).is_some());
}

#[test]
fn a_command_window_that_windows_opens_for_a_chat_goes_to_the_taskbar() {
    let Some(_screen) =
        screen("a_command_window_that_windows_opens_for_a_chat_goes_to_the_taskbar")
    else {
        return;
    };
    let _asking = only_one_asking();
    const SHOWN: u16 = 1;
    let line = own_line(602);
    let _ends = Ends(line.clone());
    let mut owners = Program::start();
    let owners_window = owners.take_front();

    for (terminal, class) in [(WITH_CLASSIC, CLASSIC_CONSOLE), (WITH_TERMINAL, TERMINAL)] {
        open_command_windows(terminal);
        // Terminal keeps the window of an ended program.
        let before = RefCell::new(all_shown());
        let opened = || {
            let mut all = all_shown().into_iter();
            all.find(|it| class_of(*it) == class && !before.borrow().contains(it))
        };
        // SAFETY: any number may be asked about.
        let is_down = |it| unsafe { IsIconic(it) } != 0;
        loop {
            let mut free = Shell::start();
            free.run(&through_wmi(&line, SHOWN));
            until_blocking("a command window that is no chat's", || {
                opened().is_some_and(|it| is_front(it) || is_down(it))
            });
            until_all_clear();
            let done = opened().is_some_and(is_front);
            owners.take_front();
            drop(Ends(line.clone()));
            until_blocking("its program to end", || with_line(&line).is_empty());
            before.replace(all_shown());
            // Otherwise it was taken for one of the chat that a test beside this one has.
            if done {
                break;
            }
        }

        let mut shell = Shell::start();
        let _chat = Follower::of(shell.child.id(), "", &[], None).unwrap();
        until_blocking("Windows to tell of windows", || shared().hears);
        owners.take_front();
        until_blocking("the owner's window in front", || is_front(owners_window));
        pause_blocking(
            OPENED_WITHIN,
            "the front may have been the desktop's between the windows, where the owner opens \
             programs; a longer pause is as good",
        );
        shell.run(&through_wmi(&line, SHOWN));
        until_blocking("the command window in the taskbar", || {
            opened().is_some_and(is_down) && is_front(owners_window)
        });
        drop(Ends(line.clone()));
        until_blocking("its program to end", || with_line(&line).is_empty());
    }
}

/// A stand-in for Terminal, as the real one stops reading its settings again after a while and so
/// cannot be told each time to open tabs.
#[test]
fn a_chats_new_tab_does_not_bring_up_the_owners_terminal() {
    let Some(_screen) = screen("a_chats_new_tab_does_not_bring_up_the_owners_terminal") else {
        return;
    };
    let mut terminal = Program::with_window(TERMINAL);
    let mut free = Program::start();
    let terminals_window = terminal.take_front();
    free.open_tab_in(terminals_window);
    let mut owners = Program::start();
    let owners_window = owners.take_front();

    let mut chats = Program::start();
    let _chat = Follower::of(chats.child.id(), "", &[], None).unwrap();
    until_blocking("Windows to tell of windows", || shared().hears);
    for _ in 0..2 {
        // Again with a newer tab should this machine take too long over one, or a window of CI's
        // own come to the front.
        until_blocking("the front to be given back", || {
            let before = shared().from_tabs;
            owners.take_front();
            if !is_front(owners_window) {
                return false;
            }
            chats.open_tab_in(terminals_window);
            terminal.ask_for_front_once();
            pause_blocking(
                Duration::from_millis(200),
                "when the guard takes longer, or Windows refused, there is one more round",
            );
            shared().from_tabs > before && is_front(owners_window)
        });
        // SAFETY: any number may be asked about.
        let is_down = unsafe { IsIconic(terminals_window) } != 0;
        assert!(!is_down, "the owner's Terminal is minimised");
    }

    pause_blocking(
        CONSOLE_BEFORE,
        "Terminal can ask again when the tab's program is no longer new; a longer pause is as good",
    );
    until_blocking("the front to be given back for the same tab", || {
        let before = shared().from_tabs;
        owners.take_front();
        if !is_front(owners_window) {
            return false;
        }
        terminal.ask_for_front_once();
        pause_blocking(
            Duration::from_millis(200),
            "when Windows refused, it is asked once more",
        );
        shared().from_tabs > before && is_front(owners_window)
    });
}

#[test]
fn the_owners_new_tab_brings_up_their_terminal_while_a_chat_runs_commands() {
    let test = "the_owners_new_tab_brings_up_their_terminal_while_a_chat_runs_commands";
    let Some(_screen) = screen(test) else {
        return;
    };
    let mut terminal = Program::with_window(TERMINAL);
    let mut free = Program::start();
    let terminals_window = terminal.take_front();
    free.open_tab_in(terminals_window);
    let mut owners = Program::start();
    let owners_window = owners.take_front();

    let mut chats = Program::start();
    let _chat = Follower::of(chats.child.id(), "", &[], None).unwrap();
    until_blocking("Windows to tell of windows", || shared().hears);
    owners.take_front();
    until_blocking("the owner's window in front", || is_front(owners_window));
    // A console of the chat's that is in no window of Terminal's.
    chats.open_tab_in(owners_window);
    free.open_tab_in(terminals_window);
    terminal.take_front();
    pause_blocking(
        Duration::from_millis(500),
        "nothing may happen; a slow guard could only miss its mistake",
    );
    assert!(is_front(terminals_window));
}

#[test]
fn a_tap_on_the_owners_terminal_keeps_it_in_front_after_a_chats_new_tab() {
    let test = "a_tap_on_the_owners_terminal_keeps_it_in_front_after_a_chats_new_tab";
    let Some(_screen) = screen(test) else {
        return;
    };
    let mut terminal = Program::with_window(TERMINAL);
    let mut free = Program::start();
    let terminals_window = terminal.take_front();
    free.open_tab_in(terminals_window);
    put_where_taps_come(terminals_window);
    let mut owners = Program::start();
    let owners_window = owners.take_front();
    let mut chats = Program::start();
    let _chat = Follower::of(chats.child.id(), "", &[], None).unwrap();
    until_blocking("Windows to tell of windows", || shared().hears);
    until_blocking("the front to be given back", || {
        let before = shared().from_tabs;
        owners.take_front();
        chats.open_tab_in(terminals_window);
        terminal.ask_for_front_once();
        pause_blocking(
            Duration::from_millis(200),
            "when the guard takes longer, or Windows refused, there is one more round",
        );
        shared().from_tabs > before && is_front(owners_window)
    });

    tap(terminals_window);
    until_blocking("the tap to bring it up", || is_front(terminals_window));
    pause_blocking(
        Duration::from_millis(500),
        "nothing may happen; a slow guard could only miss its mistake",
    );
    assert!(is_front(terminals_window));
}

#[test]
fn a_chats_tab_in_the_window_the_owner_is_in_is_noticed() {
    let Some(_screen) = screen("a_chats_tab_in_the_window_the_owner_is_in_is_noticed") else {
        return;
    };
    let mut terminal = Program::with_window(TERMINAL);
    let mut free = Program::start();
    let terminals_window = terminal.take_front();
    free.open_tab_in(terminals_window);
    let mut owners = Program::start();
    owners.take_front();
    let mut chats = Program::start();
    let _chat = Follower::of(chats.child.id(), "", &[], None).unwrap();
    until_blocking("Windows to tell of windows", || shared().hears);
    let before = shared().in_home;
    until_blocking("the tab to be noticed", || {
        // A chat of a test beside this one can have a new console too. The window would be taken to
        // have come up for that if it did so by itself, and only after UNCLEAR_FOR to be the owner's.
        if !is_front(terminals_window) {
            put_where_taps_come(terminals_window);
            tap(terminals_window);
            pause_blocking(
                Duration::from_millis(200),
                "when the window takes longer, or loses the front again, there is one more tap",
            );
            if !is_front(terminals_window) {
                return false;
            }
        }
        chats.open_tab_in(terminals_window);
        pause_blocking(
            Duration::from_millis(200),
            "when the guard takes longer there is one more tab",
        );
        shared().in_home > before
    });
}

/// With the real Terminal, in a window of its own that it finds by the name.
#[test]
fn terminal_shows_the_tab_again_that_was_shown_before() {
    let Some(_screen) = screen("terminal_shows_the_tab_again_that_was_shown_before") else {
        return;
    };
    let before = all_shown();
    let named = clock();
    let open_tab = || {
        let mut shell = Shell::start();
        // One that a run before left open is not this one, and Windows gives its process id out again.
        let name = format!("feresa-test-{named}");
        shell.run(&format!("wt -w {name} new-tab cmd /d /k rem"));
        shell
    };
    let _first = open_tab();
    let tabs = Tabs::new().unwrap();
    let mut window = ptr::null_mut();
    until_blocking("the window of Terminal's", || {
        let mut new = all_shown().into_iter().filter(|it| !before.contains(it));
        window = new.find(|it| class_of(*it) == TERMINAL).unwrap_or(window);
        !window.is_null()
    });
    // A busy Terminal does not always answer in time, and shows no tab while it goes to another.
    let tab_shown = || {
        let mut tab = None;
        until_blocking("a tab of Terminal's", || {
            tab = tabs.shown_in(window).ok();
            tab.is_some()
        });
        tab.unwrap()
    };
    let first = tab_shown();
    let _second = open_tab();
    until_blocking("the second tab instead", || {
        first.is_shown().is_ok_and(|it| !it)
    });
    let second = tab_shown();
    until_blocking("the first tab to be asked for", || first.show().is_ok());
    until_blocking("the first tab again", || {
        first.is_shown().is_ok_and(|it| it) && second.is_shown().is_ok_and(|it| !it)
    });
}

fn folders() -> Vec<HWND> {
    let mut all = all_shown();
    all.retain(|it| class_of(*it) == HOSTED[0]);
    all
}

/// Explorer has all of them, so no program ends with the test.
struct ClosesFolders(Vec<HWND>);

impl Drop for ClosesFolders {
    fn drop(&mut self) {
        // Explorer may be slow about it, and the next test wants the front. A test that has failed
        // may not fail again here.
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(30) {
            let mut new = folders();
            new.retain(|it| !self.0.contains(it));
            if new.is_empty() {
                return;
            }
            for window in new {
                // SAFETY: the message has no content; the window may be gone.
                unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
            }
            look_again_blocking();
        }
    }
}

#[test]
fn a_folder_that_a_chat_opens_stays_behind() {
    let Some(_screen) = screen("a_folder_that_a_chat_opens_stays_behind") else {
        return;
    };
    let _asking = only_one_asking();
    let folder = || feresa_testing::tempdir().unwrap();
    let (frees_folder, chats_folder) = (folder(), folder());
    let _closes = ClosesFolders(folders());
    let mut owners = Program::start();
    let owners_window = owners.take_front();
    let open = |shell: &mut Shell, folder: &std::path::Path| {
        let before = folders();
        // The one that asks stays, so that a busy machine does not miss it.
        shell.run(&format!(
            "cmd /d /c \"explorer {} & set /p x=\"",
            folder.display()
        ));
        let mut window = ptr::null_mut();
        until_blocking("the folder's window", || {
            let mut new = folders().into_iter().filter(|it| !before.contains(it));
            window = new.next().unwrap_or(window);
            !window.is_null()
        });
        window
    };
    let free = open(&mut Shell::start(), frees_folder.path());
    until_blocking("a folder that is no chat's in front", || is_front(free));

    let mut shell = Shell::start();
    let _chat = Follower::of(shell.child.id(), "", &[], None).unwrap();
    until_blocking("Windows to tell of windows", || shared().hears);
    // Explorer brings a new folder up more than once.
    until_blocking("the owner's window to stay in front", || {
        owners.take_front();
        pause_blocking(
            2 * PRESSED_WITHIN,
            "the front was a folder's, where the owner opens programs, and a test before this one \
             pressed the mouse; a longer pause is as good",
        );
        is_front(owners_window)
    });
    let chats = open(&mut shell, chats_folder.path());
    until_blocking("the owner's window in front again", || {
        is_front(owners_window) && is_above(owners_window, chats)
    });
}

/// A stand-in for a folder the owner has open, which Explorer brings up when a chat opens it too.
#[test]
fn a_folder_the_owner_had_open_does_not_come_up_for_a_chat() {
    let Some(_screen) = screen("a_folder_the_owner_had_open_does_not_come_up_for_a_chat") else {
        return;
    };
    let _asking = only_one_asking();
    let mut folder = Program::with_window(HOSTED[0]);
    let folders_window = folder.take_front();
    let mut owners = Program::start();
    let owners_window = owners.take_front();
    let mut shell = Shell::start();
    let chat = Follower::of(shell.child.id(), "", &[], None).unwrap();
    until_blocking("Windows to tell of windows", || shared().hears);

    until_blocking("the owner's window to stay in front", || {
        owners.take_front();
        pause_blocking(
            2 * PRESSED_WITHIN,
            "a test before this one pressed the mouse, and a window of its can come up late; a \
             longer pause is as good",
        );
        is_front(owners_window)
    });
    folder.take_front();
    pause_blocking(
        Duration::from_millis(500),
        "nothing may happen, as no chat has asked; a slow guard could only miss its mistake",
    );
    // SAFETY: takes nothing.
    let front = unsafe { GetForegroundWindow() };
    let of = (class_of(front), is_front(owners_window));
    assert!(
        front == folders_window,
        "in front, and if the owner's: {of:?}"
    );

    owners.take_front();
    shell.run(r#"cmd /d /c "schtasks /run /tn feresa-test-none & set /p x=""#);
    until_blocking("the chat to have asked Windows", || {
        port::catch_up();
        chat.asked_windows(clock()).is_some()
    });
    folder.take_front();
    until_blocking("the owner's window in front again", || {
        is_front(owners_window)
    });
}
