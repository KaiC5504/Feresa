//! Where the processes for chats and terminals run. The core reaches them only through a
//! `ProcessHost`: `HelperHost` asks `feresa-helper` over its pipe, so they outlive the core, and
//! `LocalHost` runs the helper's engine in this process. Every child's output comes back as
//! numbered records, kept on the child's tape when it has one.

mod delivery;
mod helper;
mod local;

use std::error::Error;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use feresa_helper_protocol::{
    MAX_WRITE_TAG, Spawn, TapeError, TapeWriter, ToHelper, codes, write_chunks,
};
use tokio::sync::{mpsc, watch};

use self::delivery::Delivery;

pub use feresa_helper_protocol::{ChildInfo, Mode, Record, RecordBody};
pub use helper::{HelperHost, HelperOptions, TakenOver, connect_or_start, helper_build, take_over};
pub use local::LocalHost;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The core's name for a child: a uuid it picks, which also names the child's tape.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChildKey(pub String);

impl fmt::Display for ChildKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKind {
    Helper,
    Local,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnSpec {
    pub key: ChildKey,
    pub mode: Mode,
    pub exe: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    /// The whole environment.
    pub env: Vec<(OsString, OsString)>,
    /// Written to the child right after it starts: a console's answer to its cursor question.
    pub initial_input: Vec<u8>,
    /// The core's own words about the child, given back by `children` after a core swap.
    pub tag: String,
    /// Keep every record on the child's tape before it is delivered.
    pub tape: bool,
}

/// A child as the core holds it. `records` ends after the child's `Exit`. When the host is lost
/// without a word the last record is a made-up `Exit` with no code; when the core leaves the host
/// on purpose (`detach`, `leave`, `shutdown`) the channel just ends.
pub struct Child {
    pub key: ChildKey,
    pub pid: u32,
    pub records: mpsc::Receiver<Record>,
    pub control: ChildControl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteError {
    /// The child has stopped reading its input; the core ends it.
    QueueFull,
    /// The child has exited, its input is closed, or the host is gone.
    Gone,
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            WriteError::QueueFull => "the child has stopped reading its input",
            WriteError::Gone => "the child is gone",
        })
    }
}

impl Error for WriteError {}

pub trait ProcessHost: Send + Sync + 'static {
    fn kind(&self) -> HostKind;
    /// `NotFound` when the program does not exist.
    fn spawn(&self, spec: SpawnSpec) -> BoxFuture<'_, io::Result<Child>>;
    /// Takes over a child `children` reported. Its records come again from `from_seq`, and its
    /// tape, when one exists, carries on from where it ends.
    fn attach(&self, key: &ChildKey, from_seq: u64) -> BoxFuture<'_, io::Result<Child>>;
    /// The children running when the host was reached, as it reported them then.
    fn children(&self) -> Vec<ChildInfo>;
    /// When the way to the host was lost, its children were said to have exited while they may
    /// run on; this reaches the host again and returns once they really have.
    fn lost_children_ended(&self) -> BoxFuture<'_, io::Result<()>> {
        Box::pin(async { Ok(()) })
    }
    /// Leaves the children running: Detach goes after every Write already made.
    fn detach(&self) -> BoxFuture<'_, ()>;
    /// Closes the link without a word, as a core stopped by Ctrl+C does.
    fn leave(&self) -> BoxFuture<'_, ()>;
    /// Ends every child and returns once the host is gone.
    fn shutdown(&self) -> BoxFuture<'_, ()>;
}

pub fn tape_path(tapes: &Path, key: &ChildKey) -> PathBuf {
    tapes.join(format!("{}.tape", key.0))
}

/// Where a child's commands go: the helper's pipe, or an engine in this process.
pub(crate) trait Outbox: Send + Sync {
    /// False once nothing more can be sent.
    fn send(&self, message: ToHelper) -> bool;
}

/// Commands for one child. Cheap to clone; every clone drives the same child.
#[derive(Clone)]
pub struct ChildControl {
    shared: Arc<ChildShared>,
}

pub(crate) struct ChildShared {
    child: u64,
    outbox: Arc<dyn Outbox>,
    state: Mutex<ChildState>,
    exited: watch::Sender<bool>,
}

#[derive(Default)]
pub(crate) struct ChildState {
    pub(crate) gone: bool,
    pub(crate) queue_full: bool,
    pub(crate) exit_seq: Option<u64>,
    /// The child's tape until it is deleted.
    pub(crate) tape: Option<PathBuf>,
    /// The last seq the tape holds, with nothing missing before it.
    pub(crate) taped_through: u64,
    saved_sent: u64,
}

impl ChildShared {
    pub(crate) fn new(child: u64, outbox: Arc<dyn Outbox>, state: ChildState) -> Arc<ChildShared> {
        Arc::new(ChildShared {
            child,
            outbox,
            exited: watch::Sender::new(state.exit_seq.is_some()),
            state: Mutex::new(state),
        })
    }

    /// The child's last record has come, at `seq`.
    pub(crate) fn ended(&self, seq: u64) {
        {
            let mut state = self.state();
            state.exit_seq = Some(seq);
            state.gone = true;
        }
        self.exited.send_replace(true);
    }

    pub(crate) fn state(&self) -> MutexGuard<'_, ChildState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn send(&self, message: ToHelper) -> bool {
        self.outbox.send(message)
    }

    /// The host refused a command for the child, for the reason `code` stands for.
    pub(crate) fn refused(&self, code: &str) {
        let mut state = self.state();
        match code {
            codes::STDIN_QUEUE_FULL => state.queue_full = true,
            codes::STDIN_CLOSED | codes::NO_SUCH_CHILD => state.gone = true,
            _ => {}
        }
    }
}

impl ChildControl {
    /// Writes `bytes` to the child's stdin, as one Write or, past `MAX_WRITE_CHUNK`, several
    /// with `last` on the final one. Empty bytes are a note that only goes on the record.
    pub fn write(&self, after: u64, tag: &str, bytes: &[u8]) -> Result<(), WriteError> {
        debug_assert!(tag.len() <= MAX_WRITE_TAG, "a Write tag over its limit");
        let shared = &self.shared;
        // Held while queueing, so the chunks of two writes cannot interleave.
        let state = shared.state();
        if state.queue_full {
            return Err(WriteError::QueueFull);
        }
        if state.gone {
            return Err(WriteError::Gone);
        }
        for chunk in write_chunks(shared.child, after, tag, bytes) {
            if !shared.send(chunk) {
                return Err(WriteError::Gone);
            }
        }
        Ok(())
    }

    /// Closes stdin once the writes already made have gone; later writes are `Gone`.
    pub fn close_stdin(&self) {
        let mut state = self.shared.state();
        state.gone = true;
        self.shared.send(ToHelper::CloseStdin {
            child: self.shared.child,
        });
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        self.shared.send(ToHelper::Resize {
            child: self.shared.child,
            cols,
            rows,
        });
    }

    fn replay(&self, from_seq: u64) {
        self.shared.send(ToHelper::Replay {
            child: self.shared.child,
            from_seq,
        });
    }

    /// Ends the child's whole tree; its `Exit` still comes as a record.
    pub fn kill(&self) {
        self.shared.send(ToHelper::Kill {
            child: self.shared.child,
        });
    }

    /// Returns once the child has exited, whether or not anyone takes its records; never when the
    /// core leaves the host first.
    pub async fn exited(&self) {
        // Fails only when the sender is gone, and `self` holds it.
        let _ = self
            .shared
            .exited
            .subscribe()
            .wait_for(|exited| *exited)
            .await;
    }

    /// Records up to `seq` are in the core's files and their effects in its database. The host
    /// forgets them, though never past what the tape holds; once `seq` reaches the child's
    /// `Exit` the tape is deleted.
    pub fn saved(&self, seq: u64) {
        let shared = &self.shared;
        let mut state = shared.state();
        let forward = match state.exit_seq {
            Some(exit) if seq >= exit => {
                if let Some(tape) = state.tape.take() {
                    remove_tape(&tape);
                }
                seq
            }
            _ if state.tape.is_some() => seq.min(state.taped_through),
            _ => seq,
        };
        if forward > state.saved_sent {
            state.saved_sent = forward;
            shared.send(ToHelper::Saved {
                child: shared.child,
                seq: forward,
            });
        }
    }
}

/// What the engine is told to start for `spec`; it takes only Unicode.
pub(crate) fn spawn_message(spec: &SpawnSpec) -> io::Result<Spawn> {
    Ok(Spawn {
        key: spec.key.0.clone(),
        mode: spec.mode,
        exe: text(spec.exe.as_os_str().to_owned(), "the program's path")?,
        args: spec
            .args
            .iter()
            .map(|arg| text(arg.clone(), "an argument"))
            .collect::<io::Result<_>>()?,
        cwd: text(spec.cwd.as_os_str().to_owned(), "the working folder")?,
        env: spec
            .env
            .iter()
            .map(|(name, value)| {
                let what = format!("the value of {}", name.to_string_lossy());
                Ok((
                    text(name.clone(), "a variable's name")?,
                    text(value.clone(), &what)?,
                ))
            })
            .collect::<io::Result<_>>()?,
        input: spec.initial_input.clone(),
        tag: spec.tag.clone(),
    })
}

fn text(value: OsString, what: &str) -> io::Result<String> {
    value.into_string().map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{what} is not valid Unicode, so the helper cannot be given it"),
        )
    })
}

pub(crate) fn new_tape(tapes: &Path, spec: &SpawnSpec) -> io::Result<(TapeWriter, PathBuf)> {
    fs::create_dir_all(tapes)?;
    let path = tape_path(tapes, &spec.key);
    Ok((TapeWriter::create(&path, &spec.key.0, &spec.tag)?, path))
}

/// The core's end of a child that has just started.
pub(crate) fn started(
    child: u64,
    pid: u32,
    key: ChildKey,
    tape: Option<(TapeWriter, PathBuf)>,
    outbox: Arc<dyn Outbox>,
) -> (Delivery, Child) {
    hold(child, pid, key, 0, None, tape, outbox)
}

/// `after` is the last seq the core has, `exit_seq` that of the Exit when the host has it.
fn hold(
    child: u64,
    pid: u32,
    key: ChildKey,
    after: u64,
    exit_seq: Option<u64>,
    tape: Option<(TapeWriter, PathBuf)>,
    outbox: Arc<dyn Outbox>,
) -> (Delivery, Child) {
    let (tape, tape_file) = tape.unzip();
    let state = ChildState {
        gone: exit_seq.is_some(),
        exit_seq,
        tape: tape_file,
        taped_through: after,
        ..ChildState::default()
    };
    let shared = ChildShared::new(child, outbox, state);
    let (delivery, records) = delivery::start(shared.clone(), tape, after);
    let made = Child {
        key,
        pid,
        records,
        control: ChildControl { shared },
    };
    (delivery, made)
}

/// The core's end of a child the host reported, its records due from `from_seq` and its tape in
/// `tapes`, when there is one, carried on. The caller sends the Replay.
pub(crate) fn adopt(
    info: &ChildInfo,
    key: ChildKey,
    from_seq: u64,
    tapes: Option<&Path>,
    outbox: Arc<dyn Outbox>,
) -> (Delivery, Child) {
    let tape = tapes.and_then(|tapes| {
        let path = tape_path(tapes, &key);
        match TapeWriter::reopen(&path) {
            Ok(writer) => Some((writer, path)),
            Err(TapeError::Io(err)) if err.kind() == io::ErrorKind::NotFound => None,
            // Attaching still works, so the core can end a child whose chat cannot carry on.
            Err(err) => {
                tracing::warn!(%key, %err, "a tape cannot be carried on");
                None
            }
        }
    });
    let after = from_seq.saturating_sub(1);
    let exit_seq = (!info.alive).then_some(info.last_seq);
    hold(info.child, info.pid, key, after, exit_seq, tape, outbox)
}

pub(crate) fn remove_tape(tape: &Path) {
    match fs::remove_file(tape) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => tracing::warn!(tape = %tape.display(), %err, "could not delete a tape"),
    }
}
