//! `HelperHost`: the core's end of `feresa-helper`'s pipe. It finds the helper through
//! `helper.json` or starts one, greets it, and then runs one writer task that sends everything
//! in order and one reader task that hands each record to its child.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions, TryLockError};
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use feresa_helper_protocol::{
    ChildInfo, Frame, FromHelper, HELPER_LOCK, Hello, HelperFile, MAGIC, MAX_SPAWN, MAX_SPAWN_TAG,
    PROTOCOL, TapeWriter, ToHelper, Welcome, codes, is_program, pipe_name, read_frame_async,
    write_frame_async,
};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncWriteExt, BufReader, BufWriter, ReadHalf, WriteHalf};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY, WAIT_OBJECT_0};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, OpenProcess,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};

use super::delivery::{Delivery, Event, HELPER_STOPPED};
use super::{
    BoxFuture, Child, ChildKey, ChildShared, HostKind, Outbox, ProcessHost, RecordBody, SpawnSpec,
    adopt, new_tape, remove_tape, spawn_message, started,
};
use crate::alone::spawn_alone_std;

const POLL: Duration = Duration::from_millis(25);
/// How long a busy pipe, or one served by the wrong process, is tried again.
const CONNECT_WAIT: Duration = Duration::from_secs(2);
const START_WAIT: Duration = Duration::from_secs(5);
/// `take_over` waits this long twice, and the window waits 10 s for the core.
const WELCOME_WAIT: Duration = Duration::from_secs(4);
/// The helper gives each tree up to this long to end on Shutdown.
const SHUTDOWN_PER_TREE: Duration = Duration::from_secs(5);
const SHUTDOWN_SLACK: Duration = Duration::from_secs(5);
/// How long a helper the core cannot reach has to be gone once it is ended.
const END_WAIT: Duration = Duration::from_secs(5);
/// How long Detach waits for the writes before it, should the helper stop reading.
const LEAVE_WAIT: Duration = Duration::from_secs(10);
const READ_BUFFER: usize = 64 << 10;

#[derive(Debug, Clone)]
pub struct HelperOptions {
    pub data_dir: PathBuf,
    /// The helper file beside the core: started when no helper runs, and the build an idle
    /// helper must have.
    pub helper_exe: PathBuf,
    pub dev: bool,
    pub tapes: PathBuf,
    /// A helper served by this very process counts as the helper (tests and an in-process
    /// server). It is never replaced, and Shutdown waits for its pipe to close.
    pub trust_this_process: bool,
}

pub struct HelperHost {
    opts: HelperOptions,
    build: Option<String>,
    first_children: Vec<ChildInfo>,
    conn: Mutex<Arc<Conn>>,
    reconnecting: tokio::sync::Mutex<()>,
    left: AtomicBool,
}

/// What `take_over` came to.
pub struct TakenOver {
    /// `None` when no helper can be started and none runs.
    pub host: Option<Arc<HelperHost>>,
    /// A helper that could not be reached was ended, and all it ran with it.
    pub ended_one: bool,
}

/// Finds the data folder's helper, or starts `helper_exe`, and greets it. An idle helper of
/// another build than `helper_exe` is shut down and the new file started in its place.
pub async fn connect_or_start(opts: HelperOptions) -> io::Result<Arc<HelperHost>> {
    let build = helper_build(&opts.helper_exe).ok();
    let conn = establish(&opts, build.as_deref()).await?;
    Ok(Arc::new(HelperHost {
        first_children: conn.welcome.children.clone(),
        opts,
        build,
        conn: Mutex::new(conn),
        reconnecting: tokio::sync::Mutex::new(()),
        left: AtomicBool::new(false),
    }))
}

/// `connect_or_start`, but a helper that runs and cannot be reached is ended, its children with
/// it, and a new one started: its chats are about to be resumed, and one left running there would
/// have two agents. An error when one still runs, so nothing may be resumed.
pub async fn take_over(opts: HelperOptions) -> io::Result<TakenOver> {
    let mut tried_again = false;
    let mut ended_one = false;
    loop {
        let err = match connect_or_start(opts.clone()).await {
            Ok(host) => {
                return Ok(TakenOver {
                    host: Some(host),
                    ended_one,
                });
            }
            Err(err) => err,
        };
        tracing::error!("cannot reach the helper: {err}");
        let refused = matches!(
            err.kind(),
            io::ErrorKind::PermissionDenied | io::ErrorKind::Unsupported
        );
        // On an overloaded PC a healthy helper can answer late, or still be about to write its
        // file. One whose file is damaged never can: the file holds the token.
        let damaged = HelperFile::read(&opts.data_dir)
            .is_err_and(|err| err.kind() == io::ErrorKind::InvalidData);
        if !refused && !damaged && !tried_again && helper_runs(&opts.data_dir)? {
            tried_again = true;
            continue;
        }
        let gave_up = ended_one;
        let ended = end_unreachable(&opts).await?;
        ended_one |= ended;
        if gave_up || !ended {
            return Ok(TakenOver {
                host: None,
                ended_one,
            });
        }
    }
}

/// Ends the data folder's helper without its pipe. False when none runs.
async fn end_unreachable(opts: &HelperOptions) -> io::Result<bool> {
    if !helper_runs(&opts.data_dir)? {
        return Ok(false);
    }
    let failed = match end_process(opts) {
        Ok(pid) => {
            tracing::warn!(pid, "ended a helper that could not be reached");
            None
        }
        Err(err) => Some(err),
    };
    // Also when it could not be ended: it may have been on its way out.
    let deadline = Instant::now() + END_WAIT;
    while helper_runs(&opts.data_dir)? {
        if Instant::now() >= deadline {
            let why = failed.map_or_else(|| "it did not end".into(), |err| err.to_string());
            return Err(io::Error::other(format!(
                "a helper that cannot be reached still runs the agents and could not be ended: {why}"
            )));
        }
        tokio::time::sleep(POLL).await;
    }
    Ok(true)
}

/// A helper holds `helper.lock` for its whole life, and Windows lets go of it when it dies.
fn helper_runs(data_dir: &Path) -> io::Result<bool> {
    let lock = match OpenOptions::new()
        .write(true)
        .open(data_dir.join(HELPER_LOCK))
    {
        Ok(lock) => lock,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err),
    };
    match lock.try_lock() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(err)) => Err(err),
    }
}

/// Goes by a looser name than `runs_the_helper`, since a name that one refuses is a reason to be
/// here; a pid reused since `helper.json` was written still does not pass.
fn end_process(opts: &HelperOptions) -> io::Result<u32> {
    let pid = match HelperFile::read(&opts.data_dir) {
        Ok(file) => file.pid,
        // Whoever serves the pipe is asked nothing, and is checked below.
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::InvalidData
            ) =>
        {
            server_pid(&ClientOptions::new().open(pipe_name(&opts.data_dir))?)?
        }
        // Held open by another program for a moment, say: no sign that the helper is lost.
        Err(err) => return Err(err),
    };
    let process = open_process(pid)?;
    let image = image_path(&process)?;
    let lower = |name: Option<&OsStr>| name.map(|name| name.to_string_lossy().to_lowercase());
    let named = lower(image.file_name())
        .zip(lower(opts.helper_exe.file_stem()))
        .is_some_and(|(running, stem)| running.starts_with(&stem));
    if pid == std::process::id() || !named {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("process {pid} runs {}", image.display()),
        ));
    }
    // SAFETY: the handle is open and carries PROCESS_TERMINATE.
    if unsafe { TerminateProcess(process.as_raw_handle(), 1) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(pid)
}

/// The first 16 hex digits of the SHA-256 of a helper file.
pub fn helper_build(exe: &Path) -> io::Result<String> {
    let digest = Sha256::digest(fs::read(exe)?);
    Ok(digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

impl HelperHost {
    /// The process id of the helper the core is talking to.
    pub fn helper_pid(&self) -> u32 {
        self.current().welcome.pid
    }

    fn current(&self) -> Arc<Conn> {
        lock(&self.conn).clone()
    }

    /// The live connection, made again when the last one was lost.
    async fn connection(&self) -> io::Result<Arc<Conn>> {
        if self.left.load(Ordering::SeqCst) {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "Feresa has left its helper",
            ));
        }
        let _one_at_a_time = self.reconnecting.lock().await;
        let current = self.current();
        {
            let state = current.shared.state();
            if state.replaced {
                return Err(io::Error::new(
                    io::ErrorKind::NotConnected,
                    "another Feresa core took over the helper",
                ));
            }
            if state.alive {
                drop(state);
                return Ok(current);
            }
        }
        let orphans = current.shared.state().orphans.clone();
        let fresh = establish(&self.opts, self.build.as_deref()).await?;
        fresh.end(&orphans);
        *lock(&self.conn) = fresh.clone();
        Ok(fresh)
    }
}

impl ProcessHost for HelperHost {
    fn kind(&self) -> HostKind {
        HostKind::Helper
    }

    fn spawn(&self, spec: SpawnSpec) -> BoxFuture<'_, io::Result<Child>> {
        Box::pin(async move {
            let conn = self.connection().await?;
            conn.spawn(spec, &self.opts.tapes).await
        })
    }

    fn attach(&self, key: &ChildKey, from_seq: u64) -> BoxFuture<'_, io::Result<Child>> {
        let key = key.clone();
        Box::pin(async move {
            // Without its kind: `NotFound`, for a missing helper file, would say that the child is
            // gone.
            let conn = self.connection().await.map_err(|err| {
                io::Error::other(format!("Feresa's helper cannot be reached: {err}"))
            })?;
            conn.attach(key, from_seq, &self.opts.tapes)
        })
    }

    fn children(&self) -> Vec<ChildInfo> {
        self.first_children.clone()
    }

    fn lost_children_ended(&self) -> BoxFuture<'_, io::Result<()>> {
        Box::pin(async move {
            loop {
                let conn = self.connection().await?;
                if conn.orphans_ended().await {
                    return Ok(());
                }
            }
        })
    }

    fn detach(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.left.store(true, Ordering::SeqCst);
            self.current().leave(Some(ToHelper::Detach)).await;
        })
    }

    fn leave(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.left.store(true, Ordering::SeqCst);
            self.current().leave(None).await;
        })
    }

    fn shutdown(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            self.left.store(true, Ordering::SeqCst);
            self.current().shutdown().await;
        })
    }
}

/// One connection to one helper.
struct Conn {
    welcome: Welcome,
    /// `None` when the helper is this process.
    process: Option<OwnedHandle>,
    shared: Arc<ConnShared>,
    writer: Mutex<Option<JoinHandle<()>>>,
    reader: Mutex<Option<JoinHandle<()>>>,
}

struct ConnShared {
    outbox: Arc<PipeOutbox>,
    state: Mutex<ConnState>,
    /// Told when a child leaves `ending` and when the pipe is lost.
    ending_changed: watch::Sender<()>,
}

struct ConnState {
    alive: bool,
    /// The core is leaving on purpose, so the pipe closing is no loss.
    leaving: bool,
    /// Another core took the helper over; this one must not take it back.
    replaced: bool,
    /// Children the helper reported that nobody has attached yet, by key.
    unattached: HashMap<String, ChildInfo>,
    pending: HashMap<String, Pending>,
    routes: HashMap<u64, Route>,
    /// Keys of the children open or starting when the pipe was lost. The core has ended them,
    /// so should the helper still run them when it is reached again, they are killed.
    orphans: Vec<String>,
    /// The last connection's orphans this helper still ran, until each one's exit is seen.
    ending: HashMap<u64, Ending>,
}

struct Ending {
    key: String,
    last_seq: u64,
    /// Whether its records, the exit among them, have been asked for.
    asked: bool,
}

struct Pending {
    key: ChildKey,
    tape: Option<(TapeWriter, PathBuf)>,
    answer: oneshot::Sender<io::Result<Child>>,
}

struct Route {
    key: String,
    delivery: Delivery,
    shared: Arc<ChildShared>,
}

/// The writer task's queue. Taking the sender out closes it, so nothing slips in after a
/// farewell.
struct PipeOutbox {
    frames: Mutex<Option<mpsc::UnboundedSender<Frame>>>,
}

impl PipeOutbox {
    fn push(&self, frame: Frame) -> bool {
        lock(&self.frames)
            .as_ref()
            .is_some_and(|frames| frames.send(frame).is_ok())
    }

    fn close(&self) -> Option<mpsc::UnboundedSender<Frame>> {
        lock(&self.frames).take()
    }
}

impl Outbox for PipeOutbox {
    fn send(&self, message: ToHelper) -> bool {
        self.push(message.to_frame())
    }
}

impl ConnShared {
    fn state(&self) -> MutexGuard<'_, ConnState> {
        lock(&self.state)
    }

    fn dispatch(&self, message: FromHelper) {
        match message {
            FromHelper::Record { child, record } => {
                let last = matches!(record.body, RecordBody::Exit { .. });
                let mut state = self.state();
                if state.ending.contains_key(&child) {
                    if last {
                        state.ending.remove(&child);
                        drop(state);
                        self.ending_changed.send_replace(());
                    } else {
                        // Or the helper holds back the ones after it, and the exit with them.
                        self.outbox.send(ToHelper::Consumed {
                            child,
                            seq: record.seq,
                        });
                    }
                    return;
                }
                match state.routes.get(&child) {
                    Some(route) => route.delivery.push(Event::Record(record)),
                    None => tracing::debug!(child, "a record for a child nobody holds"),
                }
                if last {
                    state.routes.remove(&child);
                }
            }
            FromHelper::Spawned { key, child, pid } => self.spawned(key, child, pid),
            FromHelper::SpawnFailed {
                key,
                message,
                not_found,
            } => {
                let Some(pending) = self.state().pending.remove(&key) else {
                    return;
                };
                if let Some((_, tape)) = &pending.tape {
                    remove_tape(tape);
                }
                let kind = if not_found {
                    io::ErrorKind::NotFound
                } else {
                    io::ErrorKind::Other
                };
                let _ = pending.answer.send(Err(io::Error::new(kind, message)));
            }
            FromHelper::Error {
                child,
                code,
                message,
            } => {
                tracing::warn!(?child, %code, %message, "the helper reported an error");
                if let Some(child) = child
                    && code == codes::NO_SUCH_CHILD
                    && self.state().ending.remove(&child).is_some()
                {
                    self.ending_changed.send_replace(());
                    return;
                }
                let shared = child.and_then(|child| {
                    let state = self.state();
                    state.routes.get(&child).map(|route| route.shared.clone())
                });
                if let Some(shared) = shared {
                    let mut state = shared.state();
                    match code.as_str() {
                        codes::STDIN_QUEUE_FULL => state.queue_full = true,
                        codes::STDIN_CLOSED | codes::NO_SUCH_CHILD => state.gone = true,
                        _ => {}
                    }
                }
            }
            FromHelper::Replaced => {
                tracing::warn!("another core took over the helper");
                let mut state = self.state();
                state.leaving = true;
                state.replaced = true;
            }
            FromHelper::Welcome(_) => tracing::debug!("a second Welcome from the helper"),
        }
    }

    fn spawned(&self, key: String, child: u64, pid: u32) {
        let mut state = self.state();
        let Some(pending) = state.pending.remove(&key) else {
            return;
        };
        // Whoever asked for it is gone, so nobody else would ever end it.
        if pending.answer.is_closed() {
            drop(state);
            if let Some((tape, path)) = pending.tape {
                drop(tape);
                remove_tape(&path);
            }
            self.outbox.send(ToHelper::Kill { child });
            return;
        }
        let (shared, delivery, made) =
            started(child, pid, pending.key, pending.tape, self.outbox.clone());
        state.routes.insert(
            child,
            Route {
                key,
                delivery,
                shared: shared.clone(),
            },
        );
        drop(state);
        if pending.answer.send(Ok(made)).is_err() {
            shared.send(ToHelper::Kill { child });
        }
    }

    /// The pipe is closed. Each open child ends with a made-up Exit, unless the core left on
    /// purpose.
    fn lost(&self) {
        let (routes, pending, leaving) = {
            let mut state = self.state();
            if !state.alive {
                return;
            }
            state.alive = false;
            let routes = std::mem::take(&mut state.routes);
            let pending = std::mem::take(&mut state.pending);
            if !state.leaving {
                state.orphans = routes
                    .values()
                    .map(|route| route.key.clone())
                    .chain(pending.keys().cloned())
                    .chain(state.ending.values().map(|ending| ending.key.clone()))
                    .collect();
            }
            (routes, pending, state.leaving)
        };
        self.outbox.close();
        self.ending_changed.send_replace(());
        if !leaving {
            tracing::warn!("the pipe to Feresa's helper closed");
        }
        for pending in pending.into_values() {
            if let Some((_, tape)) = &pending.tape {
                remove_tape(tape);
            }
            let _ = pending.answer.send(Err(stopped()));
        }
        for route in routes.into_values() {
            route
                .delivery
                .push(if leaving { Event::Left } else { Event::Lost });
        }
    }
}

impl Conn {
    async fn spawn(&self, spec: SpawnSpec, tapes: &Path) -> io::Result<Child> {
        let key = spec.key.0.clone();
        let spawn = ToHelper::Spawn(spawn_message(&spec)?).to_frame();
        if spawn.body.len() > MAX_SPAWN || spec.tag.len() > MAX_SPAWN_TAG {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the start of this child is too large for the helper",
            ));
        }
        let tape = if spec.tape {
            Some(new_tape(tapes, &spec)?)
        } else {
            None
        };
        let tape_file = tape.as_ref().map(|(_, path)| path.clone());
        let forget_tape = || {
            if let Some(path) = &tape_file {
                remove_tape(path);
            }
        };
        let (answer, answered) = oneshot::channel();
        {
            let mut state = self.shared.state();
            if !state.alive {
                drop(state);
                forget_tape();
                return Err(stopped());
            }
            if state.pending.contains_key(&key) {
                drop(state);
                forget_tape();
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("a child {key} is already starting"),
                ));
            }
            let pending = Pending {
                key: spec.key,
                tape,
                answer,
            };
            state.pending.insert(key.clone(), pending);
        }
        if !self.shared.outbox.push(spawn) {
            self.shared.state().pending.remove(&key);
            forget_tape();
            return Err(stopped());
        }
        answered.await.unwrap_or_else(|_| Err(stopped()))
    }

    fn attach(&self, key: ChildKey, from_seq: u64, tapes: &Path) -> io::Result<Child> {
        let info = Conn::unattached(&self.shared.state(), &key)?;
        // Outside the lock, which every other child's records wait for: this reads the tape through.
        let (shared, delivery, made) = adopt(
            &info,
            key,
            from_seq,
            Some(tapes),
            self.shared.outbox.clone(),
        );
        // Checked again and put in at once: a child taken from a pipe lost since would never hear
        // of it, and the next connection would not end it.
        let mut state = self.shared.state();
        Conn::unattached(&state, &made.key)?;
        state.unattached.remove(&made.key.0);
        let route = Route {
            key: made.key.0.clone(),
            delivery,
            shared: shared.clone(),
        };
        state.routes.insert(info.child, route);
        drop(state);
        shared.send(ToHelper::Replay {
            child: info.child,
            from_seq,
        });
        Ok(made)
    }

    fn unattached(state: &ConnState, key: &ChildKey) -> io::Result<ChildInfo> {
        if !state.alive {
            return Err(stopped());
        }
        if state.routes.values().any(|route| route.key == key.0) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("the child {key} is already attached"),
            ));
        }
        if state.ending.values().any(|ending| ending.key == key.0) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("the child {key} is being ended"),
            ));
        }
        state.unattached.get(&key.0).cloned().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("Feresa's helper has no child {key} to attach"),
            )
        })
    }

    /// Kills the children with these keys, should the helper still run them. When this connection
    /// is lost already, they are left to the next.
    fn end(&self, keys: &[String]) {
        let mut state = self.shared.state();
        if !state.alive {
            state.orphans.extend_from_slice(keys);
            return;
        }
        for info in &self.welcome.children {
            if keys.contains(&info.key) && state.unattached.remove(&info.key).is_some() {
                self.shared
                    .outbox
                    .send(ToHelper::Kill { child: info.child });
                if info.alive {
                    let ending = Ending {
                        key: info.key.clone(),
                        last_seq: info.last_seq,
                        asked: false,
                    };
                    state.ending.insert(info.child, ending);
                }
            }
        }
    }

    /// Returns once the children `end` killed have exited; false when the pipe was lost first.
    async fn orphans_ended(&self) -> bool {
        let mut changed = self.shared.ending_changed.subscribe();
        loop {
            {
                let mut state = self.shared.state();
                if !state.alive {
                    return false;
                }
                if state.ending.is_empty() {
                    return true;
                }
                for (&child, ending) in &mut state.ending {
                    if !std::mem::replace(&mut ending.asked, true) {
                        self.shared.outbox.send(ToHelper::Replay {
                            child,
                            from_seq: ending.last_seq + 1,
                        });
                    }
                }
            }
            // Fails only when the sender is gone, and `self` holds it.
            let _ = changed.changed().await;
        }
    }

    /// Sends `farewell` after everything already queued, waits until the writer has put it
    /// all on the pipe, then closes it.
    async fn leave(&self, farewell: Option<ToHelper>) {
        self.shared.state().leaving = true;
        if let Some(frames) = self.shared.outbox.close()
            && let Some(farewell) = farewell
        {
            let _ = frames.send(farewell.to_frame());
        }
        self.finish_writer().await;
        let reader = lock(&self.reader).take();
        if let Some(reader) = reader {
            reader.abort();
            let _ = reader.await;
        }
        self.shared.lost();
    }

    async fn shutdown(&self) {
        let trees = {
            let mut state = self.shared.state();
            state.leaving = true;
            state.routes.len() + state.unattached.len()
        };
        if let Some(frames) = self.shared.outbox.close() {
            let _ = frames.send(ToHelper::Shutdown.to_frame());
        }
        self.finish_writer().await;
        let wait = SHUTDOWN_PER_TREE * trees as u32 + SHUTDOWN_SLACK;
        let reader = lock(&self.reader).take();
        if let Some(process) = &self.process {
            if !exited_within(process, wait).await {
                tracing::warn!(
                    pid = self.welcome.pid,
                    "the helper did not stop in time; ending it"
                );
                // SAFETY: the handle is open and carries PROCESS_TERMINATE.
                unsafe { TerminateProcess(process.as_raw_handle(), 1) };
                exited_within(process, SHUTDOWN_SLACK).await;
            }
            if let Some(reader) = reader {
                reader.abort();
                let _ = reader.await;
            }
        } else if let Some(mut reader) = reader
            // A helper in this process is gone once it closes the pipe.
            && tokio::time::timeout(wait, &mut reader).await.is_err()
        {
            reader.abort();
            let _ = reader.await;
        }
        self.shared.lost();
    }

    async fn finish_writer(&self) {
        let writer = lock(&self.writer).take();
        if let Some(mut writer) = writer
            && tokio::time::timeout(LEAVE_WAIT, &mut writer).await.is_err()
        {
            tracing::warn!("Feresa's helper stopped reading what the core sends");
            writer.abort();
            let _ = writer.await;
        }
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.shared.outbox.close();
        if let Some(reader) = lock(&self.reader).take() {
            reader.abort();
        }
    }
}

/// A connected pipe whose server is the pid `helper.json` names.
struct Link {
    pipe: NamedPipeClient,
    file: HelperFile,
    process: Option<OwnedHandle>,
}

async fn establish(opts: &HelperOptions, build: Option<&str>) -> io::Result<Arc<Conn>> {
    let mut replaced = false;
    loop {
        let link = match find(opts).await? {
            Some(link) => link,
            None => start_and_find(opts).await?,
        };
        let conn = greet(opts, link).await?;
        let outdated = conn.process.is_some()
            && conn.welcome.children.is_empty()
            && build.is_some_and(|build| build != conn.welcome.helper_build);
        if outdated && !replaced {
            tracing::info!(
                pid = conn.welcome.pid,
                "replacing an idle helper of another build"
            );
            conn.shutdown().await;
            replaced = true;
            continue;
        }
        return Ok(conn);
    }
}

/// The helper `helper.json` names, connected; `None` when none answers on the pipe.
async fn find(opts: &HelperOptions) -> io::Result<Option<Link>> {
    let name = pipe_name(&opts.data_dir);
    let deadline = Instant::now() + CONNECT_WAIT;
    loop {
        // Read again each time: a helper that is starting has its pipe before its file.
        let file = match HelperFile::read(&opts.data_dir) {
            Ok(file) => file,
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                ) =>
            {
                return Ok(None);
            }
            Err(err) => return Err(err),
        };
        match ClientOptions::new().open(&name) {
            // The server pid Windows reports is whoever made the pipe's first instance, on every
            // instance. A connection whose pipe some other program holds is left before a word
            // (or the token) goes over it.
            Ok(pipe) => match server_pid(&pipe)? {
                pid if pid == file.pid => return checked(opts, pipe, file).map(Some),
                pid => tracing::warn!(
                    pid,
                    helper = file.pid,
                    "another program serves the helper's pipe; trying again"
                ),
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {}
            Err(err) => return Err(err),
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        tokio::time::sleep(POLL).await;
    }
}

/// The server runs the helper's program (or a copy an update set aside), so a pid reused since
/// `helper.json` was written does not pass.
fn checked(opts: &HelperOptions, pipe: NamedPipeClient, file: HelperFile) -> io::Result<Link> {
    let process = if opts.trust_this_process && file.pid == std::process::id() {
        None
    } else {
        let process = open_process(file.pid)?;
        let image = image_path(&process)?;
        if !runs_the_helper(&image, &opts.helper_exe) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "{} serves the pipe of Feresa's helper, which is {}",
                    image.display(),
                    opts.helper_exe.display()
                ),
            ));
        }
        Some(process)
    };
    Ok(Link {
        pipe,
        file,
        process,
    })
}

fn runs_the_helper(image: &Path, helper_exe: &Path) -> bool {
    let name = |path: &Path| Some(path.file_name()?.to_str()?.to_owned());
    name(image)
        .zip(name(helper_exe))
        .is_some_and(|(running, exe)| is_program(&running, &exe))
}

/// Starts the helper and waits for it to answer on its pipe. Another helper that comes up
/// meanwhile, say because another start won the data folder, does as well.
async fn start_and_find(opts: &HelperOptions) -> io::Result<Link> {
    let mut started = start(opts)?;
    let deadline = Instant::now() + START_WAIT;
    let mut exited = None;
    loop {
        if let Some(link) = find(opts).await? {
            return Ok(link);
        }
        if exited.is_none() {
            exited = started.try_wait()?;
        }
        if Instant::now() >= deadline {
            let exe = opts.helper_exe.display();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                match exited {
                    Some(status) => format!("Feresa's helper ({exe}) stopped with {status}"),
                    None => format!(
                        "Feresa's helper ({exe}) did not answer within {} s",
                        START_WAIT.as_secs()
                    ),
                },
            ));
        }
        tokio::time::sleep(POLL).await;
    }
}

/// Outside the core's job, so the helper outlives the core; no console, no inherited stdio.
fn start(opts: &HelperOptions) -> io::Result<std::process::Child> {
    let mut command = Command::new(&opts.helper_exe);
    command
        .arg("--data-dir")
        .arg(&opts.data_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if opts.dev {
        command.arg("--dev");
    }
    let flags = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP;
    match spawn_alone_std(command.creation_flags(flags | CREATE_BREAKAWAY_FROM_JOB)) {
        // A job that forbids breaking away refuses the whole start; the helper then shares
        // the core's job.
        Err(err) if err.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => {
            spawn_alone_std(command.creation_flags(flags))
        }
        other => other,
    }
}

/// Hello, then Welcome; the reader and writer tasks start after it.
async fn greet(opts: &HelperOptions, link: Link) -> io::Result<Arc<Conn>> {
    let Link {
        pipe,
        file,
        process,
    } = link;
    let (read, mut write) = tokio::io::split(pipe);
    let mut read = BufReader::with_capacity(READ_BUFFER, read);
    let hello = ToHelper::Hello(Hello {
        magic: MAGIC.into(),
        versions: PROTOCOL,
        token: file.token,
        data_dir: opts.data_dir.to_string_lossy().into_owned(),
    });
    write_frame_async(&mut write, &hello.to_frame()).await?;
    write.flush().await?;
    let answer = tokio::time::timeout(WELCOME_WAIT, read_frame_async(&mut read))
        .await
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "Feresa's helper did not answer its Hello",
            )
        })?
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    let welcome = match FromHelper::from_frame(answer) {
        Ok(FromHelper::Welcome(welcome)) => welcome,
        Ok(FromHelper::Error { code, message, .. }) => {
            let kind = if code == codes::VERSION {
                io::ErrorKind::Unsupported
            } else {
                io::ErrorKind::PermissionDenied
            };
            return Err(io::Error::new(
                kind,
                format!("Feresa's helper refused the core ({code}): {message}"),
            ));
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Feresa's helper did not answer with Welcome",
            ));
        }
    };
    if welcome.pid != file.pid || !(PROTOCOL[0]..=PROTOCOL[1]).contains(&welcome.version) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Feresa's helper answered as process {} speaking version {}",
                welcome.pid, welcome.version
            ),
        ));
    }
    let (frames, queued) = mpsc::unbounded_channel();
    let shared = Arc::new(ConnShared {
        ending_changed: watch::Sender::new(()),
        outbox: Arc::new(PipeOutbox {
            frames: Mutex::new(Some(frames)),
        }),
        state: Mutex::new(ConnState {
            alive: true,
            leaving: false,
            replaced: false,
            unattached: welcome
                .children
                .iter()
                .map(|child| (child.key.clone(), child.clone()))
                .collect(),
            pending: HashMap::new(),
            routes: HashMap::new(),
            orphans: Vec::new(),
            ending: HashMap::new(),
        }),
    });
    let writer = tokio::spawn(send_all(shared.clone(), queued, write));
    let reader = tokio::spawn(receive_all(shared.clone(), read));
    Ok(Arc::new(Conn {
        welcome,
        process,
        shared,
        writer: Mutex::new(Some(writer)),
        reader: Mutex::new(Some(reader)),
    }))
}

/// Writes every queued frame in order, flushing whenever the queue runs dry, until the queue is
/// closed and empty.
async fn send_all(
    shared: Arc<ConnShared>,
    mut queued: mpsc::UnboundedReceiver<Frame>,
    pipe: WriteHalf<NamedPipeClient>,
) {
    let mut pipe = BufWriter::new(pipe);
    while let Some(frame) = queued.recv().await {
        let mut written = write_frame_async(&mut pipe, &frame).await;
        while written.is_ok()
            && let Ok(frame) = queued.try_recv()
        {
            written = write_frame_async(&mut pipe, &frame).await;
        }
        if let Err(err) = written.and(pipe.flush().await) {
            tracing::warn!(%err, "could not write to Feresa's helper");
            shared.lost();
            return;
        }
    }
}

async fn receive_all(shared: Arc<ConnShared>, mut pipe: BufReader<ReadHalf<NamedPipeClient>>) {
    loop {
        let frame = match read_frame_async(&mut pipe).await {
            Ok(frame) => frame,
            Err(err) => {
                tracing::debug!(%err, "the pipe to Feresa's helper ended");
                break;
            }
        };
        match FromHelper::from_frame(frame) {
            Ok(message) => shared.dispatch(message),
            Err(err) => tracing::warn!(%err, "a message from Feresa's helper was not understood"),
        }
    }
    shared.lost();
}

fn stopped() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, HELPER_STOPPED)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn server_pid(pipe: &NamedPipeClient) -> io::Result<u32> {
    let mut pid = 0;
    // SAFETY: the pipe handle is open for as long as `pipe` lives.
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(pid)
}

fn open_process(pid: u32) -> io::Result<OwnedHandle> {
    let rights = PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE;
    // SAFETY: plain call; the result is checked for null before it is owned.
    let raw = unsafe { OpenProcess(rights, 0, pid) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a fresh handle that nothing else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

fn image_path(process: &OwnedHandle) -> io::Result<PathBuf> {
    let mut name = vec![0u16; 32 * 1024];
    let mut len = name.len() as u32;
    // SAFETY: the handle is open with PROCESS_QUERY_LIMITED_INFORMATION, and `len` is the
    // buffer's length in characters.
    let named = unsafe {
        QueryFullProcessImageNameW(
            process.as_raw_handle(),
            PROCESS_NAME_WIN32,
            name.as_mut_ptr(),
            &mut len,
        )
    };
    if named == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(PathBuf::from(OsString::from_wide(&name[..len as usize])))
}

async fn exited_within(process: &OwnedHandle, wait: Duration) -> bool {
    let deadline = Instant::now() + wait;
    loop {
        // SAFETY: the handle is open and carries SYNCHRONIZE.
        if unsafe { WaitForSingleObject(process.as_raw_handle(), 0) } == WAIT_OBJECT_0 {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(POLL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connection_lost_before_it_ends_the_orphans_leaves_them_to_the_next() {
        let (frames, _written) = mpsc::unbounded_channel();
        let conn = Conn {
            welcome: Welcome {
                version: PROTOCOL[1],
                helper_build: "test".into(),
                pid: std::process::id(),
                children: Vec::new(),
            },
            process: None,
            shared: Arc::new(ConnShared {
                ending_changed: watch::Sender::new(()),
                outbox: Arc::new(PipeOutbox {
                    frames: Mutex::new(Some(frames)),
                }),
                state: Mutex::new(ConnState {
                    alive: true,
                    leaving: false,
                    replaced: false,
                    unattached: HashMap::new(),
                    pending: HashMap::new(),
                    routes: HashMap::new(),
                    orphans: Vec::new(),
                    ending: HashMap::new(),
                }),
            }),
            writer: Mutex::new(None),
            reader: Mutex::new(None),
        };
        conn.shared.lost();
        conn.end(&["a".into(), "b".into()]);
        assert_eq!(conn.shared.state().orphans, ["a", "b"]);
    }
}
