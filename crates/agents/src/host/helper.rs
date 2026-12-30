//! `HelperHost`: the core's end of `feresa-helper`'s pipe. It finds the helper through
//! `helper.json` or starts one, greets it, and then runs one writer task that sends everything
//! in order and one reader task that hands each record to its child.
//!
//! A running helper of another build is asked to hand its children to the installed one. One that
//! cannot keeps them until they end, beside a second helper that gets every new child.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{self, OpenOptions, TryLockError};
use std::io;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use feresa_helper::engine::{SpawnError, check, owned};
use feresa_helper::server::image_path;
use feresa_helper_protocol::{
    ChildInfo, FromHelper, Hello, HelperFile, MAGIC, MAX_SPAWN, MAX_SPAWN_TAG, PROTOCOL,
    SPARE_SECS, Slot, TapeWriter, ToHelper, Welcome, codes, is_program, read_frame_async,
    short_hash, write_frame_async,
};
use tokio::io::{AsyncWriteExt, BufReader, BufWriter, ReadHalf, WriteHalf};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY, WAIT_OBJECT_0};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess,
    WaitForSingleObject,
};

use super::delivery::{Delivery, Event, HELPER_STOPPED};
use super::{
    BoxFuture, Child, ChildKey, HostKind, ProcessHost, RecordBody, SpawnSpec, adopt, new_tape,
    remove_tape, spawn_message, started,
};
use crate::alone::spawn_alone_std;

/// How often a helper that is about to have its name is looked for: chats stand still meanwhile.
const NAMED_LOOK: Duration = Duration::from_millis(5);
/// Longer than a helper that hands over leaves its name and lock to nobody.
const BETWEEN_HELPERS: Duration = Duration::from_millis(500);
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
/// How long a hand-over may take: the helper gives up on the new one well before.
const HAND_OVER_WAIT: Duration = Duration::from_secs(40);
/// How long a helper that let go of its pipe's name, or went back to it, has to be there again.
const NAMED_AGAIN: Duration = Duration::from_secs(15);
/// The first version in which a helper can hand its children over.
const HANDS_OVER: u32 = 2;
/// The first in which it can start the next helper ahead of that.
const PREPARES: u32 = 3;
/// How long the next helper may take to start: past it the hand-over starts one itself.
const PREPARE_WAIT: Duration = Duration::from_secs(12);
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
    /// An older helper that keeps the children it could not hand over until they end.
    retiring: Mutex<Option<Arc<Conn>>>,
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

/// Finds the data folder's helper, or starts `helper_exe`, and greets it. A helper of another
/// build than `helper_exe` hands its children to the new file, or, when it cannot, keeps them
/// beside it; an idle one is shut down for it.
pub async fn connect_or_start(opts: HelperOptions) -> io::Result<Arc<HelperHost>> {
    connect(opts).await.map_err(|(_, err)| err)
}

async fn connect(opts: HelperOptions) -> Result<Arc<HelperHost>, (Slot, io::Error)> {
    let build = helper_build(&opts.helper_exe).ok();
    let (conn, retiring) = newest(&opts, build.as_deref()).await?;
    let conns = retiring.iter().chain([&conn]);
    let host = Arc::new(HelperHost {
        first_children: conns.flat_map(|conn| conn.children.clone()).collect(),
        opts,
        build,
        conn: Mutex::new(conn),
        retiring: Mutex::new(retiring.clone()),
        reconnecting: tokio::sync::Mutex::new(()),
        left: AtomicBool::new(false),
    });
    if let Some(retiring) = retiring {
        tokio::spawn(retire(Arc::downgrade(&host), retiring));
    }
    Ok(host)
}

/// The helper new children go to, and an older one that still has some of its own.
async fn newest(
    opts: &HelperOptions,
    build: Option<&str>,
) -> Result<(Arc<Conn>, Option<Arc<Conn>>), (Slot, io::Error)> {
    let main = reach(opts, Slot::Main).await?;
    let second = reach(opts, Slot::Second).await?;
    let (conn, older) = match (main, second) {
        (None, None) => {
            let started = establish(opts, build, Slot::Main).await;
            return started
                .map(|it| (it, None))
                .map_err(|err| (Slot::Main, err));
        }
        (Some(main), None) => (main, None),
        // The second is always the later one.
        (Some(main), Some(second)) if !main.children.is_empty() => (second, Some(main)),
        (main, Some(second)) => {
            if let Some(main) = main {
                main.shutdown().await;
            }
            second.take_main_name();
            second.leave(Some(ToHelper::Detach)).await;
            (reach_again(opts, Slot::Main).await?, None)
        }
    };
    let slot = conn.slot();
    if !conn.outdated(build) {
        return Ok((conn, older));
    }
    if conn.children.is_empty() {
        tracing::info!(
            pid = conn.pid(),
            "replacing an idle helper of another build"
        );
        conn.shutdown().await;
        return match (establish(opts, None, slot).await, older) {
            (Ok(new), older) => Ok((new, older)),
            (Err(err), Some(older)) => {
                tracing::error!("the new helper cannot be started, so the old one goes on: {err}");
                Ok((older, None))
            }
            (Err(err), None) => Err((slot, err)),
        };
    }
    let conn = if conn.version >= HANDS_OVER {
        let old = conn.pid();
        let why = conn.hand_over().await;
        let conn = reach_again(opts, slot).await?;
        if conn.pid() != old {
            tracing::info!(old, new = conn.pid(), "the helper handed its children over");
            conn.shelter();
            return Ok((conn, older));
        }
        tracing::warn!(
            why = why.as_deref(),
            "the helper could not hand its children over"
        );
        conn
    } else {
        conn
    };
    if older.is_some() {
        return Ok((conn, older));
    }
    match establish(opts, None, slot.other()).await {
        Ok(new) => {
            tracing::info!(
                old = conn.pid(),
                new = new.pid(),
                "an older helper keeps its children until they end"
            );
            Ok((new, Some(conn)))
        }
        Err(err) => {
            tracing::error!("the new helper cannot be started, so the old one goes on: {err}");
            Ok((conn, None))
        }
    }
}

/// The slot's helper greeted, or None when none runs there.
async fn reach(opts: &HelperOptions, slot: Slot) -> Result<Option<Arc<Conn>>, (Slot, io::Error)> {
    let found = async {
        match find(opts, slot).await? {
            Some(link) => greet(opts, link, slot).await.map(Some),
            None => Ok(None),
        }
    };
    found.await.map_err(|err| (slot, err))
}

/// `reach` for a helper that has just taken the slot's name, or is about to.
async fn reach_again(opts: &HelperOptions, slot: Slot) -> Result<Arc<Conn>, (Slot, io::Error)> {
    let deadline = Instant::now() + NAMED_AGAIN;
    loop {
        match reach(opts, slot).await {
            Ok(Some(conn)) => return Ok(conn),
            Err(err) if Instant::now() >= deadline => return Err(err),
            Ok(None) if Instant::now() >= deadline => {
                let gone = io::Error::new(io::ErrorKind::TimedOut, "Feresa's helper is gone");
                return Err((slot, gone));
            }
            _ => tokio::time::sleep(NAMED_LOOK).await,
        }
    }
}

/// The installed helper, started beside a running one of another build, so that chats stand still
/// only while it is given the children. Kept until `take_over` is done: it ends with this unless
/// it has them by then.
pub struct NextHelper(#[allow(dead_code)] NamedPipeClient);

impl NextHelper {
    /// `None` when the running helper stays or cannot start another ahead of time. The core that
    /// is connected to it notices nothing.
    pub async fn start(opts: &HelperOptions) -> io::Result<Option<NextHelper>> {
        let build = helper_build(&opts.helper_exe)?;
        // The second is always the later one, whose children are handed over.
        let mut link = find(opts, Slot::Second).await?;
        if link.is_none() {
            link = find(opts, Slot::Main).await?;
        }
        let Some(Link { mut pipe, file, .. }) = link else {
            return Ok(None);
        };
        if file.build == build || file.protocol[1] < PREPARES {
            return Ok(None);
        }
        let prepare = ToHelper::Prepare(hello(opts, file.token));
        write_frame_async(&mut pipe, &prepare.to_frame()).await?;
        pipe.flush().await?;
        let answer = tokio::time::timeout(PREPARE_WAIT, read_frame_async(&mut pipe))
            .await?
            .map_err(io::Error::other)?;
        match FromHelper::from_frame(answer) {
            Ok(FromHelper::Prepared) => Ok(Some(NextHelper(pipe))),
            Ok(FromHelper::Error { message, .. }) => Err(io::Error::other(message)),
            _ => Err(io::Error::other("it did not answer with Prepared")),
        }
    }
}

/// Ends an older helper once its last child is gone, and gives the one beside it the main name.
async fn retire(host: Weak<HelperHost>, old: Arc<Conn>) {
    old.emptied().await;
    let alive = old.shared.state().alive;
    let Some(host) = host.upgrade() else {
        return;
    };
    if host.left.load(Ordering::SeqCst) {
        return;
    }
    if alive {
        tracing::info!(pid = old.pid(), "an older helper has no child left");
        old.shutdown().await;
    } else if helper_runs(&host.opts.data_dir, old.slot()).unwrap_or(true) {
        return;
    }
    *lock(&host.retiring) = None;
    if old.slot() == Slot::Main {
        host.current().take_main_name();
    }
}

/// `connect_or_start`, but a helper that runs and cannot be reached is ended, its children with
/// it, and a new one started: its chats are about to be resumed, and one left running there would
/// have two agents. An error when one still runs, so nothing may be resumed.
pub async fn take_over(opts: HelperOptions) -> io::Result<TakenOver> {
    let mut tried_again = false;
    let mut looked_again = false;
    let mut ended_one = false;
    let mut gave_up = false;
    loop {
        let (slot, err) = match connect(opts.clone()).await {
            Ok(host) => {
                return Ok(TakenOver {
                    host: Some(host),
                    ended_one,
                });
            }
            Err(failed) => failed,
        };
        tracing::error!(?slot, "cannot reach the helper: {err}");
        let refused = matches!(
            err.kind(),
            io::ErrorKind::PermissionDenied | io::ErrorKind::Unsupported
        );
        // On an overloaded PC a healthy helper can answer late, or still be about to write its
        // file. One whose file is damaged never can: the file holds the token.
        let damaged = HelperFile::read_in(&opts.data_dir, slot)
            .is_err_and(|err| err.kind() == io::ErrorKind::InvalidData);
        if !refused && !damaged && !tried_again && helper_runs(&opts.data_dir, slot)? {
            tried_again = true;
            continue;
        }
        // While one helper hands over to the next, neither can be found for a moment.
        if !looked_again && !helper_runs(&opts.data_dir, slot)? {
            looked_again = true;
            tokio::time::sleep(BETWEEN_HELPERS).await;
            continue;
        }
        let ended = end_unreachable(&opts, slot).await?;
        ended_one |= ended;
        if gave_up || !ended {
            // Nothing may be resumed beside a helper that still runs, whichever failed.
            for slot in [Slot::Main, Slot::Second] {
                ended_one |= end_unreachable(&opts, slot).await?;
            }
            return Ok(TakenOver {
                host: None,
                ended_one,
            });
        }
        gave_up = slot == Slot::Main;
    }
}

/// Ends the slot's helper without its pipe. False when none runs.
async fn end_unreachable(opts: &HelperOptions, slot: Slot) -> io::Result<bool> {
    if !helper_runs(&opts.data_dir, slot)? {
        return Ok(false);
    }
    let failed = match end_process(opts, slot) {
        Ok(pid) => {
            tracing::warn!(pid, "ended a helper that could not be reached");
            None
        }
        Err(err) => Some(err),
    };
    // Also when it could not be ended: it may have been on its way out.
    let deadline = Instant::now() + END_WAIT;
    while helper_runs(&opts.data_dir, slot)? {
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

/// A helper holds its slot's lock while it serves, and Windows lets go of it when it dies.
fn helper_runs(data_dir: &Path, slot: Slot) -> io::Result<bool> {
    let lock = match OpenOptions::new()
        .write(true)
        .open(data_dir.join(slot.lock()))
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
fn end_process(opts: &HelperOptions, slot: Slot) -> io::Result<u32> {
    let pid = match HelperFile::read_in(&opts.data_dir, slot) {
        Ok(file) => file.pid,
        // Whoever serves the pipe is asked nothing, and is checked below.
        Err(err) if says_nothing(&err) => {
            server_pid(&ClientOptions::new().open(slot.pipe(&opts.data_dir))?)?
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
    check(unsafe { TerminateProcess(process.as_raw_handle(), 1) })?;
    Ok(pid)
}

/// Whether a slot's file could not be read because it is missing, damaged or not all written.
fn says_nothing(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::InvalidData
    )
}

/// The build a helper file reports as its own.
pub fn helper_build(exe: &Path) -> io::Result<String> {
    Ok(short_hash(&fs::read(exe)?))
}

impl HelperHost {
    /// The process id of the helper the core is talking to.
    pub fn helper_pid(&self) -> u32 {
        self.current().pid()
    }

    fn current(&self) -> Arc<Conn> {
        lock(&self.conn).clone()
    }

    /// An older helper that still has children of its own.
    fn older(&self) -> Option<Arc<Conn>> {
        lock(&self.retiring).clone()
    }

    /// Every connection there is, for a core that makes no other from here on.
    fn leaving(&self) -> impl Iterator<Item = Arc<Conn>> {
        self.left.store(true, Ordering::SeqCst);
        self.older().into_iter().chain([self.current()])
    }

    /// Whether every child `older` was said to have ended has.
    async fn older_ended(&self) -> io::Result<()> {
        loop {
            let Some(mut conn) = self.older() else {
                return Ok(());
            };
            let orphans = {
                let state = conn.shared.state();
                (!state.alive).then(|| state.orphans.clone())
            };
            if let Some(orphans) = orphans {
                if orphans.is_empty() {
                    return Ok(());
                }
                let Some(fresh) = reach(&self.opts, conn.slot())
                    .await
                    .map_err(|(_, err)| err)?
                else {
                    return Ok(());
                };
                fresh.end(&orphans);
                *lock(&self.retiring) = Some(fresh.clone());
                conn = fresh;
            }
            if conn.orphans_ended().await {
                return Ok(());
            }
        }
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
        let fresh = establish(&self.opts, self.build.as_deref(), current.slot()).await?;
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
            conn.spawn(spec, Some(&self.opts.tapes)).await
        })
    }

    fn attach(&self, key: &ChildKey, from_seq: u64) -> BoxFuture<'_, io::Result<Child>> {
        let key = key.clone();
        Box::pin(async move {
            if let Some(older) = self.older()
                && older.children.iter().any(|info| info.key == key.0)
            {
                return older.attach(key, from_seq, Some(&self.opts.tapes));
            }
            // Without its kind: `NotFound`, for a missing helper file, would say that the child is
            // gone.
            let conn = self.connection().await.map_err(|err| {
                io::Error::other(format!("Feresa's helper cannot be reached: {err}"))
            })?;
            conn.attach(key, from_seq, Some(&self.opts.tapes))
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
                    return self.older_ended().await;
                }
            }
        })
    }

    fn detach(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            for conn in self.leaving() {
                conn.leave(Some(ToHelper::Detach)).await;
            }
        })
    }

    fn leave(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            for conn in self.leaving() {
                conn.leave(None).await;
            }
        })
    }

    fn shutdown(&self) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            for conn in self.leaving() {
                conn.shutdown().await;
            }
        })
    }
}

/// One connection to one helper, or to an engine in this process.
pub(super) struct Conn {
    version: u32,
    build: String,
    /// As they were when it was greeted.
    children: Vec<ChildInfo>,
    pub(super) shared: Arc<ConnShared>,
    reader: Mutex<Option<JoinHandle<()>>>,
}

pub(super) struct ConnShared {
    /// `None` when an engine in this process is at the other end, which is only ever left.
    opts: Option<HelperOptions>,
    slot: Mutex<Slot>,
    server: Mutex<Server>,
    outbox: Arc<Outbox>,
    writer: Mutex<Option<JoinHandle<()>>>,
    /// What the helper said against a hand-over.
    not_handed_over: Mutex<Option<String>>,
    state: Mutex<ConnState>,
    /// Told when a child leaves `ending` and when the pipe is lost.
    ending_changed: watch::Sender<()>,
}

struct Server {
    pid: u32,
    /// `None` when the helper is this process.
    process: Option<OwnedHandle>,
}

#[derive(Default)]
pub(super) struct ConnState {
    pub(super) alive: bool,
    /// The core is leaving on purpose, so the pipe closing is no loss.
    leaving: bool,
    /// Another core took the helper over; this one must not take it back.
    replaced: bool,
    /// Children the helper reported that nobody has attached yet, by key.
    pub(super) unattached: HashMap<String, ChildInfo>,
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
    last_seq: u64,
}

/// The writer task's queue. Taking the sender out closes it, so nothing slips in after a
/// farewell.
pub(crate) struct Outbox {
    queue: Mutex<Queue>,
    /// Told when the last child this helper holds is forgotten.
    emptied: watch::Sender<bool>,
}

struct Queue {
    messages: Option<mpsc::UnboundedSender<ToHelper>>,
    /// Every child the helper holds, with the seq of its Exit once that has come.
    held: HashMap<u64, Option<u64>>,
    shelter: Option<Shelter>,
    /// The seq each child's records were up to when the helper was reached.
    reached_at: HashMap<u64, u64>,
}

/// While the helper before this one stands by, a helper that dies takes with it only what it had
/// been sent and not yet recorded. That is kept here, to be sent again.
struct Shelter {
    until: Instant,
    /// Each with the seq from which a record can be of it: one from before says nothing about it.
    sent: Vec<(u64, ToHelper)>,
    /// Children whose records are not through yet, up to the seq at which they are; what is sent to
    /// them waits, since a record may still say it had arrived. 0 stands for new children.
    waiting: HashMap<u64, u64>,
}

fn reached_at(children: &[ChildInfo]) -> HashMap<u64, u64> {
    children
        .iter()
        .map(|info| (info.child, info.last_seq))
        .collect()
}

impl Outbox {
    fn new(messages: mpsc::UnboundedSender<ToHelper>, children: &[ChildInfo]) -> Outbox {
        let held = children
            .iter()
            .map(|info| (info.child, (!info.alive).then_some(info.last_seq)))
            .collect();
        Outbox {
            queue: Mutex::new(Queue {
                messages: Some(messages),
                held,
                shelter: None,
                reached_at: reached_at(children),
            }),
            emptied: watch::Sender::new(children.is_empty()),
        }
    }

    /// False once nothing more can be sent.
    pub(super) fn send(&self, message: ToHelper) -> bool {
        let mut queue = lock(&self.queue);
        let child = message.child();
        let after = queue.reached_at.get(&child).copied().unwrap_or(0);
        if let Some(shelter) = &mut queue.shelter {
            if shelter.waiting.is_empty() && Instant::now() >= shelter.until {
                queue.shelter = None;
            } else if matches!(
                message,
                ToHelper::Spawn(_)
                    | ToHelper::Write { .. }
                    | ToHelper::CloseStdin { .. }
                    | ToHelper::Resize { .. }
                    | ToHelper::Kill { .. }
            ) {
                shelter.sent.push((after, message.clone()));
                if shelter.waiting.contains_key(&child) {
                    return queue.messages.is_some();
                }
            }
        }
        let exit = queue.held.get(&child).copied().flatten();
        let forgets =
            matches!(message, ToHelper::Saved { seq, .. } if exit.is_some_and(|exit| seq >= exit));
        let messages = queue.messages.as_ref();
        let sent = messages.is_some_and(|messages| messages.send(message).is_ok());
        drop(queue);
        if forgets {
            self.forgotten(child);
        }
        sent
    }

    fn close(&self) -> Option<mpsc::UnboundedSender<ToHelper>> {
        lock(&self.queue).messages.take()
    }

    fn sheltered(&self) -> bool {
        let queue = lock(&self.queue);
        let sheltered = |it: &Shelter| Instant::now() < it.until || !it.waiting.is_empty();
        queue.messages.is_some() && queue.shelter.as_ref().is_some_and(sheltered)
    }

    /// A record of the child has come: what it shows to have arrived is not sent again, and once
    /// its records are through, what is left is.
    fn recorded(&self, child: u64, seq: u64, body: &RecordBody) {
        let mut queue = lock(&self.queue);
        queue.arrived(|after, sent| {
            let shown = matches!(
                (body, sent),
                (RecordBody::In { .. }, ToHelper::Write { .. })
                    | (RecordBody::StdinClosed, ToHelper::CloseStdin { .. })
            );
            shown && seq > after && sent.child() == child
        });
        if matches!(body, RecordBody::Exit { .. }) {
            if let Some(exit) = queue.held.get_mut(&child) {
                *exit = Some(seq);
            }
            if let Some(shelter) = &mut queue.shelter {
                shelter.sent.retain(|(_, sent)| sent.child() != child);
            }
        }
        queue.through(child, seq);
    }

    fn forgotten(&self, child: u64) {
        let mut queue = lock(&self.queue);
        if queue.held.remove(&child).is_some() && queue.held.is_empty() {
            self.emptied.send_replace(true);
        }
    }
}

impl Queue {
    /// The first message like this that was sent has arrived.
    fn arrived(&mut self, like: impl Fn(u64, &ToHelper) -> bool) {
        if let Some(shelter) = &mut self.shelter
            && let Some(at) = shelter
                .sent
                .iter()
                .position(|(after, sent)| like(*after, sent))
        {
            shelter.sent.remove(at);
        }
    }

    fn started(&mut self, key: &str) {
        self.arrived(|_, sent| matches!(sent, ToHelper::Spawn(spawn) if spawn.key == key));
    }

    /// The child's records have come up to `seq`.
    fn through(&mut self, child: u64, seq: u64) {
        let Some(shelter) = &mut self.shelter else {
            return;
        };
        if shelter.waiting.get(&child).is_none_or(|&due| seq < due) {
            return;
        }
        shelter.waiting.remove(&child);
        if let Some(messages) = &self.messages {
            for (_, sent) in shelter.sent.iter().filter(|(_, it)| it.child() == child) {
                let _ = messages.send(sent.clone());
            }
        }
    }
}

impl ConnShared {
    fn new(
        opts: impl Into<Option<HelperOptions>>,
        slot: Slot,
        server: Server,
        messages: mpsc::UnboundedSender<ToHelper>,
        children: &[ChildInfo],
    ) -> Arc<ConnShared> {
        let opts = opts.into();
        Arc::new(ConnShared {
            slot: Mutex::new(slot),
            server: Mutex::new(server),
            outbox: Arc::new(Outbox::new(messages, children)),
            writer: Mutex::new(None),
            not_handed_over: Mutex::new(None),
            ending_changed: watch::Sender::new(()),
            state: Mutex::new(ConnState {
                alive: true,
                leaving: opts.is_none(),
                unattached: children
                    .iter()
                    .map(|child| (child.key.clone(), child.clone()))
                    .collect(),
                ..ConnState::default()
            }),
            opts,
        })
    }

    pub(super) fn state(&self) -> MutexGuard<'_, ConnState> {
        lock(&self.state)
    }

    /// Why nothing more can be started or attached here.
    fn gone(&self) -> io::Error {
        match self.opts {
            Some(_) => io::Error::new(io::ErrorKind::BrokenPipe, HELPER_STOPPED),
            None => io::Error::new(
                io::ErrorKind::NotConnected,
                "the core has left its in-process host",
            ),
        }
    }

    pub(super) fn refused(&self, child: u64, code: &str) {
        let held = self
            .state()
            .routes
            .get(&child)
            .map(|it| it.delivery.child());
        if let Some(held) = held {
            held.refused(code);
        }
    }

    pub(super) fn dispatch(&self, message: FromHelper) {
        match message {
            FromHelper::Record { child, record } => {
                let last = matches!(record.body, RecordBody::Exit { .. });
                self.outbox.recorded(child, record.seq, &record.body);
                let mut state = self.state();
                if state.ending.contains_key(&child) {
                    if last {
                        state.ending.remove(&child);
                        drop(state);
                        self.outbox.forgotten(child);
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
                match state.routes.get_mut(&child) {
                    Some(route) => {
                        route.last_seq = record.seq;
                        route.delivery.push(Event::Record(record));
                    }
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
                lock(&self.outbox.queue).started(&key);
                let Some(pending) = self.state().pending.remove(&key) else {
                    return;
                };
                if let Some((_, tape)) = &pending.tape {
                    remove_tape(tape);
                }
                let failed = SpawnError { message, not_found };
                let _ = pending.answer.send(Err(failed.into()));
            }
            FromHelper::Error {
                child,
                code,
                message,
            } => {
                tracing::warn!(?child, %code, %message, "the helper reported an error");
                if code == codes::NOT_HANDED_OVER {
                    *lock(&self.not_handed_over) = Some(message);
                    return;
                }
                let Some(child) = child else {
                    return;
                };
                if code == codes::NO_SUCH_CHILD && self.state().ending.remove(&child).is_some() {
                    self.ending_changed.send_replace(());
                    return;
                }
                self.refused(child, &code);
            }
            FromHelper::Replaced => {
                tracing::warn!("another core took over the helper");
                let mut state = self.state();
                state.leaving = true;
                state.replaced = true;
            }
            FromHelper::Welcome(_) | FromHelper::Prepared => {
                tracing::debug!("an answer from the helper to nothing asked");
            }
        }
    }

    fn spawned(&self, key: String, child: u64, pid: u32) {
        let mut queue = lock(&self.outbox.queue);
        queue.started(&key);
        queue.held.insert(child, None);
        drop(queue);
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
        let (delivery, made) = started(child, pid, pending.key, pending.tape, self.outbox.clone());
        let route = Route {
            key,
            delivery,
            last_seq: 0,
        };
        state.routes.insert(child, route);
        drop(state);
        if let Err(Ok(made)) = pending.answer.send(Ok(made)) {
            made.control.kill();
        }
    }

    /// The pipe is closed. Each open child ends with a made-up Exit, unless the core left on
    /// purpose.
    pub(super) fn lost(&self) {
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
        // So that whoever waits for its last child does not wait for good.
        self.outbox.emptied.send_replace(true);
        if !leaving {
            tracing::warn!("the pipe to Feresa's helper closed");
        }
        for pending in pending.into_values() {
            if let Some((_, tape)) = &pending.tape {
                remove_tape(tape);
            }
            let _ = pending.answer.send(Err(self.gone()));
        }
        for route in routes.into_values() {
            route
                .delivery
                .push(if leaving { Event::Left } else { Event::Lost });
        }
    }
}

impl ConnShared {
    /// Goes on with the helper that took its children back when the one it had handed them to
    /// died. Nobody who holds a child notices. None when there is no such helper.
    async fn revive(self: &Arc<ConnShared>) -> Option<PipeReader> {
        let opts = self.opts.as_ref()?;
        if self.state().leaving {
            return None;
        }
        tracing::warn!("the new helper is gone; going back to the one before it");
        let (messages, queued) = mpsc::unbounded_channel();
        let children: Vec<u64> = self.state().routes.keys().copied().collect();
        {
            let mut queue = lock(&self.outbox.queue);
            // Closed means the core is leaving.
            queue.messages.as_ref()?;
            queue.messages = Some(messages.clone());
            let shelter = queue.shelter.as_mut()?;
            shelter.waiting = children
                .into_iter()
                .chain([0])
                .map(|it| (it, u64::MAX))
                .collect();
        }
        let slot = *lock(&self.slot);
        let deadline = Instant::now() + NAMED_AGAIN;
        let greeted = loop {
            if let Ok(Some(link)) = find(opts, slot).await
                && let Ok(greeted) = say_hello(opts, link).await
            {
                break greeted;
            }
            if Instant::now() >= deadline || self.state().leaving {
                return None;
            }
            tokio::time::sleep(NAMED_LOOK).await;
        };
        let Greeted {
            read,
            write,
            welcome,
            server,
        } = greeted;
        *lock(&self.server) = server;
        *lock(&self.writer) = Some(tokio::spawn(send_all(self.clone(), queued, write)));

        let mut gone = Vec::new();
        lock(&self.outbox.queue).reached_at = reached_at(&welcome.children);
        let mut state = self.state();
        state.routes.retain(|&child, route| {
            let Some(info) = welcome.children.iter().find(|info| info.child == child) else {
                gone.push(child);
                route.delivery.push(Event::Lost);
                return false;
            };
            let from_seq = route.last_seq + 1;
            let _ = messages.send(ToHelper::Replay { child, from_seq });
            let mut queue = lock(&self.outbox.queue);
            if let Some(shelter) = &mut queue.shelter {
                shelter.waiting.insert(child, info.last_seq);
            }
            queue.through(child, route.last_seq);
            true
        });
        let started: Vec<ChildInfo> = welcome
            .children
            .into_iter()
            .filter(|info| state.pending.contains_key(&info.key))
            .collect();
        drop(state);
        for child in gone {
            if let Some(shelter) = &mut lock(&self.outbox.queue).shelter {
                shelter.waiting.remove(&child);
            }
            self.outbox.forgotten(child);
        }
        for info in started {
            self.spawned(info.key, info.child, info.pid);
            let from_seq = 1;
            let child = info.child;
            let _ = messages.send(ToHelper::Replay { child, from_seq });
        }
        lock(&self.outbox.queue).through(0, u64::MAX);
        Some(read)
    }
}

impl Conn {
    /// `serve` is the other end: it takes every message in order, until there are no more.
    pub(super) fn here<F: Future<Output = ()> + Send + 'static>(
        serve: impl FnOnce(Arc<ConnShared>, mpsc::UnboundedReceiver<ToHelper>) -> F,
    ) -> Arc<Conn> {
        let server = Server {
            pid: std::process::id(),
            process: None,
        };
        let (messages, queued) = mpsc::unbounded_channel();
        let shared = ConnShared::new(None::<HelperOptions>, Slot::Main, server, messages, &[]);
        *lock(&shared.writer) = Some(tokio::spawn(serve(shared.clone(), queued)));
        Arc::new(Conn {
            version: PROTOCOL[1],
            build: String::new(),
            children: Vec::new(),
            shared,
            reader: Mutex::new(None),
        })
    }

    fn pid(&self) -> u32 {
        lock(&self.shared.server).pid
    }

    fn slot(&self) -> Slot {
        *lock(&self.shared.slot)
    }

    /// Whether the installed helper is another build. One in this process never is.
    fn outdated(&self, build: Option<&str>) -> bool {
        lock(&self.shared.server).process.is_some()
            && build.is_some_and(|build| build != self.build)
    }

    /// Asks the helper to hand its children to the installed one, and returns once its pipe has
    /// closed, with what it said against it.
    async fn hand_over(&self) -> Option<String> {
        self.shared.state().leaving = true;
        self.shared.outbox.send(ToHelper::HandOver);
        let reader = lock(&self.reader).take();
        finish(reader, HAND_OVER_WAIT).await;
        self.shared.lost();
        lock(&self.shared.not_handed_over).take()
    }

    /// The helper before this one stands by from now on, for a while.
    fn shelter(&self) {
        lock(&self.shared.outbox.queue).shelter = Some(Shelter {
            until: Instant::now() + Duration::from_secs(SPARE_SECS),
            sent: Vec::new(),
            waiting: HashMap::new(),
        });
    }

    fn take_main_name(&self) {
        if self.slot() == Slot::Second {
            self.shared.outbox.send(ToHelper::TakeMainName);
            *lock(&self.shared.slot) = Slot::Main;
        }
    }

    /// Returns once the helper holds no child, or is lost.
    async fn emptied(&self) {
        // Fails only when the sender is gone, and `self` holds it.
        let mut emptied = self.shared.outbox.emptied.subscribe();
        let _ = emptied.wait_for(|emptied| *emptied).await;
    }

    pub(super) async fn spawn(&self, spec: SpawnSpec, tapes: Option<&Path>) -> io::Result<Child> {
        let spawn = ToHelper::Spawn(spawn_message(&spec)?);
        if self.shared.opts.is_some()
            && (spawn.to_frame().body.len() > MAX_SPAWN || spec.tag.len() > MAX_SPAWN_TAG)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the start of this child is too large for the helper",
            ));
        }
        let tape = match tapes {
            Some(tapes) if spec.tape => Some(new_tape(tapes, &spec)?),
            _ => None,
        };
        let tape_file = tape.as_ref().map(|(_, path)| path.clone());
        let (answer, answered) = oneshot::channel();
        let pending = Pending {
            key: spec.key,
            tape,
            answer,
        };
        if let Err(err) = self.ask_for(pending, spawn) {
            if let Some(path) = &tape_file {
                remove_tape(path);
            }
            return Err(err);
        }
        answered.await.unwrap_or_else(|_| Err(self.shared.gone()))
    }

    fn ask_for(&self, pending: Pending, spawn: ToHelper) -> io::Result<()> {
        let key = pending.key.0.clone();
        let mut state = self.shared.state();
        if !state.alive {
            return Err(self.shared.gone());
        }
        if state.pending.contains_key(&key) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("a child {key} is already starting"),
            ));
        }
        state.pending.insert(key.clone(), pending);
        drop(state);
        if !self.shared.outbox.send(spawn) {
            self.shared.state().pending.remove(&key);
            return Err(self.shared.gone());
        }
        Ok(())
    }

    pub(super) fn attach(
        &self,
        key: ChildKey,
        from_seq: u64,
        tapes: Option<&Path>,
    ) -> io::Result<Child> {
        let info = self.unattached(&self.shared.state(), &key)?;
        // Outside the lock, which every other child's records wait for: this reads the tape through.
        let (delivery, made) = adopt(&info, key, from_seq, tapes, self.shared.outbox.clone());
        // Checked again and put in at once: a child taken from a pipe lost since would never hear
        // of it, and the next connection would not end it.
        let mut state = self.shared.state();
        self.unattached(&state, &made.key)?;
        state.unattached.remove(&made.key.0);
        let route = Route {
            key: made.key.0.clone(),
            delivery,
            last_seq: from_seq.saturating_sub(1),
        };
        state.routes.insert(info.child, route);
        drop(state);
        made.control.replay(from_seq);
        Ok(made)
    }

    fn unattached(&self, state: &ConnState, key: &ChildKey) -> io::Result<ChildInfo> {
        if !state.alive {
            return Err(self.shared.gone());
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
        for info in &self.children {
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
    pub(super) async fn leave(&self, farewell: Option<ToHelper>) {
        self.shared.state().leaving = true;
        if let Some(messages) = self.shared.outbox.close()
            && let Some(farewell) = farewell
        {
            let _ = messages.send(farewell);
        }
        self.finish_writer().await;
        let reader = lock(&self.reader).take();
        finish(reader, Duration::ZERO).await;
        self.shared.lost();
    }

    async fn shutdown(&self) {
        let trees = {
            let mut state = self.shared.state();
            state.leaving = true;
            state.routes.len() + state.unattached.len()
        };
        if let Some(messages) = self.shared.outbox.close() {
            let _ = messages.send(ToHelper::Shutdown);
        }
        self.finish_writer().await;
        let mut wait = SHUTDOWN_PER_TREE * trees as u32 + SHUTDOWN_SLACK;
        // Taken before the wait for the process: whoever leaves meanwhile finds neither and goes on.
        let reader = lock(&self.reader).take();
        let process = lock(&self.shared.server).process.take();
        if let Some(process) = &process {
            if !exited_within(process, wait).await {
                tracing::warn!(
                    pid = self.pid(),
                    "the helper did not stop in time; ending it"
                );
                // SAFETY: the handle is open and carries PROCESS_TERMINATE.
                unsafe { TerminateProcess(process.as_raw_handle(), 1) };
                exited_within(process, SHUTDOWN_SLACK).await;
            }
            wait = Duration::ZERO;
        }
        // A helper in this process is gone once it closes the pipe.
        finish(reader, wait).await;
        self.shared.lost();
    }

    async fn finish_writer(&self) {
        let writer = lock(&self.shared.writer).take();
        if self.shared.opts.is_none() {
            // It starts the processes itself here, and what asked for a slow one still waits.
            if let Some(task) = writer {
                let _ = task.await;
            }
        } else if !finish(writer, LEAVE_WAIT).await {
            tracing::warn!("Feresa's helper stopped reading what the core sends");
        }
    }
}

/// Gives the task `wait` to end by itself, then stops it. False when it had to.
async fn finish(task: Option<JoinHandle<()>>, wait: Duration) -> bool {
    let Some(mut task) = task else {
        return true;
    };
    if !wait.is_zero() && tokio::time::timeout(wait, &mut task).await.is_ok() {
        return true;
    }
    task.abort();
    let _ = task.await;
    false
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

async fn establish(opts: &HelperOptions, build: Option<&str>, slot: Slot) -> io::Result<Arc<Conn>> {
    let mut replaced = false;
    loop {
        let link = match find(opts, slot).await? {
            Some(link) => link,
            None => start_and_find(opts, slot).await?,
        };
        let conn = greet(opts, link, slot).await?;
        if conn.children.is_empty() && conn.outdated(build) && !replaced {
            tracing::info!(
                pid = conn.pid(),
                "replacing an idle helper of another build"
            );
            conn.shutdown().await;
            replaced = true;
            continue;
        }
        return Ok(conn);
    }
}

/// The helper the slot's file names, connected; `None` when none answers on the pipe.
async fn find(opts: &HelperOptions, slot: Slot) -> io::Result<Option<Link>> {
    let name = slot.pipe(&opts.data_dir);
    let deadline = Instant::now() + CONNECT_WAIT;
    loop {
        // Read again each time: a helper that is starting has its pipe before its file.
        let file = match HelperFile::read_in(&opts.data_dir, slot) {
            Ok(file) => file,
            Err(err) if says_nothing(&err) => return Ok(None),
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
async fn start_and_find(opts: &HelperOptions, slot: Slot) -> io::Result<Link> {
    let mut started = start(opts, slot)?;
    let deadline = Instant::now() + START_WAIT;
    let mut exited = None;
    loop {
        if let Some(link) = find(opts, slot).await? {
            return Ok(link);
        }
        if exited.is_none() {
            exited = started.try_wait()?;
        }
        // No other core starts a second helper, so nothing else can come up there.
        if Instant::now() >= deadline || (slot == Slot::Second && exited.is_some()) {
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
fn start(opts: &HelperOptions, slot: Slot) -> io::Result<std::process::Child> {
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
    if slot == Slot::Second {
        command.arg("--second");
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

type PipeReader = BufReader<ReadHalf<NamedPipeClient>>;

struct Greeted {
    read: PipeReader,
    write: WriteHalf<NamedPipeClient>,
    welcome: Welcome,
    server: Server,
}

fn hello(opts: &HelperOptions, token: String) -> Hello {
    Hello {
        magic: MAGIC.into(),
        versions: PROTOCOL,
        token,
        data_dir: opts.data_dir.to_string_lossy().into_owned(),
    }
}

/// Hello, then Welcome.
async fn say_hello(opts: &HelperOptions, link: Link) -> io::Result<Greeted> {
    let Link {
        pipe,
        file,
        process,
    } = link;
    let (read, mut write) = tokio::io::split(pipe);
    let mut read = BufReader::with_capacity(READ_BUFFER, read);
    let hello = ToHelper::Hello(hello(opts, file.token));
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
    let pid = file.pid;
    Ok(Greeted {
        read,
        write,
        welcome,
        server: Server { pid, process },
    })
}

/// The reader and writer tasks start once the helper has answered.
async fn greet(opts: &HelperOptions, link: Link, slot: Slot) -> io::Result<Arc<Conn>> {
    let Greeted {
        read,
        write,
        welcome,
        server,
    } = say_hello(opts, link).await?;
    let (messages, queued) = mpsc::unbounded_channel();
    let shared = ConnShared::new(opts.clone(), slot, server, messages, &welcome.children);
    *lock(&shared.writer) = Some(tokio::spawn(send_all(shared.clone(), queued, write)));
    let reader = tokio::spawn(receive_all(shared.clone(), read));
    Ok(Arc::new(Conn {
        version: welcome.version,
        build: welcome.helper_build,
        children: welcome.children,
        shared,
        reader: Mutex::new(Some(reader)),
    }))
}

/// Writes every queued message in order, flushing whenever the queue runs dry, until the queue is
/// closed and empty.
async fn send_all(
    shared: Arc<ConnShared>,
    mut queued: mpsc::UnboundedReceiver<ToHelper>,
    pipe: WriteHalf<NamedPipeClient>,
) {
    let mut pipe = BufWriter::new(pipe);
    while let Some(message) = queued.recv().await {
        let mut written = write_frame_async(&mut pipe, &message.to_frame()).await;
        while written.is_ok()
            && let Ok(message) = queued.try_recv()
        {
            written = write_frame_async(&mut pipe, &message.to_frame()).await;
        }
        if let Err(err) = written.and(pipe.flush().await) {
            tracing::warn!(%err, "could not write to Feresa's helper");
            // The reader hears of it too, and goes back to the helper before this one.
            if !shared.outbox.sheltered() {
                shared.lost();
            }
            return;
        }
    }
}

async fn receive_all(shared: Arc<ConnShared>, mut pipe: PipeReader) {
    loop {
        let frame = match read_frame_async(&mut pipe).await {
            Ok(frame) => frame,
            Err(err) => {
                tracing::debug!(%err, "the pipe to Feresa's helper ended");
                if shared.outbox.sheltered()
                    && let Some(again) = shared.revive().await
                {
                    pipe = again;
                    continue;
                }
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

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn server_pid(pipe: &NamedPipeClient) -> io::Result<u32> {
    let mut pid = 0;
    // SAFETY: the pipe handle is open for as long as `pipe` lives.
    check(unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) })?;
    Ok(pid)
}

fn open_process(pid: u32) -> io::Result<OwnedHandle> {
    let rights = PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE;
    // SAFETY: plain call; the result is a fresh handle or null, which `owned` checks.
    unsafe { owned(OpenProcess(rights, 0, pid)) }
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
        let server = Server {
            pid: std::process::id(),
            process: None,
        };
        let opts = HelperOptions {
            data_dir: "data".into(),
            helper_exe: "helper".into(),
            dev: true,
            tapes: "tapes".into(),
            trust_this_process: true,
        };
        let conn = Conn {
            version: PROTOCOL[1],
            build: "test".into(),
            children: Vec::new(),
            shared: ConnShared::new(opts, Slot::Main, server, frames, &[]),
            reader: Mutex::new(None),
        };
        conn.shared.lost();
        conn.end(&["a".into(), "b".into()]);
        assert_eq!(conn.shared.state().orphans, ["a", "b"]);
    }
}
