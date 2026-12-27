//! A new window taking over from the one an update replaces with no gap on screen: it stands
//! straight behind the old one, as large as that is, until its page is drawn, and only then comes
//! forward and tells the old one to go.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::Path;
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{HWND, RECT, WAIT_OBJECT_0};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows_sys::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, GetCurrentProcess, OpenEventW, SetEvent, TerminateProcess,
    WaitForMultipleObjects,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, GWL_STYLE, GetForegroundWindow, GetWindowLongW, GetWindowPlacement,
    GetWindowRect, IsIconic, IsWindowVisible, IsZoomed, SET_WINDOW_POS_FLAGS, SW_HIDE,
    SW_SHOWMINNOACTIVE, SWP_FRAMECHANGED, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SetWindowLongW, SetWindowPlacement, SetWindowPos, WINDOWPLACEMENT, WS_MAXIMIZE,
};

use crate::quiet::{self, Started};
use crate::update::DESKTOP_EXE;

/// Ends this program after `at_most`, should it still be here: the next window waits for it to go.
pub fn end_within(at_most: Duration) {
    thread::spawn(move || {
        thread::sleep(at_most);
        // SAFETY: the pseudo handle of this process needs no closing.
        unsafe { TerminateProcess(GetCurrentProcess(), 0) };
    });
}

/// The flag a taking-over window gets, with the pid and window handle of the one it replaces.
pub const TAKE_OVER: &str = "--take-over";

/// Beside `TAKE_OVER`: the web pages stay in the window of the older program, which goes on for them and is reached by
/// this pipe. A change to what the two say to each other needs another flag. A build names its own in its manifest, so that
/// none is given one it would not understand.
pub const LEAVES_PAGES: &str = "--leaves-pages-1";

pub fn pages_stay(args: impl IntoIterator<Item = String>) -> Option<String> {
    let mut args = args.into_iter();
    args.find(|arg| arg == LEAVES_PAGES)?;
    args.next()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Predecessor {
    pub pid: u32,
    pub hwnd: isize,
}

pub fn predecessor(args: impl IntoIterator<Item = String>) -> Option<Predecessor> {
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == TAKE_OVER {
            let pid = args.next()?.parse().ok()?;
            let hwnd = args.next()?.parse().ok()?;
            return Some(Predecessor { pid, hwnd });
        }
    }
    None
}

/// How long a window that comes beside the older one may take. That one can be used all the while.
pub const SHOWS_BESIDE_WITHIN: Duration = Duration::from_secs(90);

/// What `feresa.exe` ends with when the window it started did not show in that time.
pub const TOO_LATE: u32 = 2;

fn ready_event(pid: u32) -> Vec<u16> {
    format!("Local\\feresa-window-ready-{pid}")
        .encode_utf16()
        .chain(Some(0))
        .collect()
}

/// What a window that takes over from this program sets once it shows. It has to be there before
/// that one starts, so the signal cannot come too early to be seen.
pub struct ReadyEvent(OwnedHandle);

impl ReadyEvent {
    /// The one that `pid` waits for.
    pub fn of(pid: u32) -> io::Result<Self> {
        const SYNCHRONIZE: u32 = 0x0010_0000;
        let name = ready_event(pid);
        // SAFETY: the name is NUL-terminated and outlives the call; a null handle is checked, and the fresh one is
        // owned here.
        unsafe {
            let raw = OpenEventW(SYNCHRONIZE, 0, name.as_ptr());
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(OwnedHandle::from_raw_handle(raw)))
        }
    }

    pub fn mine() -> io::Result<Self> {
        let name = ready_event(std::process::id());
        // SAFETY: the name is NUL-terminated and outlives the call; a null handle is checked, and
        // the fresh one is owned here.
        unsafe {
            let raw = CreateEventW(std::ptr::null(), 1, 0, name.as_ptr());
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(OwnedHandle::from_raw_handle(raw)))
        }
    }
}

impl AsRawHandle for ReadyEvent {
    fn as_raw_handle(&self) -> RawHandle {
        self.0.as_raw_handle()
    }
}

pub enum Outcome {
    Ready,
    Exited,
    TimedOut,
}

/// The old window's end.
pub struct Handoff {
    ready: ReadyEvent,
    child: Started,
}

impl Handoff {
    /// Starts the new window outside this one's job, so it outlives this window's exit, and lets it
    /// take the foreground this window may hold. `pages` is the pipe for the pages that stay here.
    pub fn start(install_dir: &Path, hwnd: isize, pages: Option<&str>) -> io::Result<Handoff> {
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        const ERROR_ACCESS_DENIED: i32 = 5;
        let pid = std::process::id();
        let ready = ReadyEvent::mine()?;
        let exe = install_dir.join(DESKTOP_EXE);
        let mut args = vec![
            TAKE_OVER.into(),
            pid.to_string().into(),
            hwnd.to_string().into(),
        ];
        if let Some(pipe) = pages {
            args.extend([LEAVES_PAGES.into(), pipe.into()]);
        }
        let child = match quiet::start(&exe, &args, CREATE_BREAKAWAY_FROM_JOB) {
            Err(err) if err.raw_os_error() == Some(ERROR_ACCESS_DENIED) => {
                quiet::start(&exe, &args, 0)?
            }
            other => other?,
        };
        // SAFETY: a plain call with a pid.
        unsafe { AllowSetForegroundWindow(child.id()) };
        Ok(Handoff { ready, child })
    }

    /// Waits for the new window to say it is on screen, or to exit first.
    pub fn wait(&self, at_most: Duration) -> Outcome {
        match wait_for(&self.ready, &self.child, at_most) {
            Outcome::Exited if self.child.exit_code() == TOO_LATE => Outcome::TimedOut,
            other => other,
        }
    }

    /// Stops a new window that never got ready, so it cannot show up after its update was undone.
    pub fn abandon(self) {
        self.child.end();
    }
}

/// Waits for `child` to say by `ready` that it is on screen, or to exit first.
pub fn wait_for(ready: &ReadyEvent, child: &Started, at_most: Duration) -> Outcome {
    let handles = [ready.as_raw_handle(), child.as_raw_handle()];
    let millis = u32::try_from(at_most.as_millis()).unwrap_or(u32::MAX);
    // SAFETY: both handles stay open for the call.
    match unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, millis) } {
        WAIT_OBJECT_0 => Outcome::Ready,
        n if n == WAIT_OBJECT_0 + 1 => Outcome::Exited,
        _ => Outcome::TimedOut,
    }
}

/// The new window's end: it is on screen in the old one's place.
pub fn signal_ready(pid: u32) {
    let name = ready_event(pid);
    // SAFETY: the name is NUL-terminated; a null handle is checked and the owned one closes it.
    unsafe {
        let raw = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
        if raw.is_null() {
            return;
        }
        let event = OwnedHandle::from_raw_handle(raw);
        SetEvent(event.as_raw_handle());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    /// In the tray.
    Hidden,
    Minimized,
    /// On screen while the owner works in another window.
    Behind,
    /// In front, with the keyboard.
    Front,
}

pub fn shown(visible: bool, minimized: bool, foreground: bool) -> Shown {
    match (visible, minimized, foreground) {
        (false, _, _) => Shown::Hidden,
        (true, true, _) => Shown::Minimized,
        (true, false, true) => Shown::Front,
        (true, false, false) => Shown::Behind,
    }
}

/// How another program's window stands on screen.
pub fn state_of(window: isize) -> Shown {
    let window = hwnd(window);
    // SAFETY: reading another process's top-level window is allowed; a closed handle answers false.
    unsafe {
        shown(
            IsWindowVisible(window) != 0,
            IsIconic(window) != 0,
            GetForegroundWindow() == window,
        )
    }
}

fn hwnd(raw: isize) -> HWND {
    raw as HWND
}

fn placement(window: HWND) -> Option<WINDOWPLACEMENT> {
    // SAFETY: the struct is plain data sized for the call.
    unsafe {
        let mut place: WINDOWPLACEMENT = std::mem::zeroed();
        place.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
        (GetWindowPlacement(window, &mut place) != 0).then_some(place)
    }
}

/// Whether Windows may let the window grow in and fade out, through which the screen behind it shows.
fn moves_softly(window: HWND, may: bool) {
    let never = i32::from(!may);
    // SAFETY: the value is of the size the attribute has and outlives the call.
    unsafe {
        DwmSetWindowAttribute(
            window,
            DWMWA_TRANSITIONS_FORCEDISABLED as u32,
            (&raw const never).cast(),
            std::mem::size_of::<i32>() as u32,
        );
    }
}

/// Gives the hidden new window the old one's place and size, so its page lays out at the size it
/// will show at. Moving to a screen at another scale makes the window library rescale the window,
/// so a second call lands on the size asked for.
pub fn copy_place(new: isize, old: isize) -> Option<WINDOWPLACEMENT> {
    let mut place = placement(hwnd(old))?;
    moves_softly(hwnd(new), false);
    let restore = place.showCmd;
    place.showCmd = SW_HIDE as u32;
    // SAFETY: plain calls on a window this process owns, with a filled struct.
    unsafe {
        SetWindowPlacement(hwnd(new), &place);
        SetWindowPlacement(hwnd(new), &place);
    }
    place.showCmd = restore;
    Some(place)
}

/// Windows has no maximize that leaves the window behind or hidden: the style marks it maximized,
/// restoring to the place `copy_place` gave it, and the old window's own rectangle gives the size.
///
/// # Safety
/// `new` is a window of this process.
unsafe fn mark_maximized(new: HWND, old: HWND, how: SET_WINDOW_POS_FLAGS) {
    // SAFETY: plain calls on this process's window.
    unsafe {
        SetWindowLongW(
            new,
            GWL_STYLE,
            GetWindowLongW(new, GWL_STYLE) | WS_MAXIMIZE as i32,
        );
        lay_behind(new, old, SWP_FRAMECHANGED | how);
    }
}

/// Straight behind the old window and as large as that is, wherever it stands.
///
/// # Safety
/// `new` is a window of this process.
unsafe fn lay_behind(new: HWND, old: HWND, how: SET_WINDOW_POS_FLAGS) {
    // SAFETY: plain calls, with a struct of plain data, and Windows checks the old handle.
    unsafe {
        let mut rect: RECT = std::mem::zeroed();
        GetWindowRect(old, &mut rect);
        SetWindowPos(
            new,
            old,
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            SWP_NOACTIVATE | how,
        );
    }
}

/// Shows the new window as the old one is shown and straight below it, so the old one covers it
/// while it still draws. It never takes the keyboard: one whose old window is in front is brought
/// forward by its program once it is drawn.
pub fn show_in_place(new: isize, old: isize) {
    let (new, old_raw) = (hwnd(new), old);
    let old = hwnd(old);
    let state = state_of(old_raw);
    let Some(mut place) = copy_place(new as isize, old_raw) else {
        return;
    };
    // SAFETY: plain calls on this process's window, placed relative to the old one.
    unsafe {
        match state {
            Shown::Hidden if IsZoomed(old) != 0 => mark_maximized(new, old, SWP_HIDEWINDOW),
            Shown::Hidden => {}
            Shown::Minimized => {
                place.showCmd = SW_SHOWMINNOACTIVE as u32;
                SetWindowPlacement(new, &place);
            }
            _ if IsZoomed(old) != 0 => mark_maximized(new, old, SWP_SHOWWINDOW),
            Shown::Front | Shown::Behind => lay_behind(new, old, SWP_SHOWWINDOW),
        }
    }
}

/// The new window is drawn. True when it is to come forward, as the old one is in front.
pub fn is_drawn(new: isize, old: isize) -> bool {
    moves_softly(hwnd(new), true);
    state_of(old) == Shown::Front
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn a_taking_over_window_knows_the_one_it_replaces() {
        assert_eq!(
            predecessor(args(&["feresa.exe", "--take-over", "4242", "131234"])),
            Some(Predecessor {
                pid: 4242,
                hwnd: 131234
            })
        );
        assert_eq!(predecessor(args(&["feresa.exe"])), None);
        assert_eq!(
            predecessor(args(&["feresa.exe", "--take-over", "4242"])),
            None
        );
        assert_eq!(
            predecessor(args(&["feresa.exe", "--take-over", "x", "1"])),
            None
        );
    }

    #[test]
    fn a_window_hears_that_the_pages_stay_and_where() {
        let stays = args(&[
            "feresa.exe",
            "--take-over",
            "4242",
            "1",
            LEAVES_PAGES,
            "feresa-pages-ab",
        ]);
        assert_eq!(pages_stay(stays), Some("feresa-pages-ab".into()));
        assert_eq!(
            pages_stay(args(&["feresa.exe", "--take-over", "4242", "1"])),
            None
        );
        assert_eq!(pages_stay(args(&["feresa.exe", LEAVES_PAGES])), None);
    }

    #[test]
    fn the_new_window_is_shown_as_the_old_one_was() {
        assert_eq!(shown(false, false, true), Shown::Hidden);
        assert_eq!(shown(false, true, false), Shown::Hidden);
        assert_eq!(shown(true, true, true), Shown::Minimized);
        assert_eq!(shown(true, false, true), Shown::Front);
        assert_eq!(shown(true, false, false), Shown::Behind);
    }

    fn pings(times: &str) -> Started {
        let args = ["-n", times, "127.0.0.1"].map(Into::into);
        quiet::start(Path::new(r"C:\Windows\System32\ping.exe"), &args, 0).unwrap()
    }

    #[test]
    fn the_old_window_hears_when_the_new_one_is_ready_or_gone() {
        // A stand-in for the new window: it signals the old window's event, then exits.
        let pid = std::process::id();
        let name = ready_event(pid);
        let raw = unsafe { CreateEventW(std::ptr::null(), 1, 0, name.as_ptr()) };
        assert!(!raw.is_null());
        let ready = unsafe { OwnedHandle::from_raw_handle(raw) };
        let waiting = Handoff {
            ready: ReadyEvent(ready),
            child: pings("60"),
        };
        assert!(matches!(
            waiting.wait(Duration::from_millis(50)),
            Outcome::TimedOut
        ));
        signal_ready(pid);
        assert!(matches!(
            waiting.wait(Duration::from_secs(5)),
            Outcome::Ready
        ));
        waiting.abandon();

        let name = ready_event(pid);
        let raw = unsafe { CreateEventW(std::ptr::null(), 1, 0, name.as_ptr()) };
        let gone = Handoff {
            ready: unsafe { ReadyEvent(OwnedHandle::from_raw_handle(raw)) },
            child: pings("1"),
        };
        assert!(matches!(
            gone.wait(Duration::from_secs(10)),
            Outcome::Exited
        ));

        // It ends with 2 when it is asked nothing it knows.
        let late = quiet::start(
            Path::new(r"C:\Windows\System32\where.exe"),
            &["/nothing".into()],
            0,
        );
        let late = Handoff {
            ready: ReadyEvent::mine().unwrap(),
            child: late.unwrap(),
        };
        assert!(matches!(
            late.wait(Duration::from_secs(10)),
            Outcome::TimedOut
        ));
    }
}
