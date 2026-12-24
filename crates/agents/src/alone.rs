//! Starting any program from a process that may run the helper's engine itself (`LocalHost`).
//! A program started the usual way takes every inheritable handle in the process, the pipe ends
//! of an agent the engine is starting at that moment among them, and would hold that agent's
//! output open, and its exit back, for as long as it runs. These wait that moment out.

use std::io;
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle};

use feresa_helper::engine::start_alone;
use windows_sys::Win32::System::Threading::{
    PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, SetProcessInformation,
};

#[expect(
    clippy::disallowed_methods,
    reason = "the one way the core starts a program"
)]
pub fn spawn_alone(command: &mut tokio::process::Command) -> io::Result<tokio::process::Child> {
    let child = start_alone(|| command.spawn())?;
    if let Some(process) = child.raw_handle() {
        // SAFETY: `child` keeps the handle open.
        let _ = at_full_speed(unsafe { BorrowedHandle::borrow_raw(process) });
    }
    Ok(child)
}

#[expect(
    clippy::disallowed_methods,
    reason = "the one way the core starts a program"
)]
pub fn spawn_alone_std(command: &mut std::process::Command) -> io::Result<std::process::Child> {
    let child = start_alone(|| command.spawn())?;
    let _ = at_full_speed(child.as_handle());
    Ok(child)
}

/// Windows slows a program down to save power when none of its windows can be seen, which on a
/// laptop made the same work take five times as long. What it starts does not take this over.
/// The handle has to allow setting information.
pub fn at_full_speed(process: BorrowedHandle<'_>) -> io::Result<()> {
    let speed = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    // SAFETY: the handle is open, and `speed` is what this class takes, with its size.
    let set = unsafe {
        SetProcessInformation(
            process.as_raw_handle(),
            ProcessPowerThrottling,
            (&raw const speed).cast(),
            size_of_val(&speed) as u32,
        )
    };
    match set {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}
