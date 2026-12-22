//! The processes a chat's agent has started, and what each uses.

use std::collections::HashMap;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

use windows_sys::Win32::Foundation::{FILETIME, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::{
    GetPriorityClass, GetProcessTimes, OpenProcess, PROCESS_ACCESS_RIGHTS,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, SetPriorityClass,
};

/// Every process, by the id of the one that started it.
pub(super) struct Tree(HashMap<u32, Vec<u32>>);

impl Tree {
    pub fn read() -> io::Result<Tree> {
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
        Ok(Tree(children))
    }

    /// What `parent` started that still runs. Windows gives ids out again, so one older than its
    /// parent belongs to another process that had the parent's id.
    pub fn children(&self, parent: u32, started: u64) -> Vec<Process> {
        let ids = self.0.get(&parent).map_or(&[][..], Vec::as_slice);
        ids.iter()
            .filter(|&&id| id != parent)
            .filter_map(|&id| Process::open(id))
            .filter(|child| child.started >= started)
            .collect()
    }

    /// Everything `root` started, and what that started in turn.
    pub fn under(&self, root: u32) -> Vec<Process> {
        let Some(root) = Process::open(root) else {
            return Vec::new();
        };
        let mut found = self.children(root.id, root.started);
        let mut at = 0;
        while at < found.len() {
            let children = self.children(found[at].id, found[at].started);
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
        let [mut started, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: the handle is open with the right asked for; the out pointers are live.
        let ok = unsafe {
            GetProcessTimes(
                handle.as_raw_handle(),
                &mut started,
                &mut ended,
                &mut kernel,
                &mut user,
            )
        };
        (ok != 0).then(|| Process {
            id,
            started: ticks(started),
            cpu: ticks(kernel) + ticks(user),
            handle,
        })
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

fn open(id: u32, rights: PROCESS_ACCESS_RIGHTS) -> Option<OwnedHandle> {
    // SAFETY: plain call with no pointers; a null result is checked below.
    let raw = unsafe { OpenProcess(rights, 0, id) };
    // SAFETY: `raw` is a handle just opened here and owned by nothing else.
    (!raw.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(raw) })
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
    use std::time::Duration;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// A `cmd` standing for an agent, running `script`; its tree ends with it.
    pub struct Agent(Child);

    impl Agent {
        pub fn run(script: &str) -> Agent {
            let child = Command::new("cmd")
                .raw_arg(format!("/d /s /c \"{script}\""))
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            Agent(child)
        }

        pub fn id(&self) -> u32 {
            self.0.id()
        }
    }

    impl Drop for Agent {
        fn drop(&mut self) {
            let _ = Command::new("taskkill")
                .args(["/t", "/f", "/pid", &self.0.id().to_string()])
                .creation_flags(CREATE_NO_WINDOW)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let _ = self.0.wait();
        }
    }

    pub fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        for _ in 0..200 {
            if done() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("timed out: {what}");
    }
}
