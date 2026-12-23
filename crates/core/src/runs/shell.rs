//! A command in Git Bash, as Claude Code runs its own, with everything it starts.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::Context;
use feresa_agents::{Job, scrubbed_env, spawn_alone};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;
use windows_sys::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW, CREATE_SUSPENDED,
};

use crate::git;

/// Cargo's files without what only a debugger or the next edit of one file needs: less than half
/// the size.
const SMALL_BUILDS: [(&str, &str); 3] = [
    ("CARGO_INCREMENTAL", "0"),
    ("CARGO_PROFILE_DEV_DEBUG", "0"),
    ("CARGO_PROFILE_TEST_DEBUG", "0"),
];
const TEMP: [&str; 3] = ["TEMP", "TMP", "TMPDIR"];

/// Git Bash reads a command line by rules of its own, which turn `\\\\` into `\\` on the way.
const COMMAND: &str = "FERESA_COMMAND";
const RUN_IT: &str = r#"c=$FERESA_COMMAND; unset FERESA_COMMAND; eval "$c""#;

pub(super) struct Shell {
    job: Job,
    child: Child,
    output: mpsc::Receiver<(bool, Vec<u8>)>,
    ended: Option<io::Result<i32>>,
}

impl Shell {
    pub async fn start(command: &str, folder: &Path, temp: &Path) -> anyhow::Result<Shell> {
        std::fs::create_dir_all(temp).with_context(|| format!("making {}", temp.display()))?;
        let bash = bash().await?;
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
            .env(COMMAND, command)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED | BELOW_NORMAL_PRIORITY_CLASS)
            .kill_on_drop(true);
        let mut child =
            spawn_alone(&mut shell).with_context(|| format!("starting {}", bash.display()))?;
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

    /// Ends all of it, and returns once Windows has let go of the processes, so that their files
    /// can be deleted.
    pub async fn end(self) {
        let _ = self.job.terminate();
        for _ in 0..50 {
            if self.job.active_processes().map_or(true, |left| left == 0) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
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

/// The Bash that belongs to the installed Git.
async fn bash() -> anyhow::Result<PathBuf> {
    let said = git::run(&std::env::temp_dir(), &["--exec-path"]).await?;
    let programs = PathBuf::from(String::from_utf8_lossy(&said).trim());
    let mut above = programs
        .ancestors()
        .map(|folder| folder.join("bin").join("bash.exe"));
    above
        .find(|bash| bash.is_file())
        .context("Git Bash is not installed")
}
