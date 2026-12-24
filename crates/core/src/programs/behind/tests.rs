use std::io::{self, BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, ChildStdin, Command, Stdio};

use feresa_testing::{pause_blocking, until_blocking};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, GW_HWNDNEXT, GetWindow, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

use super::*;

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
        since,
        free,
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

#[test]
fn a_chats_window_stays_behind_the_one_the_owner_is_in() {
    if std::env::var_os(MAY_SHOW).is_none() {
        assert!(std::env::var_os("CI").is_none(), "CI has to set {MAY_SHOW}");
        // Past the capture, which hides the words of a test that passes.
        let said = "NOT RUN: a_chats_window_stays_behind_the_one_the_owner_is_in opens windows";
        writeln!(io::stderr(), "{said}; only CI sets {MAY_SHOW}").unwrap();
        return;
    }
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
    let family = Arc::new(Family::of(chats.child.id()).unwrap());
    keep(&family);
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
