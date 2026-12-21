//! Children, their jobs and their record streams: all of `feresa-helper` but the pipe. The
//! same engine runs in-process behind `LocalHost` when there is no helper.
//!
//! One lock guards every child's state. Each child has threads of its own: one turns stdout
//! into records, one keeps stderr's tail, one writes stdin in order, one waits for the exit.
//! Records reach the core through the one open `Outlet`.

mod child;
mod console;
mod job;
pub(crate) mod spawn;

use std::collections::{BTreeMap, VecDeque};
use std::error::Error;
use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use feresa_helper_protocol::{
    ALL_UNSAVED, CHILD_UNSAVED, ChildInfo, MAX_OUT, MAX_SPAWN_TAG, Mode, Record, RecordBody,
    STDERR_TAIL, STDIN_QUEUE, Spawn, WINDOW, codes,
};
use tokio::sync::Notify;

use self::console::Pty;
use self::job::Job;

pub use self::spawn::start_alone;

/// What a record weighs against the limits on top of its bytes, so empty ones count too.
const RECORD_OVERHEAD: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Record bytes sent for one child and not yet consumed; sending pauses past it.
    pub window: usize,
    /// Unsaved record bytes past which a child's output is no longer read.
    pub child_unsaved: usize,
    /// The same over all children.
    pub all_unsaved: usize,
    /// Stdin bytes waiting for one child past which a write is refused.
    pub stdin_queue: usize,
    pub stderr_tail: usize,
    /// The most output in one Out record.
    pub max_out: usize,
    /// How long output is read once a root process has exited before what is left of its tree
    /// is ended.
    pub settle: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            window: WINDOW,
            child_unsaved: CHILD_UNSAVED,
            all_unsaved: ALL_UNSAVED,
            stdin_queue: STDIN_QUEUE,
            stderr_tail: STDERR_TAIL,
            max_out: MAX_OUT,
            settle: Duration::from_millis(250),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnError {
    pub message: String,
    /// The program does not exist.
    pub not_found: bool,
}

impl fmt::Display for SpawnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for SpawnError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineError {
    NoSuchChild,
    /// More than `Limits::stdin_queue` would wait for the child's stdin.
    StdinQueueFull,
    /// Stdin was closed, or the child has exited.
    StdinClosed,
}

impl EngineError {
    /// The protocol's Error code for it.
    pub fn code(self) -> &'static str {
        match self {
            EngineError::NoSuchChild => codes::NO_SUCH_CHILD,
            EngineError::StdinQueueFull => codes::STDIN_QUEUE_FULL,
            EngineError::StdinClosed => codes::STDIN_CLOSED,
        }
    }
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            EngineError::NoSuchChild => "no such child",
            EngineError::StdinQueueFull => "too much is waiting for the child's stdin",
            EngineError::StdinClosed => "the child's stdin is closed",
        })
    }
}

impl Error for EngineError {}

/// Dropping it ends every child, as a helper that exits does.
pub struct Engine {
    inner: Arc<Inner>,
}

struct Inner {
    limits: Limits,
    state: Mutex<State>,
    /// Wakes the children's threads: readers waiting for room, writers for bytes, exits for
    /// the end of output.
    changed: Condvar,
}

#[derive(Default)]
struct State {
    children: BTreeMap<u64, ChildState>,
    last_child: u64,
    /// Unsaved record bytes over all children.
    unsaved: usize,
    /// The open outlet's number and the way to wake it.
    outlet: Option<(u64, Arc<Notify>)>,
    outlets: u64,
    /// The child the outlet looks at first, so a busy child cannot starve the others.
    cursor: u64,
    /// Shutting down: no new child, and output is read whatever the limits.
    ending: bool,
}

struct ChildState {
    key: String,
    pid: u32,
    tag: String,
    size: Option<[u16; 2]>,
    pty: Option<Arc<Pty>>,
    job: Job,
    last_seq: u64,
    out_offset: u64,
    /// Every record not yet saved, with its weight, in seq order.
    kept: VecDeque<(Record, usize)>,
    unsaved: usize,
    /// The open outlet sends this child's records.
    attached: bool,
    next_send: u64,
    in_flight: VecDeque<(u64, usize)>,
    in_flight_bytes: usize,
    stdin: VecDeque<Vec<u8>>,
    stdin_queued: usize,
    close_stdin: bool,
    stdout_done: bool,
    stderr_done: bool,
    stderr: child::Tail,
    /// The root exited and the job was ended; the writer stops once its queue is empty.
    tree_ended: bool,
    exited: bool,
}

impl Engine {
    pub fn new(limits: Limits) -> Arc<Engine> {
        Arc::new(Engine {
            inner: Arc::new(Inner {
                limits,
                state: Mutex::default(),
                changed: Condvar::new(),
            }),
        })
    }

    /// Starts the child inside its own job; its initial input is written to it first. While an
    /// outlet is open, it sends the child's records from the first.
    pub fn spawn(&self, spawn: Spawn) -> Result<(u64, u32), SpawnError> {
        if spawn.tag.len() > MAX_SPAWN_TAG {
            return Err(SpawnError {
                message: "the tag is over its limit".to_string(),
                not_found: false,
            });
        }
        let ending = || SpawnError {
            message: "the helper is shutting down".to_string(),
            not_found: false,
        };
        if self.inner.lock().ending {
            return Err(ending());
        }
        let started = spawn::start(&spawn)?;
        let pid = started.pid;
        let mut state = self.inner.lock();
        // Dropping `started` ends the child through its job.
        if state.ending {
            return Err(ending());
        }
        state.last_child += 1;
        let id = state.last_child;
        let attached = state.outlet.is_some();
        let console = matches!(spawn.mode, Mode::Console { .. });
        state.children.insert(
            id,
            ChildState {
                key: spawn.key,
                pid,
                tag: spawn.tag,
                size: match spawn.mode {
                    Mode::Console { cols, rows } => Some([cols, rows]),
                    Mode::Piped => None,
                },
                pty: started.pty.clone(),
                job: started.job,
                last_seq: 0,
                out_offset: 0,
                kept: VecDeque::new(),
                unsaved: 0,
                attached,
                next_send: 1,
                in_flight: VecDeque::new(),
                in_flight_bytes: 0,
                stdin_queued: spawn.input.len(),
                stdin: VecDeque::from_iter((!spawn.input.is_empty()).then_some(spawn.input)),
                close_stdin: false,
                stdout_done: false,
                stderr_done: console,
                stderr: child::Tail::default(),
                tree_ended: false,
                exited: false,
            },
        );
        drop(state);
        if let Err(err) = child::run(&self.inner, id, started.process, started.io, started.pty) {
            let mut state = self.inner.lock();
            if let Some(child) = state.remove(id) {
                child.job.terminate();
            }
            drop(state);
            self.inner.changed.notify_all();
            return Err(SpawnError {
                message: format!("cannot watch the child: {err}"),
                not_found: false,
            });
        }
        Ok((id, pid))
    }

    /// Echoes the write as an In record at once, then queues its bytes for stdin. Empty bytes
    /// are a note that only goes on the record.
    pub fn write(
        &self,
        child: u64,
        after: u64,
        tag: String,
        last: bool,
        bytes: Vec<u8>,
    ) -> Result<(), EngineError> {
        let limit = self.inner.limits.stdin_queue;
        let mut state = self.inner.lock();
        let entry = state.child(child)?;
        if entry.close_stdin || entry.tree_ended {
            return Err(EngineError::StdinClosed);
        }
        if entry.stdin_queued + bytes.len() > limit {
            return Err(EngineError::StdinQueueFull);
        }
        if !bytes.is_empty() {
            entry.stdin_queued += bytes.len();
            entry.stdin.push_back(bytes.clone());
        }
        state.push(
            child,
            RecordBody::In {
                after,
                tag,
                last,
                bytes,
            },
        );
        drop(state);
        self.inner.changed.notify_all();
        Ok(())
    }

    /// Closes stdin once every queued write has gone; a StdinClosed record follows.
    pub fn close_stdin(&self, child: u64) -> Result<(), EngineError> {
        self.inner.lock().child(child)?.close_stdin = true;
        self.inner.changed.notify_all();
        Ok(())
    }

    /// Resizes a console child; a piped child has no size.
    pub fn resize(&self, child: u64, cols: u16, rows: u16) -> Result<(), EngineError> {
        let pty = {
            let mut state = self.inner.lock();
            let entry = state.child(child)?;
            if entry.size.is_some() {
                entry.size = Some([cols, rows]);
            }
            entry.pty.clone()
        };
        if let Some(pty) = pty {
            pty.resize(cols, rows);
        }
        Ok(())
    }

    /// Ends the child's whole tree; its Exit record follows.
    pub fn kill(&self, child: u64) -> Result<(), EngineError> {
        self.inner.lock().child(child)?.job.terminate();
        Ok(())
    }

    /// The outlet's receiver has taken the child's records up to `seq`.
    pub fn consumed(&self, child: u64, seq: u64) -> Result<(), EngineError> {
        let mut state = self.inner.lock();
        let entry = state.child(child)?;
        while let Some(&(sent, weight)) = entry.in_flight.front()
            && sent <= seq
        {
            entry.in_flight.pop_front();
            entry.in_flight_bytes -= weight;
        }
        state.wake_outlet();
        Ok(())
    }

    /// Forgets the child's records up to `seq`; once its Exit is saved, the child is gone.
    pub fn saved(&self, child: u64, seq: u64) -> Result<(), EngineError> {
        let mut state = self.inner.lock();
        let entry = state.child(child)?;
        let mut freed = 0;
        while let Some((record, weight)) = entry.kept.front()
            && record.seq <= seq
        {
            freed += weight;
            entry.kept.pop_front();
        }
        entry.unsaved -= freed;
        let forget = entry.exited && entry.kept.is_empty();
        state.unsaved -= freed;
        if forget {
            state.remove(child);
        }
        drop(state);
        self.inner.changed.notify_all();
        Ok(())
    }

    pub fn children(&self) -> Vec<ChildInfo> {
        let state = self.inner.lock();
        state
            .children
            .iter()
            .map(|(&id, child)| ChildInfo {
                key: child.key.clone(),
                child: id,
                pid: child.pid,
                tag: child.tag.clone(),
                alive: !child.exited,
                first_kept: child.first_kept(),
                last_seq: child.last_seq,
                console: child.size,
            })
            .collect()
    }

    /// The outlet records go out through from now on. The one open before yields `None` from
    /// then on, and children it was sending wait for `Outlet::replay`.
    pub fn open_outlet(&self) -> Outlet {
        let mut state = self.inner.lock();
        if let Some((_, old)) = state.outlet.take() {
            old.notify_one();
        }
        state.outlets += 1;
        let number = state.outlets;
        let notify = Arc::new(Notify::new());
        state.outlet = Some((number, notify.clone()));
        for child in state.children.values_mut() {
            child.detach();
        }
        Outlet {
            inner: self.inner.clone(),
            number,
            notify,
        }
    }

    /// Ends every tree and waits until each has reported its exit, at most `per_tree` each.
    /// No child starts after it.
    pub async fn shutdown(&self, per_tree: Duration) {
        let ids: Vec<u64> = {
            let mut state = self.inner.lock();
            state.ending = true;
            for child in state.children.values() {
                child.job.terminate();
            }
            state.children.keys().copied().collect()
        };
        self.inner.changed.notify_all();
        for id in ids {
            let deadline = Instant::now() + per_tree;
            while !self.exited(id) && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }

    fn exited(&self, id: u64) -> bool {
        let state = self.inner.lock();
        state.children.get(&id).is_none_or(|child| child.exited)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let mut state = self.inner.lock();
        state.ending = true;
        if let Some((_, outlet)) = state.outlet.take() {
            outlet.notify_one();
        }
        for child in state.children.values() {
            child.job.terminate();
        }
        drop(state);
        self.inner.changed.notify_all();
    }
}

/// Where records leave the engine: one at a time, each child's in seq order, each child held
/// to its unconsumed window.
pub struct Outlet {
    inner: Arc<Inner>,
    number: u64,
    notify: Arc<Notify>,
}

impl Outlet {
    /// The next record of any child it sends, or `None` once another outlet has opened.
    /// Cancel-safe.
    pub async fn recv(&mut self) -> Option<(u64, Record)> {
        loop {
            let woken = self.notify.notified();
            match self.next() {
                Next::Record(child, record) => return Some((child, record)),
                Next::Replaced => return None,
                Next::Wait => woken.await,
            }
        }
    }

    /// Sends what is kept of the child from `from_seq`, then its new records as they come.
    pub fn replay(&mut self, child: u64, from_seq: u64) -> Result<(), EngineError> {
        let mut state = self.inner.lock();
        let open = state
            .outlet
            .as_ref()
            .is_some_and(|(n, _)| *n == self.number);
        let entry = state.child(child)?;
        if open {
            entry.detach();
            entry.attached = true;
            entry.next_send = from_seq.max(1);
            self.notify.notify_one();
        }
        Ok(())
    }

    fn next(&self) -> Next {
        let window = self.inner.limits.window;
        let mut state = self.inner.lock();
        if state.outlet.as_ref().is_none_or(|(n, _)| *n != self.number) {
            return Next::Replaced;
        }
        let cursor = state.cursor;
        let ready = state
            .children
            .range(cursor..)
            .chain(state.children.range(..cursor))
            .find_map(|(&id, child)| child.sendable(window).map(|index| (id, index)));
        let Some((id, index)) = ready else {
            return Next::Wait;
        };
        state.cursor = id + 1;
        let Some(child) = state.children.get_mut(&id) else {
            return Next::Wait;
        };
        let (record, weight) = child.kept[index].clone();
        child.next_send = record.seq + 1;
        child.in_flight.push_back((record.seq, weight));
        child.in_flight_bytes += weight;
        Next::Record(id, record)
    }
}

impl Drop for Outlet {
    fn drop(&mut self) {
        let mut state = self.inner.lock();
        if state
            .outlet
            .as_ref()
            .is_some_and(|(n, _)| *n == self.number)
        {
            state.outlet = None;
            for child in state.children.values_mut() {
                child.detach();
            }
        }
    }
}

enum Next {
    Record(u64, Record),
    Replaced,
    Wait,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn child(&mut self, id: u64) -> Result<&mut ChildState, EngineError> {
        self.children.get_mut(&id).ok_or(EngineError::NoSuchChild)
    }

    fn remove(&mut self, id: u64) -> Option<ChildState> {
        let child = self.children.remove(&id)?;
        self.unsaved -= child.unsaved;
        Some(child)
    }

    /// Numbers the record and keeps it until saved. Nothing follows an Exit.
    fn push(&mut self, id: u64, body: RecordBody) {
        let Some(child) = self.children.get_mut(&id) else {
            return;
        };
        if child.exited {
            return;
        }
        let weight = RECORD_OVERHEAD
            + match &body {
                RecordBody::Out { bytes, .. } => bytes.len(),
                RecordBody::In { tag, bytes, .. } => tag.len() + bytes.len(),
                RecordBody::StdinClosed => 0,
                RecordBody::Exit { stderr_tail, .. } => stderr_tail.len(),
            };
        child.exited = matches!(body, RecordBody::Exit { .. });
        child.last_seq += 1;
        let record = Record {
            seq: child.last_seq,
            at_ms: now_ms(),
            body,
        };
        child.kept.push_back((record, weight));
        child.unsaved += weight;
        self.unsaved += weight;
        if child.attached {
            self.wake_outlet();
        }
    }

    fn wake_outlet(&self) {
        if let Some((_, notify)) = &self.outlet {
            notify.notify_one();
        }
    }
}

impl ChildState {
    fn first_kept(&self) -> u64 {
        self.kept
            .front()
            .map_or(self.last_seq + 1, |(record, _)| record.seq)
    }

    /// Where in `kept` the next record to send is, if the window lets it go now. A record
    /// heavier than the window still goes when nothing else is in flight.
    fn sendable(&self, window: usize) -> Option<usize> {
        if !self.attached {
            return None;
        }
        let index = self.next_send.saturating_sub(self.first_kept()) as usize;
        let (_, weight) = self.kept.get(index)?;
        (self.in_flight_bytes == 0 || self.in_flight_bytes + weight <= window).then_some(index)
    }

    fn detach(&mut self) {
        self.attached = false;
        self.in_flight.clear();
        self.in_flight_bytes = 0;
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}
