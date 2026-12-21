//! A Job Object that holds one child's whole process tree.

use std::io;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::ptr;

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};

use super::spawn::{check, owned};

/// The exit code every process ended through the job gets.
const KILLED: u32 = 1;

/// A Job Object with kill-on-close: when its handle closes, every process in it ends. Only the
/// helper holds the handle, so a helper that dies takes every tree with it.
pub(super) struct Job(OwnedHandle);

impl Job {
    pub(super) fn new() -> io::Result<Job> {
        // SAFETY: both pointers may be null (default security, so not inheritable; no name);
        // the result is a fresh handle or null, which `owned` checks.
        let job = Job(unsafe { owned(CreateJobObjectW(ptr::null(), ptr::null())) }?);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: `limits` is the struct this information class expects, passed with its size.
        check(unsafe {
            SetInformationJobObject(
                job.raw(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
        })?;
        Ok(job)
    }

    /// For a process created suspended, so nothing it starts can be outside the job.
    pub(super) fn assign(&self, process: HANDLE) -> io::Result<()> {
        // SAFETY: the job handle is open for as long as `self` lives; the caller's is too.
        check(unsafe { AssignProcessToJobObject(self.raw(), process) })
    }

    pub(super) fn terminate(&self) {
        // SAFETY: the job handle is open for as long as `self` lives. A failure leaves the
        // tree to kill-on-close when the job is dropped.
        unsafe { TerminateJobObject(self.raw(), KILLED) };
    }

    fn raw(&self) -> HANDLE {
        self.0.as_raw_handle()
    }
}
