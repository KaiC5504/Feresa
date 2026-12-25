//! Another core's process, held open so that its pid cannot come to mean another one.

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;

use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    PROCESS_TERMINATE, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};

const FAILED: u32 = 1;

pub(crate) struct Process {
    pub(crate) pid: u32,
    handle: OwnedHandle,
}

impl Process {
    /// The core with this pid, which must run from this one's folder.
    pub(crate) fn of_core(pid: u32) -> io::Result<Process> {
        let rights = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE;
        // SAFETY: a plain open by pid; the result is checked before use.
        let raw = unsafe { OpenProcess(rights, 0, pid) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: OpenProcess succeeded, so `raw` is open and ours alone.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        let process = Process { pid, handle };
        let theirs = process.image()?;
        let own = std::env::current_exe()?;
        let folder = |path: &PathBuf| path.parent()?.canonicalize().ok();
        if folder(&theirs).is_none() || folder(&theirs) != folder(&own) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{} is not a core of this Feresa", theirs.display()),
            ));
        }
        Ok(process)
    }

    fn image(&self) -> io::Result<PathBuf> {
        let mut buffer = vec![0u16; 32 * 1024];
        let mut len = buffer.len() as u32;
        // SAFETY: the buffer holds `len` UTF-16 units, and the handle is open.
        let named = unsafe {
            QueryFullProcessImageNameW(
                self.handle.as_raw_handle(),
                PROCESS_NAME_WIN32,
                buffer.as_mut_ptr(),
                &mut len,
            )
        };
        if named == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(OsString::from_wide(&buffer[..len as usize]).into())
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
