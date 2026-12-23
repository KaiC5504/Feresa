//! While the CPU is overloaded, what the chats started runs at a lower Windows priority, so the
//! PC stays usable; it goes back once that is over.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use windows_sys::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS};

use super::family::Family;
use super::tree::{Key, Process, Tree, clock};

/// Restoring goes over the processes again for any that a lowered one started meanwhile.
const ROUNDS: usize = 3;

#[derive(Default)]
pub(super) struct Lowered {
    /// By its agent.
    chats: HashMap<Key, Chat>,
    stopped: bool,
}

struct Chat {
    family: Arc<Family>,
    since: u64,
    /// Still to be put back.
    lowered: HashSet<Key>,
    /// `lowered`, with those put back.
    ever: HashSet<Key>,
    /// Below normal by its own choice.
    kept: HashSet<Key>,
}

impl Lowered {
    pub fn is_empty(&self) -> bool {
        self.chats.is_empty()
    }

    /// Lowers what these chats run at normal priority; the agents themselves stay.
    pub fn lower(&mut self, families: &[Arc<Family>]) {
        if self.stopped {
            return;
        }
        for family in families {
            self.chats.entry(family.agent()).or_insert_with(|| Chat {
                family: family.clone(),
                since: clock(),
                lowered: HashSet::new(),
                ever: HashSet::new(),
                kept: HashSet::new(),
            });
        }
        let Some(tree) = read() else { return };
        for family in families {
            let chat = self.chats.get_mut(&family.agent());
            for process in chat.into_iter().flat_map(|chat| chat.adopt(&tree)) {
                process.set_priority(BELOW_NORMAL_PRIORITY_CLASS);
            }
        }
    }

    pub fn restore(&mut self) {
        for _ in 0..ROUNDS {
            let tree = read();
            let mut any = false;
            for chat in self.chats.values_mut() {
                if let Some(tree) = &tree {
                    chat.look(tree);
                }
                for (id, started) in chat.lowered.drain() {
                    any = true;
                    if let Some(process) = Process::open(id)
                        && process.started == started
                        && process.priority() == BELOW_NORMAL_PRIORITY_CLASS
                    {
                        process.set_priority(NORMAL_PRIORITY_CLASS);
                    }
                }
            }
            if !any {
                break;
            }
        }
        self.chats.clear();
    }

    /// Restores, and lowers nothing any more.
    pub fn stop(&mut self) {
        self.restore();
        self.stopped = true;
    }
}

impl Chat {
    /// Counts what is at normal priority as lowered, and gives it for that to be done.
    fn adopt(&mut self, tree: &Tree) -> Vec<Process> {
        let normal = self.look(tree);
        for process in &normal {
            self.lower(process.key());
        }
        normal
    }

    fn lower(&mut self, process: Key) {
        self.lowered.insert(process);
        self.ever.insert(process);
    }

    /// Windows starts the child of a lowered process lowered too, and it has to go back as well.
    /// One that was low before anything was lowered, or that something else than a lowered one
    /// started, chose so and stays; one whose parent has ended cannot tell. Gives what is at
    /// normal priority.
    fn look(&mut self, tree: &Tree) -> Vec<Process> {
        let members = self.family.members(tree).into_iter();
        let mut members: Vec<Process> = members.map(|(process, _)| process).collect();
        // Parents first.
        members.sort_by_key(|process| process.started);
        let agent = self.family.agent();
        let mut normal: HashSet<Key> = HashSet::new();
        normal.extend((self.family.priority() == NORMAL_PRIORITY_CLASS).then_some(agent));
        members.retain(|process| {
            let key = process.key();
            match process.priority() {
                NORMAL_PRIORITY_CLASS => {
                    normal.insert(key);
                    return true;
                }
                BELOW_NORMAL_PRIORITY_CLASS
                    if !self.ever.contains(&key) && !self.kept.contains(&key) =>
                {
                    let parent = tree.parent(process.id);
                    let chose = process.started < self.since
                        || self.kept.iter().chain(&normal).any(|&parent_key| {
                            Some(parent_key.0) == parent
                                && parent_key.1 <= process.started
                                && !self.ever.contains(&parent_key)
                        });
                    if chose {
                        self.kept.insert(key);
                    } else {
                        self.lower(key);
                    }
                }
                _ => {}
            }
            false
        });
        members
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

    use super::super::tree::tests::{Agent, HELD, ORPHAN, WAIT, wait_until};
    use super::*;

    const NORMAL: u32 = NORMAL_PRIORITY_CLASS;
    const LOW: u32 = BELOW_NORMAL_PRIORITY_CLASS;

    fn family(agent: &Agent) -> Arc<Family> {
        Arc::new(Family::of(agent.id()).unwrap())
    }

    /// Counts the console host, which Windows runs under a command that has no window.
    fn under(family: &Family) -> Vec<u32> {
        let members = family.members(&Tree::read().unwrap());
        let mut found: Vec<u32> = members.iter().map(|(p, _)| p.priority()).collect();
        // By the classes' numbers: normal 32, idle 64, below normal 16384.
        found.sort();
        found
    }

    #[test]
    fn what_an_agent_started_is_lowered_and_put_back_and_the_agent_is_not() {
        let agent = Agent::run(&format!("start /b /low {WAIT} & {WAIT}"));
        let family = family(&agent);
        let normal = [NORMAL, NORMAL, IDLE_PRIORITY_CLASS];
        wait_until("both commands run", || under(&family) == normal);
        let mut priority = Lowered::default();
        priority.lower(std::slice::from_ref(&family));
        assert_eq!(under(&family), [IDLE_PRIORITY_CLASS, LOW, LOW]);
        assert_eq!(Process::open(agent.id()).unwrap().priority(), NORMAL);
        priority.restore();
        assert_eq!(under(&family), normal);
        assert!(priority.is_empty());
    }

    #[test]
    fn a_command_already_lower_stays_as_it_was_with_what_it_starts() {
        // Under a shell that is lowered itself; the low one starts another once it may go on.
        let low = format!("start /b /belownormal cmd /d /c {HELD} ^& {WAIT}");
        let mut agent = Agent::run(&format!("cmd /d /s /c \"{low} & {WAIT}\""));
        let family = family(&agent);
        let mixed = [NORMAL, NORMAL, NORMAL, LOW, LOW];
        wait_until("all commands run", || under(&family) == mixed);
        let first = Tree::read().unwrap();
        let mut priority = Lowered::default();
        priority.lower(std::slice::from_ref(&family));
        assert_eq!(under(&family), [LOW; 5]);
        let ids = |tree: &Tree| -> HashSet<Key> {
            family.members(tree).iter().map(|(p, _)| p.key()).collect()
        };
        let before = ids(&first);
        agent.go_on();
        wait_until("the low one starts another", || {
            let now = ids(&Tree::read().unwrap());
            now.len() == 5 && now != before
        });
        priority.restore();
        assert_eq!(under(&family), mixed);
    }

    #[test]
    fn a_command_started_low_during_the_overload_stays_low() {
        let low = format!("start /b /belownormal {WAIT} & {WAIT}");
        let mut agent = Agent::run(&format!("{HELD} & cmd /d /s /c \"{low}\""));
        let family = family(&agent);
        wait_until("the first command runs", || under(&family).len() == 2);
        let mut priority = Lowered::default();
        priority.lower(std::slice::from_ref(&family));
        agent.go_on();
        // The console host is lowered already; the new shell and what it waits for are not.
        wait_until("a new shell starts a low command", || {
            under(&family) == [NORMAL, NORMAL, LOW, LOW]
        });
        priority.lower(std::slice::from_ref(&family));
        assert_eq!(under(&family), [LOW; 4]);
        priority.restore();
        assert_eq!(under(&family), [NORMAL, NORMAL, NORMAL, LOW]);
    }

    #[test]
    fn an_orphan_born_lowered_goes_back_too() {
        let mut agent = Agent::run(ORPHAN);
        let family = family(&agent);
        wait_until("the first command runs", || under(&family).len() == 2);
        let shell = Process::open(agent.id()).unwrap();
        // As a shell that was lowered: what it starts is born low.
        assert!(shell.set_priority(LOW));
        let mut priority = Lowered::default();
        priority.lower(std::slice::from_ref(&family));
        agent.go_on();
        wait_until("the orphan is born low, and its parent has ended", || {
            let tree = Tree::read().unwrap();
            let members = family.members(&tree);
            let from_shell = |p: &Process| tree.parent(p.id).map(|id| id == agent.id());
            // The shell starts its last command once the orphan's parent has ended, so only a
            // command of its own that is newer than the orphan is that one.
            let orphan = members.iter().find(|(p, _)| from_shell(p) == Some(false));
            let last_runs = orphan.is_some_and(|(orphan, _)| {
                let newer = |p: &Process| from_shell(p) == Some(true) && p.started > orphan.started;
                members.iter().any(|(p, _)| newer(p))
            });
            last_runs && members.len() == 3 && members.iter().all(|(p, _)| p.priority() == LOW)
        });
        priority.restore();
        assert_eq!(under(&family), [NORMAL; 3]);
    }

    #[test]
    fn nothing_is_lowered_after_a_stop() {
        let agent = Agent::run(WAIT);
        let family = family(&agent);
        wait_until("the command runs", || under(&family).len() == 2);
        let mut priority = Lowered::default();
        priority.stop();
        priority.lower(std::slice::from_ref(&family));
        assert_eq!(under(&family), [NORMAL; 2]);
    }
}
