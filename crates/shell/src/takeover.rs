//! A new window taking over from the one an update replaces with no gap on screen: it paints
//! hidden while the old one stays up, shows itself where and as the old one is shown, and only
//! then tells the old one to go.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::Path;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{HWND, RECT, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, GetCurrentProcess, OpenEventW, SetEvent, TerminateProcess,
    WaitForMultipleObjects,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, GWL_STYLE, GetForegroundWindow, GetWindowLongW, GetWindowPlacement,
    GetWindowRect, IsIconic, IsWindowVisible, IsZoomed, SET_WINDOW_POS_FLAGS, SW_HIDE,
    SW_SHOWMAXIMIZED, SW_SHOWMINNOACTIVE, SW_SHOWNORMAL, SWP_FRAMECHANGED, SWP_HIDEWINDOW,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowLongW, SetWindowPlacement,
    SetWindowPos, ShowWindow, WINDOWPLACEMENT, WS_MAXIMIZE,
};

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
    child: Child,
}

impl Handoff {
    /// Starts the new window outside this one's job, so it outlives this window's exit, and lets it
    /// take the foreground this window may hold.
    pub fn start(install_dir: &Path, hwnd: isize) -> io::Result<Handoff> {
        use std::os::windows::process::CommandExt;

        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        const ERROR_ACCESS_DENIED: i32 = 5;
        let pid = std::process::id();
        let ready = ReadyEvent::mine()?;
        let mut command = Command::new(install_dir.join(DESKTOP_EXE));
        command
            .arg(TAKE_OVER)
            .arg(pid.to_string())
            .arg(hwnd.to_string());
        let child = match command.creation_flags(CREATE_BREAKAWAY_FROM_JOB).spawn() {
            Err(err) if err.raw_os_error() == Some(ERROR_ACCESS_DENIED) => {
                command.creation_flags(0).spawn()?
            }
            other => other?,
        };
        // SAFETY: a plain call with a pid.
        unsafe { AllowSetForegroundWindow(child.id()) };
        Ok(Handoff { ready, child })
    }

    /// Waits for the new window to say it is on screen, or to exit first.
    pub fn wait(&self, at_most: Duration) -> Outcome {
        let handles = [self.ready.as_raw_handle(), self.child.as_raw_handle()];
        let millis = u32::try_from(at_most.as_millis()).unwrap_or(u32::MAX);
        // SAFETY: both handles stay open for the call.
        match unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, millis) } {
            WAIT_OBJECT_0 => Outcome::Ready,
            n if n == WAIT_OBJECT_0 + 1 => Outcome::Exited,
            _ => Outcome::TimedOut,
        }
    }

    /// Stops a new window that never got ready, so it cannot show up after its update was undone.
    pub fn abandon(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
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

/// Gives the hidden new window the old one's place and size, so its page lays out at the size it
/// will show at. Moving to a screen at another scale makes the window library rescale the window,
/// so a second call lands on the size asked for.
pub fn copy_place(new: isize, old: isize) -> Option<WINDOWPLACEMENT> {
    let mut place = placement(hwnd(old))?;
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
    // SAFETY: plain calls, with a struct of plain data, and Windows checks the old handle.
    unsafe {
        let mut rect: RECT = std::mem::zeroed();
        GetWindowRect(old, &mut rect);
        SetWindowLongW(
            new,
            GWL_STYLE,
            GetWindowLongW(new, GWL_STYLE) | WS_MAXIMIZE as i32,
        );
        SetWindowPos(
            new,
            old,
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            SWP_NOACTIVATE | SWP_FRAMECHANGED | how,
        );
    }
}

static TELL_ON_FOCUS: AtomicBool = AtomicBool::new(false);

/// Shows the new window as the old one is shown, straight above it when in front and straight
/// below it otherwise, so the old one covers any frame of the change. Only a window in front is
/// activated: one shown behind or minimized never takes the keyboard from the owner's other work.
pub fn show_in_place(new: isize, old: isize) -> Shown {
    let (new, old_raw) = (hwnd(new), old);
    let old = hwnd(old);
    let state = state_of(old_raw);
    let Some(mut place) = copy_place(new as isize, old_raw) else {
        return Shown::Hidden;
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
            Shown::Front => {
                ShowWindow(
                    new,
                    if IsZoomed(old) != 0 {
                        SW_SHOWMAXIMIZED
                    } else {
                        SW_SHOWNORMAL
                    },
                );
            }
            Shown::Behind if IsZoomed(old) != 0 => mark_maximized(new, old, SWP_SHOWWINDOW),
            Shown::Behind => {
                SetWindowPos(
                    new,
                    old,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
    }
    if matches!(state, Shown::Behind | Shown::Minimized) {
        TELL_ON_FOCUS.store(true, Ordering::Relaxed);
    }
    state
}

/// The window library re-applies its own idea of the window on every change it makes, and a
/// window it thinks hidden gets hidden again. Telling it shows the window with activation, so a
/// window shown behind is told once the owner brings it forward.
pub fn tell_on_focus() -> bool {
    TELL_ON_FOCUS.swap(false, Ordering::Relaxed)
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
    fn the_new_window_is_shown_as_the_old_one_was() {
        assert_eq!(shown(false, false, true), Shown::Hidden);
        assert_eq!(shown(false, true, false), Shown::Hidden);
        assert_eq!(shown(true, true, true), Shown::Minimized);
        assert_eq!(shown(true, false, true), Shown::Front);
        assert_eq!(shown(true, false, false), Shown::Behind);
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
            child: Command::new("cmd")
                .args(["/c", "ping -n 3 127.0.0.1 >nul"])
                .spawn()
                .unwrap(),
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
            child: Command::new("cmd").args(["/c", "exit 0"]).spawn().unwrap(),
        };
        assert!(matches!(
            gone.wait(Duration::from_secs(10)),
            Outcome::Exited
        ));
    }
}
