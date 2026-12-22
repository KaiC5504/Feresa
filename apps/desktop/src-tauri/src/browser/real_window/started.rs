//! Every program the test starts ends with it, however it ends. A browser that outlives its folder
//! says so in a box on the screen.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};

/// Drop it before the folders are deleted.
pub struct Started(HANDLE);

impl Started {
    /// Windows ends all of them when the test's own process is gone, also after a crash.
    pub fn from_here_on() -> Self {
        // SAFETY: a job of this process alone. Its handle stays open, for this process is in it too.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let set = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            );
            assert!(set != 0 && AssignProcessToJobObject(job, GetCurrentProcess()) != 0);
            Self(job)
        }
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        // One that is ending can still start another.
        loop {
            let left: Vec<_> = below(std::process::id())
                .into_iter()
                .filter(|process| {
                    let mut is_ours = 0;
                    // SAFETY: both handles are open.
                    unsafe { IsProcessInJob(process.as_raw_handle(), self.0, &mut is_ours) };
                    is_ours != 0
                })
                .collect();
            if left.is_empty() {
                return;
            }
            end(&left, Duration::ZERO);
        }
    }
}

/// The processes `root` started and those they started, held so that no other gets their numbers.
pub fn below(root: u32) -> Vec<OwnedHandle> {
    let all = processes();
    let mut ids = vec![root];
    let mut at = 0;
    while let Some(parent) = ids.get(at).copied() {
        let children = all.iter().filter(|(_, its)| *its == parent);
        let new: Vec<u32> = children
            .map(|(id, _)| *id)
            .filter(|id| !ids.contains(id))
            .collect();
        ids.extend(new);
        at += 1;
    }
    let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE;
    // SAFETY: each handle is checked before it is owned.
    let held = ids[1..].iter().filter_map(|id| unsafe {
        let process = OpenProcess(access, 0, *id);
        (!process.is_null()).then(|| OwnedHandle::from_raw_handle(process))
    });
    held.filter(|process| !has_ended(process, Duration::ZERO))
        .collect()
}

/// Waits for them, and ends those that take longer than `within`.
pub fn end(processes: &[OwnedHandle], within: Duration) {
    let until = Instant::now() + within;
    for process in processes {
        if !has_ended(process, until.saturating_duration_since(Instant::now())) {
            // SAFETY: the handle is open, and the process is the test's own.
            unsafe { TerminateProcess(process.as_raw_handle(), 1) };
            assert!(
                has_ended(process, Duration::from_secs(10)),
                "a browser stays"
            );
        }
    }
}

fn has_ended(process: &OwnedHandle, within: Duration) -> bool {
    // SAFETY: the handle is open.
    unsafe {
        WaitForSingleObject(process.as_raw_handle(), within.as_millis() as u32) == WAIT_OBJECT_0
    }
}

/// Every process with its parent's number.
fn processes() -> Vec<(u32, u32)> {
    let mut all = Vec::new();
    // SAFETY: the snapshot is owned once it is there, and the entry says its own size.
    unsafe {
        let list = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        assert_ne!(list, INVALID_HANDLE_VALUE);
        let _list = OwnedHandle::from_raw_handle(list);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut there = Process32FirstW(list, &mut entry);
        while there != 0 {
            all.push((entry.th32ProcessID, entry.th32ParentProcessID));
            there = Process32NextW(list, &mut entry);
        }
    }
    all
}
