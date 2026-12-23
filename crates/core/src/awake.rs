//! Keeps the PC from going to sleep by itself.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::{Mutex, PoisonError};

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Power::{
    PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest,
};
use windows_sys::Win32::System::Threading::{
    POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
};

const FOR_PHONES: &str = "Feresa keeps this PC awake so your iPhone can reach it.";
/// `POWER_REQUEST_CONTEXT_VERSION`, which windows-sys leaves out.
const CONTEXT_VERSION: u32 = 0;

/// On while a phone may want to reach the PC.
#[derive(Default)]
pub(crate) struct StayAwake {
    /// Closing it ends the request.
    request: Mutex<Option<OwnedHandle>>,
}

impl StayAwake {
    pub fn set(&self, on: bool) {
        let mut request = self.request.lock().unwrap_or_else(PoisonError::into_inner);
        if !on {
            *request = None;
        } else if request.is_none() {
            match ask(FOR_PHONES) {
                Ok(handle) => *request = Some(handle),
                Err(err) => tracing::warn!("cannot keep the PC awake for phones: {err}"),
            }
        }
    }

    #[cfg(test)]
    pub fn is_on(&self) -> bool {
        self.request.lock().unwrap().is_some()
    }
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
    fn windows_takes_the_request_and_it_ends() {
        let awake = StayAwake::default();
        awake.set(true);
        awake.set(true);
        assert!(awake.is_on());
        awake.set(false);
        assert!(!awake.is_on());
    }
}
