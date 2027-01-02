//! Each loaded thread is one task that alone owns its state and its agent; everything else
//! talks to it through commands.

mod agents;
mod for_good;
mod freeze;
mod notices;
pub mod policy;
mod runtime;
mod steps;
mod store;
mod waits;

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use feresa_agents::AgentDriver;
use feresa_protocol::{
    AgentKind, BackgroundTask, ContextReport, Decision, Empty, FileAttachment, ImageInput, Item,
    ItemBody, ItemId, ProjectId, QueueEditParams, RewindCheck, RewindParams, RpcError, RunningKind,
    SessionId, ThreadId, ThreadSendResult, ThreadSnapshot,
};
use futures_util::future::BoxFuture;
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::Core;
use crate::events::{Conn, ConnId};
use crate::lock;
use crate::rewind::ForkPoint;
use crate::router::internal;
use crate::store::{sessions, threads};
use agents::Agents;
pub use freeze::{Frozen, StillRunning};
pub use policy::Policy;

/// Looks for an agent's program, which may have been installed since the core started.
pub type Finder =
    Arc<dyn Fn(AgentKind) -> BoxFuture<'static, Option<Arc<dyn AgentDriver>>> + Send + Sync>;

/// The agent drivers the core can run, one per kind of agent. A kind that has none is looked
/// for again whenever a chat needs it: the core outlives the window that started it, so
/// restarting the app does not restart the core.
#[derive(Default)]
pub struct Drivers {
    known: Mutex<Vec<Arc<dyn AgentDriver>>>,
    finder: Mutex<Option<Finder>>,
    /// One search at a time, so chats that need a driver together start one program check.
    search: tokio::sync::Mutex<()>,
}

impl Drivers {
    /// Replaces any driver already registered for the same kind.
    pub fn register(&self, driver: Arc<dyn AgentDriver>) {
        let mut known = lock(&self.known);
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
        *lock(&self.finder) = Some(Arc::new(finder));
    }

    pub fn get(&self, kind: AgentKind) -> Option<Arc<dyn AgentDriver>> {
        lock(&self.known)
            .iter()
            .find(|driver| driver.kind() == kind)
            .cloned()
    }

    /// The registered driver for `kind`, or else one found now and kept.
    pub async fn find(&self, kind: AgentKind) -> Option<Arc<dyn AgentDriver>> {
        if let Some(driver) = self.get(kind) {
            return Some(driver);
        }
        let finder = lock(&self.finder).clone()?;
        let _searching = self.search.lock().await;
        if let Some(driver) = self.get(kind) {
            return Some(driver);
        }
        let driver = finder(kind).await?;
        self.register(driver.clone());
        Some(driver)
    }

    /// Lets go of a driver whose program is gone, so the next chat that needs one looks again.
    pub(crate) fn lost(&self, driver: &Arc<dyn AgentDriver>) {
        lock(&self.known).retain(|known| !Arc::ptr_eq(known, driver));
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
    Act {
        act: Act,
        reply: Reply<Empty>,
    },
    RewindCheck {
        item_id: ItemId,
        reply: Reply<RewindCheck>,
    },
    ForkPoint {
        item_id: ItemId,
        reply: Reply<ForkPoint>,
    },
    Context {
        reply: Reply<ContextReport>,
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
    /// The core has something to show in the chat; an error is also an alert.
    Say {
        body: Box<ItemBody>,
        reply: Reply<Empty>,
    },
}

impl Command {
    /// Whether it would start the agent, reach it, or change what the chat does next.
    fn works(&self) -> bool {
        matches!(
            self,
            Command::Send { .. }
                | Command::Act { .. }
                | Command::RewindCheck { .. }
                | Command::ForkPoint { .. }
        )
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
            Command::Act { reply, .. } | Command::Say { reply, .. } => drop(reply.send(Err(err))),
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

/// What the owner does in a chat that only answers once it is done.
pub(crate) enum Act {
    Prewarm,
    Retry,
    /// Takes the chat back to before the message, and its files when `files`; `losing` are the
    /// owner's own changes they agreed to lose.
    Rewind(RewindParams),
    RewindUndo,
    Stop,
    Queue(ItemId, Change),
    StopTask(String),
    SetModel {
        model: String,
        effort: Option<String>,
    },
    SetMode(String),
    RemoteControl(bool),
    Answer(ItemId, Answer),
    /// Has the held command of this card read once more.
    CheckAgain(ItemId),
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
    Edit(QueueEditParams),
}

#[derive(Default)]
pub(crate) struct Doing {
    /// `Chat` or `Question` while a turn runs or the owner's answer is waited for.
    pub turn: Option<RunningKind>,
    pub background: Vec<BackgroundTask>,
    /// A message waits in the chat's queue.
    pub unsent: bool,
}

/// Which of a chat's items a watcher needs, wherever they are in it.
pub(crate) type Wanted = Arc<dyn Fn(&Item) -> bool + Send + Sync>;

pub(crate) struct Watched {
    pub seq: u64,
    pub items: Vec<Item>,
    /// Its list of steps is left from before the owner's last message.
    pub old_steps: bool,
    /// The commands it waits for in the background, by name.
    pub waits_for: Vec<String>,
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
const SAVE_GRACE: Duration = Duration::from_secs(10);
/// Longer than `Policy::earlier_timeout`, or a chat still waiting for its earlier agent could start
/// another in a folder that is being deleted.
const FORGET_GRACE: Duration = Duration::from_secs(25);

/// The loaded threads.
#[derive(Default)]
pub struct Threads {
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

/// Starts the id of a message in which Feresa tells the agent what was cut off, which the owner
/// did not write.
pub(crate) const CUT_OFF_ID: &str = "cut-off-";

impl Threads {
    /// Unsubscribes dropped connections everywhere and starts letting idle agents go.
    pub(crate) fn start(self: &Arc<Self>, core: &Arc<Core>) {
        let threads = self.clone();
        core.events.on_disconnect(move |conn| {
            for entry in lock(&threads.loaded).values() {
                let _ = entry.commands.send(Command::Disconnected { conn });
            }
        });
        let reaper = tokio::spawn(reap(core.clone()));
        *lock(&self.reaper) = Some(reaper);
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
        *lock(&self.recovery) = Some(recovery);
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
        C: FnOnce(Reply<T>) -> Command,
    {
        let (reply, answer) = oneshot::channel();
        let mut refused = Some(command(reply));
        // A task that is ending as the command is sent no longer takes it; the next one does.
        for _ in 0..ATTEMPTS {
            refused = refused.and_then(|command| self.send(core, id, command));
        }
        let taken = refused.is_none();
        let id = id.clone();
        async move {
            if !taken {
                return Err(internal(anyhow::anyhow!(
                    "the task of thread {} would not take a command",
                    id.0
                )));
            }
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
        if let Some(entry) = lock(&self.loaded).get(id) {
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
        for entry in lock(&self.loaded).values() {
            let _ = entry.commands.send(Command::ProgramChanged);
        }
    }

    /// Lets go of the scope's threads, and returns once each one's agent, and every process it
    /// started, has exited: deleting a session removes its folder next, which a process still
    /// working in it would keep.
    pub(crate) async fn forget(&self, scope: Scope) {
        let waits: Vec<oneshot::Receiver<()>> = lock(&self.loaded)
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
        if !self.end_all(|done| Command::Shutdown { done }).await {
            tracing::warn!("some chats did not finish saving in time");
        }
    }

    /// Saves every loaded thread and leaves every agent running in the host, for the next core
    /// to take over.
    pub async fn handover(&self) {
        if !self.end_all(|done| Command::Handover { done }).await {
            tracing::warn!("some chats did not hand over in time");
        }
    }

    /// Whether every loaded thread was done with the command in time.
    async fn end_all(&self, command: fn(oneshot::Sender<()>) -> Command) -> bool {
        if let Some(reaper) = lock(&self.reaper).take() {
            reaper.abort();
        }
        // Waited for, so it cannot load a thread after the loaded ones were told to stop.
        let recovery = lock(&self.recovery).take();
        if let Some(recovery) = recovery {
            recovery.abort();
            let _ = recovery.await;
        }
        let entries = std::mem::take(&mut *lock(&self.loaded));
        let waits = entries.into_values().filter_map(|entry| {
            let (done, finished) = oneshot::channel();
            let sent = entry.commands.send(command(done));
            sent.is_ok().then_some(finished)
        });
        let all = futures_util::future::join_all(waits);
        tokio::time::timeout(SAVE_GRACE, all).await.is_ok()
    }

    /// Every command is sent with `loaded` held, so a task that finds its queue empty
    /// while holding it can end without losing one. Gives back one that was not taken.
    fn send(&self, core: &Arc<Core>, id: &ThreadId, command: Command) -> Option<Command> {
        let mut loaded = lock(&self.loaded);
        if loaded
            .get(id)
            .is_none_or(|entry| entry.commands.is_closed())
        {
            let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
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
        let sent = loaded[id].commands.send(command);
        sent.err().map(|refused| refused.0)
    }

    /// Takes an unused task out; `false` when a command is waiting for it after all.
    fn unload(
        &self,
        id: &ThreadId,
        generation: u64,
        commands: &mpsc::UnboundedReceiver<Command>,
    ) -> bool {
        let loaded = lock(&self.loaded);
        if !commands.is_empty() {
            return false;
        }
        self.take_out(loaded, id, generation);
        true
    }

    /// A task that is ending takes itself out, unless a newer task already took its place.
    fn unloaded(&self, id: &ThreadId, generation: u64) {
        self.take_out(lock(&self.loaded), id, generation);
    }

    fn take_out(
        &self,
        mut loaded: MutexGuard<'_, HashMap<ThreadId, Entry>>,
        id: &ThreadId,
        generation: u64,
    ) {
        if loaded
            .get(id)
            .is_some_and(|entry| entry.generation == generation)
        {
            loaded.remove(id);
        }
        drop(loaded);
        self.set_idle(id, None);
    }

    /// The owner can be done with a session now whose chats still have work in the background.
    pub(crate) fn session_changed(&self) {
        self.idle_changed.notify_one();
    }

    fn set_idle(&self, id: &ThreadId, since: Option<policy::Idle>) {
        let mut idle = lock(&self.idle);
        let changed = match since {
            Some(since) => idle.insert(id.clone(), since) != Some(since),
            None => idle.remove(id).is_some(),
        };
        if changed {
            self.idle_changed.notify_one();
        }
    }
}

/// Brings up to date which idle chats with work in the background belong to a session that the
/// owner is done with, and since when, as far as was seen here.
async fn look_who_is_unwanted(
    core: &Core,
    unwanted: &mut HashMap<ThreadId, Instant>,
) -> anyhow::Result<()> {
    let working: Vec<ThreadId> = lock(&core.threads.idle)
        .iter()
        .filter(|(_, idle)| idle.in_background)
        .map(|(id, _)| id.clone())
        .collect();
    if working.is_empty() {
        unwanted.clear();
        return Ok(());
    }
    let found = core
        .store
        .call(move |db| {
            let mut found = Vec::new();
            for id in working {
                let Some(chat) = threads::get(db, &id)? else {
                    continue;
                };
                let session = sessions::get(db, &chat.session_id)?;
                if session.is_some_and(|session| !sessions::is_wanted(&session)) {
                    found.push(id);
                }
            }
            Ok(found)
        })
        .await?;
    unwanted.retain(|id, _| found.contains(id));
    for id in found {
        unwanted.entry(id).or_insert_with(Instant::now);
    }
    Ok(())
}

/// Lets idle agents go when the policy says so, waking when the idle set or a session changes or
/// the next one is due.
async fn reap(core: Arc<Core>) {
    let (threads, policy) = (&core.threads, &core.config.policy);
    let mut unwanted = HashMap::new();
    loop {
        if let Err(err) = look_who_is_unwanted(&core, &mut unwanted).await {
            tracing::error!("cannot tell which sessions the owner is done with: {err:#}");
        }
        let next = {
            let mut idle = lock(&threads.idle);
            for (id, since) in policy::to_drop(&idle, &unwanted, Instant::now(), policy) {
                idle.remove(&id);
                if let Some(entry) = lock(&threads.loaded).get(&id) {
                    let _ = entry.commands.send(Command::DropAgent { since });
                }
            }
            let due = idle
                .iter()
                .filter_map(|(id, idle)| idle.due(policy, unwanted.get(id).copied()));
            due.min()
        };
        let due = async {
            match next {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = threads.idle_changed.notified() => {}
            () = due => {}
        }
    }
}
