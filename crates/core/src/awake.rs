//! Keeps the PC from going to sleep by itself.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::{Mutex, MutexGuard};

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Power::{
    GetSystemPowerStatus, PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest,
    SYSTEM_POWER_STATUS,
};
use windows_sys::Win32::System::Threading::{
    POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
};

const FOR_PHONES: &str = "Feresa keeps this PC awake so your iPhone can reach it.";
/// `POWER_REQUEST_CONTEXT_VERSION`, which windows-sys leaves out.
const CONTEXT_VERSION: u32 = 0;

/// On while a phone may want to reach the PC, but not at the cost of a laptop's battery.
#[derive(Default)]
pub(crate) struct StayAwake(Mutex<Wanted>);

#[derive(Default)]
struct Wanted {
    on: bool,
    /// Closing it ends the request.
    request: Option<OwnedHandle>,
}

impl StayAwake {
    pub fn set(&self, on: bool) {
        self.lock().on = on;
        self.look_again();
    }

    /// Goes by where the power comes from now, which Windows tells no service of by itself.
    pub fn look_again(&self) {
        self.go_by(on_battery());
    }

    fn go_by(&self, on_battery: bool) {
        let mut wanted = self.lock();
        if !wanted.on || on_battery {
            wanted.request = None;
        } else if wanted.request.is_none() {
            match ask(FOR_PHONES) {
                Ok(handle) => wanted.request = Some(handle),
                Err(err) => tracing::warn!("cannot keep the PC awake for phones: {err}"),
            }
        }
    }

    /// Whether Windows is asked to stay awake now.
    pub fn is_held(&self) -> bool {
        self.lock().request.is_some()
    }

    fn lock(&self) -> MutexGuard<'_, Wanted> {
        crate::lock(&self.0)
    }

    #[cfg(test)]
    pub fn is_wanted(&self) -> bool {
        self.lock().on
    }
}

fn on_battery() -> bool {
    const BATTERY: u8 = 0;
    let mut power = SYSTEM_POWER_STATUS::default();
    // SAFETY: `power` is the struct the call fills in.
    let known = unsafe { GetSystemPowerStatus(&mut power) } != 0;
    known && power.ACLineStatus == BATTERY
}

/// Awake until the handle is dropped. The screen may still turn off, and Sleep picked by hand still
/// works. `powercfg /requests` shows the reason.
pub(crate) fn ask(reason: &str) -> io::Result<OwnedHandle> {
    let mut reason: Vec<u16> = reason.encode_utf16().chain([0]).collect();
    let context = REASON_CONTEXT {
        Version: CONTEXT_VERSION,
        Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
        Reason: REASON_CONTEXT_0 {
            SimpleReasonString: reason.as_mut_ptr(),
        },
    };
    // SAFETY: the context and the text it points at outlive the call, which copies them.
    let handle = unsafe { PowerCreateRequest(&context) };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: Windows just gave us this handle, and nothing else owns it.
    let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
    // SAFETY: the handle is a power request, open until `handle` is dropped.
    if unsafe { PowerSetRequest(handle.as_raw_handle(), PowerRequestSystemRequired) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_is_asked_only_while_it_is_wanted_and_plugged_in() {
        let awake = StayAwake::default();
        let is_on = || awake.lock().request.is_some();
        awake.go_by(false);
        assert!(!is_on());
        awake.set(true);
        for (on_battery, on) in [(false, true), (false, true), (true, false), (false, true)] {
            awake.go_by(on_battery);
            assert_eq!(is_on(), on);
        }
        awake.set(false);
        assert!(!is_on());
    }
}
