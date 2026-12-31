//! Running the installed `gh`, and a stand-in that answers from recorded replies.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};

use feresa_agents::spawn_alone;
use futures_util::future::BoxFuture;
use tokio::io::AsyncWriteExt;
use tokio::sync::Semaphore;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GhOutput {
    pub status: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GhError {
    /// `gh` is not installed, or `FERESA_GH_EXE` names nothing.
    Missing,
    TimedOut,
    Io(String),
}

impl fmt::Display for GhError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GhError::Missing => f.write_str(super::MISSING),
            GhError::TimedOut => write!(
                f,
                "gh did not answer within {} s.",
                super::GH_LIMIT.as_secs()
            ),
            GhError::Io(err) => write!(f, "gh could not run: {err}"),
        }
    }
}

impl std::error::Error for GhError {}

/// Runs `gh` with `args`, feeding it `stdin` when given. Whether `gh` itself succeeded is in
/// the output's status; the core puts its own time limit around every call.
pub trait GhRunner: Send + Sync {
    fn run(
        &self,
        args: Vec<String>,
        stdin: Option<Vec<u8>>,
    ) -> BoxFuture<'static, Result<GhOutput, GhError>>;

    /// In a folder, whose repository `gh` takes when the arguments name none.
    fn run_in(
        &self,
        folder: &Path,
        args: Vec<String>,
    ) -> BoxFuture<'static, Result<GhOutput, GhError>>;
}

/// The `gh` named by `FERESA_GH_EXE`, or the one on PATH.
pub struct SystemGh {
    program: PathBuf,
}

impl SystemGh {
    pub fn new() -> Self {
        let program = std::env::var_os("FERESA_GH_EXE")
            .filter(|program| !program.is_empty())
            .map_or_else(|| PathBuf::from("gh"), PathBuf::from);
        SystemGh { program }
    }

    pub fn at(program: impl Into<PathBuf>) -> Self {
        SystemGh {
            program: program.into(),
        }
    }
}

impl Default for SystemGh {
    fn default() -> Self {
        SystemGh::new()
    }
}

impl GhRunner for SystemGh {
    fn run(
        &self,
        args: Vec<String>,
        stdin: Option<Vec<u8>>,
    ) -> BoxFuture<'static, Result<GhOutput, GhError>> {
        self.start(None, args, stdin)
    }

    fn run_in(
        &self,
        folder: &Path,
        args: Vec<String>,
    ) -> BoxFuture<'static, Result<GhOutput, GhError>> {
        self.start(Some(folder), args, None)
    }
}

impl SystemGh {
    fn start(
        &self,
        folder: Option<&Path>,
        args: Vec<String>,
        stdin: Option<Vec<u8>>,
    ) -> BoxFuture<'static, Result<GhOutput, GhError>> {
        let mut gh = tokio::process::Command::new(&self.program);
        if let Some(folder) = folder {
            gh.current_dir(folder);
        }
        gh.args(&args)
            // Nobody is there to answer a prompt or read a notice about a newer gh.
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("GH_SPINNER_DISABLED", "1")
            .env("NO_COLOR", "1")
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // The core's time limit drops this future; gh must not outlive it.
            .kill_on_drop(true);
        #[cfg(windows)]
        gh.creation_flags(CREATE_NO_WINDOW);
        Box::pin(async move {
            let mut child = spawn_alone(&mut gh).map_err(|err| match err.kind() {
                io::ErrorKind::NotFound => GhError::Missing,
                _ => GhError::Io(err.to_string()),
            })?;
            let pipe = child.stdin.take();
            let feed = async move {
                if let (Some(mut pipe), Some(bytes)) = (pipe, stdin) {
                    pipe.write_all(&bytes).await?;
                    pipe.shutdown().await?;
                }
                Ok::<_, io::Error>(())
            };
            let (fed, output) = tokio::join!(feed, child.wait_with_output());
            let output = output.map_err(|err| GhError::Io(err.to_string()))?;
            // A gh that stopped before reading its input says why on stderr, which beats the
            // broken pipe.
            if let Err(err) = fed {
                tracing::debug!("writing to gh failed: {err}");
            }
            Ok(GhOutput {
                status: output.status.code().unwrap_or(-1),
                stdout: output.stdout,
                stderr: output.stderr,
            })
        })
    }
}

/// One call a `FakeGh` answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GhCall {
    pub args: Vec<String>,
    pub stdin: Option<Vec<u8>>,
}

impl GhCall {
    /// The arguments joined by spaces, as replies are matched against them.
    pub fn line(&self) -> String {
        self.args.join(" ")
    }

    pub fn stdin_json(&self) -> serde_json::Value {
        let stdin = self.stdin.as_deref().unwrap_or_default();
        serde_json::from_slice(stdin).expect("the call's input is JSON")
    }
}

enum Reply {
    Done(Result<GhOutput, GhError>),
    Hang,
    After(Arc<Semaphore>, GhOutput),
}

/// Answers like `gh` from replies given up front and remembers every call, for tests. A call
/// gets the most recently added reply whose needle is in its arguments joined by spaces; one
/// with no reply fails as `gh` would, naming the call.
#[derive(Default)]
pub struct FakeGh {
    replies: Mutex<Vec<(String, Reply)>>,
    calls: Mutex<Vec<GhCall>>,
}

impl FakeGh {
    pub fn new() -> Arc<FakeGh> {
        Arc::new(FakeGh::default())
    }

    /// Succeeds with `stdout`.
    pub fn reply(&self, needle: &str, stdout: impl Into<Vec<u8>>) {
        self.reply_with(
            needle,
            GhOutput {
                status: 0,
                stdout: stdout.into(),
                stderr: Vec::new(),
            },
        );
    }

    pub fn reply_with(&self, needle: &str, output: GhOutput) {
        self.add(needle, Reply::Done(Ok(output)));
    }

    pub fn fail(&self, needle: &str, error: GhError) {
        self.add(needle, Reply::Done(Err(error)));
    }

    /// Never answers.
    pub fn hang(&self, needle: &str) {
        self.add(needle, Reply::Hang);
    }

    /// Succeeds with `stdout` once `gate` has a permit for the call, so a test can act while the
    /// call is out.
    pub fn reply_after(&self, needle: &str, gate: Arc<Semaphore>, stdout: impl Into<Vec<u8>>) {
        let output = GhOutput {
            status: 0,
            stdout: stdout.into(),
            stderr: Vec::new(),
        };
        self.add(needle, Reply::After(gate, output));
    }

    pub fn calls(&self) -> Vec<GhCall> {
        self.calls.lock().unwrap().clone()
    }

    fn add(&self, needle: &str, reply: Reply) {
        self.replies
            .lock()
            .unwrap()
            .push((needle.to_owned(), reply));
    }
}

impl GhRunner for FakeGh {
    fn run(
        &self,
        args: Vec<String>,
        stdin: Option<Vec<u8>>,
    ) -> BoxFuture<'static, Result<GhOutput, GhError>> {
        let call = GhCall { args, stdin };
        let line = call.line();
        self.calls.lock().unwrap().push(call);
        let replies = self.replies.lock().unwrap();
        let found = replies
            .iter()
            .rev()
            .find(|(needle, _)| line.contains(needle.as_str()));
        match found {
            Some((_, Reply::Done(result))) => Box::pin(std::future::ready(result.clone())),
            Some((_, Reply::Hang)) => Box::pin(std::future::pending()),
            Some((_, Reply::After(gate, output))) => {
                let (gate, output) = (gate.clone(), output.clone());
                Box::pin(async move {
                    gate.acquire().await.expect("the gate stays open").forget();
                    Ok(output)
                })
            }
            None => Box::pin(std::future::ready(Ok(GhOutput {
                status: 1,
                stdout: Vec::new(),
                stderr: format!("FakeGh has no reply for: gh {line}").into_bytes(),
            }))),
        }
    }

    fn run_in(&self, _: &Path, args: Vec<String>) -> BoxFuture<'static, Result<GhOutput, GhError>> {
        self.run(args, None)
    }
}
