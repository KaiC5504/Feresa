//! Another core's process, held open so that its pid cannot come to mean another one.

use std::io;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::PathBuf;

use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::System::Threading::{
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess,
    WaitForSingleObject,
};

use crate::load::{open_process, tree};

const FAILED: u32 = 1;

pub(crate) struct Process {
    pub(crate) pid: u32,
    handle: OwnedHandle,
}

impl Process {
    /// The core with this pid, which must run from this one's folder.
    pub(crate) fn of_core(pid: u32) -> io::Result<Process> {
        let rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE;
        let handle = open_process(pid, rights).ok_or_else(io::Error::last_os_error)?;
        let theirs = tree::file(&handle)?;
        let own = std::env::current_exe()?;
        let folder = |path: &PathBuf| path.parent()?.canonicalize().ok();
        if folder(&theirs).is_none() || folder(&theirs) != folder(&own) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{} is not a core of this Feresa", theirs.display()),
            ));
        }
        Ok(Process { pid, handle })
    }

    pub(crate) fn has_ended(&self) -> bool {
        // SAFETY: the handle is open for as long as `self` lives.
        unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) == WAIT_OBJECT_0 }
    }

    pub(crate) fn end(&self) {
        // SAFETY: as above.
        unsafe { TerminateProcess(self.handle.as_raw_handle(), FAILED) };
    }
}
