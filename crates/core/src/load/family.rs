//! What one agent started, found however it was started: Git Bash leaves the scripts it runs
//! without a living parent, so the tree of parents alone misses them.

use std::collections::HashSet;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;

use windows_sys::Win32::Foundation::{DuplicateHandle, ERROR_MORE_DATA};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_AFFINITY,
    JOB_OBJECT_LIMIT_SUBSET_AFFINITY, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicAccountingInformation, JobObjectBasicProcessIdList,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
};
use windows_sys::Win32::System::SystemServices::JOB_OBJECT_QUERY;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, PROCESS_DUP_HANDLE, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
};

use super::tree::{Key, Process, Tree, open};

/// An agent and all it starts from here on, in a job inside the one its host holds it in. The job
/// ends nothing: it counts, and says which of the PC's threads they may use.
pub struct Family {
    agent: Process,
    job: Option<OwnedHandle>,
}

impl Family {
    /// `None` when the agent has ended.
    pub(crate) fn of(agent: u32) -> Option<Family> {
        let agent = Process::open(agent)?;
        let job = job_around(&agent)
            .inspect_err(|err| {
                // Windows refuses it for one that has just ended, which starts nothing more.
                if agent.running() {
                    tracing::warn!("some commands of a chat will not be seen: {err}");
                }
            })
            .ok();
        Some(Family { agent, job })
    }

    pub(crate) fn agent(&self) -> Key {
        self.agent.key()
    }

    pub(crate) fn process(&self) -> &Process {
        &self.agent
    }

    pub(crate) fn ended(&self) -> bool {
        !self.agent.running()
    }

    pub(crate) fn job(&self) -> Option<&OwnedHandle> {
        self.job.as_ref()
    }

    /// The ids of all in the job, the agent's too.
    pub(crate) fn ids(&self) -> io::Result<Vec<u32>> {
        let job = self.job.as_ref();
        ids(job.ok_or_else(|| io::Error::other("the chat has no job"))?)
    }

    pub(crate) fn holds(&self, process: &Process) -> bool {
        self.job.as_ref().is_some_and(|job| is_in(process, job))
    }

    /// All that runs of it, without the agent, each with whether the job counts it.
    pub(crate) fn members(&self, tree: &Tree) -> Vec<(Process, bool)> {
        let mut members: Vec<(Process, bool)> = Vec::new();
        if let Some(job) = &self.job {
            let ids = ids(job).unwrap_or_default();
            let inside = ids.into_iter().filter_map(Process::open);
            // Asked of the open process, whose id cannot have passed to another.
            members.extend(inside.filter(|p| is_in(p, job)).map(|p| (p, true)));
        }
        let counted: HashSet<Key> = members.iter().map(|(p, _)| p.key()).collect();
        // What the agent started before the job was there, such as its MCP servers.
        let before = tree.under(self.agent());
        members.extend(before.into_iter().map(|p| (p, false)));
        members.retain(|(p, inside)| {
            p.key() != self.agent() && (*inside || !counted.contains(&p.key()))
        });
        members
    }

    /// Has all in the job, and what joins it later, use only the `threads` out of `all`, both one bit
    /// for each.
    pub(super) fn keep_to(&self, threads: usize, all: usize) -> io::Result<()> {
        let Some(job) = &self.job else {
            return Ok(());
        };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        let size = size_of_val(&limits) as u32;
        // SAFETY: the job is open, and `limits` is what this class fills, with its size.
        let read = unsafe {
            QueryInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw mut limits).cast(),
                size,
                ptr::null_mut(),
            )
        };
        if read == 0 {
            return Err(io::Error::last_os_error());
        }
        let basic = &mut limits.BasicLimitInformation;
        let now = match basic.LimitFlags & JOB_OBJECT_LIMIT_AFFINITY {
            0 => all,
            _ => basic.Affinity,
        };
        if now == threads {
            return Ok(());
        }
        // Taking the limit away would leave each program where it is, so all threads are one too.
        // The other flag lets a program choose among them until the next change, as some
        // measurements do, and Windows takes it only in the extended structure.
        basic.LimitFlags |= JOB_OBJECT_LIMIT_AFFINITY | JOB_OBJECT_LIMIT_SUBSET_AFFINITY;
        basic.Affinity = threads;
        // SAFETY: the job is open, and `limits` is what this class takes, with its size.
        let set = unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size,
            )
        };
        match set {
            0 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        }
    }

    /// CPU time of what the job counts, ended processes included, without the agent's own.
    pub(super) fn cpu(&self) -> Option<u64> {
        let own = self.agent.cpu_now()?;
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: the job is open, and `info` is what this class fills, with its size.
        let ok = unsafe {
            QueryInformationJobObject(
                self.job.as_ref()?.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                size_of_val(&info) as u32,
                ptr::null_mut(),
            )
        };
        let all = (info.TotalUserTime + info.TotalKernelTime) as u64;
        (ok != 0).then(|| all.saturating_sub(own))
    }
}

/// The agent's job by its name, which a core before this one may have made. The agent itself holds
/// it open, so that it is still there for the next core.
fn job_around(agent: &Process) -> io::Result<OwnedHandle> {
    let rights = PROCESS_SET_QUOTA | PROCESS_TERMINATE | PROCESS_DUP_HANDLE;
    let process = open(agent.id, rights).ok_or_else(io::Error::last_os_error)?;
    let name = format!("Local\\feresa-chat-{}-{:x}\0", agent.id, agent.started);
    let name: Vec<u16> = name.encode_utf16().collect();
    // SAFETY: no attributes, and `name` ends with a null; the result is checked before use.
    let raw = unsafe { CreateJobObjectW(ptr::null(), name.as_ptr()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw` is a fresh handle owned by nothing else.
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    if is_in(agent, &job) {
        return Ok(job);
    }
    // SAFETY: both handles are open with the rights this needs.
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut theirs = ptr::null_mut();
    // SAFETY: every handle is open with the rights this needs. The new one is the agent's and
    // closes as it ends.
    let held = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            job.as_raw_handle(),
            process.as_raw_handle(),
            &mut theirs,
            JOB_OBJECT_QUERY,
            0,
            0,
        )
    };
    if held == 0 {
        let err = io::Error::last_os_error();
        tracing::warn!("the next core will not know every program of a chat: {err}");
    }
    Ok(job)
}

fn ids(job: &OwnedHandle) -> io::Result<Vec<u32>> {
    // The list starts with two u32 counts, then holds ids as wide as a pointer.
    const COUNTS: usize = 2 * size_of::<u32>() / size_of::<usize>();
    let mut buffer = vec![0usize; 256];
    loop {
        // SAFETY: the job is open, and `buffer` is aligned for the list and passed with its size.
        let ok = unsafe {
            QueryInformationJobObject(
                job.as_raw_handle(),
                JobObjectBasicProcessIdList,
                buffer.as_mut_ptr().cast(),
                size_of_val(&buffer[..]) as u32,
                ptr::null_mut(),
            )
        };
        if ok != 0 {
            // SAFETY: the call has filled the list's counts at the start of `buffer`.
            let list = unsafe { &*buffer.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>() };
            let count = list.NumberOfProcessIdsInList as usize;
            let ids = buffer[COUNTS..].iter().take(count);
            return Ok(ids.map(|&id| id as u32).collect());
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(ERROR_MORE_DATA as i32) {
            return Err(err);
        }
        let more = buffer.len() * 4;
        buffer.resize(more, 0);
    }
}

fn is_in(process: &Process, job: &OwnedHandle) -> bool {
    let mut inside = 0;
    // SAFETY: both handles are open; the out pointer is live.
    let ok = unsafe { IsProcessInJob(process.raw(), job.as_raw_handle(), &mut inside) };
    ok != 0 && inside != 0
}

#[cfg(test)]
mod tests {
    use super::super::at_pc::Threads;
    use windows_sys::Win32::System::Threading::{PROCESS_SET_INFORMATION, SetProcessAffinityMask};

    use super::super::tree::tests::{Agent, ORPHAN, WAIT, wait_until};
    use super::*;

    #[test]
    fn a_command_whose_parent_has_ended_still_belongs_to_its_chat() {
        let mut agent = Agent::run(ORPHAN);
        let family = Family::of(agent.id()).unwrap();
        agent.go_on();
        let found = |tree: &Tree| family.members(tree).len();
        wait_until("the orphan runs", || {
            let tree = Tree::read().unwrap();
            // The console host and the waiting command, then the orphan the tree does not reach.
            tree.under(family.agent()).len() == 2 && found(&tree) == 3
        });
    }

    #[test]
    fn a_chat_keeps_to_the_threads_it_is_given_until_it_has_all_again() {
        let threads = Threads::of_pc().expect("a PC with more than one thread");
        let mut agent = Agent::run(&format!("set /p x= & {WAIT}"));
        let family = Family::of(agent.id()).unwrap();
        let every = |on: usize| {
            let members = family.members(&Tree::read().unwrap());
            let inside = members.iter().filter(|(_, inside)| *inside);
            let on_them: Vec<bool> = inside.map(|(it, _)| it.threads() == Some(on)).collect();
            !on_them.is_empty() && on_them.iter().all(|it| *it)
        };
        family.keep_to(threads.shared, threads.all).unwrap();
        agent.step();
        wait_until("what starts later keeps to them", || every(threads.shared));
        family.keep_to(threads.all, threads.all).unwrap();
        assert!(every(threads.all));
        family.keep_to(threads.shared, threads.all).unwrap();
        assert!(every(threads.shared));

        let one = threads.shared & threads.shared.wrapping_neg();
        let agent = open(agent.id(), PROCESS_SET_INFORMATION).unwrap();
        // SAFETY: the handle is open with the right this needs.
        let set = unsafe { SetProcessAffinityMask(agent.as_raw_handle(), one) };
        assert!(set != 0, "a program may still choose among them");
    }

    #[test]
    fn what_an_agent_started_before_it_was_seen_belongs_to_it() {
        let agent = Agent::run(WAIT);
        let key = Process::open(agent.id()).unwrap().key();
        wait_until("the command runs", || {
            Tree::read().unwrap().under(key).len() == 2
        });
        let family = Family::of(agent.id()).unwrap();
        let members = family.members(&Tree::read().unwrap());
        assert_eq!(members.len(), 2);
        assert!(members.iter().all(|(_, counted)| !counted));
    }
}
