//! The core of an update while it warms up beside the running one.

use std::fs;
use std::path::Path;
use std::process::Child;
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::core_link;

/// What it says of itself once it is ready.
const NEXT_FILE: &str = "next.json";
/// It reads the data twice and looks for Claude Code first, on a PC that may be busy.
const READY_WAIT: Duration = Duration::from_secs(45);
const POLL: Duration = Duration::from_millis(25);

/// Where it will answer. No `Debug`, so the token cannot end up in a log by accident.
#[derive(Clone, Serialize, Deserialize)]
pub struct Waiting {
    pub pid: u32,
    pub port: u16,
    pub token: String,
    #[serde(default, skip_serializing)]
    differs: Option<String>,
}

/// Ends with this, unless it `runs_on`.
pub struct NextCore {
    program: Option<Child>,
    waiting: Waiting,
}

impl NextCore {
    pub fn start(data_dir: &Path, core_exe: &Path, dev: bool) -> Result<Self, String> {
        Self::start_within(data_dir, core_exe, dev, READY_WAIT)
    }

    fn start_within(
        data_dir: &Path,
        core_exe: &Path,
        dev: bool,
        at_most: Duration,
    ) -> Result<Self, String> {
        let program = core_link::start(data_dir, core_exe, dev, true)?;
        let pid = program.id();
        let mut next = NextCore {
            program: Some(program),
            waiting: Waiting {
                pid,
                port: 0,
                token: String::new(),
                differs: None,
            },
        };
        let deadline = Instant::now() + at_most;
        loop {
            let ready = fs::read(data_dir.join(NEXT_FILE))
                .ok()
                .and_then(|text| serde_json::from_slice::<Waiting>(&text).ok())
                .filter(|it| it.pid == pid);
            match ready {
                Some(Waiting {
                    differs: Some(differs),
                    ..
                }) => {
                    return Err(format!(
                        "The new core reads the data differently: {differs}"
                    ));
                }
                Some(ready) => {
                    next.waiting = ready;
                    return Ok(next);
                }
                None if next.has_ended() => {
                    return Err("The new core closed before it was ready.".into());
                }
                None if Instant::now() >= deadline => {
                    return Err(format!(
                        "The new core was not ready within {} seconds.",
                        at_most.as_secs()
                    ));
                }
                None => thread::sleep(POLL),
            }
        }
    }

    pub fn waiting(&self) -> &Waiting {
        &self.waiting
    }

    pub fn pid(&self) -> u32 {
        self.waiting.pid
    }

    pub fn has_ended(&mut self) -> bool {
        match &mut self.program {
            Some(program) => !matches!(program.try_wait(), Ok(None)),
            None => true,
        }
    }

    /// It has its turn, and lives on without this window.
    pub fn runs_on(mut self) {
        self.program.take();
    }
}

impl Drop for NextCore {
    fn drop(&mut self) {
        if let Some(mut program) = self.program.take() {
            let _ = program.kill();
            let _ = program.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core_link::image_of;

    fn stand_in() -> std::path::PathBuf {
        let test_exe = std::env::current_exe().unwrap();
        test_exe
            .ancestors()
            .map(|dir| dir.join("examples").join("stand_in_core.exe"))
            .find(|exe| exe.is_file())
            .expect("cargo test builds examples/stand_in_core.exe")
    }

    fn start(mode: &str, at_most: Duration) -> (tempfile::TempDir, Result<NextCore, String>) {
        let data = tempfile::tempdir().unwrap();
        fs::write(data.path().join("stand-in.mode"), mode).unwrap();
        let next = NextCore::start_within(data.path(), &stand_in(), false, at_most);
        (data, next)
    }

    #[test]
    fn it_is_ready_once_its_file_says_so_and_goes_with_an_update_that_is_undone() {
        let (_data, next) = start("next", READY_WAIT);
        let next = next.unwrap_or_else(|err| panic!("{err}"));
        let pid = next.pid();
        assert_eq!(next.waiting().token, "next");
        assert!(image_of(pid).is_some());
        drop(next);
        assert!(image_of(pid).is_none());
    }

    #[test]
    fn it_stays_once_it_has_its_turn() {
        let (_data, next) = start("next", READY_WAIT);
        let next = next.unwrap_or_else(|err| panic!("{err}"));
        let pid = next.pid();
        next.runs_on();
        assert!(image_of(pid).is_some());
        std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/F"])
            .output()
            .unwrap();
    }

    #[test]
    fn one_that_differs_closes_or_never_gets_ready_is_not_used() {
        let refused = |mode, at_most| start(mode, at_most).1.err().expect("it is not used");
        assert!(refused("next differs", READY_WAIT).contains("made to"));
        assert!(refused("exit 1", READY_WAIT).contains("closed before"));
        let (data, silent) = start("silent", Duration::from_secs(1));
        assert!(
            silent
                .err()
                .expect("it says nothing")
                .contains("within 1 s")
        );
        let pid = fs::read_to_string(data.path().join("stand-in.pid")).unwrap();
        assert!(image_of(pid.trim().parse().unwrap()).is_none());
    }
}
