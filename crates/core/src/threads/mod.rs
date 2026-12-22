//! Each loaded thread is one task that alone owns its state and its agent; everything else
//! talks to it through commands.

mod notices;
pub mod policy;
mod runtime;
mod store;

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use feresa_agents::driver::Output;
use feresa_agents::{AgentDriver, ChildLink};
use feresa_protocol::{
    AgentKind, BackgroundTask, ContextReport, Decision, Empty, FileAttachment, ImageInput, Item,
    ItemId, ProjectId, RpcError, RunningKind, RunningThing, SessionId, TaskKind, Thread, ThreadId,
    ThreadSendResult, ThreadSnapshot,
};
use futures_util::future::BoxFuture;
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::Core;
use crate::events::{Conn, ConnId};
use crate::router::internal;
use crate::store::{sessions, threads};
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
    Unsubscribe {
        conn: ConnId,
    },
    Items {
        start: u32,
        limit: u32,
        reply: Reply<Vec<Item>>,
    },
    Send {
        text: String,
        images: Vec<ImageInput>,
        mentions: Vec<String>,
        attachments: Vec<FileAttachment>,
        reply: Reply<ThreadSendResult>,
    },
    Prewarm {
        reply: Reply<Empty>,
    },
    Retry {
        reply: Reply<Empty>,
    },
    Stop {
        reply: Reply<Empty>,
    },
    SendNow {
        item_id: ItemId,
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
}

impl Command {
    /// Whether it would start the agent, reach it, or change what the chat does next.
    fn works(&self) -> bool {
        match self {
            Command::Send { .. }
            | Command::Prewarm { .. }
            | Command::Retry { .. }
            | Command::Stop { .. }
            | Command::SendNow { .. }
            | Command::StopTask { .. }
            | Command::SetModel { .. }
            | Command::SetMode { .. }
            | Command::RemoteControl { .. }
            | Command::Answer { .. } => true,
            Command::Open { .. }
            | Command::Unsubscribe { .. }
            | Command::Items { .. }
            | Command::Context { .. }
            | Command::DropAgent { .. }
            | Command::ProgramChanged
            | Command::Forget { .. }
            | Command::Shutdown { .. }
            | Command::Handover { .. }
            | Command::Doing { .. }
            | Command::Freeze { .. } => false,
        }
    }

    /// Answers with `err`; a command nobody waits for on success is only acknowledged.
    fn refuse(self, err: RpcError) {
        match self {
            Command::Open { reply, .. } => drop(reply.send(Err(err))),
            Command::Items { reply, .. } => drop(reply.send(Err(err))),
            Command::Send { reply, .. } => drop(reply.send(Err(err))),
            Command::Context { reply } => drop(reply.send(Err(err))),
            Command::Prewarm { reply }
            | Command::Retry { reply }
            | Command::Stop { reply }
            | Command::SendNow { reply, .. }
            | Command::StopTask { reply, .. }
            | Command::SetModel { reply, .. }
            | Command::SetMode { reply, .. }
            | Command::RemoteControl { reply, .. }
            | Command::Answer { reply, .. } => drop(reply.send(Err(err))),
            Command::Shutdown { done }
            | Command::Forget { done, .. }
            | Command::Handover { done } => drop(done.send(())),
            // Dropped unanswered, which says the task has ended.
            Command::Doing { .. } | Command::Freeze { .. } => {}
            Command::Unsubscribe { .. } | Command::DropAgent { .. } | Command::ProgramChanged => {}
        }
    }
}

#[derive(Default)]
pub(crate) struct Doing {
    /// `Chat` or `Question` while a turn runs or the owner's answer is waited for.
    turn: Option<RunningKind>,
    background: Vec<BackgroundTask>,
}

/// A chat of a frozen session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frozen {
    pub thread_id: ThreadId,
    /// The freeze ended it in the middle of a turn, which is stored as under way: it carries on
    /// when the chat loads where the session runs.
    pub cut_off: bool,
}

/// The session may still be changing; `why` is for the owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StillRunning {
    pub why: String,
}

fn still_running(why: impl Into<String>) -> StillRunning {
    StillRunning { why: why.into() }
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
const FORGET_GRACE: Duration = Duration::from_secs(10);
const HANDOVER_GRACE: Duration = Duration::from_secs(10);
/// How long a post or a pull request already on its way gets before a freeze gives up: as long
/// as `gh` itself does.
const WORK_GRACE: Duration = Duration::from_secs(30);
/// How long a session's agents and shells get to end.
const FREEZE_GRACE: Duration = Duration::from_secs(10);
/// A chat that says nothing for this long is busy starting its agent.
const DOING_GRACE: Duration = Duration::from_secs(2);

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
    /// Agents no task holds any more that have not exited yet.
    leaving: watch::Sender<HashMap<u64, Leaving>>,
    stopping: AtomicBool,
}

struct Leaving {
    thread: ThreadId,
    link: Option<ChildLink>,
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
                let _ = entry.commands.send(Command::Unsubscribe { conn });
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
            let answers: Vec<_> = ids
                .iter()
                .map(|id| {
                    core.threads.ask(&core, id, |reply| Command::Items {
                        start: 0,
                        limit: 0,
                        reply,
                    })
                })
                .collect();
            for (id, answer) in ids
                .iter()
                .zip(futures_util::future::join_all(answers).await)
            {
                if let Err(err) = answer {
                    tracing::warn!(thread = %id.0, "a chat the last stop cut off did not load: {}", err.message);
                }
            }
        });
        *lock(&self.registry.recovery) = Some(recovery);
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

    /// Saves the session's chats, ends its agents and shells, and returns once every one has
    /// exited and nothing else is under way in it. The session must be locked already: whatever
    /// saw it unlocked is waited for or ended here, and nothing starts after that.
    pub async fn freeze(
        &self,
        core: &Arc<Core>,
        id: &SessionId,
    ) -> Result<Vec<Frozen>, StillRunning> {
        let (here, _) = chats(core, id).await?;
        if here {
            tracing::error!(session = %id.0, "a session was to be frozen without being locked");
            return Err(still_running("This session still runs here."));
        }
        // First, so nothing has been stopped when this gives up.
        if tokio::time::timeout(WORK_GRACE, core.session_work.finished(id))
            .await
            .is_err()
        {
            return Err(still_running(
                "Something Feresa was doing for this session, such as posting to GitHub, did not finish in time.",
            ));
        }
        let (_, threads) = chats(core, id).await?;
        let deadline = Instant::now() + FREEZE_GRACE;
        let (agents, shells) = tokio::join!(
            self.end_agents(core, &threads, deadline),
            core.terminals.end_session(core, id)
        );
        agents?;
        shells.map_err(|err| still_running(err.message))?;
        if self.registry.stopping.load(Ordering::SeqCst) {
            // A stopping core lets go of its chats, and may leave their agents to the next one.
            return Err(still_running("Feresa is stopping."));
        }
        let (here, threads) = chats(core, id).await?;
        if here {
            return Err(still_running("This session still runs here."));
        }
        Ok(threads
            .into_iter()
            .map(|thread| Frozen {
                cut_off: threads::UNDER_WAY.contains(&thread.status),
                thread_id: thread.id,
            })
            .collect())
    }

    async fn end_agents(
        &self,
        core: &Arc<Core>,
        threads: &[Thread],
        deadline: Instant,
    ) -> Result<(), StillRunning> {
        let asked: Vec<_> = threads
            .iter()
            .filter_map(|thread| {
                // Read before the loaded ones, which a chat joins before it takes its agent
                // back. An agent nobody has taken back yet is ended by loading its chat.
                let live = lock(&core.live)
                    .as_ref()
                    .is_some_and(|live| live.chats.contains_key(&thread.id));
                let (done, frozen) = oneshot::channel();
                let command = Command::Freeze { done };
                let sent = if live {
                    self.send(core, &thread.id, command)
                } else {
                    let loaded = lock(&self.registry.loaded);
                    loaded.get(&thread.id)?.commands.send(command).is_ok()
                };
                sent.then_some((thread, frozen))
            })
            .collect();
        for (thread, frozen) in asked {
            match tokio::time::timeout_at(deadline, frozen).await {
                // A task that ended without answering has let go of its agent, watched below.
                Ok(Ok(true) | Err(_)) => {}
                Ok(Ok(false)) => {
                    return Err(still_running(format!(
                        "The chat \"{}\" could not be saved.",
                        thread.title
                    )));
                }
                Err(_) => {
                    return Err(still_running(format!(
                        "The chat \"{}\" did not close in time.",
                        thread.title
                    )));
                }
            }
        }
        let mut leaving = self.registry.leaving.subscribe();
        for agent in leaving.borrow().values() {
            if let Some(link) = &agent.link
                && threads.iter().any(|thread| thread.id == agent.thread)
            {
                link.control.kill();
            }
        }
        for thread in threads {
            let exited = leaving.wait_for(|all| all.values().all(|a| a.thread != thread.id));
            if tokio::time::timeout_at(deadline, exited).await.is_err() {
                return Err(still_running(format!(
                    "The agent of the chat \"{}\" did not end in time.",
                    thread.title
                )));
            }
        }
        Ok(())
    }

    /// From then on no session is frozen, since its agents may be left to the next core.
    pub(crate) fn refuse_freezes(&self) {
        self.registry.stopping.store(true, Ordering::SeqCst);
    }

    /// What the session's chats are doing: turns, unanswered questions, and work in the
    /// background. The turn of `except`, the chat that asks, is left out.
    pub async fn running(
        &self,
        core: &Arc<Core>,
        id: &SessionId,
        except: Option<&ThreadId>,
    ) -> Vec<RunningThing> {
        let Ok((_, threads)) = chats(core, id).await else {
            return Vec::new();
        };
        let asked: Vec<_> = {
            let loaded = lock(&self.registry.loaded);
            threads
                .iter()
                .filter_map(|thread| {
                    let (reply, doing) = oneshot::channel();
                    let sent = loaded
                        .get(&thread.id)?
                        .commands
                        .send(Command::Doing { reply });
                    sent.is_ok().then_some((thread, doing))
                })
                .collect()
        };
        let deadline = Instant::now() + DOING_GRACE;
        let mut running = Vec::new();
        for (thread, doing) in asked {
            let doing = match tokio::time::timeout_at(deadline, doing).await {
                Ok(doing) => doing.unwrap_or_default(),
                Err(_) => Doing {
                    turn: Some(RunningKind::Chat),
                    background: Vec::new(),
                },
            };
            if let Some(kind) = doing.turn.filter(|_| Some(&thread.id) != except) {
                running.push(RunningThing {
                    kind,
                    name: thread.title.clone(),
                    can_wait: kind != RunningKind::Question,
                    can_stop: true,
                    started_ms: None,
                });
            }
            running.extend(doing.background.into_iter().map(|task| RunningThing {
                kind: match task.kind {
                    TaskKind::Agent | TaskKind::Workflow => RunningKind::BackgroundAgent,
                    TaskKind::Command | TaskKind::Monitor | TaskKind::Other => {
                        RunningKind::BackgroundCommand
                    }
                },
                name: task.name,
                can_wait: true,
                can_stop: true,
                started_ms: Some(task.started_ms),
            }));
        }
        running
    }

    /// Watches an agent its task let go of until it has exited, and tells the host to forget its
    /// child then.
    fn leave(&self, id: &ThreadId, mut output: mpsc::Receiver<Output>, link: Option<ChildLink>) {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let key = NEXT.fetch_add(1, Ordering::Relaxed);
        let agent = Leaving {
            thread: id.clone(),
            link: link.clone(),
        };
        self.registry.leaving.send_modify(|all| {
            all.insert(key, agent);
        });
        let registry = self.registry.clone();
        tokio::spawn(async move {
            let last = runtime::until_exited(&mut output).await;
            if let (Some(link), Some(seq)) = (link, last) {
                link.control.saved(seq);
            }
            registry.leaving.send_modify(|all| {
                all.remove(&key);
            });
        });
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

/// Whether the session runs here, and its chats.
async fn chats(core: &Core, id: &SessionId) -> Result<(bool, Vec<Thread>), StillRunning> {
    let id = id.clone();
    core.store
        .call(move |db| Ok((sessions::runs_here(db, &id)?, threads::list(db, &id)?)))
        .await
        .map_err(|err| {
            tracing::error!("reading a session's chats failed: {err:#}");
            still_running("Feresa could not read this session's chats.")
        })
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
