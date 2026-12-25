//! The mouse and the keyboard, on whichever desktop has the input: the owner's, the lock screen's or an admin
//! prompt's.

use std::collections::BTreeSet;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use feresa_protocol::{ScreenAsk, ScreenButton, ScreenTold};
use windows::Win32::Foundation::{HANDLE, RECT};
use windows::Win32::System::RemoteDesktop::{
    WTS_CURRENT_SESSION, WTSFreeMemory, WTSINFOEXW, WTSQuerySessionInformationW, WTSSessionInfoEx,
};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_ACCESS_FLAGS, DESKTOP_CONTROL_FLAGS, GetUserObjectInformationW, HDESK,
    OpenInputDesktop, SetThreadDesktop, UOI_NAME,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE,
    MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL,
    MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, SendInput, VK_PAUSE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use windows::core::PWSTR;

use super::agent::Shared;
use super::keys::scan_of;
use super::text_of;

const ALL: u32 = 0x1000_0000;
/// The longest a thread may be on a desktop that is no longer the one in front.
const LOOK_EVERY: Duration = Duration::from_millis(100);

/// The desktop a thread works on. Only for threads without windows, as Windows moves no other.
pub(super) struct Desktop {
    now: Option<HDESK>,
    name: String,
    looked: Instant,
}

impl Desktop {
    pub(super) fn new() -> Self {
        let mut own = Desktop {
            now: None,
            name: String::new(),
            looked: Instant::now(),
        };
        own.follow();
        own
    }

    /// Goes to the desktop that has the input now; whether that is another one than before.
    pub(super) fn follow(&mut self) -> bool {
        self.looked = Instant::now();
        // SAFETY: the handle is closed below or kept until the next one took its place.
        unsafe {
            let Ok(desk) =
                OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_ACCESS_FLAGS(ALL))
            else {
                return false;
            };
            let mut name = [0u16; 64];
            let _ = GetUserObjectInformationW(
                HANDLE(desk.0),
                UOI_NAME,
                Some(name.as_mut_ptr().cast()),
                size_of_val(&name) as u32,
                None,
            );
            let name = text_of(&name);
            if (self.now.is_some() && name == self.name) || SetThreadDesktop(desk).is_err() {
                let _ = CloseDesktop(desk);
                return false;
            }
            if let Some(before) = self.now.replace(desk) {
                let _ = CloseDesktop(before);
            }
            self.name = name;
            true
        }
    }

    /// As `follow`, when it is time to look again.
    pub(super) fn keep_up(&mut self) -> bool {
        self.looked.elapsed() >= LOOK_EVERY && self.follow()
    }

    /// Whether the lock screen or an admin prompt is there, not the owner's own desktop.
    pub(super) fn is_guarded(&self) -> bool {
        !self.name.eq_ignore_ascii_case("Default") || is_locked()
    }
}

/// Whether the lock screen is up, whose picture is on the owner's own desktop.
fn is_locked() -> bool {
    const UNLOCKED: i32 = 1;
    let (mut info, mut len) = (PWSTR::null(), 0);
    // SAFETY: Windows gives a whole struct, freed here.
    unsafe {
        let asked = WTSQuerySessionInformationW(
            None,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut info,
            &mut len,
        );
        if asked.is_err() {
            return true;
        }
        let flags = (*info.0.cast::<WTSINFOEXW>())
            .Data
            .WTSInfoExLevel1
            .SessionFlags;
        WTSFreeMemory(info.0.cast());
        flags != UNLOCKED
    }
}

/// Where on the desktop the picture is.
pub(super) type Place = Arc<Mutex<RECT>>;

fn mouse(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data as u32,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn key(scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn pressed(code: &str, down: bool) -> Option<INPUT> {
    // Its place is a row of three codes, which `SendInput` does not take.
    if code == "Pause" {
        let flags = if down {
            KEYBD_EVENT_FLAGS(0)
        } else {
            KEYEVENTF_KEYUP
        };
        let mut input = key(0, flags);
        input.Anonymous.ki.wVk = VK_PAUSE;
        return Some(input);
    }
    let (scan, extended) = scan_of(code)?;
    let mut flags = KEYEVENTF_SCANCODE;
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    Some(key(scan, flags))
}

fn button(which: ScreenButton, down: bool) -> INPUT {
    let (flags, data) = match (which, down) {
        (ScreenButton::Left, true) => (MOUSEEVENTF_LEFTDOWN, 0),
        (ScreenButton::Left, false) => (MOUSEEVENTF_LEFTUP, 0),
        (ScreenButton::Right, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
        (ScreenButton::Right, false) => (MOUSEEVENTF_RIGHTUP, 0),
        (ScreenButton::Middle, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
        (ScreenButton::Middle, false) => (MOUSEEVENTF_MIDDLEUP, 0),
        (ScreenButton::Back, true) => (MOUSEEVENTF_XDOWN, 1),
        (ScreenButton::Back, false) => (MOUSEEVENTF_XUP, 1),
        (ScreenButton::Forward, true) => (MOUSEEVENTF_XDOWN, 2),
        (ScreenButton::Forward, false) => (MOUSEEVENTF_XUP, 2),
    };
    mouse(0, 0, data, flags)
}

/// `part` of the way along a side that begins at `from` and is `length` long, in the 65536 steps in which
/// `SendInput` counts the whole desktop.
fn steps(part: f32, from: i32, length: i32, all_from: i32, all: i32) -> i32 {
    let at =
        (f64::from(part.clamp(0.0, 1.0)) * f64::from(length)).min(f64::from(length - 1).max(0.0));
    let at = f64::from(from - all_from) + at.floor() + 0.5;
    (at * 65536.0 / f64::from(all.max(1))) as i32
}

fn moved(x: f32, y: f32, place: &Place) -> INPUT {
    let r = *place.lock().unwrap();
    // SAFETY: plain queries.
    let [left, top, width, height] = unsafe {
        [
            SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN,
            SM_CXVIRTUALSCREEN,
            SM_CYVIRTUALSCREEN,
        ]
        .map(|what| GetSystemMetrics(what))
    };
    mouse(
        steps(x, r.left, r.right - r.left, left, width),
        steps(y, r.top, r.bottom - r.top, top, height),
        0,
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
    )
}

/// Moves the pointer by a point, upon which Windows gives the picture of a screen where nothing moves.
pub(super) fn stir(right: bool) {
    let by = if right { 1 } else { -1 };
    send_here(&[mouse(by, 0, 0, MOUSEEVENTF_MOVE)]);
}

/// Does what is asked until nobody asks any more, and then lets go of everything.
pub(super) fn run(asks: &Receiver<ScreenAsk>, place: &Place, shared: &Shared) {
    let mut desktop = Desktop::new();
    let mut keys = BTreeSet::new();
    let mut buttons = Vec::new();
    loop {
        let ask = asks.recv().ok();
        let done = ask.is_none();
        let (ask, from_claude) = match ask.unwrap_or(ScreenAsk::LetGo) {
            ScreenAsk::FromClaude { input } => (*input, true),
            ask => (ask, false),
        };
        if from_claude {
            desktop.follow();
            if desktop.is_guarded() {
                shared.out.told(&ScreenTold::Guarded { on: true });
                continue;
            }
        }
        let inputs = match ask {
            ScreenAsk::Move { x, y } => vec![moved(x, y, place)],
            ScreenAsk::Button {
                button: which,
                down,
            } => {
                buttons.retain(|it| *it != which);
                if down {
                    buttons.push(which);
                }
                vec![button(which, down)]
            }
            ScreenAsk::Wheel { x, y } => [(x, MOUSEEVENTF_HWHEEL), (y, MOUSEEVENTF_WHEEL)]
                .into_iter()
                .filter(|(by, _)| *by != 0)
                .map(|(by, how)| mouse(0, 0, by, how))
                .collect(),
            ScreenAsk::Key { code, down } => {
                let input = pressed(&code, down);
                if down && input.is_some() {
                    keys.insert(code);
                } else {
                    keys.remove(&code);
                }
                input.into_iter().collect()
            }
            ScreenAsk::Type { text } => text
                .encode_utf16()
                .flat_map(|unit| match unit {
                    0x0a => [pressed("Enter", true), pressed("Enter", false)],
                    0x09 => [pressed("Tab", true), pressed("Tab", false)],
                    unit => [
                        Some(key(unit, KEYEVENTF_UNICODE)),
                        Some(key(unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)),
                    ],
                })
                .flatten()
                .collect(),
            ScreenAsk::LetGo => std::mem::take(&mut keys)
                .iter()
                .filter_map(|code| pressed(code, false))
                .chain(buttons.drain(..).map(|which| button(which, false)))
                .collect(),
            _ => Vec::new(),
        };
        if from_claude {
            send_here(&inputs);
        } else {
            desktop.keep_up();
            send(&inputs, &mut desktop);
        }
        if done || shared.done.load(Relaxed) && keys.is_empty() && buttons.is_empty() {
            return;
        }
    }
}

/// Whether anything went in: nothing does when another desktop came to the front since the last look.
fn send_here(inputs: &[INPUT]) -> bool {
    // SAFETY: a slice of whole inputs and their size.
    unsafe { SendInput(inputs, size_of::<INPUT>() as i32) != 0 }
}

fn send(inputs: &[INPUT], desktop: &mut Desktop) {
    if !inputs.is_empty() && !send_here(inputs) && desktop.follow() {
        send_here(inputs);
    }
}

#[cfg(test)]
mod tests {
    use super::steps;

    #[test]
    fn a_place_in_the_picture_is_the_same_pixel_there() {
        // As Windows turns it back into a pixel.
        let pixel = |part, from, length, all_from, all| {
            steps(part, from, length, all_from, all) * all / 65536 + all_from
        };
        assert_eq!(pixel(0.0, 0, 2560, 0, 2560), 0);
        assert_eq!(pixel(0.5, 0, 2560, 0, 2560), 1280);
        assert_eq!(pixel(1.0, 0, 2560, 0, 2560), 2559);
        // A second display left of the main one.
        assert_eq!(pixel(0.0, -1920, 1920, -1920, 4480), -1920);
        assert_eq!(pixel(1.0, -1920, 1920, -1920, 4480), -1);
        for x in [0, 1, 333, 1279, 2559] {
            assert_eq!(pixel((x as f32 + 0.5) / 2560.0, 0, 2560, 0, 2560), x);
        }
    }
}
