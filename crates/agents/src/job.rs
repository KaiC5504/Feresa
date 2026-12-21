//! The Windows side: a Job Object that holds an agent's or a terminal's whole process tree,
//! and a child that is inside it before it runs a single instruction.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;

use tokio::process::Child;
use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME};

/// The exit code every process ended through the job gets.
const KILLED: u32 = 1;

/// A Job Object with kill-on-close: when its handle closes, every process in it ends.
pub struct Job(OwnedHandle);

impl Job {
    pub(crate) fn new() -> io::Result<Job> {
        // SAFETY: both pointers may be null (default security, no name); the result is a fresh
        // handle or null, which `owned` checks.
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

    /// Puts a child started with `CREATE_SUSPENDED` into the job, then lets it run. Assigning
    /// after a normal start would leave a gap in which the child could start a process that is
    /// never in the job.
    pub(crate) fn adopt_suspended(&self, child: &Child) -> io::Result<()> {
        let (Some(process), Some(pid)) = (child.raw_handle(), child.id()) else {
            return Err(io::Error::other("the child has already exited"));
        };
        // SAFETY: both handles are open: `self` owns the job and `child` the process.
        check(unsafe { AssignProcessToJobObject(self.raw(), process) })?;
        resume_threads(pid)
    }

    pub(crate) fn terminate(&self) -> io::Result<()> {
        // SAFETY: the job handle is open for as long as `self` lives.
        check(unsafe { TerminateJobObject(self.raw(), KILLED) })
    }

    pub(crate) fn active_processes(&self) -> io::Result<u32> {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: `info` is the struct this information class expects, passed with its size;
        // the returned-length pointer may be null.
        check(unsafe {
            QueryInformationJobObject(
                self.raw(),
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                size_of_val(&info) as u32,
                ptr::null_mut(),
            )
        })?;
        Ok(info.ActiveProcesses)
    }

    fn raw(&self) -> HANDLE {
        self.0.as_raw_handle()
    }
}

/// Resumes a process created suspended. std closes the primary thread's handle inside
/// `spawn`, so the thread is found again among the threads its process owns. The caller holds
/// the process handle, so `pid` cannot have been reused by another process.
fn resume_threads(pid: u32) -> io::Result<()> {
    // SAFETY: plain call; the result is a fresh handle or INVALID_HANDLE_VALUE, which `owned`
    // checks.
    let snapshot = unsafe { owned(CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)) }?;
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut resumed = 0;
    // SAFETY: the snapshot is open and `entry` carries its own size, as the call requires.
    let mut more = unsafe { Thread32First(snapshot.as_raw_handle(), &mut entry) } != 0;
    while more {
        if entry.th32OwnerProcessID == pid {
            // SAFETY: plain call; the result is a fresh handle or null, which `owned` checks.
            let thread = unsafe { owned(OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID)) };
            if let Ok(thread) = thread {
                // SAFETY: `thread` is open with the right to resume it.
                if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
                    return Err(io::Error::last_os_error());
                }
                resumed += 1;
            }
        }
        // SAFETY: as for Thread32First.
        more = unsafe { Thread32Next(snapshot.as_raw_handle(), &mut entry) } != 0;
    }
    if resumed == 0 {
        return Err(io::Error::other(format!(
            "found no thread of process {pid} to resume"
        )));
    }
    Ok(())
}

/// Takes ownership of a handle a Win32 call just returned, so it is closed exactly once.
///
/// # Safety
/// `raw` must be null, INVALID_HANDLE_VALUE, or an open handle that nothing else owns.
unsafe fn owned(raw: HANDLE) -> io::Result<OwnedHandle> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the caller guarantees `raw` is open and unowned.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
