//! A Job Object that holds one child's whole process tree.

use std::io;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::ptr;

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicProcessIdList,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};

use super::spawn::{check, owned};

/// The exit code every process ended through the job gets.
const KILLED: u32 = 1;

/// How many processes of one tree `processes` finds.
const LISTED: usize = 1024;

/// A Job Object with kill-on-close: when its handle closes, every process in it ends. Only
/// helpers hold the handle, so the last one that dies takes every tree with it.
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

    /// A job another helper made, by a handle it duplicated into this process.
    pub(super) fn passed(handle: OwnedHandle) -> Job {
        Job(handle)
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

    /// The processes in it now, to wait on. A process closes its pipes a moment before it has
    /// ended, so the end of a tree's output does not say that the tree is gone.
    pub(super) fn processes(&self) -> Vec<OwnedHandle> {
        // JOBOBJECT_BASIC_PROCESS_ID_LIST: two u32 counts, the second of the ids that follow.
        let mut list = [0u64; 1 + LISTED];
        // SAFETY: `list` is aligned for the struct this information class writes and passed with
        // its size. When not every id fits, those that do are there.
        unsafe {
            QueryInformationJobObject(
                self.raw(),
                JobObjectBasicProcessIdList,
                list.as_mut_ptr().cast(),
                size_of_val(&list) as u32,
                ptr::null_mut(),
            )
        };
        let listed = (list[0] >> 32) as usize;
        list[1..]
            .iter()
            .take(listed)
            // SAFETY: plain call with no pointers; `owned` refuses a null result.
            .filter_map(|&pid| {
                unsafe { owned(OpenProcess(PROCESS_SYNCHRONIZE, 0, pid as u32)) }.ok()
            })
            .collect()
    }

    pub(super) fn raw(&self) -> HANDLE {
        self.0.as_raw_handle()
    }
}
