//! The Windows side: a Job Object that holds an agent's or a terminal's whole process tree,
//! and a child that is inside it before it runs a single instruction.

use std::io;
use std::os::windows::io::{AsRawHandle, BorrowedHandle};
use std::ptr;

use feresa_helper::engine::{self, check, owned};
use tokio::process::Child;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAccountingInformation,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{OpenThread, ResumeThread, THREAD_SUSPEND_RESUME};

/// The engine's job, for a child this process starts itself.
pub struct Job(engine::Job);

impl Job {
    pub fn new() -> io::Result<Job> {
        engine::Job::new().map(Job)
    }

    /// Puts a child started with `CREATE_SUSPENDED` into the job, then lets it run. Assigning
    /// after a normal start would leave a gap in which the child could start a process that is
    /// never in the job.
    pub fn adopt_suspended(&self, child: &Child) -> io::Result<()> {
        let (Some(process), Some(pid)) = (child.raw_handle(), child.id()) else {
            return Err(io::Error::other("the child has already exited"));
        };
        // SAFETY: `child` owns the process's handle and is borrowed for the whole call.
        self.0
            .assign(unsafe { BorrowedHandle::borrow_raw(process) })?;
        resume_threads(pid)
    }

    /// Windows then refuses every program the first one tries to start.
    pub fn hold_one_program(&self) -> io::Result<()> {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        let size = size_of_val(&limits) as u32;
        // SAFETY: `limits` is the struct this information class expects, passed with its size;
        // the returned-length pointer may be null.
        check(unsafe {
            QueryInformationJobObject(
                self.0.raw(),
                JobObjectExtendedLimitInformation,
                (&raw mut limits).cast(),
                size,
                ptr::null_mut(),
            )
        })?;
        limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        // SAFETY: as above.
        check(unsafe {
            SetInformationJobObject(
                self.0.raw(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size,
            )
        })
    }

    pub fn terminate(&self) -> io::Result<()> {
        self.0.terminate()
    }

    pub fn active_processes(&self) -> io::Result<u32> {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: `info` is the struct this information class expects, passed with its size;
        // the returned-length pointer may be null.
        check(unsafe {
            QueryInformationJobObject(
                self.0.raw(),
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                size_of_val(&info) as u32,
                ptr::null_mut(),
            )
        })?;
        Ok(info.ActiveProcesses)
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
