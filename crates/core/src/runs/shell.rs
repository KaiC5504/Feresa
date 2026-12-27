//! A command in Git Bash, as Claude Code runs its own, with everything it starts.

use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use feresa_agents::{Job, scrubbed_env, spawn_alone};
use feresa_protocol::{ProgramLeft, ProgramStopped};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;
use windows_sys::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW, CREATE_SUSPENDED,
};

use crate::git_bash;
use crate::programs::Follower;

/// Cargo's files without what only a debugger or the next edit of one file needs: less than half
/// the size.
const SMALL_BUILDS: [(&str, &str); 3] = [
    ("CARGO_INCREMENTAL", "0"),
    ("CARGO_PROFILE_DEV_DEBUG", "0"),
    ("CARGO_PROFILE_TEST_DEBUG", "0"),
];
/// Without `TMP`, which every session's `/tmp` could come from.
const TEMP: [&str; 2] = ["TEMP", "TMPDIR"];

/// Git Bash reads a command line by rules of its own, which turn `\\\\` into `\\` on the way.
const COMMAND: &str = "FERESA_COMMAND";
/// Once this Bash runs, `/tmp` is settled, and Windows programs can have the command's own `TMP`.
const RUN_IT: &str = r#"c=$FERESA_COMMAND; unset FERESA_COMMAND; export TMP="$TEMP"; eval "$c""#;

pub(super) struct Shell {
    job: Job,
    /// `None` when Windows does not let it be followed.
    follower: Option<Arc<Follower>>,
    child: Child,
    output: mpsc::Receiver<(bool, Vec<u8>)>,
    ended: Option<io::Result<i32>>,
}

impl Shell {
    pub async fn start(command: &str, folder: &Path, temp: &Path) -> anyhow::Result<Shell> {
        std::fs::create_dir_all(temp).with_context(|| format!("making {}", temp.display()))?;
        let bash = git_bash::find()
            .await?
            .context("Git Bash is not installed")?;
        let ours = |name: &OsString| {
            let mut set = TEMP.iter().chain(SMALL_BUILDS.iter().map(|(name, _)| name));
            set.any(|it| name.eq_ignore_ascii_case(it))
        };
        let mut env = scrubbed_env(std::env::vars_os());
        env.retain(|(name, _)| !ours(name));
        env.extend(TEMP.map(|name| (name.into(), temp.into())));
        env.extend(SMALL_BUILDS.map(|(name, value)| (name.into(), value.into())));

        let job = Job::new()?;
        let mut shell = Command::new(&bash);
        shell
            .args(["-c", RUN_IT])
            .current_dir(folder)
            .env_clear()
            .envs(env)
            // Without `TMP`, Git Bash takes `TEMP`.
            .env("TMP", std::env::temp_dir())
            .env(COMMAND, command)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED | BELOW_NORMAL_PRIORITY_CLASS)
            .kill_on_drop(true);
        let mut child =
            spawn_alone(&mut shell).with_context(|| format!("starting {}", bash.display()))?;
        // Before its first instruction, so that it knows all it starts.
        let follower = child
            .id()
            .and_then(|id| Follower::of_all(id, &folder.to_string_lossy(), command));
        job.adopt_suspended(&child)?;
        let (tell, output) = mpsc::channel(16);
        if let Some(out) = child.stdout.take() {
            tokio::spawn(read(out, false, tell.clone()));
        }
        if let Some(err) = child.stderr.take() {
            tokio::spawn(read(err, true, tell));
        }
        Ok(Shell {
            job,
            follower,
            child,
            output,
            ended: None,
        })
    }

    /// The next output, and whether it is an error's; `None` once the command has ended and all of
    /// it was read. What the command left running ends with it. Cancel-safe.
    pub async fn next(&mut self) -> Option<(bool, Vec<u8>)> {
        if self.ended.is_none() {
            tokio::select! {
                biased;
                Some(output) = self.output.recv() => return Some(output),
                ended = self.child.wait() => {
                    self.ended = Some(ended.map(|status| status.code().unwrap_or(1)));
                    let _ = self.job.terminate();
                }
            }
        }
        self.output.recv().await
    }

    pub async fn code(&mut self) -> io::Result<i32> {
        match self.ended.take() {
            Some(ended) => ended,
            None => Ok(self.child.wait().await?.code().unwrap_or(1)),
        }
    }

    pub fn follower(&self) -> Option<&Arc<Follower>> {
        self.follower.as_ref()
    }

    /// Ends all of it, and returns once Windows has let go of the processes, so that their files
    /// can be deleted. Says what is left after some seconds.
    pub async fn end(self, name: &str) -> ProgramStopped {
        let running = self.job.active_processes().unwrap_or(0);
        let _ = self.job.terminate();
        let mut left = Ok(running);
        for _ in 0..50 {
            left = self.job.active_processes();
            if matches!(left, Ok(0)) {
                return ProgramStopped {
                    name: name.to_owned(),
                    ended: running,
                    left: Vec::new(),
                };
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let why = match left {
            Ok(left) => format!("{left} of its programs did not end in time."),
            Err(err) => format!("Windows did not say whether it ended: {err}"),
        };
        ProgramStopped {
            name: name.to_owned(),
            ended: 0,
            left: vec![ProgramLeft {
                name: name.to_owned(),
                pid: self.child.id(),
                why,
            }],
        }
    }
}

async fn read(mut from: impl AsyncRead + Unpin, err: bool, tell: mpsc::Sender<(bool, Vec<u8>)>) {
    let mut chunk = vec![0; 16 << 10];
    while let Ok(read) = from.read(&mut chunk).await {
        if read == 0 || tell.send((err, chunk[..read].to_vec())).await.is_err() {
            return;
        }
    }
}
