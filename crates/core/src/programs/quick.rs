//! A terminal's shell and all it starts, at the CPU's full speed.

use std::sync::Arc;

use super::follow::CONSOLE;
use super::port::{self, Hears};
use super::words;
use crate::load::{Family, Process, Tree};

pub(crate) struct Quick {
    shell: Family,
}

impl Quick {
    /// `None` when the shell has ended or cannot be followed. Lasts as long as it is held.
    pub fn of(shell: u32) -> Option<Arc<Quick>> {
        let quick = Arc::new(Quick {
            shell: Family::of(shell)?,
        });
        let hears: Arc<dyn Hears> = quick.clone();
        port::listen(quick.shell.job()?, Arc::downgrade(&hears))
            .inspect_err(|err| tracing::warn!("a terminal's programs may be slow: {err}"))
            .ok()?;
        quick.shell.process().run_at_full_speed();
        if let Ok(tree) = Tree::read() {
            for (process, _) in quick.shell.members(&tree) {
                process.run_at_full_speed();
            }
            // All it prints goes through its console and what holds that.
            if let Some(host) = quick.shell.process().parent().and_then(Process::open) {
                host.run_at_full_speed();
                let beside = tree.children(host.key()).into_iter();
                beside
                    .filter(is_console)
                    .for_each(|it| it.run_at_full_speed());
            }
        }
        Some(quick)
    }
}

fn is_console(process: &Process) -> bool {
    let file = process.file().unwrap_or_default();
    words::stem(&file).eq_ignore_ascii_case(CONSOLE)
}

impl Hears for Quick {
    fn started(&self, id: u32) {
        if let Some(process) = Process::open(id)
            && self.shell.holds(&process)
        {
            process.run_at_full_speed();
        }
    }

    fn ended(&self, _: u32) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load::tree::tests::{Agent, WAIT, wait_until};

    #[test]
    fn what_a_terminal_runs_is_not_slowed_to_save_power() {
        let mut shell = Agent::run(&format!("set /p x= & cmd /d /c {WAIT}"));
        let itself = Process::open(shell.id()).unwrap();
        let quick = Quick::of(shell.id()).unwrap();
        assert!(itself.at_full_speed());
        shell.step();
        wait_until("both it starts run at full speed", || {
            let members = quick.shell.members(&Tree::read().unwrap());
            let programs = members.iter().filter(|(it, _)| !is_console(it));
            programs.filter(|(it, _)| it.at_full_speed()).count() == 2
        });
    }
}
