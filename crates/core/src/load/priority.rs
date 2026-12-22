//! While the CPU is overloaded, what the chats started runs at a lower Windows priority, so the
//! PC stays usable; it goes back once that is over.

use std::collections::HashMap;

use windows_sys::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS};

use super::tree::{Process, Tree};

#[derive(Default)]
pub(super) struct Lowered {
    /// When each process lowered here started, by its id.
    processes: HashMap<u32, u64>,
    stopped: bool,
}

impl Lowered {
    pub fn is_empty(&self) -> bool {
        self.processes.is_empty()
    }

    /// Lowers what runs under these agents at normal priority; the agents themselves stay.
    pub fn lower(&mut self, agents: &[u32]) {
        if self.stopped {
            return;
        }
        let Some(tree) = read() else { return };
        self.adopt(&tree);
        for &agent in agents {
            for process in tree.under(agent) {
                if process.priority() == NORMAL_PRIORITY_CLASS
                    && process.set_priority(BELOW_NORMAL_PRIORITY_CLASS)
                {
                    self.processes.insert(process.id, process.started);
                }
            }
        }
    }

    /// Windows starts the child of a lowered process lowered too, and it has to go back with it.
    fn adopt(&mut self, tree: &Tree) {
        let mut parents: Vec<(u32, u64)> =
            self.processes.iter().map(|(&id, &at)| (id, at)).collect();
        while let Some((parent, started)) = parents.pop() {
            for child in tree.children(parent, started) {
                if child.priority() == BELOW_NORMAL_PRIORITY_CLASS
                    && self.processes.insert(child.id, child.started) != Some(child.started)
                {
                    parents.push((child.id, child.started));
                }
            }
        }
    }

    pub fn restore(&mut self) {
        if self.processes.is_empty() {
            return;
        }
        if let Some(tree) = read() {
            self.adopt(&tree);
        }
        for (id, started) in self.processes.drain() {
            if let Some(process) = Process::open(id)
                && process.started == started
                && process.priority() == BELOW_NORMAL_PRIORITY_CLASS
            {
                process.set_priority(NORMAL_PRIORITY_CLASS);
            }
        }
    }

    /// Restores, and lowers nothing any more.
    pub fn stop(&mut self) {
        self.restore();
        self.stopped = true;
    }
}

fn read() -> Option<Tree> {
    Tree::read()
        .inspect_err(|err| tracing::warn!("cannot list the PC's processes: {err}"))
        .ok()
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::System::Threading::IDLE_PRIORITY_CLASS;

    use super::super::tree::tests::{Agent, wait_until};
    use super::*;

    /// Counts the console host, which Windows runs under a command that has no window.
    fn under(agent: &Agent) -> Vec<u32> {
        let mut found: Vec<u32> = Tree::read()
            .unwrap()
            .under(agent.id())
            .iter()
            .map(Process::priority)
            .collect();
        found.sort();
        found
    }

    fn own(agent: &Agent) -> u32 {
        Process::open(agent.id()).unwrap().priority()
    }

    const WAIT: &str = "ping -n 30 127.0.0.1";

    #[test]
    fn what_an_agent_started_is_lowered_and_put_back_and_the_agent_is_not() {
        let agent = Agent::run(&format!("start /b /low {WAIT} & {WAIT}"));
        // `sort` gives the classes by their numbers: normal 32, idle 64, below normal 16384.
        let (as_usual, low) = (NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS);
        let normal = [as_usual, as_usual, IDLE_PRIORITY_CLASS];
        let lowered = [IDLE_PRIORITY_CLASS, low, low];
        wait_until("both commands run", || under(&agent) == normal);
        let mut priority = Lowered::default();
        priority.lower(&[agent.id()]);
        assert_eq!(under(&agent), lowered);
        assert_eq!(own(&agent), NORMAL_PRIORITY_CLASS);
        priority.restore();
        assert_eq!(under(&agent), normal);
        assert!(priority.is_empty());
    }

    #[test]
    fn a_command_already_lower_stays_as_it_was() {
        let agent = Agent::run(&format!("start /b /belownormal {WAIT} & {WAIT}"));
        let (as_usual, low) = (NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS);
        let mixed = [as_usual, as_usual, low];
        wait_until("both commands run", || under(&agent) == mixed);
        let mut priority = Lowered::default();
        priority.lower(&[agent.id()]);
        assert_eq!(under(&agent), [low; 3]);
        priority.restore();
        assert_eq!(under(&agent), mixed);
    }

    #[test]
    fn a_child_born_lowered_goes_back_too() {
        let agent = Agent::run(&format!("cmd /d /c \"ping -n 3 127.0.0.1 & {WAIT}\""));
        wait_until("the shell runs its first command", || {
            under(&agent).len() == 3
        });
        let mut priority = Lowered::default();
        priority.lower(&[agent.id()]);
        let first = Tree::read().unwrap().under(agent.id());
        let first = first.last().unwrap().id;
        wait_until("its second command is born lowered", || {
            let now = Tree::read().unwrap().under(agent.id());
            now.len() == 3 && now.last().unwrap().id != first
        });
        assert_eq!(under(&agent), [BELOW_NORMAL_PRIORITY_CLASS; 3]);
        priority.restore();
        assert_eq!(under(&agent), [NORMAL_PRIORITY_CLASS; 3]);
    }

    #[test]
    fn nothing_is_lowered_after_a_stop() {
        let agent = Agent::run(WAIT);
        wait_until("the command runs", || under(&agent).len() == 2);
        let mut priority = Lowered::default();
        priority.stop();
        priority.lower(&[agent.id()]);
        assert_eq!(under(&agent), [NORMAL_PRIORITY_CLASS; 2]);
    }
}
