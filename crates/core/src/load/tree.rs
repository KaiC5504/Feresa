//! The processes a chat's agent has started, and what each uses.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::ptr;

use windows_sys::Wdk::System::Threading::{
    NtQueryInformationProcess, PROCESSINFOCLASS, ProcessBasicInformation,
    ProcessCommandLineInformation,
};
use windows_sys::Win32::Foundation::{
    FILETIME, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetPriorityClass, GetProcessTimes, OpenProcess, PROCESS_ACCESS_RIGHTS,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, PROCESS_SYNCHRONIZE,
    PROCESS_TERMINATE, QueryFullProcessImageNameW, SetPriorityClass, TerminateProcess,
    WaitForSingleObject,
};

/// A process for good: its id, which Windows gives out again, and when it started.
pub(crate) type Key = (u32, u64);

/// Every process at one moment, with the one that started it.
pub(crate) struct Tree {
    at: u64,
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
        let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
        // SAFETY: the snapshot is open and `entry` carries its own size.
        let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) } != 0;
        while more {
            children
                .entry(entry.th32ParentProcessID)
                .or_default()
                .push(entry.th32ProcessID);
            // SAFETY: as above.
            more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } != 0;
        }
        Ok(Tree { at, children })
    }

    /// What `parent` started that still runs. One older than its parent belongs to another process
    /// that had the parent's id, and one newer than the tree has taken the id of an ended one.
    pub fn children(&self, (parent, started): Key) -> Vec<Process> {
        let ids = self.children.get(&parent).map_or(&[][..], Vec::as_slice);
        ids.iter()
            .filter(|&&id| id != parent)
            .filter_map(|&id| Process::open(id))
            .filter(|child| (started..=self.at).contains(&child.started))
            .collect()
    }

    /// Whether any process names this one as its parent.
    pub fn has_children(&self, id: u32) -> bool {
        self.children.contains_key(&id)
    }

    pub fn ids(&self) -> impl Iterator<Item = u32> {
        self.children.values().flatten().copied()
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
pub(crate) struct Process {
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
        let handle = open(id, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE)
            .or_else(|| open(id, PROCESS_QUERY_LIMITED_INFORMATION))?;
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

    /// Until Windows has closed its files and ports and freed its memory, which for a big one is
    /// well after its exit time is set.
    pub fn running(&self) -> bool {
        // SAFETY: the handle is open; a wait of no time only asks.
        match unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) } {
            WAIT_TIMEOUT => true,
            WAIT_OBJECT_0 => false,
            // Not opened with the right to wait for it.
            _ => times(&self.handle).is_none_or(|(_, ended, _)| ended == 0),
        }
    }

    /// When it ended, as `started` is given.
    pub fn ended(&self) -> Option<u64> {
        if self.running() {
            return None;
        }
        times(&self.handle).map(|(_, ended, _)| ended)
    }

    /// The same, but already while Windows still clears it away.
    pub fn end_time(&self) -> Option<u64> {
        let (_, ended, _) = times(&self.handle)?;
        (ended != 0).then_some(ended)
    }

    /// Only of one that has ended.
    pub fn exit_code(&self) -> Option<i32> {
        let mut code = 0;
        // SAFETY: the handle is open with the right this needs; the out pointer is live.
        let ok = unsafe { GetExitCodeProcess(self.handle.as_raw_handle(), &mut code) };
        (ok != 0).then_some(code as i32)
    }

    /// The id of the process that started it, whether or not that one still runs.
    pub fn parent(&self) -> Option<u32> {
        // PROCESS_BASIC_INFORMATION: six fields as wide as a pointer, the last the parent's id.
        let mut basic = [0usize; 6];
        ask(&self.handle, ProcessBasicInformation, &mut basic)?;
        Some(basic[5] as u32)
    }

    /// The program's file.
    pub fn file(&self) -> Option<String> {
        let file = file(&self.handle).ok()?;
        Some(file.to_string_lossy().into_owned())
    }

    pub fn command_line(&self) -> Option<String> {
        // A UNICODE_STRING, its length in bytes in the lowest 16 bits, with the text behind it.
        const HEAD: usize = 2;
        let mut buffer = vec![0usize; HEAD + (64 << 10) / size_of::<usize>() + 1];
        ask(&self.handle, ProcessCommandLineInformation, &mut buffer)?;
        let length = usize::from(buffer[0] as u16) / 2;
        let bytes = buffer[HEAD..].iter().flat_map(|part| part.to_le_bytes());
        let bytes: Vec<u8> = bytes.take(length * 2).collect();
        let text: Vec<u16> = bytes
            .as_chunks()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        Some(String::from_utf16_lossy(&text))
    }

    /// Asks Windows to end it, which it does a moment later.
    pub fn terminate(&self) -> io::Result<()> {
        // `self` keeps the id from being given out again, so this opens the same process.
        let handle = open(self.id, PROCESS_TERMINATE).ok_or_else(io::Error::last_os_error)?;
        // SAFETY: the handle is open with the right this needs.
        if unsafe { TerminateProcess(handle.as_raw_handle(), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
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

    /// Those of the PC's threads it may use, one bit for each.
    #[cfg(test)]
    pub fn threads(&self) -> Option<usize> {
        let (mut own, mut all) = (0, 0);
        // SAFETY: the handle is open with the right this needs; the out pointers are live.
        let ok = unsafe {
            windows_sys::Win32::System::Threading::GetProcessAffinityMask(
                self.handle.as_raw_handle(),
                &mut own,
                &mut all,
            )
        };
        (ok != 0).then_some(own)
    }

    pub fn set_priority(&self, class: u32) -> bool {
        // `self` keeps the id from being given out again, so this opens the same process.
        open(self.id, PROCESS_SET_INFORMATION)
            // SAFETY: the handle is open with the right this needs.
            .is_some_and(|handle| unsafe { SetPriorityClass(handle.as_raw_handle(), class) } != 0)
    }

    pub fn run_at_full_speed(&self) {
        let Some(process) = open(self.id, PROCESS_SET_INFORMATION) else {
            return;
        };
        if let Err(err) = feresa_agents::at_full_speed(process.as_handle()) {
            tracing::debug!("a program may be slowed to save power: {err}");
        }
    }

    #[cfg(test)]
    pub fn at_full_speed(&self) -> bool {
        use windows_sys::Win32::System::Threading::{
            GetProcessInformation, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
            ProcessPowerThrottling,
        };
        let mut speed = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ..Default::default()
        };
        let size = size_of_val(&speed) as u32;
        // SAFETY: the handle is open with the right this needs, and `speed` is what this class
        // fills, with its size.
        let read = unsafe {
            GetProcessInformation(
                self.handle.as_raw_handle(),
                ProcessPowerThrottling,
                (&raw mut speed).cast(),
                size,
            )
        };
        let ours = PROCESS_POWER_THROTTLING_EXECUTION_SPEED;
        read != 0 && speed.ControlMask & ours != 0 && speed.StateMask & ours == 0
    }
}

/// The program a process runs, by a handle that may query it.
pub(crate) fn file(process: &OwnedHandle) -> io::Result<PathBuf> {
    let mut name = vec![0u16; 32768];
    let mut length = name.len() as u32;
    // SAFETY: the handle is open, and `name` holds `length` characters.
    let ok = unsafe {
        QueryFullProcessImageNameW(process.as_raw_handle(), 0, name.as_mut_ptr(), &mut length)
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(OsString::from_wide(&name[..length as usize]).into())
}

pub(crate) fn ask(
    process: &OwnedHandle,
    class: PROCESSINFOCLASS,
    into: &mut [usize],
) -> Option<()> {
    // SAFETY: the handle is open, and `into` is writable for the size given.
    let status = unsafe {
        NtQueryInformationProcess(
            process.as_raw_handle(),
            class,
            into.as_mut_ptr().cast(),
            size_of_val(into) as u32,
            ptr::null_mut(),
        )
    };
    (status >= 0).then_some(())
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

/// A time of Windows' as the milliseconds since 1970 that the rest of Feresa counts in.
pub(crate) fn as_ms(time: u64) -> i64 {
    const TO_1970: i64 = 11_644_473_600_000;
    (time / 10_000) as i64 - TO_1970
}

/// Now, by the clock Windows stamps a process's start with.
pub(crate) fn clock() -> u64 {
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
pub(crate) mod tests {
    use std::io::Write;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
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
        job: OwnedHandle,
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
            Agent { child, job }
        }

        pub fn id(&self) -> u32 {
            self.child.id()
        }

        /// Lets the script past one `set /p x=`.
        pub fn step(&mut self) {
            let mut stdin = self.child.stdin.as_ref().unwrap();
            stdin.write_all(b"\r\n").unwrap();
        }

        pub fn go_on(&mut self) {
            drop(self.child.stdin.take());
        }
    }

    impl Drop for Agent {
        fn drop(&mut self) {
            let agent = Process::open(self.child.id());
            // SAFETY: the job is open, with every right.
            unsafe { TerminateJobObject(self.job.as_raw_handle(), 1) };
            // On a busy PC it may have started something before it was in the job.
            if let (Some(agent), Ok(tree)) = (agent, Tree::read()) {
                for left in tree.under(agent.key()) {
                    let _ = left.terminate();
                }
            }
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

    pub fn wait_until(what: &str, done: impl FnMut() -> bool) {
        assert!(in_time(done), "timed out: {what}");
    }

    /// Whether it is `done` before the test has to give up.
    pub fn in_time(mut done: impl FnMut() -> bool) -> bool {
        // What runs at low priority hardly moves while CI's other tests fill its few cores. CI ends
        // the whole test program after 300 s, and with it what this test has to say.
        let end = Instant::now() + Duration::from_secs(150);
        while Instant::now() < end {
            if done() {
                return true;
            }
            feresa_testing::look_again_blocking();
        }
        false
    }
}
