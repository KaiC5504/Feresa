use std::io::{self, BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};

use feresa_testing::{pause_blocking, until_blocking};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GW_HWNDNEXT, GetWindow, PostMessageW, WM_CLOSE, WS_OVERLAPPEDWINDOW,
    WS_VISIBLE,
};

use super::*;
use crate::load::Family;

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

/// A program with one window, which it opens in front, and brings there again, at each line it
/// reads.
struct Program {
    child: Child,
    lines: ChildStdin,
    said: io::Lines<BufReader<std::process::ChildStdout>>,
}

impl Program {
    fn start() -> Program {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "--nocapture"])
            .arg("programs::behind::tests::the_program_with_a_window")
            .env(IS_PROGRAM, "1")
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
        writeln!(self.lines, "front").unwrap();
        let line = self
            .said
            .by_ref()
            .map(Result::unwrap)
            .find_map(|line| line.strip_prefix("in front: ").map(str::to_owned));
        let window: usize = line.expect("the program ended").parse().unwrap();
        ptr::with_exposed_provenance_mut(window)
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn the_program_with_a_window() {
    if std::env::var_os(IS_PROGRAM).is_none() {
        return;
    }
    let (send, asked) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in io::stdin().lines() {
            let _ = send.send(line);
        }
    });
    let mut window: HWND = ptr::null_mut();
    loop {
        match asked.recv_timeout(Duration::from_millis(10)) {
            Ok(_) => {
                if window.is_null() {
                    window = open_window();
                }
                until_blocking("the window to take the front", || bring_to_front(window));
                // Past the capture of the test's output, whose own words may stand before it.
                writeln!(io::stdout(), "\nin front: {}", window.expose_provenance()).unwrap();
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => return,
        }
        let mut message = MSG::default();
        // SAFETY: `message` is live, and the window is this thread's.
        while unsafe { PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
            // SAFETY: as above.
            unsafe { DispatchMessageW(&message) };
        }
    }
}

fn open_window() -> HWND {
    let words = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
    let (class, title) = (words("STATIC"), words("Feresa test"));
    // SAFETY: both texts end with a null, and the class is one of Windows' own.
    let window = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            100,
            100,
            400,
            300,
            ptr::null_mut(),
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

/// The screen, for one test at a time; `None` when the test must not run here.
fn screen(test: &str) -> Option<MutexGuard<'static, ()>> {
    static SCREEN: Mutex<()> = Mutex::new(());
    if std::env::var_os(MAY_SHOW).is_none() {
        assert!(std::env::var_os("CI").is_none(), "CI has to set {MAY_SHOW}");
        // Past the capture, which hides the words of a test that passes.
        let said = format!("NOT RUN: {test} opens windows; only CI sets {MAY_SHOW}");
        writeln!(io::stderr(), "{said}").unwrap();
        return None;
    }
    Some(SCREEN.lock().unwrap_or_else(PoisonError::into_inner))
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

fn is_command_window(window: HWND) -> bool {
    [TERMINAL, CLASSIC_CONSOLE].contains(&class_of(window).as_str())
}

#[test]
fn a_chats_command_windows_go_to_the_taskbar_with_either_terminal() {
    let test = "a_chats_command_windows_go_to_the_taskbar_with_either_terminal";
    let Some(_screen) = screen(test) else {
        return;
    };
    let mut owners = Program::start();
    let owners_window = owners.take_front();
    // CI's own can be among them.
    let before = all_shown();
    let opened = || {
        let new = all_shown().into_iter().filter(|it| !before.contains(it));
        new.filter(|it| is_command_window(*it))
    };
    // SAFETY: any number may be asked about.
    let is_down = |window: &HWND| unsafe { IsIconic(*window) } != 0;
    let end = |family: &Family| {
        // Terminal keeps the window of a program that failed, as an ended one has.
        for window in opened() {
            // SAFETY: the window may be gone, which is an error that changes nothing.
            unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
        }
        for it in family.ids().unwrap().into_iter().filter_map(Process::open) {
            if it.key() != family.agent() {
                let _ = it.terminate();
            }
        }
        until_blocking("the command windows to close", || opened().next().is_none());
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
            let done = in_front();
            end(&frees);
            // Otherwise it was taken for one of the chat that a test beside this one has.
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
        assert!(is_front(owners_window));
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
