//! The processes a chat's agent has started, and what each uses.

use std::collections::HashMap;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use windows_sys::Win32::Foundation::{FILETIME, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows_sys::Win32::System::Threading::{
    GetPriorityClass, GetProcessTimes, OpenProcess, PROCESS_ACCESS_RIGHTS,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, SetPriorityClass,
};

/// A process for good: its id, which Windows gives out again, and when it started.
pub(super) type Key = (u32, u64);

/// Every process at one moment, with the one that started it.
pub(super) struct Tree {
    at: u64,
    parents: HashMap<u32, u32>,
    children: HashMap<u32, Vec<u32>>,
}

impl Tree {
    pub fn read() -> io::Result<Tree> {
        let at = clock();
        // SAFETY: plain call; the result is checked before use and owned right after.
        let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a fresh handle owned by nothing else.
        let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut parents = HashMap::new();
        let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
        // SAFETY: the snapshot is open and `entry` carries its own size.
        let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) } != 0;
        while more {
            parents.insert(entry.th32ProcessID, entry.th32ParentProcessID);
            children
                .entry(entry.th32ParentProcessID)
                .or_default()
                .push(entry.th32ProcessID);
            // SAFETY: as above.
            more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } != 0;
        }
        Ok(Tree {
            at,
            parents,
            children,
        })
    }

    /// The id a process was started from, whether or not that one still runs.
    pub fn parent(&self, id: u32) -> Option<u32> {
        self.parents.get(&id).copied()
    }

    /// What `parent` started that still runs. One older than its parent belongs to another process
    /// that had the parent's id, and one newer than the tree has taken the id of an ended one.
    fn children(&self, (parent, started): Key) -> Vec<Process> {
        let ids = self.children.get(&parent).map_or(&[][..], Vec::as_slice);
        ids.iter()
            .filter(|&&id| id != parent)
            .filter_map(|&id| Process::open(id))
            .filter(|child| (started..=self.at).contains(&child.started))
            .collect()
    }

    /// Everything `root` started, and what that started in turn.
    pub fn under(&self, root: Key) -> Vec<Process> {
        let mut found = self.children(root);
        let mut at = 0;
        while at < found.len() {
            let children = self.children(found[at].key());
            found.extend(children);
            at += 1;
        }
        found
    }
}

/// Held open, so its id cannot pass to another process meanwhile.
pub(super) struct Process {
    pub id: u32,
    /// As Windows gives it: 100 ns steps since 1601.
    pub started: u64,
    /// CPU time over all its threads, in 100 ns steps.
    pub cpu: u64,
    handle: OwnedHandle,
}

impl Process {
    /// `None` for one that has ended or that this program may not look at.
    pub fn open(id: u32) -> Option<Process> {
        let handle = open(id, PROCESS_QUERY_LIMITED_INFORMATION)?;
        let (started, _, cpu) = times(&handle)?;
        Some(Process {
            id,
            started,
            cpu,
            handle,
        })
    }

    pub fn key(&self) -> Key {
        (self.id, self.started)
    }

    pub fn cpu_now(&self) -> Option<u64> {
        times(&self.handle).map(|(_, _, cpu)| cpu)
    }

    pub fn running(&self) -> bool {
        times(&self.handle).is_some_and(|(_, ended, _)| ended == 0)
    }

    pub fn raw(&self) -> HANDLE {
        self.handle.as_raw_handle()
    }

    /// Memory it holds, in bytes.
    pub fn memory(&self) -> u64 {
        let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let mut counters = PROCESS_MEMORY_COUNTERS {
            cb: size,
            ..Default::default()
        };
        // SAFETY: the handle is open, and `counters` is passed with its size.
        let ok = unsafe { GetProcessMemoryInfo(self.handle.as_raw_handle(), &mut counters, size) };
        if ok == 0 {
            0
        } else {
            counters.WorkingSetSize as u64
        }
    }

    /// The Windows priority class; 0 when it cannot be read.
    pub fn priority(&self) -> u32 {
        // SAFETY: the handle is open with the right this needs.
        unsafe { GetPriorityClass(self.handle.as_raw_handle()) }
    }

    pub fn set_priority(&self, class: u32) -> bool {
        // `self` keeps the id from being given out again, so this opens the same process.
        open(self.id, PROCESS_SET_INFORMATION)
            // SAFETY: the handle is open with the right this needs.
            .is_some_and(|handle| unsafe { SetPriorityClass(handle.as_raw_handle(), class) } != 0)
    }
}

/// When it started and ended, 0 while it runs, and its CPU time.
fn times(process: &OwnedHandle) -> Option<(u64, u64, u64)> {
    let [mut started, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: the handle is open with the right this needs; the out pointers are live.
    let ok = unsafe {
        GetProcessTimes(
            process.as_raw_handle(),
            &mut started,
            &mut ended,
            &mut kernel,
            &mut user,
        )
    };
    (ok != 0).then(|| (ticks(started), ticks(ended), ticks(kernel) + ticks(user)))
}

pub(crate) fn open(id: u32, rights: PROCESS_ACCESS_RIGHTS) -> Option<OwnedHandle> {
    // SAFETY: plain call with no pointers; a null result is checked below.
    let raw = unsafe { OpenProcess(rights, 0, id) };
    // SAFETY: `raw` is a handle just opened here and owned by nothing else.
    (!raw.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(raw) })
}

/// Now, by the clock Windows stamps a process's start with.
pub(super) fn clock() -> u64 {
    let mut now = FILETIME::default();
    // SAFETY: the out pointer is live.
    unsafe { GetSystemTimeAsFileTime(&mut now) };
    ticks(now)
}

pub(super) fn ticks(time: FILETIME) -> u64 {
    u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)
}

#[cfg(test)]
#[expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]
pub(super) mod tests {
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, NORMAL_PRIORITY_CLASS};

    use super::*;

    /// Outlasts every wait here.
    pub const WAIT: &str = "ping -n 600 127.0.0.1";
    /// Runs until `Agent::go_on`.
    pub const HELD: &str = "findstr x";
    /// Runs a command alone until `Agent::go_on`, then one whose own parent ends at once.
    pub const ORPHAN: &str =
        "findstr x & cmd /d /c start /b ping -n 600 127.0.0.1 & ping -n 600 127.0.0.1";

    /// A `cmd` standing for an agent, running `script`; all it started ends with it.
    pub struct Agent {
        child: Child,
        /// Holds the orphans too, which its tree does not reach.
        _job: OwnedHandle,
    }

    impl Agent {
        pub fn run(script: &str) -> Agent {
            let child = Command::new("cmd")
                .raw_arg(format!("/d /s /c \"{script}\""))
                // CI runs the tests below normal, which the agent would take over.
                .creation_flags(CREATE_NO_WINDOW | NORMAL_PRIORITY_CLASS)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let job = ending_with_its_handle();
            // SAFETY: both handles are open.
            let held =
                unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) };
            assert!(held != 0, "{}", io::Error::last_os_error());
            Agent { child, _job: job }
        }

        pub fn id(&self) -> u32 {
            self.child.id()
        }

        pub fn go_on(&mut self) {
            drop(self.child.stdin.take());
        }
    }

    impl Drop for Agent {
        fn drop(&mut self) {
            let _ = Command::new("taskkill")
                .args(["/t", "/f", "/pid", &self.child.id().to_string()])
                .creation_flags(CREATE_NO_WINDOW)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let _ = self.child.wait();
        }
    }

    fn ending_with_its_handle() -> OwnedHandle {
        // SAFETY: no attributes and no name; the result is checked before use.
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        assert!(!raw.is_null(), "{}", io::Error::last_os_error());
        // SAFETY: `raw` is a fresh handle owned by nothing else.
        let job = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the job is open, and `limits` is what this class takes, with its size.
        let set = unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
        };
        assert!(set != 0, "{}", io::Error::last_os_error());
        job
    }

    pub fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        // What runs at low priority hardly moves while CI's other tests fill its few cores.
        let end = Instant::now() + Duration::from_secs(240);
        while Instant::now() < end {
            if done() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("timed out: {what}");
    }
}
