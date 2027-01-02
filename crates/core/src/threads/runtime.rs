mod clock;
mod held;
mod queue;
mod rewind;
mod sleep;

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use feresa_agents::claude::map::newest_of_family;
use feresa_agents::claude::{Position, SpawnTag};
use feresa_agents::driver::{Output, reattach};
use feresa_agents::host::{ChildInfo, ChildKey, tape_path};
use feresa_agents::{
    AgentDriver, ChildLink, Exit, HookAnswer, HookAsk, HookPoint, Input, McpLaunch, Reattach,
    Reattached, Running, ThreadStart,
};
use feresa_helper_protocol::read_tape;
use feresa_protocol::{
    AgentKind, AlertKind, BackgroundTask, Compacted, ContextReport, Decision, Empty,
    FileAttachment, HeldCheck, ImageInput, Item, ItemBody, ItemId, McpServer, NoticeKind,
    OnSessionChanged, OnThreadAlert, OnThreadChanged, OnThreadEvent, ProjectId, ReadMark, RpcError,
    SessionId, SlashCommand, StepStatus, TaskKind, ThreadAlert, ThreadEvent, ThreadEventData,
    ThreadId, ThreadMeta, ThreadSendResult, ThreadSnapshot, ThreadState, ThreadStatus, ToolKind,
    ToolResult, ToolStep, TurnId, TurnOutcome, UPDATING, WakeUp,
};
use rusqlite::Connection;
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;
use tokio::task::{AbortHandle, JoinHandle, JoinSet};
use tokio::time::Instant;

use super::agents::Listed;
use super::for_good;
use super::notices;
use super::policy::{DEFAULT_TAIL, Idle, MAX_PAGE, MAX_RESUMES};
use super::steps::Steps;
use super::store::{self as thread_store, AgentPoint, Loaded, Storage};
use super::waits;
use super::{Act, Answer, CUT_OFF_ID, Command, Lifted, Reply, Scope, Watched, lock};
use crate::claude_update::{HOLD_MAX, Hold, newer};
use crate::events::{Conn, ConnId, event_frame};
use crate::handlers::{images, sessions as session_handlers};
use crate::live::Owner;
use crate::load::warn::Told;
use crate::local_issues;
use crate::made::ENTER_WORKTREE;
use crate::moves::exchange::gone;
use crate::outside::Held;
use crate::patience::at_most;
use crate::prefs::{self, Catalog};
use crate::programs::{Earlier, OnEnd};
use crate::router::{
    agent_busy, agent_missing, conflict, internal, no_such_chat, not_found, unavailable,
};
use crate::store::outside::Pull;
use crate::store::threads::{self, ThreadChange, Waits};
use crate::store::{landings, new_id, now_ms, sessions};
use crate::titles;
use crate::works_in::{self, Step};
use crate::{Core, areas, guard, made, moves, outside, runs, trips};

const TITLE_CHARS: usize = 60;
const ALERT_CHARS: usize = 120;
/// Claude Code drops a repeating wake-up by itself after as long.
const REPEATS_FOR: Duration = Duration::from_hours(30 * 24);
/// How long a killed agent gets to report its exit; the driver waits for its whole tree first.
const KILL_WAIT: Duration = Duration::from_secs(5);
/// How long after background work has ended the agent may still start the turn that reports it.
/// Claude Code does within 100 ms on a PC with room, and has taken 19 s to get to a message.
const REPORT_WAIT: Duration = Duration::from_secs(60);
/// How long a handed-over agent's driver gets to stop.
const DETACH_WAIT: Duration = Duration::from_secs(5);
/// How long an agent that has messages left gets to exit as the core stops.
const QUIT_WAIT: Duration = Duration::from_secs(2);

struct Agent {
    input: mpsc::Sender<Input>,
    output: mpsc::Receiver<Output>,
    listed: Option<Listed>,
    /// The version of Claude Code it runs, as it said when it started.
    version: Option<String>,
    /// Outputs past the last mark have been applied: a save now would hold more than its
    /// position says, so it waits for the mark.
    unmarked: bool,
}

/// A subagent's work is one step of the main agent's.
fn held(steps: &mut Steps, servers: &[McpServer], ask: &HookAsk) -> Option<String> {
    let of_main = ask.agent_id.is_none();
    let text = of_main.then(|| steps.hold(servers, std::time::Instant::now()))??;
    Some(text.to_owned())
}

/// Has the owner decide on what is held, if anything, and keeps what it is until they do.
fn asks_owner(held_calls: &mut Vec<Held>, held: Option<Held>) -> HookAnswer {
    let Some(held) = held else {
        return HookAnswer::Nothing;
    };
    let why = held.why.clone();
    held_calls.push(held);
    HookAnswer::Ask(why)
}

/// Why another server's tool must not run the commands it is given, or what the owner has to
/// decide on them.
async fn judged_elsewhere(
    core: &Core,
    id: &SessionId,
    ask: &HookAsk,
) -> Result<Option<Held>, String> {
    let commands = guard::commands_in(ask);
    let judged = async {
        if let Some(reason) = guard::refuses(core, id, &commands).await {
            tracing::info!(
                tool = ask.tool,
                reason,
                "another server's command was refused"
            );
            return Err(reason);
        }
        Ok(outside::holds(core, id, &commands).await)
    };
    let judged = tokio::time::timeout(JUDGED, judged).await;
    judged.unwrap_or_else(|_| Err(TOO_LONG.to_owned()))
}

/// Claude Code waits 30 s for a word on a call, and blocks it without saying why.
const JUDGED: Duration = at_most(26);
const TOO_SLOW: &str = "Feresa could not look at this command in time, as GitHub or this PC is slow, so it did not run. Make this call again.";
const TOO_LONG: &str = "Feresa could not look at all commands of this call in time, so none ran. Give it fewer commands at once.";

const NO_NAME: &str = "Feresa held this command; nothing is wrong with it. The owner sees what runs in the background by its description, and it has none. Make this call again with one: what the command is for, in a few plain words without command or file names, such as \"Waiting for the checks on GitHub\".";

/// What to refuse a command with that would run on under no name but its code.
fn unnamed(ask: &HookAsk) -> Option<String> {
    let name = ask.input["description"].as_str().unwrap_or_default();
    let runs_on = ask.input["run_in_background"] == true;
    (runs_on && name.trim().is_empty()).then(|| NO_NAME.to_owned())
}

/// Why an agent was not started.
enum NotStarted {
    /// The session does not run on this device.
    NotHere(RpcError),
    /// The core stops before the start could be made.
    Stopping(RpcError),
    Failed(RpcError),
}

impl From<NotStarted> for RpcError {
    fn from(err: NotStarted) -> RpcError {
        match err {
            NotStarted::NotHere(err) | NotStarted::Stopping(err) | NotStarted::Failed(err) => err,
        }
    }
}

/// How a turn was cut off.
#[derive(Clone, Copy)]
pub(super) enum Cut<'a> {
    Died(Option<&'a Exit>),
    CoreClosed,
    /// A core update left the agent running, and this core could not take it over.
    Updated,
    Lifted(Lifted),
    /// The agent never started on a message it was given, and was ended for it.
    PassedOver,
}

impl<'a> Cut<'a> {
    pub(super) fn exit(self) -> Option<&'a Exit> {
        match self {
            Cut::Died(exit) => exit,
            _ => None,
        }
    }
}

/// What the agent is at. A message is the chat's to give (`queued`, not in `unread`), the agent's
/// (`unread`), or one the agent has started on, which its conversation has.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Work {
    None,
    /// To start on this message. A turn that started is no answer to it: the Claude driver starts
    /// one the moment it is given a message.
    Asked(ItemId),
    /// To carry on a cut-off turn, which it has not started on yet, with the message that turn had
    /// said nothing to.
    CarryOn(Option<ItemId>),
    /// In a turn, with the message it has said nothing to yet.
    Turn(Option<ItemId>),
    /// At what the owner stopped, until the turn's end says that it is over.
    Stopped(Halted),
}

/// What the agent was at as the owner stopped it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Halted {
    /// Asked to start on this message.
    Before(ItemId),
    Turn,
    /// Asked to carry a turn on.
    CarryOn,
}

struct ThreadTask {
    core: Arc<Core>,
    id: ThreadId,
    session_id: SessionId,
    project_id: ProjectId,
    kind: AgentKind,
    workdir: String,
    agent_session_id: Option<String>,
    state: ThreadState,
    storage: Storage,
    subscribers: HashMap<ConnId, Conn>,
    /// Get every event as subscribers do, without the chat counting as looked at.
    watchers: HashMap<ConnId, Conn>,
    agent: Option<Agent>,
    work: Work,
    /// The last turn ended failed and without usage, which is how a driver closes a turn
    /// whose program died. If the exit follows before a status or a new turn, `work` was cut off.
    cut_off: bool,
    turn: Option<TurnId>,
    /// The messages on their way to the agent, or given to it, that it has not started on, oldest
    /// first. They are lost with the agent, so whatever ends it takes them back.
    unread: Vec<ItemId>,
    /// Since when the agent has had messages, nothing else to do, and nothing to say.
    unread_since: Option<Instant>,
    /// The message an agent was ended for not starting on.
    passed_over: Option<ItemId>,
    /// The agent did not take a queued message; when to offer it again.
    clogged: Option<Instant>,
    /// The queued message open to change, and the connection it is open through. It is not given
    /// to the agent meanwhile, nor are those behind it.
    editing: Option<(ConnId, ItemId)>,
    /// The message that what the agent has to know of a move went along with.
    noted: Option<ItemId>,
    resumes: u32,
    /// The turn this failed thread gave up on was cut off, and Retry carries it on.
    resumable: bool,
    idle_since: Option<Instant>,
    /// Until when the agent may start a turn by itself to report background work that has ended.
    reports_until: Option<Instant>,
    /// The commands in the background that turned out to be servers, by task.
    servers: HashSet<String>,
    /// Those that kept a port open when last looked at, by their calls, and when to look again.
    listened: HashSet<ItemId>,
    look_at: Option<Instant>,
    /// When the next wake-up that has not come is given up.
    missed_at: Option<Instant>,
    /// The chat was saved with work running in the background.
    left_in_background: bool,
    told: Told,
    /// The agent's last context report, kept while the thread is loaded.
    context: Option<ContextReport>,
    /// Waiting for the running agent's context report, each until its deadline.
    context_waiting: Vec<(Instant, Reply<ContextReport>)>,
    /// The session did not run on this device when last looked: no agent runs, and a turn stored
    /// as under way is left to whichever device runs it next.
    asleep: bool,
    /// Set once the task is to end: what it answers whatever is still queued.
    over: Option<RpcError>,
    /// The host child the agent this chat ran last runs as, when its driver runs one; such a
    /// driver marks its outputs. Kept after the agent goes so the save that covers its exit lets
    /// the host forget it.
    link: Option<ChildLink>,
    /// How far into that child's records the outputs applied to the chat reach.
    position: Position,
    save_waiting: bool,
    /// What the load monitor knows of this chat: whether it works, and its agent's process.
    at_work: Option<Option<u32>>,
    steps: Steps,
    /// The commands that wait for the owner.
    held_calls: Vec<Held>,
    /// The separate Claudes that read them, each by its card.
    checking: JoinSet<(ItemId, HeldCheck)>,
    checks: HashMap<ItemId, AbortHandle>,
    /// The agent's process whose programs are followed.
    followed: Option<u32>,
    /// Copies of the files at a message, made one after the other; and that they take too long here.
    taking: JoinSet<()>,
    one_point: Arc<tokio::sync::Mutex<()>>,
    no_points: Arc<AtomicBool>,
    /// The agent's tools that wait for them.
    held_asks: Vec<HookAsk>,
    left_running: trips::LeftRunning,
}

impl Drop for ThreadTask {
    fn drop(&mut self) {
        if self.at_work.is_some() {
            self.core.load.not_working(&self.id);
        }
        self.core.commands.forget(&self.id);
    }
}

pub(super) async fn run(
    core: Arc<Core>,
    id: ThreadId,
    generation: u64,
    mut commands: mpsc::UnboundedReceiver<Command>,
) {
    let loaded = thread_store::load(&core, &id).await;
    let loaded = loaded.map_err(|err| internal(err.context("loading a chat")));
    let loaded = match loaded.and_then(|loaded| loaded.ok_or_else(no_such_chat)) {
        Ok(loaded) => loaded,
        Err(err) => return refuse(&core, &id, generation, commands, err),
    };
    let stored_agent = loaded.stored.agent.clone();
    let here = loaded.session.place.is_here();
    let mut task = ThreadTask::new(core.clone(), loaded);
    let chat = id.clone();
    let told = core.store.call(move |db| prefs::told(db, &chat)).await;
    let told = task.logged("reading when the chat was warned", told);
    task.told = told.unwrap_or_default();
    if here {
        task.recover(stored_agent).await;
    } else {
        task.stay_asleep().await;
    }
    task.tell_monitor();
    loop {
        let due = task.storage.due;
        let context_due = task.context_due();
        let clogged = task.clogged;
        let reports = task.reports_until;
        let overdue = task.unread_due();
        let look_at = task.look_at;
        let missed_at = task.missed_at;
        tokio::select! {
            command = commands.recv() => match command {
                Some(command) => task.command(command).await,
                None => {
                    task.close_down().await;
                    return;
                }
            },
            output = next_output(&mut task.agent) => task.output(output).await,
            () = until(due) => {
                task.save().await;
            }
            () = until(context_due) => task.context_overdue(),
            () = until(clogged) => task.pass_waiting().await,
            () = until(reports) => task.reports_until = None,
            () = until(overdue) => task.passed_over().await,
            () = until(look_at) => task.look_for_servers().await,
            () = until(missed_at) => task.wake_up_missed().await,
            Some(_) = task.taking.join_next() => task.copied().await,
            Some(done) = task.checking.join_next() => task.checked(done).await,
        }
        task.tell_monitor();
        // Whatever is still queued is answered, so a caller never has to guess whether its
        // command ran.
        if let Some(err) = task.over.take() {
            return refuse(&core, &id, generation, commands, err);
        }
        if task.on_old_program() {
            task.restart_on_new_program().await;
        }
        if task.unloadable() {
            task.save().await;
            if core.threads.unload(&id, generation, &commands) {
                return;
            }
        }
    }
}

/// Answers every waiting command with `err` once the thread cannot be loaded.
fn refuse(
    core: &Core,
    id: &ThreadId,
    generation: u64,
    mut commands: mpsc::UnboundedReceiver<Command>,
    err: RpcError,
) {
    core.threads.unloaded(id, generation);
    commands.close();
    while let Ok(command) = commands.try_recv() {
        command.refuse(err.clone());
    }
}

async fn next_output(agent: &mut Option<Agent>) -> Option<Output> {
    match agent {
        Some(agent) => agent.output.recv().await,
        None => std::future::pending().await,
    }
}

fn names<'a>(tasks: impl Iterator<Item = &'a BackgroundTask>) -> Vec<String> {
    tasks.map(|task| task.name.clone()).collect()
}

async fn until(due: Option<Instant>) {
    match due {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

impl ThreadTask {
    fn new(core: Arc<Core>, loaded: Loaded) -> ThreadTask {
        let Loaded {
            thread,
            session,
            stored,
            resumable,
        } = loaded;
        let state = ThreadState {
            seq: stored.seq,
            items: stored.items,
            status: thread.status,
            meta: stored.meta,
        };
        let known = state.meta.background_tasks.iter();
        let servers = known.filter(|task| task.for_good);
        let servers = servers.map(|task| task.id.clone()).collect();
        ThreadTask {
            core,
            id: thread.id,
            session_id: session.id,
            project_id: session.project_id,
            kind: thread.agent,
            workdir: session.workdir,
            agent_session_id: thread.agent_session_id,
            storage: Storage::new(&state, stored.agent),
            state,
            subscribers: HashMap::new(),
            watchers: HashMap::new(),
            agent: None,
            work: Work::None,
            cut_off: false,
            turn: None,
            unread: Vec::new(),
            unread_since: None,
            passed_over: None,
            clogged: None,
            editing: None,
            noted: None,
            resumes: 0,
            resumable,
            idle_since: None,
            reports_until: None,
            servers,
            listened: HashSet::new(),
            look_at: None,
            missed_at: None,
            left_in_background: stored.in_background,
            told: Told::default(),
            context: None,
            context_waiting: Vec::new(),
            asleep: false,
            over: None,
            link: None,
            position: Position::default(),
            save_waiting: false,
            at_work: None,
            steps: Steps::default(),
            held_calls: Vec::new(),
            checking: JoinSet::new(),
            checks: HashMap::new(),
            followed: None,
            taking: JoinSet::new(),
            one_point: Arc::default(),
            no_points: Arc::default(),
            held_asks: Vec::new(),
            left_running: trips::LeftRunning::default(),
        }
    }

    /// What runs in the background.
    fn tasks_running(&self) -> impl Iterator<Item = &BackgroundTask> {
        let tasks = self.state.meta.background_tasks.iter();
        tasks.filter(|task| task.ended.is_none())
    }

    fn commands_running(&self) -> Vec<Earlier> {
        let in_background = |id: &ItemId| {
            self.tasks_running()
                .any(|it| it.item_id.as_ref() == Some(id))
        };
        let commands = self.state.items.iter().filter_map(|item| {
            let ItemBody::ToolStep(step) = &item.body else {
                return None;
            };
            let runs = step.status == StepStatus::Running || in_background(&item.id);
            let text = |field: &str| Some(step.input.get(field)?.as_str()?.to_owned());
            (runs && step.kind == ToolKind::Command).then_some(())?;
            Some(Earlier {
                call: item.id.clone(),
                command: text("command")?,
                description: text("description"),
            })
        });
        commands.collect()
    }

    /// A chat works while its turn runs, and while a command or an agent of it runs in the
    /// background.
    fn tell_monitor(&mut self) {
        let works = self.agent.is_some() && (self.busy() || self.tasks_running().next().is_some());
        let pid = self.link.as_ref().map(|link| link.pid);
        // Between turns too, so that nothing it starts is missed.
        if let Some(agent) = pid.filter(|_| self.agent.is_some() && pid != self.followed) {
            self.followed = pid;
            let earlier = self.commands_running();
            let (core, project) = (Arc::downgrade(&self.core), self.project_id.clone());
            let runtime = Handle::current();
            let on_end: OnEnd = Box::new(move |ran| {
                if let Some(core) = core.upgrade() {
                    runtime.spawn(runs::learn(core, project.clone(), ran));
                }
            });
            self.core.programs.follow(
                &self.id,
                &self.session_id,
                agent,
                &self.workdir,
                &earlier,
                on_end,
            );
        }
        let now = works.then_some(pid);
        if now == self.at_work {
            return;
        }
        match now {
            Some(_) => {
                let family = self.core.programs.family(&self.id);
                self.core.load.working(&self.id, &self.session_id, family);
            }
            None => self.core.load.not_working(&self.id),
        }
        self.at_work = now;
    }

    /// An agent the host still runs for this chat is taken over. Otherwise no agent outlived
    /// the core: prompts left waiting cannot be answered any more, and a turn that was running
    /// when the core stopped carries on.
    async fn recover(&mut self, stored: AgentPoint) {
        let live = lock(&self.core.live)
            .as_ref()
            .and_then(|live| live.chats.get(&self.id).cloned());
        let lifted = self.core.threads.lifted(&self.id);
        let cut = match live {
            Some((info, tag)) => {
                let alive = info.alive;
                if self.reattach(info, tag, stored).await {
                    return;
                }
                if alive {
                    self.core.not_taken_back();
                }
                Cut::Updated
            }
            None => {
                if stored.is_some() && threads::UNDER_WAY.contains(&self.state.status) {
                    self.core.not_taken_back();
                }
                lifted.map_or(Cut::CoreClosed, Cut::Lifted)
            }
        };
        self.pick_up(cut).await;
    }

    /// Nothing the chat shows as going on outlived its agent; a turn that was under way carries
    /// on.
    async fn pick_up(&mut self, cut: Cut<'_>) {
        self.show_given().await;
        let status = self.state.status;
        let was_left = std::mem::take(&mut self.left_in_background);
        let lost = if was_left {
            self.in_background()
        } else {
            Vec::new()
        };
        self.agent_state_ended().await;
        if !threads::in_a_turn(status, &self.state.items) {
            if status != ThreadStatus::Failed {
                self.set_status(ThreadStatus::Idle).await;
            }
            let why = notices::why_cut_off(self.name(), cut);
            return self.tell_cut_off(&why, lost).await;
        }
        // An agent that is only starting has no turn yet.
        let turn = status != ThreadStatus::Starting;
        let has_session = self.agent_session_id.is_some();
        if !turn || !has_session {
            self.put_back_last(turn).await;
        }
        let unanswered = self.unanswered();
        self.carry_on(cut, turn, unanswered).await;
    }

    /// Rebuilds the agent a previous core left running from its child's records, and carries
    /// on with it; false once it could not be, and the child has been ended.
    async fn reattach(&mut self, info: ChildInfo, tag: SpawnTag, stored: AgentPoint) -> bool {
        let key = ChildKey(info.key.clone());
        let tape = tape_path(&self.core.config.tapes_dir(), &key);
        let Some((_, saved)) = stored.filter(|(saved_key, _)| *saved_key == info.key) else {
            tracing::warn!(thread = %self.id.0, %key, "the agent left running is not the one this chat saved; ending it");
            return self.end_left_agent(&tape).await;
        };
        let read = {
            let tape = tape.clone();
            tokio::task::spawn_blocking(move || read_tape(&tape)).await
        };
        let records = match read {
            Ok(Ok(read)) if read.key == info.key => read.records,
            Ok(Ok(_)) => {
                tracing::warn!(thread = %self.id.0, %key, "the agent's tape belongs to another child; ending it");
                return self.end_left_agent(&tape).await;
            }
            Ok(Err(err)) => {
                tracing::warn!(thread = %self.id.0, %key, %err, "the agent's tape cannot be read; ending it");
                return self.end_left_agent(&tape).await;
            }
            Err(err) => {
                tracing::error!(thread = %self.id.0, %key, "reading the agent's tape failed: {err}");
                return self.end_left_agent(&tape).await;
            }
        };
        let from_seq = records.last().map_or(0, |record| record.seq) + 1;
        let child = match self.core.host.attach(&key, from_seq).await {
            Ok(child) => child,
            Err(err) => {
                tracing::warn!(thread = %self.id.0, %key, %err, "cannot take over the agent left running");
                if err.kind() == io::ErrorKind::NotFound {
                    self.core.no_longer_left(&info.key);
                }
                return false;
            }
        };
        let control = child.control.clone();
        let resumed = tag.start.continue_interrupted;
        self.steps = Steps::of(&tag.start);
        let agent = Reattach {
            child,
            tag,
            tape: records,
            saved,
            last_seq: info.last_seq,
        };
        // Not looked for when there is none yet: only a start needs the program.
        let reattached = match self.core.config.drivers.get(self.kind) {
            Some(driver) => driver.reattach(agent).await,
            None => reattach(self.kind, self.core.host.clone(), agent).await,
        };
        let Reattached {
            running,
            silent,
            given,
        } = match reattached {
            Ok(reattached) => reattached,
            Err(failure) => {
                tracing::warn!(thread = %self.id.0, %key, %failure, "the agent left running cannot be rebuilt");
                // The driver has killed it; none of its records are wanted any more.
                let exited = tokio::time::timeout(KILL_WAIT, control.exited()).await;
                control.saved(u64::MAX);
                remove_tape(&tape);
                if exited.is_ok() {
                    self.core.no_longer_left(&info.key);
                }
                return false;
            }
        };
        let version = silent.iter().rev().find_map(|output| match output {
            Output::Program(version) => Some(version.clone()),
            _ => None,
        });
        let commands = silent.iter().rev().find_map(|output| match output {
            Output::Commands(commands) => Some(commands.clone()),
            _ => None,
        });
        let listed_commands = commands.is_some();
        if let Some(commands) = commands {
            // Other chats may have had newer ones since.
            self.remember_commands(commands, true).await;
        }
        if resumed {
            self.work = Work::CarryOn(None);
        }
        self.recall_held().await;
        for output in silent {
            self.silent(output).await;
        }
        if self.work == Work::CarryOn(None) {
            self.work = Work::None;
        }
        self.taken_over(given).await;
        self.set_agent(running, version, saved);
        self.core.no_longer_left(&info.key);
        self.restore_background().await;
        if listed_commands && self.carrying_on() {
            self.nothing_to_carry_on().await;
        } else {
            self.pass_waiting().await;
        }
        if self.remote_control_on() {
            // The window has no switch for it, so an agent taken over with it on would keep it on.
            if let Err(err) = self.pass(Input::RemoteControl { enabled: false }) {
                tracing::warn!("Remote Control stays on: {}", err.message);
            }
        }
        self.check_held().await;
        // Timers from the old core start again from zero.
        self.set_idle(true);
        true
    }

    /// Ends the agent left running, which this chat will not take over, and waits for its exit.
    async fn end_left_agent(&self, tape: &Path) -> bool {
        if self.core.end_left(&Owner::Chat(self.id.clone())).await {
            remove_tape(tape);
        }
        false
    }

    /// An output the saved chat already shows: it sets only the task's own state.
    async fn silent(&mut self, output: Output) {
        match output {
            Output::Event(ThreadEvent::TurnStarted { turn_id }) => {
                self.turn = Some(turn_id);
                self.work = match self.work {
                    Work::Stopped(Halted::CarryOn) => Work::Stopped(Halted::Turn),
                    _ => Work::Turn(None),
                };
                self.cut_off = false;
            }
            Output::Event(ThreadEvent::TurnEnded { outcome, usage, .. }) => {
                self.turn = None;
                self.cut_off = outcome == TurnOutcome::Failed && usage.is_none();
                if !self.cut_off {
                    self.work = Work::None;
                }
            }
            Output::Event(ThreadEvent::Status { .. }) => {
                if std::mem::take(&mut self.cut_off) {
                    self.work = Work::None;
                }
            }
            Output::Taken(id) => {
                self.steps.message();
                self.started_on(&id);
            }
            Output::Event(ThreadEvent::Upsert { item }) => self.steps.saw(&item),
            Output::Stopped(None) => self.stopped(None).await,
            Output::Stopped(Some(id)) => self.work = Work::Stopped(Halted::Before(id)),
            Output::Commands(_) if self.carrying_on() => self.work = Work::None,
            Output::AgentSession(id) => self.remember_session(Some(id)).await,
            Output::Context(report) => {
                if report.is_some() {
                    self.context = report;
                }
            }
            Output::Event(_)
            | Output::Dropped(_)
            | Output::Mark(_)
            | Output::Exited(_)
            | Output::Program(_)
            | Output::Commands(_)
            | Output::Hook(_) => {}
        }
    }

    fn item(&self, id: &ItemId) -> Option<&Item> {
        self.state.items.iter().rfind(|item| item.id == *id)
    }

    fn unloadable(&self) -> bool {
        self.subscribers.is_empty()
            && self.watchers.is_empty()
            && self.agent.is_none()
            && !self.busy()
            && !self.being_edited()
            && self.taking.is_empty()
    }

    fn busy(&self) -> bool {
        self.work != Work::None
    }

    /// In a turn that is carried on should the agent end now.
    fn mid_turn(&self) -> bool {
        matches!(self.work, Work::Turn(_) | Work::CarryOn(_))
    }

    /// Started to carry a turn on that has not started yet, stopped or not.
    fn carrying_on(&self) -> bool {
        matches!(self.work, Work::CarryOn(_) | Work::Stopped(Halted::CarryOn))
    }

    async fn command(&mut self, command: Command) {
        let works = command.works();
        let reads = matches!(
            command,
            Command::Open { .. }
                | Command::Watch { .. }
                | Command::Items { .. }
                | Command::Cards { .. }
        );
        loop {
            if works || (self.asleep && reads) {
                match self.not_here().await {
                    Ok(Some(refused)) if works => return command.refuse(refused),
                    Ok(Some(_)) => {}
                    Ok(None) => {
                        if self.asleep {
                            if let Err(err) = self.wake().await {
                                return command.refuse(err);
                            }
                            let lifted = self.core.threads.lifted(&self.id);
                            let lifted = lifted.unwrap_or(Lifted::Unlocked);
                            self.pick_up(Cut::Lifted(lifted)).await;
                        }
                    }
                    Err(err) if works && self.asleep => return command.refuse(err),
                    // Whatever reaches the agent still does, a stop above all; a start asks again.
                    Err(_) => {}
                }
            }
            // Not as the chat loads: the command it loads for may be the stop.
            if (works || reads) && !self.asleep && self.agent.is_none() {
                if matches!(command, Command::Act { act: Act::Stop, .. }) {
                    self.take_back_held().await;
                } else {
                    self.send_held_back().await;
                }
            }
            // Either start can wait long enough for the session to be locked again.
            if !(works && self.asleep) {
                break;
            }
        }
        match command {
            Command::Open { conn, tail, reply } => {
                let _ = reply.send(self.open(conn, tail).await);
            }
            Command::Watch {
                conn,
                wanted,
                reply,
            } => {
                self.watchers.insert(conn.id(), conn);
                let items = self.state.items.iter().filter(|item| wanted(item));
                let _ = reply.send(Ok(Watched {
                    seq: self.state.seq,
                    items: items.cloned().collect(),
                    old_steps: self.steps.are_old(),
                    waits_for: names(self.state.meta.commands_waited_for()),
                }));
            }
            Command::Unsubscribe { conn } => {
                self.subscribers.remove(&conn);
                self.watchers.remove(&conn);
            }
            Command::Disconnected { conn } => {
                self.subscribers.remove(&conn);
                self.watchers.remove(&conn);
                self.no_longer_editing(conn).await;
            }
            Command::Items {
                start,
                limit,
                reply,
            } => {
                let _ = reply.send(Ok(self.items(start, limit)));
            }
            Command::Cards { reply } => {
                let _ = reply.send(Ok(self.cards()));
            }
            Command::Send {
                id,
                text,
                images,
                mentions,
                attachments,
                reply,
            } => {
                if let Some(item_id) = id.clone().filter(|id| self.item(id).is_some()) {
                    let _ = reply.send(Ok(ThreadSendResult { item_id }));
                    return;
                }
                self.stays_for_the_owner().await;
                let given = id.is_some();
                let id = id.unwrap_or_else(|| ItemId(new_id()));
                let sent = self.send(id, text, images, mentions, attachments).await;
                if given && sent.is_ok() {
                    // Whoever sent it lets go of it now, and may ask again after a crash.
                    self.save().await;
                }
                let _ = reply.send(sent);
            }
            Command::ReadSoFar => self.read_so_far().await,
            Command::Act { act, reply } => {
                let _ = reply.send(self.act(act).await);
            }
            Command::RewindCheck { item_id, reply } => {
                let _ = reply.send(self.rewind_check(&item_id).await);
            }
            Command::ForkPoint { item_id, reply } => {
                let _ = reply.send(self.fork_point(&item_id).await);
            }
            Command::Context { reply } => {
                if self.agent.is_none() || self.pass(Input::ContextUsage).is_err() {
                    let _ = reply.send(Ok(self.context_report()));
                } else {
                    let due = Instant::now() + self.core.config.policy.context_timeout;
                    self.context_waiting.push((due, reply));
                }
            }
            Command::DropAgent { since } => {
                self.settle().await;
                if !self.busy() && self.idle_since == Some(since) {
                    let lost = self.in_background();
                    if !lost.is_empty() {
                        self.kill_agent().await;
                    }
                    self.drop_agent().await;
                    let why = notices::why_let_go(self.name());
                    self.tell_cut_off(&why, lost).await;
                }
            }
            // The loop that ran this command looks for an agent on the old program.
            Command::ProgramChanged => {}
            Command::Forget { scope, done } => {
                let mine = match scope {
                    Scope::Session(id) => id == self.session_id,
                    Scope::Project(id) => id == self.project_id,
                };
                if mine {
                    self.over = Some(no_such_chat());
                    self.taking.shutdown().await;
                    self.kill_agent().await;
                }
                let _ = done.send(());
            }
            Command::Shutdown { done } => {
                self.close_down().await;
                self.over = Some(unavailable("Feresa is stopping."));
                let _ = done.send(());
            }
            Command::Handover { done } => {
                self.hand_over().await;
                self.over = Some(unavailable(UPDATING));
                let _ = done.send(());
            }
            Command::Doing { reply } => {
                let _ = reply.send(self.doing());
            }
            Command::Freeze { done } => {
                // A freeze that gave up waiting may have been undone since.
                if !done.is_closed() && matches!(self.not_here().await, Ok(Some(_))) {
                    let saved = self.freeze().await;
                    let _ = done.send(saved);
                }
            }
            Command::Say { body, reply } => {
                self.show(body.as_ref().clone()).await;
                if let ItemBody::Notice { kind, text, .. } = *body
                    && kind == NoticeKind::Error
                {
                    self.alert(AlertKind::Failed, None, text).await;
                }
                self.save().await;
                let _ = reply.send(Ok(Empty {}));
            }
        }
    }

    async fn act(&mut self, act: Act) -> Result<Empty, RpcError> {
        match act {
            Act::Prewarm => self.prewarm().await,
            Act::Retry => self.retry().await,
            Act::Rewind(to) => self.rewind(&to.item_id, to.files, &to.losing).await,
            Act::RewindUndo => self.rewind_undo().await,
            Act::Stop => {
                self.core.work_throughs.owner_stopped(&self.id);
                if let Some(agent) = &self.agent {
                    let ended = agent.input.is_closed();
                    let passed = self.pass(Input::Stop);
                    if passed.is_err() && !ended {
                        return passed;
                    }
                    self.stop_work().await;
                }
                Ok(Empty {})
            }
            Act::Queue(item_id, change) => self.change_queue(item_id, change).await,
            Act::StopTask(task_id) => self.stop_task(task_id),
            Act::SetModel { model, effort } => {
                let (picked, picked_effort) = (model.clone(), effort.clone());
                if self.agent.is_some() {
                    self.pass(Input::SetModel { model, effort })?;
                } else {
                    // Kept for the next start.
                    self.set_meta(|meta| {
                        meta.model = Some(model);
                        if effort.is_some() {
                            meta.effort = effort;
                        }
                    })
                    .await;
                }
                self.remember_pick(move |db| prefs::pick_model(db, picked, picked_effort))
                    .await;
                Ok(Empty {})
            }
            Act::SetMode(mode) => {
                let picked = mode.clone();
                if self.agent.is_some() {
                    self.pass(Input::SetMode { mode })?;
                } else {
                    self.set_meta(|meta| meta.mode = Some(mode)).await;
                }
                self.remember_pick(move |db| prefs::pick_mode(db, picked))
                    .await;
                Ok(Empty {})
            }
            Act::RemoteControl(enabled) => self.remote_control(enabled).await,
            Act::CheckAgain(item_id) => self.check_again(&item_id).await,
            Act::Answer(item_id, answer) => {
                let code = self.code_allowed(&item_id, &answer);
                let answered = self.answer(item_id, answer);
                if answered.is_ok() && !code.is_empty() {
                    outside::code::allow(&self.core, &self.session_id, code).await;
                }
                answered
            }
        }
    }

    async fn output(&mut self, output: Option<Output>) {
        if let Some(agent) = self.agent.as_mut().filter(|_| self.link.is_some())
            && !matches!(output, None | Some(Output::Mark(_) | Output::Exited(_)))
        {
            agent.unmarked = true;
        }
        match output {
            Some(Output::Event(event)) => {
                self.unread_since = None;
                self.driver_event(event).await;
            }
            Some(Output::AgentSession(id)) => self.remember_session(Some(id)).await,
            Some(Output::Taken(item_id)) => {
                self.steps.message();
                // `finish_session` may have run after the message was sent.
                self.no_longer_safe().await;
                self.taken(&item_id).await;
            }
            Some(Output::Dropped(item_id)) => self.dropped(&item_id).await,
            Some(Output::Stopped(message)) => self.stopped(message).await,
            Some(Output::Context(report)) => {
                if report.is_some() {
                    self.context = report;
                }
                self.answer_context_waiting();
            }
            Some(Output::Exited(exit)) => self.agent_gone(Some(exit)).await,
            Some(Output::Mark(position)) => self.marked(position).await,
            Some(Output::Program(version)) => {
                if let Some(agent) = &mut self.agent {
                    agent.version = Some(version);
                }
            }
            Some(Output::Commands(commands)) => {
                self.remember_commands(commands, false).await;
                // Claude Code starts on the turn it carries on before it lists them, so without
                // one it has none.
                if self.carrying_on() {
                    self.nothing_to_carry_on().await;
                }
            }
            Some(Output::Hook(ask)) => self.hook(ask).await,
            None => self.agent_gone(None).await,
        }
    }

    async fn hook(&mut self, ask: HookAsk) {
        if matches!(
            ask.point,
            HookPoint::BeforeShell | HookPoint::BeforeWork | HookPoint::BeforeOther
        ) && !self.taking.is_empty()
        {
            return self.held_asks.push(ask);
        }
        let told_before = self.told.clone();
        let (core, workdir) = (self.core.clone(), &self.workdir);
        let mut warning = None;
        let answer = match ask.point {
            HookPoint::AfterTool | HookPoint::AfterFailure => {
                core.commands.end(&core, &self.id, workdir, &ask).await;
                // One that failed at once can be over before its call is answered.
                let over = ask.call.as_ref().filter(|call| {
                    self.state.meta.background_tasks.iter().any(|task| {
                        task.ended.is_some()
                            && task.item_id.as_ref().is_some_and(|it| it.0 == **call)
                    })
                });
                if let Some(call) = over {
                    let session = &self.session_id;
                    core.commands.ended(&core, session, &self.id, call).await;
                }
                if let ("Agent" | "Task", Some(agent)) =
                    (ask.tool.as_str(), ask.output["agentId"].as_str())
                {
                    made::agents::record(&core, &self.session_id, workdir, agent).await;
                }
                core.programs.answered(&self.id, &ask);
                outside::code::ended(&core, &self.session_id, &ask).await;
                let chat = trips::Chat {
                    project: &self.project_id,
                    session: &self.session_id,
                    thread: &self.id,
                    workdir,
                };
                let left = &mut self.left_running;
                let known = trips::count(&core, &chat, left, &ask).await;
                if let Some(call) = over {
                    trips::ended(&core, &chat, left, call).await;
                }
                warning = self.load_warning(ask.agent_id.as_deref()).await;
                let closed = core.browser.take_closed(&self.id);
                let reminder = ask.agent_id.is_none().then(|| {
                    let servers = &self.state.meta.mcp_servers;
                    self.steps.remind(servers).map(str::to_owned)
                });
                let told: Vec<String> = closed
                    .into_iter()
                    .chain(known)
                    .chain(warning.clone())
                    .chain(reminder.flatten())
                    .collect();
                match told.is_empty() {
                    true => HookAnswer::Nothing,
                    false => HookAnswer::Tell(told.join("\n\n")),
                }
            }
            HookPoint::BeforeShell => {
                let until = Instant::now() + JUDGED;
                let one = std::slice::from_ref(&ask);
                let refused = guard::refuses(&core, &self.session_id, one);
                let refused = tokio::time::timeout_at(until, refused).await;
                if let Some(reason) = refused.unwrap_or_else(|_| Some(TOO_SLOW.into())) {
                    tracing::info!(thread = %self.id.0, reason, "a command was refused");
                    HookAnswer::Refuse(reason)
                } else if let Some(reason) = unnamed(&ask).or_else(|| waits::too_long(&ask)) {
                    HookAnswer::Refuse(reason)
                } else if let Some(reason) =
                    held(&mut self.steps, &self.state.meta.mcp_servers, &ask)
                {
                    HookAnswer::Refuse(reason)
                } else if let Some(reason) = runs::elsewhere(&core, &self.project_id, &ask).await {
                    tracing::info!(
                        thread = %self.id.0,
                        subagent = ask.agent_id,
                        reason,
                        "a heavy command goes to another device"
                    );
                    HookAnswer::Refuse(reason)
                } else {
                    let held = outside::holds(&core, &self.session_id, one);
                    let held = tokio::time::timeout_at(until, held).await;
                    // Claude Code tells of no end of a Monitor.
                    if ask.tool != "Monitor" {
                        core.commands
                            .begin(&core, &self.session_id, &self.id, workdir, &ask)
                            .await;
                        core.programs.asked(&self.id, &ask);
                    }
                    match held {
                        Ok(held) => asks_owner(&mut self.held_calls, held),
                        Err(_) => HookAnswer::Refuse(TOO_SLOW.into()),
                    }
                }
            }
            HookPoint::AgentStart => {
                if let Some(agent) = &ask.agent_id {
                    made::agents::record(&core, &self.session_id, workdir, agent).await;
                }
                let folders = vec![Path::new(workdir).to_path_buf(), ask.cwd.clone()];
                let here = tokio::task::spawn_blocking(move || areas::projects_in(folders)).await;
                HookAnswer::Tell(areas::for_agents(here.unwrap_or_default()))
            }
            HookPoint::BeforeOther => match judged_elsewhere(&core, &self.session_id, &ask).await {
                Ok(held) => asks_owner(&mut self.held_calls, held),
                Err(reason) => HookAnswer::Refuse(reason),
            },
            HookPoint::BeforeWeb => {
                let url = ask.input["url"].as_str().unwrap_or_default();
                let call = Some(outside::code::call_of(&ask));
                match outside::page_held(&core, &self.session_id, url, call).await {
                    Some(reason) => HookAnswer::Refuse(reason),
                    None => HookAnswer::Nothing,
                }
            }
            HookPoint::BeforeWork => {
                match held(&mut self.steps, &self.state.meta.mcp_servers, &ask) {
                    Some(reason) => HookAnswer::Refuse(reason),
                    None => {
                        if ask.tool == ENTER_WORKTREE {
                            core.commands
                                .begin(&core, &self.session_id, &self.id, workdir, &ask)
                                .await;
                        }
                        HookAnswer::Nothing
                    }
                }
            }
        };
        if matches!(answer, HookAnswer::Refuse(_)) && ask.point != HookPoint::BeforeWork {
            let call = outside::code::call_of(&ask);
            outside::code::never_ran(&core, &self.session_id, call).await;
        }
        // Not every tool is asked about afterwards, such as an edit.
        let answer = match answer {
            HookAnswer::Nothing
                if ask.agent_id.is_none()
                    && matches!(ask.point, HookPoint::BeforeShell | HookPoint::BeforeWork) =>
            {
                let reminder = self.steps.remind(&self.state.meta.mcp_servers);
                reminder.map_or(HookAnswer::Nothing, |text| HookAnswer::Tell(text.into()))
            }
            answer => answer,
        };
        let step = match answer {
            HookAnswer::Refuse(_) => None,
            HookAnswer::Nothing | HookAnswer::Tell(_) | HookAnswer::Ask(_) => Step::of(&ask),
        };
        if matches!(answer, HookAnswer::Ask(_)) {
            self.keep_held().await;
        }
        let input = Input::Hook { id: ask.id, answer };
        if let Err(err) = self.pass(input) {
            tracing::warn!(thread = %self.id.0, err = %err.message, "a hook request went unanswered");
            self.told = told_before;
            return;
        }
        if let Some(step) = step {
            works_in::follow(&core, &self.session_id, step).await;
        }
        let Some(text) = warning else { return };
        tracing::info!(
            thread = %self.id.0,
            subagent = ask.agent_id,
            text,
            "told that the PC is overloaded"
        );
        let (chat, told) = (self.id.clone(), self.told.clone());
        let store = &self.core.store;
        let saved = store.call(move |db| prefs::remember_told(db, &chat, &told));
        self.logged("saving when the chat was warned", saved.await);
    }

    /// What came of a write, or `None` once it is logged that it failed.
    fn logged<T>(&self, what: &str, done: anyhow::Result<T>) -> Option<T> {
        if let Err(err) = &done {
            tracing::error!(thread = %self.id.0, "{what} failed: {err:#}");
        }
        done.ok()
    }

    /// Changes the chat as it is stored, and tells every window.
    async fn change(
        &self,
        what: &str,
        write: impl FnOnce(&mut Connection, &ThreadId) -> anyhow::Result<Option<ThreadChange>>
        + Send
        + 'static,
    ) {
        let id = self.id.clone();
        let changed = self.core.commit(move |db, out| {
            if let Some(change) = write(db, &id)? {
                change.announce(out);
            }
            Ok(())
        });
        self.logged(what, changed.await);
    }

    /// The session works again, so what was found before may not be so any more.
    async fn no_longer_safe(&self) {
        let id = self.session_id.clone();
        let changed = self.core.commit(move |db, out| {
            landings::forget_cards(db, &id)?;
            if let Some(session) = sessions::set_safe_to_remove(db, &id, false)? {
                out.broadcast::<OnSessionChanged>(&session);
            }
            Ok(())
        });
        self.logged(
            "taking back that the session is safe to remove",
            changed.await,
        );
    }

    /// Only for a turn that runs in a session that runs here, so that a warning never makes a
    /// chat work.
    async fn load_warning(&mut self, subagent: Option<&str>) -> Option<String> {
        self.turn.as_ref()?;
        let others = self.core.devices.list().devices.iter().any(|it| it.online);
        let text = self.core.load.warning(&self.id, others)?;
        if !matches!(self.not_here().await, Ok(None)) {
            return None;
        }
        let turn = self.turn.as_ref()?;
        if !self.told.take(now_ms(), &turn.0, subagent) {
            return None;
        }
        Some(text)
    }

    async fn driver_event(&mut self, mut event: ThreadEvent) {
        if let ThreadEvent::Meta { meta } = &mut event {
            self.known_models(meta);
            self.known_last_compaction(meta).await;
            meta.rewound = self.state.meta.rewound;
        }
        if let ThreadEvent::Upsert { item } = &event
            && let ItemBody::Notice {
                compacted: Some(compacted),
                ..
            } = &item.body
        {
            self.remember_compaction(compacted).await;
        }
        if let ThreadEvent::Upsert { item } = &mut event {
            self.name_kept_issues(item).await;
            self.keep_check(item);
        }
        self.answered(&event);
        if let ThreadEvent::Upsert { item } = &event {
            self.steps.saw(item);
            if let ItemBody::ToolStep(step) = &item.body {
                self.step_changed(&item.id, step).await;
            }
        }
        let mut ended = None;
        let started = matches!(event, ThreadEvent::TurnStarted { .. });
        let prompt = match &event {
            ThreadEvent::Upsert { item } if self.item(&item.id).is_none() => {
                prompt_alert(&item.body).map(|(kind, text)| (kind, item.id.clone(), text))
            }
            _ => None,
        };
        let remote_before = self.remote_control_on();
        match &event {
            ThreadEvent::TurnStarted { turn_id } => {
                self.turn = Some(turn_id.clone());
                self.reports_until = None;
                if std::mem::take(&mut self.cut_off) {
                    self.work = Work::None;
                }
                match &mut self.work {
                    Work::None => self.work = Work::Turn(None),
                    Work::CarryOn(unanswered) => self.work = Work::Turn(unanswered.take()),
                    Work::Stopped(halted @ Halted::CarryOn) => *halted = Halted::Turn,
                    Work::Asked(_) | Work::Turn(_) | Work::Stopped(_) => {}
                }
                self.set_idle(false);
                self.no_longer_safe().await;
            }
            ThreadEvent::TurnEnded { outcome, usage, .. } => {
                self.turn = None;
                self.cut_off = *outcome == TurnOutcome::Failed && usage.is_none();
                if !self.cut_off {
                    self.resumes = 0;
                }
                ended = Some(*outcome);
            }
            // A driver whose program lives says what it does next; one whose program died
            // sends nothing more before the exit.
            ThreadEvent::Status { .. } => {
                let lived_on = std::mem::take(&mut self.cut_off);
                if lived_on {
                    self.turn_over().await;
                    self.set_idle(true);
                }
            }
            _ => {}
        }
        if started && self.state.status == ThreadStatus::Failed {
            // The owner went on from the phone, which leaves out what waits for Retry.
            self.leave_out().await;
        }
        self.emit(event).await;
        if prompt.is_some() {
            self.check_held().await;
        }
        if started {
            self.clock_on().await;
        }
        if ended.is_some() {
            self.clock_off(now_ms(), ended).await;
        }
        if self.remote_control_on() != remote_before {
            self.offer_to_reaper();
        }
        if let Some((kind, item_id, text)) = prompt {
            self.alert(kind, Some(item_id), text).await;
        }
        if let Some(outcome) = ended {
            self.turn_done(outcome).await;
        }
    }

    async fn turn_done(&mut self, outcome: TurnOutcome) {
        if !self.cut_off {
            self.turn_over().await;
        }
        if !self.busy() && self.unread.is_empty() {
            self.keep_after();
        }
        self.save().await;
        // With the next message under way or in the agent's hands, the chat is not finished.
        if outcome == TurnOutcome::Completed && !self.busy() && self.unread.is_empty() {
            let text = self.last_answer_line();
            self.alert(AlertKind::Finished, None, text).await;
        }
        session_handlers::look_again(&self.core, &self.session_id);
        self.set_idle(true);
        moves::turn_ended(&self.core, &self.session_id);
    }

    async fn marked(&mut self, position: Position) {
        self.position = position;
        if let Some(agent) = &mut self.agent {
            agent.unmarked = false;
        }
        if std::mem::take(&mut self.save_waiting) {
            self.save().await;
        } else {
            let point = self.agent_point();
            self.storage.schedule(self.state.seq, &point);
        }
        if self.tape_full() && self.has_reported() {
            tracing::info!(thread = %self.id.0, "the agent's tape is past its limit; letting the agent go");
            self.drop_agent().await;
        }
    }

    fn tape_full(&self) -> bool {
        self.agent.is_some()
            && self.link.is_some()
            && self.position.out_bytes > self.core.config.policy.max_tape_bytes
    }

    /// The agent has nothing left to do, and ending it loses nothing.
    fn quiet(&self) -> bool {
        !self.holds_messages() && self.resting()
    }

    /// Quiet, with nothing that has just ended in the background left to report.
    fn has_reported(&self) -> bool {
        self.quiet() && self.reports_until.is_none()
    }

    /// A message is on its way to the agent, or waits for more than the end of its turn.
    fn holds_messages(&self) -> bool {
        !self.unread.is_empty() || self.clogged.is_some() || self.waits_for_edit()
    }

    /// The turn has ended, nothing waits for the owner and nothing runs in the background.
    fn resting(&self) -> bool {
        let meta = &self.state.meta;
        !self.busy()
            && meta.waits_for() == 0
            && self.tasks_running().next().is_none()
            && meta.compacting.is_none()
            && !self.state.items.iter().any(|item| is_waiting(&item.body))
    }

    /// Applies outputs up to the next mark, so the chat's state and its position agree.
    async fn settle(&mut self) {
        while let Some(agent) = self.agent.as_mut().filter(|agent| agent.unmarked) {
            let output = agent.output.recv().await;
            self.output(output).await;
        }
    }

    /// Lets go of an idle agent; the next message starts it again.
    async fn drop_agent(&mut self) {
        self.let_go();
        self.answer_context_waiting();
        self.set_idle(false);
        self.agent_state_ended().await;
        let waits = matches!(
            self.state.status,
            ThreadStatus::NeedsApproval | ThreadStatus::NeedsAnswer
        );
        if waits && !self.busy() {
            self.set_status(ThreadStatus::Idle).await;
        }
    }

    /// Lets go of the agent, which ends once its input has. What it still says is read until it has
    /// exited, and the host forgets its child then.
    fn let_go(&mut self) -> Option<JoinHandle<()>> {
        let Agent {
            input,
            mut output,
            listed,
            ..
        } = self.agent.take()?;
        self.core.commands.forget(&self.id);
        drop(input);
        let link = self.link.clone();
        Some(tokio::spawn(async move {
            let mut last = None;
            while let Some(output) = output.recv().await {
                match output {
                    Output::Mark(position) => last = Some(position.seq),
                    Output::Exited(_) => {
                        if let (Some(link), Some(seq)) = (link, last) {
                            link.control.saved(seq);
                        }
                        break;
                    }
                    _ => {}
                }
            }
            drop(listed);
        }))
    }

    /// Saves, then leaves the agent running for the next core: whatever its driver sends after
    /// the save is on the record, and the next core replays it.
    async fn hand_over(&mut self) {
        self.settle().await;
        self.save().await;
        self.answer_context_waiting();
        self.set_idle(false);
        let Some(Agent {
            input, mut output, ..
        }) = self.agent.take()
        else {
            return;
        };
        let detached = tokio::time::timeout(DETACH_WAIT, async {
            if input.send(Input::Detach).await.is_ok() {
                while output.recv().await.is_some() {}
            }
        })
        .await;
        if detached.is_err() {
            tracing::warn!(thread = %self.id.0, "the agent's driver did not stop in time");
        }
    }

    fn agent_point(&self) -> AgentPoint {
        self.link
            .as_ref()
            .map(|link| (link.key.0.clone(), self.position))
    }

    fn set_agent(&mut self, running: Running, version: Option<String>, position: Position) {
        self.agent = Some(Agent {
            listed: self.core.threads.started(&self.id, running.link.as_ref()),
            input: running.input,
            output: running.output,
            version,
            unmarked: false,
        });
        self.link = running.link;
        self.position = position;
        self.held_asks.clear();
        self.reports_until = None;
    }

    async fn agent_gone(&mut self, exit: Option<Exit>) {
        self.agent = None;
        self.core.commands.forget(&self.id);
        let gone = self.agent_session_id.is_some() && notices::is_conversation_gone(exit.as_ref());
        self.agent_ended(Cut::Died(exit.as_ref()), gone).await;
    }

    /// The agent has exited: a turn it was in is carried on, and the messages it had not started
    /// on go to the next one.
    async fn agent_ended(&mut self, cut: Cut<'_>, conversation_gone: bool) {
        let was_busy = self.busy();
        // Claude Code itself tells a turn that is carried on, but starts none for it.
        let lost = if was_busy {
            Vec::new()
        } else {
            self.in_background()
        };
        let turn = self.mid_turn();
        let unanswered = match &self.work {
            Work::Turn(unanswered) | Work::CarryOn(unanswered) => unanswered.clone(),
            Work::None | Work::Asked(_) | Work::Stopped(_) => None,
        };
        let waiting = if conversation_gone {
            self.unread.clear();
            false
        } else {
            let given = self.take_back().await;
            given || self.clogged.is_some() || (was_busy && !self.queued().is_empty())
        };
        self.work = Work::None;
        self.cut_off = false;
        self.clogged = None;
        // Covers the exit, so the host deletes the tape, before a new agent takes the link.
        self.save().await;
        self.answer_context_waiting();
        self.set_idle(false);
        self.agent_state_ended().await;
        if conversation_gone {
            return self.start_afresh(was_busy).await;
        }
        if turn || waiting {
            return self.carry_on(cut, turn, unanswered).await;
        }
        self.turn_closed().await;
        if !matches!(self.state.status, ThreadStatus::Idle | ThreadStatus::Failed) {
            self.set_status(ThreadStatus::Idle).await;
        }
        let why = notices::why_cut_off(self.name(), cut);
        self.tell_cut_off(&why, lost).await;
    }

    /// What runs in the background, by name.
    fn in_background(&self) -> Vec<String> {
        let mut names = names(self.tasks_running());
        let wake_ups = self.state.meta.wake_ups.iter();
        names.extend(wake_ups.map(notices::wake_up));
        names
    }

    /// Starts the agent of a chat at rest again to tell it what was `lost`: nothing else would
    /// wake a chat that waits for it.
    async fn tell_cut_off(&mut self, why: &str, lost: Vec<String>) {
        if lost.is_empty() || self.state.status != ThreadStatus::Idle || !self.is_wanted().await {
            return;
        }
        tracing::info!(thread = %self.id.0, "background work was cut off: {why}");
        if self.cut_offs() >= MAX_RESUMES as usize {
            let text = notices::cut_off_again(why, &lost);
            self.notice(NoticeKind::Error, text.clone()).await;
            return self.alert(AlertKind::Failed, None, text).await;
        }
        let id = ItemId(format!("{CUT_OFF_ID}{}", new_id()));
        let text = notices::cut_off(why, &lost);
        let sent = self.send(id, text, Vec::new(), Vec::new(), Vec::new());
        if let Err(err) = sent.await {
            self.fail(err.message, false).await;
        }
    }

    /// How many times in a row the agent was told of work that was cut off. Counted in the chat
    /// itself, so that it outlives a command that takes the whole PC down.
    fn cut_offs(&self) -> usize {
        let items = self.state.items.iter().rev();
        items
            .filter(|item| matches!(item.body, ItemBody::UserMessage { .. }))
            .take_while(|item| item.id.0.starts_with(CUT_OFF_ID))
            .count()
    }

    async fn is_wanted(&self) -> bool {
        let id = self.session_id.clone();
        let session = self.core.store.call(move |db| sessions::get(db, &id)).await;
        match session {
            Ok(session) => session.is_some_and(|session| sessions::is_wanted(&session)),
            Err(err) => {
                tracing::error!(thread = %self.id.0, "cannot read the chat's session: {err:#}");
                false
            }
        }
    }

    /// Ends the agent's whole process tree at once and waits until it has exited.
    async fn kill_agent(&mut self) {
        // With its queue full, the dropped input ends the agent all the same, after a grace
        // period.
        let _ = self.pass(Input::Kill);
        let Some(exited) = self.let_go() else {
            return;
        };
        self.answer_context_waiting();
        if tokio::time::timeout(KILL_WAIT, exited).await.is_err() {
            tracing::warn!(thread = %self.id.0, "the agent did not end in time");
        }
    }

    /// Starts the agent again, to finish a `turn` that was cut off or else on the messages none has
    /// started on, and says so in the chat; or gives up when starting again cannot help. The turn
    /// had said nothing to the `unanswered` message.
    async fn carry_on(&mut self, cut: Cut<'_>, turn: bool, unanswered: Option<ItemId>) {
        // When the place cannot be read, the start asks again and says why it failed.
        if matches!(self.not_here().await, Ok(Some(_))) {
            return if turn {
                self.lay_aside().await;
            } else {
                self.wait_for_session().await;
            };
        }
        let waiting = self.queued();
        if !turn && waiting.is_empty() {
            return self.set_status(ThreadStatus::Idle).await;
        }
        let (name, exit) = (self.name(), cut.exit());
        let has_session = self.agent_session_id.is_some();
        let resumable = turn && has_session;
        if notices::is_signed_out(exit) {
            return self.fail(notices::signed_out(name), resumable).await;
        }
        if !has_session {
            return self.fail(notices::not_begun(name, cut), false).await;
        }
        if self.resumes >= MAX_RESUMES {
            let message = notices::gave_up(name, turn, self.resumes + 1, exit);
            return self.fail(message, resumable).await;
        }
        let Ok(driver) = self.driver().await else {
            return self.fail(notices::missing(self.kind), resumable).await;
        };
        self.turn_closed().await;
        self.notice(NoticeKind::Resumed, notices::going_on(name, cut, turn))
            .await;
        self.resumes += 1;
        if turn {
            self.work = Work::CarryOn(unanswered);
            self.launch(&driver, true).await;
        } else {
            self.send_again(&driver, waiting).await;
        }
    }

    /// The agent's, for the owner to read.
    fn name(&self) -> &'static str {
        notices::agent_name(self.kind)
    }

    /// Ends a turn its agent left open: clients never see one start before the last has ended.
    async fn turn_closed(&mut self) {
        if let Some(turn_id) = self.turn.take() {
            self.emit(ThreadEvent::TurnEnded {
                turn_id,
                outcome: TurnOutcome::Failed,
                usage: None,
            })
            .await;
            self.clock_off(now_ms(), Some(TurnOutcome::Failed)).await;
        } else {
            self.clock_cut_off().await;
        }
    }

    /// The agent no longer has its side of the conversation, so resuming cannot work. Feresa's
    /// copy stays, and the next message starts the agent on a new conversation.
    async fn start_afresh(&mut self, was_busy: bool) {
        self.remember_session(None).await;
        self.turn_closed().await;
        self.unqueue(None).await;
        self.resumes = 0;
        self.notice(NoticeKind::Info, notices::conversation_gone(self.name()))
            .await;
        self.set_status(ThreadStatus::Idle).await;
        if was_busy && self.subscribers.is_empty() {
            self.change("marking the chat unread", |db, id| {
                threads::set_unread(db, id, true)
            })
            .await;
        }
    }

    /// Gives up on the turn: the thread says why and what to do, and the next send starts over.
    /// A `resumable` turn was cut off where Retry can carry it on.
    async fn fail(&mut self, message: String, resumable: bool) {
        self.drop_agent().await;
        self.turn_closed().await;
        self.take_back().await;
        self.work = Work::None;
        self.cut_off = false;
        self.clogged = None;
        self.resumes = 0;
        self.keep_after();
        self.notice(NoticeKind::Error, message.clone()).await;
        // Stored before the status, so a thread stored as failed always has its own answer.
        self.resumable = resumable;
        let id = self.id.clone();
        let store = &self.core.store;
        let saved = store.call(move |db| threads::set_resumable(db, &id, resumable));
        self.logged("saving whether the chat can carry on", saved.await);
        self.set_status(ThreadStatus::Failed).await;
        self.alert(AlertKind::Failed, None, message).await;
    }

    /// Starts the agent; when it cannot start, the thread is failed and says why.
    async fn launch(&mut self, driver: &Arc<dyn AgentDriver>, continue_interrupted: bool) -> bool {
        let status = if continue_interrupted {
            ThreadStatus::Resuming
        } else {
            ThreadStatus::Starting
        };
        self.set_status(status).await;
        match self.start_agent(driver, continue_interrupted).await {
            Ok(()) => true,
            Err(NotStarted::NotHere(_)) if continue_interrupted => {
                self.lay_aside().await;
                false
            }
            Err(NotStarted::NotHere(_)) => {
                self.leave_out().await;
                self.take_back().await;
                self.wait_for_session().await;
                false
            }
            // The status stays, so the next core makes the start.
            Err(NotStarted::Stopping(_)) => false,
            Err(NotStarted::Failed(err)) => {
                self.fail(err.message, continue_interrupted).await;
                false
            }
        }
    }

    async fn start_agent(
        &mut self,
        driver: &Arc<dyn AgentDriver>,
        continue_interrupted: bool,
    ) -> Result<(), NotStarted> {
        let mut driver = driver.clone();
        if self.kind == AgentKind::Claude && self.wait_for_claude_update().await {
            // The update found the program again.
            if let Some(found) = self.core.config.drivers.get(self.kind) {
                driver = found;
            }
        }
        let driver = &driver;
        self.move_to_newest_of_family().await;
        // A short `\\?\` path is made plain: a verbatim path is not always taken as a
        // process's current folder.
        let cwd = dunce::simplified(Path::new(&self.workdir)).to_path_buf();
        if !cwd.is_dir() {
            return Err(NotStarted::Failed(unavailable(notices::folder_missing(
                &self.workdir,
            ))));
        }
        let has = crate::chats::has(&self.core, &self.session_id).await;
        let no_project = has.unwrap_or_else(|err| {
            tracing::error!("cannot read the project of {}: {err:#}", self.id.0);
            false
        });
        let fixes = trips::is_fixing(&self.core, &self.session_id).await;
        let without_folders_own = outside::code::changes_agents(&self.core, &self.session_id).await;
        let mut rules = match no_project {
            true => format!("{}\n{}", crate::mcp::RULES, crate::chats::RULES),
            false => crate::mcp::RULES.into(),
        };
        if without_folders_own {
            rules = format!("{rules}\n{}", outside::code::RULES);
        }
        let spec = ThreadStart {
            cwd: cwd.clone(),
            resume: self.agent_session_id.clone(),
            model: self.state.meta.model.clone(),
            effort: self.state.meta.effort.clone(),
            mode: self.state.meta.mode.clone(),
            continue_interrupted,
            mcp: if self.kind == AgentKind::Claude {
                self.mcp_launch(no_project, fixes)
            } else {
                None
            },
            rules: Some(rules),
            temp: if self.kind == AgentKind::Claude {
                made::open_temp(&self.core, &self.session_id).await
            } else {
                None
            },
            sets_progress: self.kind == AgentKind::Claude,
            without_folders_own,
        };
        if !self.earlier_agents_ended().await {
            if self.core.threads.stopping.load(Ordering::SeqCst) {
                return Err(NotStarted::Stopping(unavailable("Feresa is stopping.")));
            }
            return Err(NotStarted::Failed(unavailable(
                notices::earlier_agent_alive(),
            )));
        }
        // The last thing before the start. A freeze of a session locked after this waits for this
        // task, which then has the agent to end.
        if let Some(refused) = self.not_here().await.map_err(NotStarted::Failed)? {
            return Err(NotStarted::NotHere(refused));
        }
        let steps = Steps::of(&spec);
        let running = driver.start(spec, &self.id.0).await.map_err(|err| {
            if err.kind() == io::ErrorKind::NotFound {
                self.core.config.drivers.lost(driver);
            }
            NotStarted::Failed(unavailable(notices::cannot_start(self.kind, &cwd, &err)))
        })?;
        self.steps = steps;
        self.set_agent(running, None, Position::default());
        Ok(())
    }

    /// Ends any agent this chat had before and has not seen exit, so two never work in it at
    /// once; false when one is still there after the wait.
    async fn earlier_agents_ended(&self) -> bool {
        let ended = async {
            self.core.threads.agents.end(&self.id).await;
            self.core.end_left(&Owner::Chat(self.id.clone())).await
        };
        let mut ended = std::pin::pin!(ended);
        let until = Instant::now() + self.core.config.policy.earlier_timeout;
        loop {
            let look_again = until.min(Instant::now() + KILL_WAIT);
            if let Ok(ended) = tokio::time::timeout_at(look_again, &mut ended).await {
                return ended;
            }
            // A stopping core waits for its chats only for so long.
            let stopping = self.core.threads.stopping.load(Ordering::SeqCst);
            if stopping || look_again == until {
                return false;
            }
        }
    }

    /// Holds the start while Claude Code is checked or updated, so the chat starts on the newest
    /// release, and says so while it updates; past `HOLD_MAX` the chat starts on the version
    /// there is. True when it waited.
    async fn wait_for_claude_update(&mut self) -> bool {
        let mut hold = self.core.claude_updates.watch();
        let mut waited = false;
        let mut updating = false;
        loop {
            let now = hold.borrow_and_update().clone();
            let since = match now {
                Hold::Open => break,
                Hold::Checking { since } => since,
                Hold::Updating { to, since } => {
                    if !updating {
                        updating = true;
                        self.notice(NoticeKind::Info, notices::updating_claude(&to))
                            .await;
                    }
                    since
                }
            };
            waited = true;
            match tokio::time::timeout_at(since + HOLD_MAX, hold.changed()).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => break,
                Err(_) => {
                    if updating {
                        self.notice(NoticeKind::Info, notices::still_updating_claude())
                            .await;
                    }
                    return waited;
                }
            }
        }
        if updating && let Some(reason) = self.core.claude_updates.failure() {
            self.notice(NoticeKind::Info, notices::claude_update_failed(&reason))
                .await;
        }
        waited
    }

    /// The agent runs a Claude Code older than the one installed now, and has nothing to do.
    fn on_old_program(&self) -> bool {
        let agent = self.agent.as_ref();
        let Some(running) = agent.and_then(|agent| agent.version.as_deref()) else {
            return false;
        };
        let driver = self.core.config.drivers.get(self.kind);
        let installed = driver.as_ref().and_then(|driver| driver.install());
        installed.is_some_and(|it| newer(&it.version, running)) && self.has_reported()
    }

    /// Starts the agent again on the updated program, as its next message would have.
    async fn restart_on_new_program(&mut self) {
        self.settle().await;
        if !self.on_old_program() {
            return;
        }
        tracing::info!(thread = %self.id.0, "starting the agent again on the updated Claude Code");
        self.kill_agent().await;
        self.set_idle(false);
        self.remote_control_ended().await;
        if let Err(err) = self.prewarm().await {
            tracing::warn!(thread = %self.id.0, "the agent did not start again: {}", err.message);
        }
    }

    /// Decided before the agent starts, so its first turn already runs on the newest model and
    /// nothing is sent to switch it. The owner's last pick goes along when it was the same.
    async fn move_to_newest_of_family(&mut self) {
        if self.kind != AgentKind::Claude {
            return;
        }
        let Some(from) = self.state.meta.model.clone() else {
            return;
        };
        let Some(to) = newest_of_family(&from, &self.state.meta.models) else {
            return;
        };
        self.set_meta(|meta| meta.model = Some(to.into())).await;
        self.remember_pick(move |db| prefs::follow_model(db, &from, to.into()))
            .await;
    }

    /// `feresa-core mcp` for this chat, from the core's own program: it reaches this core through
    /// `core.json` in the data folder, so it keeps working across a core restart.
    fn mcp_launch(&self, no_project: bool, fixes: bool) -> Option<McpLaunch> {
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(err) => {
                tracing::warn!(thread = %self.id.0, "the chat gets no draft tools: cannot find the core's own program: {err}");
                return None;
            }
        };
        // Claude starts the server in the chat's folder, where a relative path means nothing.
        let data_dir = &self.core.config.data_dir;
        let data_dir = std::path::absolute(data_dir).unwrap_or_else(|_| data_dir.clone());
        let mut args = vec![
            "mcp".into(),
            "--data-dir".into(),
            data_dir.to_string_lossy().into_owned(),
            "--thread".into(),
            self.id.0.clone(),
        ];
        if no_project {
            args.push(crate::mcp::NO_PROJECT.into());
        }
        if fixes {
            args.push(crate::mcp::FIXES.into());
        }
        Some(McpLaunch {
            command: dunce::simplified(&exe).to_path_buf(),
            args,
        })
    }

    async fn driver(&self) -> Result<Arc<dyn AgentDriver>, RpcError> {
        self.core
            .config
            .drivers
            .find(self.kind)
            .await
            .ok_or_else(|| agent_missing(notices::cannot_find(self.kind)))
    }

    async fn open(&mut self, conn: Conn, tail: Option<u32>) -> Result<ThreadSnapshot, RpcError> {
        let conn_id = conn.id();
        self.subscribers.insert(conn_id, conn);
        let id = self.id.clone();
        let thread = self.core.change(move |db, out| {
            if let Some(change) = threads::set_unread(db, &id, false)? {
                return Ok(Some(change.announce(out)));
            }
            threads::get(db, &id)
        });
        let thread = thread.await;
        let thread = match thread.and_then(|thread| thread.ok_or_else(no_such_chat)) {
            Ok(thread) => thread,
            Err(err) => {
                self.subscribers.remove(&conn_id);
                return Err(err);
            }
        };
        let total = self.state.items.len();
        let tail = tail.unwrap_or(DEFAULT_TAIL).min(MAX_PAGE);
        let first = total.saturating_sub(tail as usize);
        let is_list = |it: &&Item| matches!(it.body, ItemBody::Todo { .. });
        let list = self.state.items.iter().rposition(|it| is_list(&it));
        Ok(ThreadSnapshot {
            steps: list
                .filter(|at| *at < first)
                .map(|at| self.state.items[at].clone()),
            thread,
            seq: self.state.seq,
            total_items: total as u32,
            first_index: first as u32,
            items: self.state.items[first..].to_vec(),
            meta: self.state.meta.clone(),
        })
    }

    fn items(&self, start: u32, limit: u32) -> Vec<Item> {
        let items = self.state.items.iter().skip(start as usize);
        items.take(limit.min(MAX_PAGE) as usize).cloned().collect()
    }

    fn cards(&self) -> Vec<Item> {
        let is_card = |it: &&Item| {
            matches!(
                it.body,
                ItemBody::IssueDraft { .. }
                    | ItemBody::SkillCard { .. }
                    | ItemBody::ProjectCard { .. }
                    | ItemBody::AfterMergeCard { .. }
                    | ItemBody::Approval(_)
            )
        };
        self.state.items.iter().filter(is_card).cloned().collect()
    }

    async fn send(
        &mut self,
        item_id: ItemId,
        text: String,
        images: Vec<ImageInput>,
        mentions: Vec<String>,
        attachments: Vec<FileAttachment>,
    ) -> Result<ThreadSendResult, RpcError> {
        let driver = self.driver().await?;
        self.keep_rewound().await;
        let refs = images::store(&self.core.config.data_dir, &self.id, &images).await?;
        let behind = self.busy() || self.holds_messages();
        if !behind && self.state.status == ThreadStatus::Idle {
            self.leave_out().await;
        }
        let has_attachments = !attachments.is_empty();
        let message = Item {
            id: item_id.clone(),
            turn_id: None,
            parent_id: None,
            at_ms: now_ms(),
            body: ItemBody::UserMessage {
                text: text.clone(),
                images: refs,
                mentions,
                attachments,
                queued: behind,
                held_back: false,
                given: false,
                worked: None,
            },
        };
        // Attachments follow the typed text after a blank line, as `@` references; a name made
        // from their paths says nothing, unless they are all there is.
        let typed = match text.rsplit_once("\n\n") {
            Some((typed, _)) if has_attachments => typed,
            _ => &text,
        };
        self.emit(ThreadEvent::Upsert { item: message }).await;
        if !behind {
            // It went in ahead of the messages it leaves behind, which were written before it.
            for left in self.ungiven() {
                self.put_before(&left, Some(item_id.clone())).await;
            }
        }
        self.name_after(typed).await;
        self.no_longer_safe().await;

        self.set_idle(false);
        if behind {
            return Ok(ThreadSendResult { item_id });
        }
        self.unread.push(item_id.clone());
        self.work = Work::Asked(item_id.clone());
        if self.agent.is_none() {
            self.resumes = 0;
            if !self.launch(&driver, false).await {
                return Ok(ThreadSendResult { item_id });
            }
        }
        let uuid = uuid::Uuid::now_v7().to_string();
        self.note_given(&item_id, &uuid).await;
        let input = Input::Send {
            item_id: item_id.clone(),
            text: self.with_note(&item_id, text).await,
            images,
            uuid,
        };
        let passed = self.pass(input);
        // This message starts over from any that no agent took in.
        self.leave_out().await;
        if let Err(err) = passed {
            self.unread.pop();
            self.work = Work::None;
            self.set_waiting(&item_id, true, false).await;
            self.clog(&err);
        }
        Ok(ThreadSendResult { item_id })
    }

    /// Starts the agent if needed; Claude Code's reply turns up as the thread's meta and a
    /// notice. The chat's next agent starts with it off.
    async fn remote_control(&mut self, enabled: bool) -> Result<Empty, RpcError> {
        if self.agent.is_none() {
            if !enabled {
                self.remote_control_ended().await;
                return Ok(Empty {});
            }
            let driver = self.driver().await?;
            self.start_agent(&driver, false).await?;
            self.set_idle(true);
        }
        self.pass(Input::RemoteControl { enabled })
    }

    /// The last report the agent gave, or the context figure from the last turn's usage.
    fn context_report(&self) -> ContextReport {
        self.context.clone().unwrap_or_else(|| ContextReport {
            used: self
                .state
                .meta
                .context
                .as_ref()
                .map_or(0, |c| c.used_tokens),
            compact_at: self.state.meta.compact_at,
            window: self.state.meta.context.as_ref().map(|c| c.max_tokens),
            ..ContextReport::default()
        })
    }

    fn answer_context_waiting(&mut self) {
        for (_, reply) in std::mem::take(&mut self.context_waiting) {
            let _ = reply.send(Ok(self.context_report()));
        }
    }

    fn context_due(&self) -> Option<Instant> {
        self.context_waiting.iter().map(|(due, _)| *due).min()
    }

    /// A CLI that never answers must not hold a caller, nor the core's stop, which waits for
    /// running requests: an overdue caller gets the last report kept.
    fn context_overdue(&mut self) {
        let now = Instant::now();
        let (overdue, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.context_waiting)
            .into_iter()
            .partition(|(due, _)| *due <= now);
        self.context_waiting = waiting;
        for (_, reply) in overdue {
            let _ = reply.send(Ok(self.context_report()));
        }
    }

    fn remote_control_on(&self) -> bool {
        self.state.meta.remote_control.is_some()
    }

    /// Remote Control lives in the agent's process, so it ends with it.
    async fn remote_control_ended(&mut self) {
        if self.remote_control_on() {
            self.set_meta(|meta| meta.remote_control = None).await;
        }
    }

    /// An agent under Remote Control does not time out, only counts toward the idle limit.
    /// Turned on or off, its idle time starts over.
    fn offer_to_reaper(&mut self) {
        if self.idle_since.take().is_some() {
            self.set_idle(true);
        }
    }

    /// Starts the agent ahead of a message the owner is about to send. The status stays as it
    /// is, and a failed chat is left alone: it waits for a send or Retry, which a prewarm on
    /// focus would otherwise take away.
    async fn prewarm(&mut self) -> Result<Empty, RpcError> {
        if self.agent.is_some() || self.state.status == ThreadStatus::Failed {
            return Ok(Empty {});
        }
        let driver = self.driver().await?;
        self.start_agent(&driver, false).await?;
        self.set_idle(true);
        Ok(Empty {})
    }

    async fn retry(&mut self) -> Result<Empty, RpcError> {
        if self.state.status != ThreadStatus::Failed {
            return Err(conflict("Only a chat that has failed can be retried."));
        }
        let driver = self.driver().await?;
        self.resumes = 0;
        if std::mem::take(&mut self.resumable) && self.agent_session_id.is_some() {
            self.notice(NoticeKind::Resumed, notices::retrying(self.name()))
                .await;
            self.work = Work::CarryOn(self.unanswered());
            self.launch(&driver, true).await;
            return Ok(Empty {});
        }
        if self.queued().is_empty() {
            // A chat stored as failed with none of them marked has only the last to go by.
            self.put_back_last(false).await;
        }
        let waiting = self.queued();
        self.send_again(&driver, waiting).await;
        Ok(Empty {})
    }

    fn stop_task(&self, task_id: String) -> Result<Empty, RpcError> {
        let running = self.tasks_running().any(|task| task.id == task_id);
        if !running || self.agent.is_none() {
            return Err(conflict("That is not running any more."));
        }
        self.pass(Input::StopTask { task_id })
    }

    /// A step goes by the id of its call.
    async fn step_changed(&self, id: &ItemId, step: &ToolStep) {
        let (core, session) = (&self.core, &self.session_id);
        if step.status == StepStatus::Denied {
            return outside::code::never_ran(core, session, &id.0).await;
        }
        if step.status != StepStatus::Done {
            return;
        }
        let path = |name: &str| step.input[name].as_str().map(Path::new);
        match step.kind {
            ToolKind::Read => {
                if let Some(file) = path("file_path") {
                    outside::file_read(core, session, &id.0, file).await;
                }
            }
            ToolKind::Write => {
                if let Some(file) = path("file_path") {
                    outside::file_written(core, file).await;
                }
            }
            // It names only files without this.
            ToolKind::Search if step.input["output_mode"] == "content" => {
                let folder = path("path")
                    .map_or_else(|| Path::new(&self.workdir).to_owned(), Path::to_owned);
                outside::file_read(core, session, &id.0, &folder).await;
                if let Some(ToolResult::Text { text, .. }) = &step.result {
                    outside::lines_found(core, session, &id.0, &folder, text).await;
                }
            }
            _ => {}
        }
    }

    /// The code that the owner lets run with this answer.
    fn code_allowed(&mut self, item_id: &ItemId, answer: &Answer) -> Vec<Pull> {
        let Some(ItemBody::Approval(asked)) = self.item(item_id).map(|item| &item.body) else {
            return Vec::new();
        };
        let Some(at) = self.call_held(asked) else {
            return Vec::new();
        };
        let held = self.held_calls.remove(at);
        match answer {
            Answer::Approval(Decision::Allowed | Decision::AllowedForSession) => held.code,
            _ => Vec::new(),
        }
    }

    fn answer(&self, item_id: ItemId, answer: Answer) -> Result<Empty, RpcError> {
        let item = self
            .item(&item_id)
            .ok_or_else(|| not_found("There is no such item in this chat."))?;
        let fits = matches!(
            (&item.body, &answer),
            (ItemBody::Approval(_), Answer::Approval(_))
                | (ItemBody::Question(_), Answer::Question(_))
                | (ItemBody::PlanProposal { .. }, Answer::Plan { .. })
        );
        if !fits || !is_waiting(&item.body) || self.agent.is_none() {
            return Err(conflict("That is not waiting for an answer any more."));
        }
        let input = match answer {
            Answer::Approval(decision) => Input::Approval { item_id, decision },
            Answer::Question(answers) => Input::Question { item_id, answers },
            Answer::Plan { approve, feedback } => Input::Plan {
                item_id,
                approve,
                feedback,
            },
        };
        self.pass(input)
    }

    /// Hands input to the agent without waiting, so a slow agent cannot hold up the thread.
    fn pass(&self, input: Input) -> Result<Empty, RpcError> {
        let Some(agent) = &self.agent else {
            return Err(conflict("The agent is not running."));
        };
        match agent.input.try_send(input) {
            Ok(()) => Ok(Empty {}),
            Err(TrySendError::Full(_)) => Err(agent_busy(
                "The agent is not taking input right now. Try again in a moment.",
            )),
            Err(TrySendError::Closed(_)) => Err(agent_busy(
                "The agent has just stopped. Try again in a moment.",
            )),
        }
    }

    /// Writes on a proposed batch which issues its numbers stand for, as the same numbers are
    /// GitHub's once the project gets a remote. The driver, which knows no project, sends the item
    /// without them each time.
    async fn name_kept_issues(&self, item: &mut Item) {
        let ItemBody::IssueBatch {
            issues,
            kept,
            status: StepStatus::Done,
            ..
        } = &mut item.body
        else {
            return;
        };
        if let Some(ItemBody::IssueBatch {
            kept: named,
            status: StepStatus::Done,
            ..
        }) = self.item(&item.id).map(|it| &it.body)
        {
            kept.clone_from(named);
            return;
        }
        match local_issues::named(&self.core, &self.project_id, issues).await {
            Ok(named) => *kept = named,
            Err(err) => tracing::warn!(
                thread = %self.id.0,
                "cannot tell which issues a batch is of: {}", err.message
            ),
        }
    }

    /// Numbers, applies, stores and sends one event; the only way the state changes.
    async fn emit(&mut self, mut event: ThreadEvent) {
        if let ThreadEvent::Meta { meta } = &mut event {
            self.tell_servers(meta);
            self.drop_missed(meta);
        }
        let turn_ended = matches!(event, ThreadEvent::TurnEnded { .. });
        let seq = self.state.seq + 1;
        let before = self.state.status;
        let waits_before = self.waits();
        let of_running = |task: &BackgroundTask| (task.id.clone(), task.item_id.clone());
        let were_running: Vec<_> = self.tasks_running().map(of_running).collect();
        let running_before = were_running.len();
        if let Err(err) = self.state.apply(seq, &event) {
            tracing::warn!(thread = %self.id.0, "an event did not apply: {err}");
        }
        if let ThreadEvent::Upsert { item } = &event
            && !is_waiting(&item.body)
        {
            self.settled(item);
        }
        self.storage.touched(&event, &self.state);
        self.publish(ThreadEventData {
            thread_id: self.id.clone(),
            seq,
            event,
        });
        if self.waits() != waits_before {
            self.waits_changed().await;
            // What no longer waits is idle only from now on.
            self.set_idle(!self.is_held());
        }
        let running = self.tasks_running().count();
        if running < running_before && self.agent.is_some() {
            self.reports_until = Some(Instant::now() + REPORT_WAIT);
        }
        for (id, call) in were_running {
            if let Some(call) = call
                && !self.tasks_running().any(|task| task.id == id)
            {
                let core = &self.core;
                let ended = core
                    .commands
                    .ended(core, &self.session_id, &self.id, &call.0);
                ended.await;
                self.count_ended(&call.0).await;
            }
        }
        if turn_ended {
            // One can be over so soon that it was never seen running.
            for call in self.left_running.calls() {
                let is_it =
                    |task: &BackgroundTask| task.item_id.as_ref().is_some_and(|it| it.0 == call);
                if !self.tasks_running().any(is_it) {
                    self.count_ended(&call).await;
                }
            }
        }
        if (running == 0) != (running_before == 0) {
            // The idle clock starts over, with the other limit.
            self.set_idle(true);
        }
        let status = self.state.status;
        if status != before {
            self.change("saving the chat's status", move |db, id| {
                threads::set_status(db, id, status)
            })
            .await;
            self.save().await;
        } else {
            let point = self.agent_point();
            self.storage.schedule(self.state.seq, &point);
        }
    }

    async fn count_ended(&mut self, call: &str) {
        let chat = trips::Chat {
            project: &self.project_id,
            session: &self.session_id,
            thread: &self.id,
            workdir: &self.workdir,
        };
        trips::ended(&self.core, &chat, &mut self.left_running, call).await;
    }

    /// Marks what runs in the background for good, and looks out for more of it.
    fn tell_servers(&mut self, meta: &mut ThreadMeta) {
        let tasks = meta.background_tasks.iter_mut();
        for task in tasks.filter(|task| task.ended.is_none()) {
            let known = self.servers.contains(&task.id);
            task.for_good = known || for_good::is_for_good(task, self.call_of(task));
        }
        let running = |id: &String| {
            let mut tasks = meta.background_tasks.iter();
            tasks.any(|task| task.id == *id && task.ended.is_none())
        };
        self.servers.retain(running);
        if meta.commands_waited_for().next().is_none() {
            (self.look_at, self.listened) = (None, HashSet::new());
        } else if self.look_at.is_none() {
            self.look_at = Some(Instant::now() + self.core.config.policy.servers_every);
        }
    }

    fn call_of(&self, task: &BackgroundTask) -> Option<&Item> {
        let id = task.item_id.as_ref()?;
        self.state.items.iter().rfind(|item| item.id == *id)
    }

    /// A server that its text does not give away keeps a port open.
    async fn look_for_servers(&mut self) {
        let listening = self.core.programs.listening(&self.id).await;
        let still: Vec<String> = self
            .state
            .meta
            .commands_waited_for()
            .filter(|task| {
                let listens = |id| listening.contains(id) && self.listened.contains(id);
                task.item_id.as_ref().is_some_and(listens)
                    && for_good::may_be_server(task, self.call_of(task))
            })
            .map(|task| task.id.clone())
            .collect();
        self.listened = listening;
        self.look_at = Some(Instant::now() + self.core.config.policy.servers_every);
        if !still.is_empty() {
            self.servers.extend(still);
            let meta = self.state.meta.clone();
            self.emit(ThreadEvent::Meta { meta }).await;
        }
    }

    /// It waits for something that is known to end or to come. Of a task of a kind Feresa does not
    /// know nobody can tell, so that one has the limit of a server.
    fn is_held(&self) -> bool {
        let meta = &self.state.meta;
        let mut known = meta.commands_waited_for();
        meta.background_agents > 0
            || !meta.wake_ups.is_empty()
            || known.any(|task| task.kind != TaskKind::Other)
    }

    fn waits(&self) -> Waits {
        let meta = &self.state.meta;
        let all = meta.waits_for();
        Waits {
            all,
            commands: all - meta.background_agents,
            shown: meta.waiting(),
        }
    }

    /// Claude Code says nothing of a wake-up that did not come, so one is only waited for until
    /// `wake_up_grace` after its time. One that repeats is kept: its time is an old one after a turn
    /// that was stopped, and the next turn to end brings the new one.
    fn drop_missed(&mut self, meta: &mut ThreadMeta) {
        let once = self.core.config.policy.wake_up_grace;
        let left = |it: &WakeUp| {
            let grace = if it.repeats { REPEATS_FOR } else { once };
            let left = u64::try_from(it.at_ms - now_ms()).unwrap_or_default();
            let late = u64::try_from(now_ms() - it.at_ms).unwrap_or_default();
            (grace + Duration::from_millis(left)).saturating_sub(Duration::from_millis(late))
        };
        meta.wake_ups.retain(|it| !left(it).is_zero());
        let next = meta.wake_ups.iter().map(left).min();
        self.missed_at = next.map(|left| Instant::now() + left);
    }

    async fn wake_up_missed(&mut self) {
        self.missed_at = None;
        self.set_meta(|_| {}).await;
    }

    /// While the chat waits for something in the background, it counts as working.
    async fn waits_changed(&mut self) {
        let waits = self.waits();
        self.change("saving what the chat waits for", move |db, id| {
            threads::set_background(db, id, &waits)
        })
        .await;
        moves::turn_ended(&self.core, &self.session_id);
    }

    /// The count is kept only as long as a core runs, so one that takes an agent over sets it again.
    async fn restore_background(&mut self) {
        // One that an earlier Feresa saved does not say what runs for good, and a wake-up can
        // have been missed since.
        let mut meta = self.state.meta.clone();
        self.tell_servers(&mut meta);
        self.drop_missed(&mut meta);
        if meta != self.state.meta {
            self.emit(ThreadEvent::Meta { meta }).await;
        }
        let waits = self.waits();
        if waits.all == 0 {
            return;
        }
        self.change("restoring what the chat waits for", move |db, id| {
            threads::restore_background(db, id, &waits)
        })
        .await;
    }

    /// Background agents and commands live in the agent's process, so they end with it.
    async fn background_ended(&mut self) {
        let mut meta = self.state.meta.clone();
        if meta.stop_background(now_ms()) {
            self.emit(ThreadEvent::Meta { meta }).await;
        }
    }

    /// A subscriber that has fallen behind is dropped here and must open the thread again.
    fn publish(&mut self, data: ThreadEventData) {
        if self.subscribers.is_empty() && self.watchers.is_empty() {
            return;
        }
        let Some(frame) = event_frame::<OnThreadEvent>(&data) else {
            return;
        };
        for conns in [&mut self.subscribers, &mut self.watchers] {
            conns.retain(|_, conn| conn.offer(frame.clone()));
        }
    }

    async fn set_meta(&mut self, set: impl FnOnce(&mut ThreadMeta)) {
        let mut meta = self.state.meta.clone();
        set(&mut meta);
        self.emit(ThreadEvent::Meta { meta }).await;
    }

    async fn set_status(&mut self, status: ThreadStatus) {
        if self.state.status != status {
            self.emit(ThreadEvent::Status { status }).await;
        }
    }

    /// Tells every client about something the owner may want to hear about, and marks the chat
    /// unread until a client says the owner has seen it.
    async fn alert(&mut self, kind: AlertKind, item_id: Option<ItemId>, text: String) {
        let id = self.id.clone();
        let alert = ThreadAlert {
            thread_id: self.id.clone(),
            session_id: self.session_id.clone(),
            kind,
            item_id,
            text,
        };
        let saved = self.core.commit(move |db, out| {
            if let Some(change) = threads::set_unread(db, &id, true)? {
                change.announce(out);
            }
            out.broadcast::<OnThreadAlert>(&alert);
            Ok(())
        });
        self.logged("alerting about the chat", saved.await);
    }

    fn last_answer_line(&self) -> String {
        let text = self
            .state
            .items
            .iter()
            .rev()
            .find_map(|item| match &item.body {
                ItemBody::AssistantText { text, .. } if !text.trim().is_empty() => Some(text),
                _ => None,
            });
        match text.and_then(|text| text.lines().map(str::trim).find(|line| !line.is_empty())) {
            Some(line) => line.chars().take(ALERT_CHARS).collect(),
            None => "Finished".to_owned(),
        }
    }

    async fn read_so_far(&mut self) {
        // A text still being written has the time it began at, and its end is not seen yet.
        let unfinished = self.state.items.iter().rev().find(|item| {
            item.parent_id.is_none()
                && matches!(
                    item.body,
                    ItemBody::AssistantText {
                        streaming: true,
                        ..
                    }
                )
        });
        let read = ReadMark {
            to_ms: unfinished.map_or_else(now_ms, |item| item.at_ms - 1),
            after: Vec::new(),
        };
        self.change("keeping what was read of the chat", move |db, id| {
            threads::add_read(db, id, read)
        })
        .await;
    }

    /// A thread still called `New chat` is named after its first message, and so is its
    /// session if that is still `New session`; then Claude is asked for a shorter title.
    async fn name_after(&mut self, text: &str) {
        let text = titles::without_command(text);
        let words: Vec<&str> = text.split_whitespace().take(TITLE_CHARS).collect();
        let title: String = words.join(" ").chars().take(TITLE_CHARS).collect();
        if title.is_empty() {
            return;
        }
        let id = self.id.clone();
        let session_id = self.session_id.clone();
        let cut = title.clone();
        let saved = self.core.commit(move |db, out| {
            let Some(thread) = threads::name_if_default(db, &id, &title)? else {
                return Ok(None);
            };
            out.broadcast::<OnThreadChanged>(&thread);
            let session = sessions::name_if_default(db, &session_id, &title)?;
            if let Some(session) = &session {
                out.broadcast::<OnSessionChanged>(session);
            }
            Ok(Some(session.map(|session| session.id)))
        });
        if let Some(Some(session)) = self.logged("naming the chat", saved.await) {
            titles::start(&self.core, self.id.clone(), session, cut, text);
        }
    }

    async fn remember_session(&mut self, agent_session_id: Option<String>) {
        if self.agent_session_id == agent_session_id {
            return;
        }
        let id = self.id.clone();
        let stored = agent_session_id.clone();
        let store = &self.core.store;
        let saved = store.call(move |db| threads::set_agent_session(db, &id, stored.as_deref()));
        self.logged("saving the agent's session", saved.await);
        self.agent_session_id = agent_session_id;
    }

    /// What only lived in the agent's process.
    async fn agent_state_ended(&mut self) {
        self.expire_prompts().await;
        self.remote_control_ended().await;
        // No word to end a compaction comes from an agent that is gone.
        if self.state.meta.compacting.is_some() {
            self.set_meta(|meta| meta.compacting = None).await;
        }
        self.background_ended().await;
    }

    /// Prompts nobody can answer any more, because the agent that asked is gone.
    async fn expire_prompts(&mut self) {
        let waiting: Vec<Item> = self
            .state
            .items
            .iter()
            .filter(|item| is_waiting(&item.body))
            .cloned()
            .collect();
        for item in waiting.into_iter().map(rewind::over) {
            self.emit(ThreadEvent::Upsert { item }).await;
        }
    }

    async fn notice(&mut self, kind: NoticeKind, text: String) {
        let compacted = None;
        self.show(ItemBody::Notice {
            kind,
            text,
            compacted,
        })
        .await;
    }

    async fn show(&mut self, body: ItemBody) {
        let item = Item {
            id: ItemId(new_id()),
            turn_id: None,
            parent_id: None,
            at_ms: now_ms(),
            body,
        };
        self.emit(ThreadEvent::Upsert { item }).await;
    }

    /// Stored before the reply, so a chat created after it starts on this pick.
    async fn remember_pick(
        &self,
        pick: impl FnOnce(&Connection) -> anyhow::Result<()> + Send + 'static,
    ) {
        if self.kind != AgentKind::Claude {
            return;
        }
        let saved = self.core.store.call(move |db| pick(db)).await;
        self.logged("saving the owner's pick", saved);
    }

    /// An agent that has not listed its models yet keeps the list the chat already shows; a
    /// new list is what the next new chat offers before its own agent runs.
    fn known_models(&self, meta: &mut ThreadMeta) {
        if meta.models.is_empty() {
            meta.models = self.state.meta.models.clone();
            meta.efforts = self.state.meta.efforts.clone();
            meta.model_efforts = self.state.meta.model_efforts.clone();
            return;
        }
        let known = &self.state.meta;
        if self.kind != AgentKind::Claude
            || (meta.models == known.models
                && meta.efforts == known.efforts
                && meta.model_efforts == known.model_efforts)
        {
            return;
        }
        let catalog = Catalog {
            models: meta.models.clone(),
            efforts: meta.efforts.clone(),
            model_efforts: meta.model_efforts.clone(),
        };
        let core = self.core.clone();
        tokio::spawn(async move {
            let saved = core
                .store
                .call(move |db| prefs::remember_catalog(db, &catalog))
                .await;
            if let Err(err) = saved {
                tracing::error!("saving the models Claude offers failed: {err:#}");
            }
        });
    }

    /// The agent knows nothing of earlier compactions; the core adds the last one to a
    /// compaction the agent starts.
    async fn known_last_compaction(&self, meta: &mut ThreadMeta) {
        let Some(compacting) = meta.compacting.as_mut() else {
            return;
        };
        if let Some(known) = &self.state.meta.compacting
            && known.started_ms == compacting.started_ms
        {
            compacting.last = known.last;
            return;
        }
        match self.core.store.call(|db| prefs::last_compaction(db)).await {
            Ok(last) => compacting.last = last,
            Err(err) => tracing::error!("reading the last compaction failed: {err:#}"),
        }
    }

    async fn remember_compaction(&self, compacted: &Compacted) {
        let compacted = *compacted;
        let saved = self
            .core
            .store
            .call(move |db| prefs::remember_compaction(db, &compacted))
            .await;
        if let Err(err) = saved {
            tracing::error!("saving the compaction's figures failed: {err:#}");
        }
    }

    async fn remember_commands(&self, commands: Vec<SlashCommand>, long_ago: bool) {
        if self.kind != AgentKind::Claude {
            return;
        }
        let project = self.project_id.clone();
        let saved = self
            .core
            .store
            .call(move |db| prefs::remember_commands(db, &project, &commands, long_ago))
            .await;
        if let Err(err) = saved {
            tracing::error!("saving the commands Claude listed failed: {err:#}");
        }
    }

    /// The idle clock runs only while the agent has nothing to do and waits for nothing.
    fn set_idle(&mut self, idle: bool) {
        let idle = idle
            && self.agent.is_some()
            && !self.busy()
            && !self.holds_messages()
            && !self.is_held();
        let since = idle.then(Instant::now);
        if since.is_none() && self.idle_since.is_none() {
            return;
        }
        self.idle_since = since;
        let remote = self.remote_control_on();
        let in_background = self.tasks_running().next().is_some();
        let idle = since.map(|since| Idle {
            since,
            remote,
            in_background,
        });
        self.core.threads.set_idle(&self.id, idle);
    }

    /// Saves the chat with its position in the agent's records, then lets the host forget the
    /// records the save covers. True once the chat is stored as it is.
    async fn save(&mut self) -> bool {
        if self.agent.as_ref().is_some_and(|agent| agent.unmarked) {
            self.save_waiting = true;
            self.storage.due = None;
            return false;
        }
        let point = self.agent_point();
        let saved = self
            .storage
            .save(&self.core, &self.id, &self.state, point)
            .await;
        if saved && let Some(link) = &self.link {
            link.control.saved(self.position.seq);
        }
        saved
    }

    async fn close_down(&mut self) {
        self.settle().await;
        let waits = self.holds_messages();
        if waits {
            // What it started on in its last moments must not go to the next agent too.
            self.end_agent(QUIT_WAIT).await;
        }
        if waits || matches!(self.work, Work::Stopped(_)) {
            let resumable = self.mid_turn() && self.agent_session_id.is_some();
            self.take_back().await;
            let failed = self.state.status == ThreadStatus::Failed;
            if !resumable && !failed {
                self.turn_closed().await;
                let status = if self.queued().is_empty() {
                    ThreadStatus::Idle
                } else {
                    // The next core makes the start this one did not see through.
                    ThreadStatus::Starting
                };
                self.set_status(status).await;
            }
        }
        self.save().await;
        self.let_go();
    }
}

fn remove_tape(tape: &Path) {
    if let Err(err) = gone(std::fs::remove_file(tape)) {
        tracing::warn!(tape = %tape.display(), %err, "could not delete a tape");
    }
}

/// The alert a new card asks for: one that waits for the owner.
fn prompt_alert(body: &ItemBody) -> Option<(AlertKind, String)> {
    match body {
        ItemBody::Approval(approval) if approval.state == Decision::Pending => Some((
            AlertKind::Approval,
            format!("Wants to {}", lower_first(&approval.title)),
        )),
        ItemBody::Question(question) if question.state == Decision::Pending => {
            let text = question
                .prompts
                .first()
                .map(|prompt| prompt.question.clone())
                .unwrap_or_default();
            Some((AlertKind::Question, text))
        }
        ItemBody::PlanProposal { state, .. } if *state == Decision::Pending => {
            Some((AlertKind::Plan, "Plan ready for review".to_owned()))
        }
        _ => None,
    }
}

/// "Run the tests" reads as "Wants to run the tests"; a word in capitals such as "README" stays.
fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(first), Some(second)) if first.is_uppercase() && second.is_lowercase() => {
            first.to_lowercase().chain(text.chars().skip(1)).collect()
        }
        _ => text.to_owned(),
    }
}

fn is_waiting(body: &ItemBody) -> bool {
    prompt_alert(body).is_some()
}
