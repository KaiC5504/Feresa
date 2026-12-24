//! While somebody is at the PC, all the chats together keep off a few of its threads. A limit in
//! percent would count for each chat alone, and stop the terminals' and agents' work in turns.

use std::ptr;
use std::time::Duration;

use windows_sys::Win32::System::Power::{
    CallNtPowerInformation, ES_DISPLAY_REQUIRED, SystemExecutionState,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessAffinityMask};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

/// One thread in this many is left free, and always one: 95 % stay for the chats.
const ONE_IN: u32 = 20;
/// Nobody is there after this long without a key or the mouse.
const AWAY: Duration = Duration::from_secs(5 * 60);

/// The PC's threads that this process may use, one bit for each: all of them, but for one that
/// runs in a chat of another Feresa.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Threads {
    pub all: usize,
    /// Those the chats keep to while somebody is there.
    pub shared: usize,
}

impl Threads {
    /// `None` when they cannot be told or there is only one.
    pub fn of_pc() -> Option<Threads> {
        let (mut own, mut all) = (0, 0);
        // SAFETY: the handle always stands for this process, and the out pointers are live.
        let ok = unsafe { GetProcessAffinityMask(GetCurrentProcess(), &mut own, &mut all) };
        (ok != 0).then(|| Threads::new(own)).flatten()
    }

    fn new(all: usize) -> Option<Threads> {
        let count = all.count_ones();
        if count < 2 {
            return None;
        }
        // The lowest ones, where Windows does most of its own work.
        let shared = (0..(count / ONE_IN).max(1)).fold(all, |left, _| left & (left - 1));
        Some(Threads { all, shared })
    }

    /// What of the PC the chats have while somebody is there, in percent.
    pub fn share(self) -> u8 {
        (self.shared.count_ones() * 100 / self.all.count_ones()) as u8
    }
}

pub(super) fn somebody_there() -> bool {
    let mut last = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `last` carries its own size.
    if unsafe { GetLastInputInfo(&mut last) } == 0 {
        return true;
    }
    // SAFETY: plain call. Both count milliseconds and start again from 0 after 49 days.
    let since = unsafe { GetTickCount() }.wrapping_sub(last.dwTime);
    Duration::from_millis(since.into()) < AWAY || screen_kept_on()
}

/// A film or a game played with a gamepad counts as no input, but keeps the screen on.
fn screen_kept_on() -> bool {
    let mut state = 0u32;
    // SAFETY: this level takes nothing in and gives one u32, which `state` is.
    let status = unsafe {
        CallNtPowerInformation(
            SystemExecutionState,
            ptr::null(),
            0,
            (&raw mut state).cast(),
            size_of::<u32>() as u32,
        )
    };
    status == 0 && state & ES_DISPLAY_REQUIRED != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_thread_in_twenty_is_left_free_and_always_one() {
        let of = |count: u32| {
            let threads = Threads::new(usize::MAX >> (usize::BITS - count)).unwrap();
            (threads.shared.count_ones(), threads.share())
        };
        assert_eq!(of(24), (23, 95));
        assert_eq!(of(20), (19, 95));
        assert_eq!(of(48), (46, 95));
        assert_eq!(of(4), (3, 75));
        assert_eq!(Threads::new(1), None);
        assert_eq!(Threads::new(0b1100).unwrap().shared, 0b1000);
    }
}
