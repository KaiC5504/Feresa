//! Each loaded thread is one task that alone owns its state and its agent; everything else
//! talks to it through commands.

mod agents;
mod freeze;
mod notices;
pub mod policy;
mod runtime;
mod steps;
mod store;

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use feresa_agents::AgentDriver;
use feresa_protocol::{
    AgentKind, BackgroundTask, ContextReport, Decision, Empty, FileAttachment, ImageInput, Item,
    ItemId, NoticeKind, ProjectId, RewindCheck, RpcError, RunningKind, SessionId, ThreadId,
    ThreadSendResult, ThreadSnapshot,
};
use futures_util::future::BoxFuture;
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::Core;
use crate::events::{Conn, ConnId};
use crate::rewind::ForkPoint;
use crate::router::internal;
use crate::store::threads;
use agents::Agents;
pub use freeze::{Frozen, StillRunning};
pub use policy::Policy;

/// Looks for an agent's program, which may have been installed since the core started.
pub type Finder =
    Arc<dyn Fn(AgentKind) -> BoxFuture<'static, Option<Arc<dyn AgentDriver>>> + Send + Sync>;

/// The agent drivers the core can run, one per kind of agent. A kind that has none is looked
/// for again whenever a chat needs it: the core outlives the window that started it, so
/// restarting the app does not restart the core.
#[derive(Clone, Default)]
pub struct Drivers {
    shared: Arc<SharedDrivers>,
}

#[derive(Default)]
struct SharedDrivers {
    known: Mutex<Vec<Arc<dyn AgentDriver>>>,
    finder: Mutex<Option<Finder>>,
    /// One search at a time, so chats that need a driver together start one program check.
    search: tokio::sync::Mutex<()>,
}

impl Drivers {
    /// Replaces any driver already registered for the same kind.
    pub fn register(&self, driver: Arc<dyn AgentDriver>) {
        let mut known = lock(&self.shared.known);
        known.retain(|known| known.kind() != driver.kind());
        known.push(driver);
    }

    pub fn find_with(
        &self,
        finder: impl Fn(AgentKind) -> BoxFuture<'static, Option<Arc<dyn AgentDriver>>>
        + Send
        + Sync
        + 'static,
    ) {
        *lock(&self.shared.finder) = Some(Arc::new(finder));
    }

    pub fn get(&self, kind: AgentKind) -> Option<Arc<dyn AgentDriver>> {
        lock(&self.shared.known)
            .iter()
            .find(|driver| driver.kind() == kind)
            .cloned()
    }

    /// The registered driver for `kind`, or else one found now and kept.
    pub async fn find(&self, kind: AgentKind) -> Option<Arc<dyn AgentDriver>> {
        if let Some(driver) = self.get(kind) {
            return Some(driver);
        }
        let finder = lock(&self.shared.finder).clone()?;
        let _searching = self.shared.search.lock().await;
        if let Some(driver) = self.get(kind) {
            return Some(driver);
        }
        let driver = finder(kind).await?;
        self.register(driver.clone());
        Some(driver)
    }

    /// Lets go of a driver whose program is gone, so the next chat that needs one looks again.
    pub(crate) fn lost(&self, driver: &Arc<dyn AgentDriver>) {
        lock(&self.shared.known).retain(|known| !Arc::ptr_eq(known, driver));
    }
}

pub(crate) type Reply<T> = oneshot::Sender<Result<T, RpcError>>;

pub(crate) enum Command {
    Open {
        conn: Conn,
        tail: Option<u32>,
        reply: Reply<ThreadSnapshot>,
    },
    /// The connection gets every event from here on, as after `Open`, but nobody is looking at
    /// the chat: it is not marked read, and it still turns unread by itself.
    Watch {
        conn: Conn,
        wanted: Wanted,
        reply: Reply<Watched>,
    },
    Unsubscribe {
        conn: ConnId,
    },
    /// The connection is gone, and with it whatever it held open.
    Disconnected {
        conn: ConnId,
    },
    Items {
        start: u32,
        limit: u32,
        reply: Reply<Vec<Item>>,
    },
    /// Its drafted issues and proposed skills, those decided on too.
    Cards {
        reply: Reply<Vec<Item>>,
    },
    Send {
        /// Made by a phone, which may send the same message again; the chat takes it once.
        id: Option<ItemId>,
        text: String,
        images: Vec<ImageInput>,
        mentions: Vec<String>,
        attachments: Vec<FileAttachment>,
        reply: Reply<ThreadSendResult>,
    },
    /// The owner has seen everything said until now.
    ReadSoFar,
    Prewarm {
        reply: Reply<Empty>,
    },
    Retry {
        reply: Reply<Empty>,
    },
    RewindCheck {
        item_id: ItemId,
        reply: Reply<RewindCheck>,
    },
    /// Takes the chat back to before the message, and its files when `files`; `losing` are the
    /// owner's own changes they agreed to lose.
    Rewind {
        item_id: ItemId,
        files: bool,
        losing: Vec<String>,
        reply: Reply<Empty>,
    },
    RewindUndo {
        reply: Reply<Empty>,
    },
    ForkPoint {
        item_id: ItemId,
        reply: Reply<ForkPoint>,
    },
    Stop {
        reply: Reply<Empty>,
    },
    Queue {
        item_id: ItemId,
        change: Change,
        reply: Reply<Empty>,
    },
    StopTask {
        task_id: String,
        reply: Reply<Empty>,
    },
    SetModel {
        model: String,
        effort: Option<String>,
        reply: Reply<Empty>,
    },
    SetMode {
        mode: String,
        reply: Reply<Empty>,
    },
    RemoteControl {
        enabled: bool,
        reply: Reply<Empty>,
    },
    Context {
        reply: Reply<ContextReport>,
    },
    Answer {
        item_id: ItemId,
        answer: Answer,
        reply: Reply<Empty>,
    },
    /// From the reaper: let the agent go if it has been idle since `since`.
    DropAgent {
        since: Instant,
    },
    /// The installed agent program changed: an agent started before starts again once quiet.
    ProgramChanged,
    /// The thread's session or project was deleted. `done` is answered once its agent has
    /// exited.
    Forget {
        scope: Scope,
        done: oneshot::Sender<()>,
    },
    Shutdown {
        done: oneshot::Sender<()>,
    },
    /// Saves, leaves the agent running for the next core and unloads.
    Handover {
        done: oneshot::Sender<()>,
    },
    /// What the chat is doing.
    Doing {
        reply: oneshot::Sender<Doing>,
    },
    /// The session does not run here any more: saves and ends the agent, leaving a turn it cuts
    /// off to be carried on. Answers whether the chat is saved.
    Freeze {
        done: oneshot::Sender<bool>,
    },
    /// The core has something to say in the chat; an error is also an alert.
    Say {
        kind: NoticeKind,
        text: String,
        reply: Reply<Empty>,
    },
}

impl Command {
    /// Whether it would start the agent, reach it, or change what the chat does next.
    fn works(&self) -> bool {
        match self {
            Command::Send { .. }
            | Command::Prewarm { .. }
            | Command::Retry { .. }
            | Command::RewindCheck { .. }
            | Command::Rewind { .. }
            | Command::RewindUndo { .. }
            | Command::ForkPoint { .. }
            | Command::Stop { .. }
            | Command::Queue { .. }
            | Command::StopTask { .. }
            | Command::SetModel { .. }
            | Command::SetMode { .. }
            | Command::RemoteControl { .. }
            | Command::Answer { .. } => true,
            Command::Open { .. }
            | Command::Watch { .. }
            | Command::Unsubscribe { .. }
            | Command::Disconnected { .. }
            | Command::Items { .. }
            | Command::Cards { .. }
            | Command::ReadSoFar
            | Command::Context { .. }
            | Command::DropAgent { .. }
            | Command::ProgramChanged
            | Command::Forget { .. }
            | Command::Shutdown { .. }
            | Command::Handover { .. }
            | Command::Doing { .. }
            | Command::Freeze { .. }
            | Command::Say { .. } => false,
        }
    }

    /// Answers with `err`; a command nobody waits for on success is only acknowledged.
    fn refuse(self, err: RpcError) {
        match self {
            Command::Open { reply, .. } => drop(reply.send(Err(err))),
            Command::Watch { reply, .. } => drop(reply.send(Err(err))),
            Command::Items { reply, .. } | Command::Cards { reply } => drop(reply.send(Err(err))),
            Command::Send { reply, .. } => drop(reply.send(Err(err))),
            Command::Context { reply } => drop(reply.send(Err(err))),
            Command::RewindCheck { reply, .. } => drop(reply.send(Err(err))),
            Command::ForkPoint { reply, .. } => drop(reply.send(Err(err))),
            Command::Prewarm { reply }
            | Command::Retry { reply }
            | Command::Rewind { reply, .. }
            | Command::RewindUndo { reply }
            | Command::Stop { reply }
            | Command::Queue { reply, .. }
            | Command::StopTask { reply, .. }
            | Command::SetModel { reply, .. }
            | Command::SetMode { reply, .. }
            | Command::RemoteControl { reply, .. }
            | Command::Answer { reply, .. }
            | Command::Say { reply, .. } => drop(reply.send(Err(err))),
            Command::Shutdown { done }
            | Command::Forget { done, .. }
            | Command::Handover { done } => drop(done.send(())),
            // Dropped unanswered, which says the task has ended.
            Command::Doing { .. } | Command::Freeze { .. } => {}
            Command::Unsubscribe { .. }
            | Command::Disconnected { .. }
            | Command::ReadSoFar
            | Command::DropAgent { .. }
            | Command::ProgramChanged => {}
        }
    }
}

/// What the owner does with a message that is still queued.
pub(crate) enum Change {
    SendNow,
    /// Opened to change through this connection, or no longer.
    Hold {
        conn: ConnId,
        hold: bool,
    },
    Remove,
    /// To just before that one, or last.
    Move(Option<ItemId>),
    Edit {
        text: String,
        images: Vec<ImageInput>,
        mentions: Vec<String>,
        attachments: Vec<FileAttachment>,
    },
}

#[derive(Default)]
pub(crate) struct Doing {
    /// `Chat` or `Question` while a turn runs or the owner's answer is waited for.
    pub turn: Option<RunningKind>,
    pub background: Vec<BackgroundTask>,
}

/// Which of a chat's items a watcher needs, wherever they are in it.
pub(crate) type Wanted = Arc<dyn Fn(&Item) -> bool + Send + Sync>;

pub(crate) struct Watched {
    pub seq: u64,
    pub items: Vec<Item>,
}

pub(crate) enum Answer {
    Approval(Decision),
    Question(Vec<Vec<String>>),
    Plan {
        approve: bool,
        feedback: Option<String>,
    },
}

#[derive(Clone)]
pub(crate) enum Scope {
    Session(SessionId),
    Project(ProjectId),
}

/// How often `ask` offers a command when the task it finds closes its queue first: each try
/// after the first goes to a fresh task, which loads the thread from the database. A command a
/// task took is never offered again.
const ATTEMPTS: usize = 5;
const SHUTDOWN_GRACE: Duration = Duration::from_secs(10);
/// Longer than `Policy::earlier_timeout`, or a chat still waiting for its earlier agent could start
/// another in a folder that is being deleted.
const FORGET_GRACE: Duration = Duration::from_secs(25);
const HANDOVER_GRACE: Duration = Duration::from_secs(10);
/// The loaded threads.
pub struct Threads {
    registry: Arc<Registry>,
}

#[derive(Default)]
struct Registry {
    loaded: Mutex<HashMap<ThreadId, Entry>>,
    next_generation: AtomicU64,
    /// Threads whose agent is running with nothing to do, and since when.
    idle: Mutex<HashMap<ThreadId, policy::Idle>>,
    idle_changed: Notify,
    reaper: Mutex<Option<JoinHandle<()>>>,
    recovery: Mutex<Option<JoinHandle<()>>>,
    agents: Agents,
    /// Chats a lock may have cut off, for when they are loaded again.
    lifted: Mutex<HashMap<ThreadId, Lifted>>,
    stopping: AtomicBool,
}

/// Why a chat that was cut off can carry on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lifted {
    /// The session was locked here, and is not any more.
    Unlocked,
    /// It moved here from another device.
    Arrived,
}

struct Entry {
    generation: u64,
    commands: mpsc::UnboundedSender<Command>,
}

impl Threads {
    pub(crate) fn new() -> Threads {
        Threads {
            registry: Arc::default(),
        }
    }

    /// Unsubscribes dropped connections everywhere and starts letting idle agents go.
    pub(crate) fn start(&self, core: &Core) {
        let registry = self.registry.clone();
        core.events.on_disconnect(move |conn| {
            for entry in lock(&registry.loaded).values() {
                let _ = entry.commands.send(Command::Disconnected { conn });
            }
        });
        let reaper = tokio::spawn(reap(self.registry.clone(), core.config.policy.clone()));
        *lock(&self.registry.reaper) = Some(reaper);
    }

    /// Loads, in the background, every thread whose turn the last stop cut off and every
    /// thread whose agent the host still runs, so each one carries on or says why it cannot
    /// without waiting for someone to open it. A thread whose session runs on another device
    /// loads only to end an agent left running.
    pub(crate) fn recover(&self, core: &Arc<Core>) {
        let core = core.clone();
        let recovery = tokio::spawn(async move {
            let mut ids = match core.store.call(|db| threads::under_way(db)).await {
                Ok(ids) => ids,
                Err(err) => {
                    tracing::error!("finding the chats the last stop cut off failed: {err:#}");
                    Vec::new()
                }
            };
            let live: Vec<ThreadId> = lock(&core.live)
                .as_ref()
                .map(|live| live.chats.keys().cloned().collect())
                .unwrap_or_default();
            for id in live {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            core.threads.load_all(&core, ids).await;
            core.done_taking_back();
        });
        *lock(&self.registry.recovery) = Some(recovery);
    }

    async fn load_all(&self, core: &Arc<Core>, ids: Vec<ThreadId>) {
        let ask = |id| {
            self.ask(core, id, |reply| Command::Items {
                start: 0,
                limit: 0,
                reply,
            })
        };
        let answers: Vec<_> = ids.iter().map(ask).collect();
        let answers = futures_util::future::join_all(answers).await;
        for (id, answer) in ids.iter().zip(answers) {
            if let Err(err) = answer {
                tracing::warn!(thread = %id.0, "a chat that was cut off did not load: {}", err.message);
            }
        }
    }

    /// Queues a command for the thread's task at once, loading the thread first when needed,
    /// so commands from one caller reach the task in the order they were asked; the returned
    /// future waits for the answer.
    pub(crate) fn ask<T, C>(
        &self,
        core: &Arc<Core>,
        id: &ThreadId,
        command: C,
    ) -> impl Future<Output = Result<T, RpcError>> + Send + use<T, C>
    where
        T: Send + 'static,
        C: Fn(Reply<T>) -> Command + Send + 'static,
    {
        let (reply, answer) = oneshot::channel();
        let mut queued = self.send(core, id, command(reply)).then_some(answer);
        // A task that is ending as the command is sent no longer takes it; the next one does.
        for _ in 1..ATTEMPTS {
            if queued.is_some() {
                break;
            }
            let (reply, answer) = oneshot::channel();
            queued = self.send(core, id, command(reply)).then_some(answer);
        }
        let id = id.clone();
        async move {
            let Some(answer) = queued else {
                return Err(internal(anyhow::anyhow!(
                    "the task of thread {} would not take a command",
                    id.0
                )));
            };
            // A task answers every command it takes, unless it panicked; running the command
            // again could do its work twice.
            answer.await.unwrap_or_else(|_| {
                Err(internal(anyhow::anyhow!(
                    "the task of thread {} ended without answering",
                    id.0
                )))
            })
        }
    }

    /// Sends a command only if the thread is loaded.
    pub(crate) fn tell(&self, id: &ThreadId, command: Command) {
        if let Some(entry) = lock(&self.registry.loaded).get(id) {
            let _ = entry.commands.send(command);
        }
    }

    /// A thread that is not loaded does nothing.
    pub(crate) async fn doing(&self, id: &ThreadId) -> Doing {
        let (reply, answer) = oneshot::channel();
        self.tell(id, Command::Doing { reply });
        answer.await.unwrap_or_default()
    }

    pub(crate) fn program_changed(&self) {
        for entry in lock(&self.registry.loaded).values() {
            let _ = entry.commands.send(Command::ProgramChanged);
        }
    }

    /// Lets go of the scope's threads, and returns once each one's agent, and every process it
    /// started, has exited: deleting a session removes its folder next, which a process still
    /// working in it would keep.
    pub(crate) async fn forget(&self, scope: Scope) {
        let waits: Vec<oneshot::Receiver<()>> = lock(&self.registry.loaded)
            .values()
            .filter_map(|entry| {
                let (done, ended) = oneshot::channel();
                let command = Command::Forget {
                    scope: scope.clone(),
                    done,
                };
                entry.commands.send(command).is_ok().then_some(ended)
            })
            .collect();
        // A task that ends without answering has let go of its agent too.
        let all = futures_util::future::join_all(waits);
        if tokio::time::timeout(FORGET_GRACE, all).await.is_err() {
            tracing::warn!("some agents did not end in time");
        }
    }

    /// Saves every loaded thread and lets every agent go.
    pub(crate) async fn shutdown(&self) {
        self.stop_loading().await;
        let entries: Vec<Entry> = lock(&self.registry.loaded)
            .drain()
            .map(|(_, e)| e)
            .collect();
        let mut waits = Vec::new();
        for entry in entries {
            let (done, finished) = oneshot::channel();
            if entry.commands.send(Command::Shutdown { done }).is_ok() {
                waits.push(finished);
            }
        }
        let all = futures_util::future::join_all(waits);
        if tokio::time::timeout(SHUTDOWN_GRACE, all).await.is_err() {
            tracing::warn!("some chats did not finish saving in time");
        }
    }

    /// Saves every loaded thread and leaves every agent running in the host, for the next core
    /// to take over.
    pub async fn handover(&self) {
        self.stop_loading().await;
        let entries: Vec<Entry> = lock(&self.registry.loaded)
            .drain()
            .map(|(_, e)| e)
            .collect();
        let mut waits = Vec::new();
        for entry in entries {
            let (done, finished) = oneshot::channel();
            if entry.commands.send(Command::Handover { done }).is_ok() {
                waits.push(finished);
            }
        }
        let all = futures_util::future::join_all(waits);
        if tokio::time::timeout(HANDOVER_GRACE, all).await.is_err() {
            tracing::warn!("some chats did not hand over in time");
        }
    }

    async fn stop_loading(&self) {
        if let Some(reaper) = lock(&self.registry.reaper).take() {
            reaper.abort();
        }
        // Waited for, so it cannot load a thread after the loaded ones were told to stop.
        let recovery = lock(&self.registry.recovery).take();
        if let Some(recovery) = recovery {
            recovery.abort();
            let _ = recovery.await;
        }
    }

    /// Every command is sent with the registry held, so a task that finds its queue empty
    /// while holding it can end without losing one.
    fn send(&self, core: &Arc<Core>, id: &ThreadId, command: Command) -> bool {
        let mut loaded = lock(&self.registry.loaded);
        if loaded
            .get(id)
            .is_none_or(|entry| entry.commands.is_closed())
        {
            let generation = self
                .registry
                .next_generation
                .fetch_add(1, Ordering::Relaxed);
            let (commands, receiver) = mpsc::unbounded_channel();
            loaded.insert(
                id.clone(),
                Entry {
                    generation,
                    commands,
                },
            );
            tokio::spawn(runtime::run(core.clone(), id.clone(), generation, receiver));
        }
        loaded[id].commands.send(command).is_ok()
    }

    /// Takes an unused task out; `false` when a command is waiting for it after all.
    fn unload(
        &self,
        id: &ThreadId,
        generation: u64,
        commands: &mpsc::UnboundedReceiver<Command>,
    ) -> bool {
        {
            let mut loaded = lock(&self.registry.loaded);
            if !commands.is_empty() {
                return false;
            }
            if loaded
                .get(id)
                .is_some_and(|entry| entry.generation == generation)
            {
                loaded.remove(id);
            }
        }
        self.set_idle(id, None);
        true
    }

    /// A task that is ending takes itself out, unless a newer task already took its place.
    fn unloaded(&self, id: &ThreadId, generation: u64) {
        {
            let mut loaded = lock(&self.registry.loaded);
            if loaded
                .get(id)
                .is_some_and(|entry| entry.generation == generation)
            {
                loaded.remove(id);
            }
        }
        self.set_idle(id, None);
    }

    fn set_idle(&self, id: &ThreadId, since: Option<policy::Idle>) {
        let mut idle = lock(&self.registry.idle);
        let changed = match since {
            Some(since) => idle.insert(id.clone(), since) != Some(since),
            None => idle.remove(id).is_some(),
        };
        if changed {
            self.registry.idle_changed.notify_one();
        }
    }
}

/// Lets idle agents go when the policy says so, waking when the idle set changes or the
/// next one is due.
async fn reap(registry: Arc<Registry>, policy: Policy) {
    loop {
        let next = {
            let mut idle = lock(&registry.idle);
            for (id, since) in policy::to_drop(&idle, Instant::now(), &policy) {
                idle.remove(&id);
                if let Some(entry) = lock(&registry.loaded).get(&id) {
                    let _ = entry.commands.send(Command::DropAgent { since });
                }
            }
            idle.values().filter_map(|idle| idle.due(&policy)).min()
        };
        let due = async {
            match next {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = registry.idle_changed.notified() => {}
            () = due => {}
        }
    }
}

/// The guarded maps stay consistent even if a holder panicked.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
