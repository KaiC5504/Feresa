//! The interface every agent driver meets: start one agent for a thread, send it what the user
//! does, receive the thread's events back.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use feresa_helper_protocol::Record;
use feresa_protocol::{
    AgentKind, ContextReport, Decision, ImageInput, ItemId, SlashCommand, ThreadEvent,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::claude::{Position, ReplayFailure, SpawnTag};
use crate::host::{BoxFuture, Child, ChildControl, ChildKey, ProcessHost};
use crate::locate::Install;
use crate::process::Exit;

/// Also kept in a chat child's tag, which a later core reads back: fields may be added, with
/// a default for tags that lack them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThreadStart {
    pub cwd: PathBuf,
    pub resume: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub mode: Option<String>,
    /// Carry on a turn that was cut off, without a new message.
    pub continue_interrupted: bool,
    /// Feresa's own MCP server, which the agent starts for itself.
    pub mcp: Option<McpLaunch>,
    /// Feresa's rules for every chat, which its driver adds to the agent's own instructions.
    pub rules: Option<String>,
    /// Where the agent and all it starts put their temporary files.
    pub temp: Option<PathBuf>,
    /// Its MCP server has the tool that sets the owner's list of steps.
    #[serde(default)]
    pub sets_progress: bool,
    /// Leaves out the folder's own settings, hooks, MCP servers and instructions, which are a
    /// stranger's there and would run as the agent starts.
    #[serde(default)]
    pub without_folders_own: bool,
}

/// The command line of a stdio MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpLaunch {
    pub command: PathBuf,
    pub args: Vec<String>,
}

/// Where the agent stops to ask its host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HookPoint {
    /// Before a shell command runs; no answer in time blocks the command.
    BeforeShell,
    /// Before an edit, an agent call or a new worktree of Claude Code's own.
    BeforeWork,
    /// Before a web page is fetched.
    BeforeWeb,
    /// Before a tool of another server that may run a shell command; no answer in time blocks it.
    BeforeOther,
    /// After a shell command, an agent call or a move to or from such a worktree; no answer in time changes nothing.
    AfterTool,
    /// The same, for one that failed.
    AfterFailure,
    /// As a subagent starts, which reads what it is told before its task; no answer in time
    /// changes nothing.
    AgentStart,
}

/// A tool call the agent asks its host about, or a subagent's start, which has no tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HookAsk {
    pub id: String,
    pub point: HookPoint,
    pub tool: String,
    /// The same for the hooks before and after one call.
    pub call: Option<String>,
    pub input: Value,
    /// What the call gave, or its error; null before it ran.
    pub output: Value,
    pub cwd: PathBuf,
    /// The subagent making the call or starting; `None` for the main agent.
    pub agent_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookAnswer {
    Nothing,
    /// Text the model reads beside the tool's result, or a subagent as it starts.
    Tell(String),
    /// Keeps a call from running, with the reason the model is given. Only before one.
    Refuse(String),
    /// Has the owner decide on the call, whatever the chat's mode, with why. Only before one.
    Ask(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    Send {
        item_id: ItemId,
        text: String,
        images: Vec<ImageInput>,
        /// Picked by the caller, since the mapper makes no random numbers; Claude Code names
        /// the message by it when it takes it in.
        uuid: String,
    },
    /// Ends the running turn and the tool call it is in; background tasks carry on.
    Stop,
    /// For a message given during a turn that the agent has not taken in yet: the commands and
    /// agents the turn waits on carry on in the background, so that it reads the message next.
    /// Nothing is stopped.
    SendNow {
        item_id: ItemId,
    },
    /// Stops one background task (an agent, a command, a monitor) by its id in the thread's
    /// `background_tasks`, with whatever it started; the rest of the thread carries on.
    StopTask {
        task_id: String,
    },
    Approval {
        item_id: ItemId,
        decision: Decision,
    },
    Question {
        item_id: ItemId,
        answers: Vec<Vec<String>>,
    },
    Plan {
        item_id: ItemId,
        approve: bool,
        feedback: Option<String>,
    },
    SetModel {
        model: String,
        effort: Option<String>,
    },
    SetMode {
        mode: String,
    },
    RemoteControl {
        enabled: bool,
    },
    /// Asks for the context report, which comes back as `Output::Context`.
    ContextUsage,
    /// Answers an `Output::Hook`; does nothing once the agent has withdrawn it.
    Hook {
        id: String,
        answer: HookAnswer,
    },
    /// Ends the agent's whole process tree at once, without the grace period dropping `input`
    /// gives; `Exited` follows once no process of the tree is left.
    Kill,
    /// The driver stops and leaves the agent running with its input open, for a later core to
    /// reattach; no `Exited` follows.
    Detach,
}

/// What a running agent sends back.
///
/// How a turn ends, which the receiver relies on to tell an ended turn from a cut-off one:
/// - Every turn ends with exactly one `TurnEnded`, whatever its outcome, and is over then.
/// - While the program lives, a `TurnEnded` is followed by a `Status` saying what the agent
///   does next (normally `Idle`).
/// - When the program ends while a turn is open, the driver closes that turn itself with
///   `TurnEnded { outcome: Failed, usage: None }` (`Stopped` once it was given `Stop`), sends
///   no `Status`, and then `Exited`.
/// - So an `Exited` that comes after a failed turn without usage, with no `Status` or
///   `TurnStarted` in between, means the program died in the middle of that turn, and the
///   receiver may start it again to carry the turn on. A failed turn without usage followed by
///   a `Status` is an ordinary failed turn.
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "nearly every output is an event; boxing it would allocate once per event"
)]
pub enum Output {
    /// In order; whoever receives them gives them their seq.
    Event(ThreadEvent),
    /// The agent's own session id: keep it, pass it back as `resume`.
    AgentSession(String),
    /// The agent has started on a message it was given, which its conversation has from then on.
    /// Said of every message, also of one that starts a turn; until then it is lost should the
    /// agent end. One that starts a turn is named after that turn's start.
    Taken(ItemId),
    /// The agent dropped a message it was given before it started on it.
    Dropped(ItemId),
    /// The agent was given `Stop`. The message is the one its turn was for, when it had not started
    /// on it; no other agent is given that one.
    Stopped(Option<ItemId>),
    /// The agent's answer to a context report request, after each turn or when asked; `None`
    /// when it refused.
    Context(Option<ContextReport>),
    /// How far into the child's records the outputs before it reach; sent after each record and
    /// each input.
    Mark(Position),
    /// Always the last output. When the program died mid-turn it comes right after the
    /// `TurnEnded` the driver closed that turn with.
    Exited(Exit),
    /// The version of the program running.
    Program(String),
    /// The slash commands the agent just listed, also when they are the ones it listed before.
    Commands(Vec<SlashCommand>),
    /// The agent waits for an `Input::Hook` with this id. Asked again after a reattach when it
    /// was still unanswered.
    Hook(HookAsk),
}

/// Dropping `input` ends the agent politely (end of input, then a kill after 3 s). When the
/// host's records end without an exit, because the core left the host, `output` ends with no
/// `Exited`.
pub struct Running {
    pub input: mpsc::Sender<Input>,
    pub output: mpsc::Receiver<Output>,
    /// The host child the agent runs as, for drivers that run one.
    pub link: Option<ChildLink>,
}

#[derive(Clone)]
pub struct ChildLink {
    pub key: ChildKey,
    pub pid: u32,
    pub control: ChildControl,
}

/// A child a previous core left running, to be taken over.
pub struct Reattach {
    /// Attached from the seq after the tape's last record.
    pub child: Child,
    pub tag: SpawnTag,
    /// The child's tape, read before attaching.
    pub tape: Vec<Record>,
    /// What the chat's last save reflects.
    pub saved: Position,
    /// The host's last seq for the child when it was reported; records up to it are replayed
    /// before the agent goes live.
    pub last_seq: u64,
}

pub struct Reattached {
    /// Starts with what happened after the save, then carries on live.
    pub running: Running,
    /// What the saved chat already reflects: for the receiver's own state, not for its items.
    pub silent: Vec<Output>,
    /// The messages the agent was given and had not started on as the chat was saved, oldest first;
    /// what it did with them since comes as output.
    pub given: Vec<ItemId>,
}

pub trait AgentDriver: Send + Sync + 'static {
    fn kind(&self) -> AgentKind;
    fn start(&self, spec: ThreadStart, thread_id: &str) -> BoxFuture<'static, io::Result<Running>>;
    /// On failure the child has been killed.
    fn reattach(&self, r: Reattach) -> BoxFuture<'static, Result<Reattached, ReplayFailure>> {
        r.child.control.kill();
        Box::pin(async { Err(ReplayFailure::BadTag) })
    }

    /// The installed program the driver runs, when it runs one.
    fn install(&self) -> Option<&Install> {
        None
    }
}

/// Takes back an agent that runs in `host`. Unlike a start it needs no driver, and so no installed
/// program, which cannot always be found: it may be updating, or the PC too busy to run it.
pub fn reattach(
    kind: AgentKind,
    host: Arc<dyn ProcessHost>,
    r: Reattach,
) -> BoxFuture<'static, Result<Reattached, ReplayFailure>> {
    match kind {
        AgentKind::Claude => Box::pin(crate::claude::reattach(host, r)),
        AgentKind::Codex => {
            r.child.control.kill();
            Box::pin(async { Err(ReplayFailure::BadTag) })
        }
    }
}

pub struct ClaudeDriver {
    pub install: Install,
    pub host: Arc<dyn ProcessHost>,
}

impl AgentDriver for ClaudeDriver {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn start(&self, spec: ThreadStart, thread_id: &str) -> BoxFuture<'static, io::Result<Running>> {
        Box::pin(crate::claude::start(
            self.install.clone(),
            self.host.clone(),
            spec,
            thread_id.to_owned(),
        ))
    }

    fn reattach(&self, r: Reattach) -> BoxFuture<'static, Result<Reattached, ReplayFailure>> {
        reattach(AgentKind::Claude, self.host.clone(), r)
    }

    fn install(&self) -> Option<&Install> {
        Some(&self.install)
    }
}
