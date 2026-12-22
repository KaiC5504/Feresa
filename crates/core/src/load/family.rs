//! What one agent started, found however it was started: Git Bash leaves the scripts it runs
//! without a living parent, so the tree of parents alone misses them.

use std::collections::HashSet;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr;

use windows_sys::Win32::Foundation::ERROR_MORE_DATA;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_BASIC_PROCESS_ID_LIST,
    JobObjectBasicAccountingInformation, JobObjectBasicProcessIdList, QueryInformationJobObject,
};
use windows_sys::Win32::System::Threading::{PROCESS_SET_QUOTA, PROCESS_TERMINATE};

use super::tree::{Key, Process, Tree, open};

/// An agent and all it starts from here on, in a job inside the one its host holds it in. The job
/// sets no limits and ends nothing: it only counts.
pub struct Family {
    agent: Process,
    job: Option<OwnedHandle>,
}

impl Family {
    /// `None` when the agent has ended.
    pub(super) fn of(agent: u32) -> Option<Family> {
        let agent = Process::open(agent)?;
        let job = job_around(&agent)
            .inspect_err(|err| tracing::warn!("some commands of a chat will not be seen: {err}"))
            .ok();
        Some(Family { agent, job })
    }

    pub(super) fn agent(&self) -> Key {
        self.agent.key()
    }

    /// The agent's own.
    pub(super) fn priority(&self) -> u32 {
        self.agent.priority()
    }

    pub(super) fn ended(&self) -> bool {
        !self.agent.running()
    }

    /// All that runs of it, without the agent, each with whether the job counts it.
    pub(super) fn members(&self, tree: &Tree) -> Vec<(Process, bool)> {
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

fn job_around(agent: &Process) -> io::Result<OwnedHandle> {
    let process = open(agent.id, PROCESS_SET_QUOTA | PROCESS_TERMINATE)
        .ok_or_else(io::Error::last_os_error)?;
    // SAFETY: no attributes and no name; the result is checked before use.
    let raw = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw` is a fresh handle owned by nothing else.
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    // SAFETY: both handles are open with the rights this needs.
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), process.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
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
    use super::super::tree::tests::{Agent, ORPHAN, wait_until};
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
    fn what_an_agent_started_before_it_was_seen_belongs_to_it() {
        let agent = Agent::run("ping -n 30 127.0.0.1");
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
