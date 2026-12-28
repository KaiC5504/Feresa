//! Claude Code's lines turned into a thread's events, pure and synchronous, so a recording can be
//! replayed through it without a process. Answers the CLI needs (permission replies, refusals of
//! requests this driver does not serve) come out as lines to write.
//!
//! The same lines must give the same effects every time, so that replaying what an agent said
//! rebuilds its chat exactly: no clock, no random number, and no map whose order reaches the
//! output.
#![deny(clippy::iter_over_hash_type)]

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Mutex;

use feresa_protocol::{
    APP_ACT_TOOL, APP_LOOK_TOOL, APP_OPEN_TOOL, ASK_DELETE_TOOL, AccountKind, Approval, BATCH_TOOL,
    Choice, Compacted, Compacting, Completed, ContextReport, ContextUse, DRAFT_TOOL, Decision,
    DeltaField, DiffLine, FINISH_TOOL, FileChange, FileDiff, GUIDE_TOOL, Hunk, Item, ItemBody,
    ItemId, LineKind, MOVE_TOOL, McpServer, ModelEfforts, NoticeKind, OPEN_FILE_TOOL,
    PAGE_ACT_TOOL, PAGE_LOG_TOOL, PAGE_LOOK_TOOL, PAGE_OPEN_TOOL, PAGE_READ_TOOL, PAGE_RUN_TOOL,
    PHONE_LOG_TOOL, POST_TOOL, PROGRAMS_TOOL, PROGRESS_TOOL, Question, QuestionOption,
    QuestionPrompt, READ_LOCAL_ISSUES_TOOL, RateLimit, RemoteControl, SCREEN_ACT_TOOL,
    SCREEN_LOOK_TOOL, SCREEN_OPEN_TOOL, SIMULATOR_ACT_TOOL, SIMULATOR_LOOK_TOOL,
    SIMULATOR_OPEN_TOOL, SKILL_TOOL, STOP_PROGRAM_TOOL, SlashCommand, StepStatus, TaskKind,
    ThreadEvent, ThreadMeta, ThreadStatus, TodoEntry, TodoStatus, ToolKind, ToolResult, ToolStep,
    TurnId, TurnOutcome, UPDATE_LOCAL_ISSUE_TOOL, UPDATE_TOOL, Usage, asked_folders_in,
    draft_id_in, finish_facts_in, finish_still_here_in, skill_id_in,
};
use serde_json::{Map, Value};

use super::args::DEFAULT_MODE;
use super::control;
use super::tasks::Tasks;
use super::wire::{self, Block, Content, Delta, Line, StreamEvent, System};
use crate::driver::{HookAnswer, HookAsk, HookPoint, ThreadStart};

const ASK_MODE: &str = "default";
const PLAN_MODE: &str = "plan";

/// Longest text or command output kept in a tool step's result.
const MAX_RESULT: usize = 64 << 10;
/// Longest string kept whole in a tool's input or an unknown message, which are sent again with
/// every change of the item.
const MAX_FIELD: usize = 4 << 10;
/// Most diff lines kept for one file, the longest line, and the most bytes of lines.
const MAX_DIFF_LINES: usize = 2000;
const MAX_DIFF_LINE: usize = 2 << 10;
const MAX_DIFF_BYTES: usize = 256 << 10;

const UNREADABLE_COMMAND: &str = "Feresa could not read this command, so it was not run.";
const COMPACT_FAILED: &str = "Compacting failed. The conversation was not shortened.";

#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::large_enum_variant,
    reason = "nearly every effect is an event; boxing it would allocate once per event"
)]
pub enum Effect {
    Event(ThreadEvent),
    /// The agent's own session id, whenever it is first known or changes.
    Session(String),
    /// A line to write to the CLI's stdin.
    Write(String),
    /// The CLI has started on a message the user sent: it is no longer waiting in its queue.
    Taken(ItemId),
    /// The CLI dropped a message before it started on it.
    Dropped(ItemId),
    /// The owner's stop went out, with the message the turn was opened for when the CLI had not
    /// started on it.
    Stopped(Option<ItemId>),
    /// The CLI's context report, or `None` when it refused to give one.
    Context(Option<ContextReport>),
    /// The version of Claude Code running, from its reply to initialize.
    Program(String),
    /// The slash commands Claude Code just listed, also when they are the ones it listed before.
    Commands(Vec<SlashCommand>),
    /// The CLI waits for the host's word on a tool call.
    Hook(HookAsk),
}

/// What a request this side sent asked for, so its reply can be put to use.
#[derive(Debug, Clone)]
pub(super) enum HostRequest {
    Initialize,
    /// With the uuids of the messages that waited as it was sent.
    Interrupt {
        waiting: Vec<String>,
    },
    SetModel {
        model: String,
    },
    SetEffort {
        effort: String,
    },
    SetMode {
        mode: String,
    },
    RemoteControl {
        enabled: bool,
    },
    ContextUsage,
    StopTask {
        task_id: String,
    },
    /// To move a tool call the turn waits on to the background.
    Background,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PendingKind {
    Tool,
    Question,
    Plan,
}

/// A permission request of the CLI's that waits for the user.
#[derive(Debug, Clone)]
pub(super) struct Pending {
    pub request_id: String,
    pub kind: PendingKind,
    pub input: Value,
    pub suggestions: Vec<Value>,
    pub can_allow_for_session: bool,
    pub tool_use_id: Option<String>,
}

#[derive(Debug, Clone)]
pub(super) struct Turn {
    pub id: TurnId,
    /// The uuid of the message it was opened for as that was written, which the CLI may start on
    /// only later.
    message: Option<String>,
    /// The CLI said that it started on a message in it.
    begun: bool,
    /// The owner stopped it, so nobody carries it on.
    stopped: bool,
}

/// A message written to the CLI that it has not started on.
#[derive(Debug, Clone)]
pub(super) struct Waiting {
    pub uuid: String,
    pub item_id: ItemId,
    /// A slash command, which waits for the turn to end while texts are folded into it.
    pub command: bool,
    /// What the turn waits on makes way for it.
    pub urgent: bool,
}

/// A tool call of the main agent's that has no result yet.
#[derive(Debug, Clone)]
pub(super) struct OpenCall {
    pub id: String,
    /// The API message that made it, with any others of its batch.
    pub message: String,
    /// The CLI runs it as a task it can move to the background.
    pub movable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Step,
    Subagent,
    Question,
    Plan,
    Todo,
    Draft,
    Batch,
    Finish,
    DeleteAsk,
    Skill,
}

#[derive(Debug, Clone)]
struct ToolUse {
    name: String,
    input: Value,
    role: Role,
}

pub struct Mapper {
    prefix: String,
    /// Counted per kind, so that a kind added later leaves the others' ids as they were.
    serials: BTreeMap<&'static str, u64>,
    /// Requests this side sent that the CLI has not answered, oldest first.
    asked: VecDeque<(String, HostRequest)>,
    /// Oldest first. A message written during a turn waits for the turn's next tool call to end, or
    /// for the turn to end.
    pub(super) waiting: Vec<Waiting>,
    /// Those of them an interrupt's reply no longer counted as queued. The CLI may just have
    /// started on one, so they count as dropped only once the turn is over.
    doubted: Vec<String>,
    /// The CLI says what it does with each message.
    tells: bool,
    pub(super) turn: Option<Turn>,
    turns: u64,
    status: ThreadStatus,
    session: Option<String>,
    meta: ThreadMeta,
    sent_meta: Option<ThreadMeta>,
    /// The `initialize` reply's account, cut down to the fields that say how it pays.
    account: Option<Value>,
    key_source: Option<String>,
    efforts_by_model: HashMap<String, Vec<String>>,
    /// The full model name each choice stands for, by the choice's id.
    resolved_models: Vec<(String, String)>,
    /// The mode to go back to when a plan is approved.
    mode_before_plan: String,
    /// Tokens in the context after the main agent's latest request.
    in_context: Option<u64>,
    /// Items of the running turn, in the order made, which later lines may still change.
    items: Vec<Item>,
    index: HashMap<String, usize>,
    tools: HashMap<String, ToolUse>,
    /// Oldest first.
    pub(super) open_calls: Vec<OpenCall>,
    pending: Vec<(ItemId, Pending)>,
    hooks: Vec<HookAsk>,
    /// Sub-agents started in the background that have not stopped, kept past the turn that
    /// started them: Claude Code says when they stop, turns later.
    background: BTreeMap<String, Item>,
    tasks: Tasks,
    /// Per stream (main agent or a subagent): the API message being streamed and its open block.
    stream_message: HashMap<Option<String>, String>,
    open_block: HashMap<Option<String>, (String, usize)>,
    blocks_seen: BTreeMap<String, usize>,
    todo: Todo,
}

/// The permission modes Claude Code offers.
pub fn modes() -> Vec<Choice> {
    let choice = |id: &str, label: &str| Choice {
        id: id.into(),
        label: label.into(),
    };
    vec![
        choice("auto", "Auto"),
        choice(ASK_MODE, "Ask before acting"),
        choice("acceptEdits", "Accept edits"),
        choice(PLAN_MODE, "Plan"),
    ]
}

struct Todo {
    id: ItemId,
    entries: Vec<(String, TodoEntry)>,
    /// The turn it was set in with Feresa's own tool, which tells Claude that a turn that ends on
    /// the last step finishes it. `None` once a later message began other work.
    set_in: Option<TurnId>,
    shown: Option<(Option<TurnId>, i64)>,
}

fn hook_ask(id: &str, point: HookPoint, input: Value) -> serde_json::Result<HookAsk> {
    if point == HookPoint::AgentStart {
        let input: wire::SubagentStart = serde_json::from_value(input)?;
        return Ok(HookAsk {
            id: id.into(),
            point,
            tool: String::new(),
            call: None,
            input: Value::Null,
            output: Value::Null,
            cwd: input.cwd,
            agent_id: Some(input.agent_id),
        });
    }
    let input: wire::HookInput = serde_json::from_value(input)?;
    Ok(HookAsk {
        id: id.into(),
        point,
        tool: input.tool_name,
        call: input.tool_use_id,
        input: input.tool_input,
        output: if input.error.is_null() {
            input.tool_response
        } else {
            input.error
        },
        cwd: input.cwd,
        agent_id: input.agent_id,
    })
}

impl Mapper {
    /// `prefix` makes the ids this mapper invents unique in the thread; a new one per process.
    pub fn new(spec: &ThreadStart, prefix: &str) -> Mapper {
        let mode = spec.mode.clone().unwrap_or_else(|| DEFAULT_MODE.into());
        let mode_before_plan = if mode == PLAN_MODE {
            ASK_MODE.to_string()
        } else {
            mode.clone()
        };
        let meta = ThreadMeta {
            model: spec.model.clone(),
            effort: spec.effort.clone(),
            mode: Some(mode),
            modes: modes(),
            ..ThreadMeta::default()
        };
        Mapper {
            prefix: prefix.to_string(),
            serials: BTreeMap::new(),
            asked: VecDeque::new(),
            waiting: Vec::new(),
            doubted: Vec::new(),
            tells: false,
            turn: None,
            turns: 0,
            status: ThreadStatus::Idle,
            session: None,
            meta,
            sent_meta: None,
            account: None,
            key_source: None,
            efforts_by_model: HashMap::new(),
            resolved_models: Vec::new(),
            mode_before_plan,
            in_context: None,
            items: Vec::new(),
            index: HashMap::new(),
            tools: HashMap::new(),
            open_calls: Vec::new(),
            pending: Vec::new(),
            hooks: Vec::new(),
            background: BTreeMap::new(),
            tasks: Tasks::default(),
            stream_message: HashMap::new(),
            open_block: HashMap::new(),
            blocks_seen: BTreeMap::new(),
            todo: Todo {
                id: ItemId(format!("{prefix}-todo")),
                entries: Vec::new(),
                set_in: None,
                shown: None,
            },
        }
    }

    /// One line from the CLI's stdout. A line that cannot be read is logged and gives nothing.
    pub fn line(&mut self, line: &str, at_ms: i64) -> Vec<Effect> {
        let mut out = Vec::new();
        match wire::parse(line) {
            Ok(line) => self.handle(line, at_ms, &mut out),
            // The line itself is not logged: it may carry the account's identity.
            Err(error) => tracing::warn!(%error, bytes = line.len(), "skipped a line from claude"),
        }
        self.flush_meta(&mut out);
        out
    }

    /// The process has ended: a turn still open is closed, without a status, since what comes
    /// next is the caller's call.
    pub fn exited(&mut self, at_ms: i64) -> Vec<Effect> {
        let mut out = Vec::new();
        self.hooks.clear();
        let outcome = match &self.turn {
            Some(turn) if turn.stopped => TurnOutcome::Stopped,
            _ => TurnOutcome::Failed,
        };
        self.close_turn(outcome, None, &mut out);
        self.waiting.clear();
        // Background agents end with the process.
        let carried: Vec<ItemId> = self
            .background
            .keys()
            .map(|id| ItemId(id.clone()))
            .collect();
        for id in &carried {
            self.update(id, &mut out, close_open);
        }
        self.background.clear();
        self.meta.stop_background(at_ms);
        self.flush_meta(&mut out);
        out
    }

    /// The items waiting for the user's answer, oldest first.
    pub fn awaiting_answer(&self) -> Vec<ItemId> {
        self.pending.iter().map(|(id, _)| id.clone()).collect()
    }

    pub fn open_hooks(&self) -> &[HookAsk] {
        &self.hooks
    }

    pub(super) fn take_hook(&mut self, id: &str) -> Option<HookAsk> {
        let at = self.hooks.iter().position(|ask| ask.id == id)?;
        Some(self.hooks.remove(at))
    }

    pub(super) fn host_request(&mut self, request: HostRequest) -> String {
        let id = self.next_id("r");
        self.asked.push_back((id.clone(), request));
        id
    }

    pub(super) fn forget_requests(&mut self, which: impl Fn(&HostRequest) -> bool) {
        self.asked.retain(|(_, asked)| !which(asked));
    }

    pub(super) fn pending_kind(&self, item_id: &ItemId) -> Option<PendingKind> {
        self.pending
            .iter()
            .find(|(id, _)| id == item_id)
            .map(|(_, p)| p.kind)
    }

    pub(super) fn take_pending(&mut self, item_id: &ItemId) -> Option<Pending> {
        let at = self.pending.iter().position(|(id, _)| id == item_id)?;
        Some(self.pending.remove(at).1)
    }

    /// Changes an item of the running turn and sends it again if it changed.
    pub(super) fn update(
        &mut self,
        item_id: &ItemId,
        out: &mut Vec<Effect>,
        change: impl FnOnce(&mut ItemBody),
    ) {
        let item = match self.index.get(&item_id.0) {
            Some(&at) => &mut self.items[at],
            None => match self.background.get_mut(&item_id.0) {
                Some(item) => item,
                None => return,
            },
        };
        let before = item.body.clone();
        change(&mut item.body);
        if item.body != before {
            out.push(Effect::Event(ThreadEvent::Upsert { item: item.clone() }));
        }
    }

    pub(super) fn set_step_status(
        &mut self,
        tool_use_id: &str,
        status: StepStatus,
        out: &mut Vec<Effect>,
    ) {
        self.update(&ItemId(tool_use_id.into()), out, |body| {
            if let ItemBody::ToolStep(step) = body {
                step.status = status;
            }
        });
    }

    pub(super) fn sync_status(&mut self, out: &mut Vec<Effect>) {
        let status = if self
            .pending
            .iter()
            .any(|(_, p)| p.kind != PendingKind::Question)
        {
            ThreadStatus::NeedsApproval
        } else if !self.pending.is_empty() {
            ThreadStatus::NeedsAnswer
        } else if self.turn.is_some() {
            ThreadStatus::Running
        } else {
            ThreadStatus::Idle
        };
        if status != self.status {
            self.status = status;
            out.push(Effect::Event(ThreadEvent::Status { status }));
        }
    }

    /// Opens a turn, for a `message` the CLI has yet to start on or because the CLI is in one.
    pub(super) fn start_turn(&mut self, message: Option<String>, out: &mut Vec<Effect>) {
        self.turns += 1;
        let id = TurnId(format!("{}-t{}", self.prefix, self.turns));
        out.push(Effect::Event(ThreadEvent::TurnStarted {
            turn_id: id.clone(),
        }));
        self.turn = Some(Turn {
            id,
            begun: message.is_none(),
            message,
            stopped: false,
        });
        self.sync_status(out);
    }

    /// The owner stops the running turn, and with it the message it was opened for.
    pub(super) fn stop_turn(&mut self, out: &mut Vec<Effect>) {
        let own = self.turn.as_mut().and_then(|turn| {
            turn.stopped = true;
            let own = |m: &Waiting| !turn.begun && turn.message.as_ref() == Some(&m.uuid);
            self.waiting.iter().position(own)
        });
        let message = own.map(|at| self.waiting.remove(at).item_id);
        out.push(Effect::Stopped(message));
    }

    /// The CLI started on a message. When it is another than the turn was opened for, the CLI let go
    /// of that one, and a stop or an interrupt was for that one only.
    fn begun(&mut self, uuid: &str) {
        let waits = self.waiting.iter().any(|m| m.uuid == uuid);
        let Some(turn) = self.turn.as_mut().filter(|turn| !turn.begun) else {
            return;
        };
        let own = turn.message.as_deref() == Some(uuid);
        if waits && !own {
            turn.stopped = false;
        }
        turn.begun = own || waits;
    }

    /// The CLI starts on texts in the order they were written, and on slash commands likewise, so
    /// with this one it is done with those of its kind before it too.
    fn taken_through(&mut self, at: usize, out: &mut Vec<Effect>) {
        let command = self.waiting[at].command;
        self.taken(at, |m| m.command == command, out);
    }

    /// The message at `at` and `those` before it wait no longer.
    fn taken(&mut self, at: usize, those: impl Fn(&Waiting) -> bool, out: &mut Vec<Effect>) {
        let last = &self.waiting[at].uuid;
        self.doubted.retain(|doubted| doubted != last);
        if self.todo.set_in.as_ref() != self.turn.as_ref().map(|turn| &turn.id) {
            self.todo.set_in = None;
        }
        for message in self.waiting.extract_if(..=at, |m| those(m)) {
            out.push(if self.doubted.contains(&message.uuid) {
                Effect::Dropped(message.item_id)
            } else {
                Effect::Taken(message.item_id)
            });
        }
    }

    /// The turn an interrupt ended is over, and what the CLI had not started on by then it dropped.
    fn drop_doubted(&mut self, out: &mut Vec<Effect>) {
        let doubted = std::mem::take(&mut self.doubted);
        self.waiting.retain(|message| {
            let dropped = doubted.contains(&message.uuid);
            if dropped {
                out.push(Effect::Dropped(message.item_id.clone()));
            }
            !dropped
        });
    }

    /// Messages written to the CLI that it has not started on, oldest first.
    pub fn unread(&self) -> Vec<ItemId> {
        self.waiting.iter().map(|m| m.item_id.clone()).collect()
    }

    fn next_id(&mut self, kind: &'static str) -> String {
        let serial = self.serials.entry(kind).or_insert(0);
        *serial += 1;
        format!("{}-{kind}{serial}", self.prefix)
    }

    fn handle(&mut self, line: Line, at_ms: i64, out: &mut Vec<Effect>) {
        match line {
            Line::StreamEvent(line) => self.stream(line, at_ms, out),
            Line::Assistant(line) => self.assistant(line, at_ms, out),
            Line::User(line) => self.user(line, at_ms, out),
            Line::Result(line) => self.result(line, at_ms, out),
            Line::System(system) => self.system(system, at_ms, out),
            Line::ControlRequest(request) => self.cli_request(request, at_ms, out),
            Line::ControlResponse(reply) => self.reply(reply.response, at_ms, out),
            Line::ControlCancel(cancel) => self.cancel(&cancel.request_id, out),
            Line::CommandLifecycle(lifecycle) => {
                self.tells = true;
                // A message folded into the running turn starts too; that is no new turn.
                if lifecycle.state == "started" {
                    if self.turn.is_none() {
                        self.start_turn(None, out);
                    }
                    self.begun(&lifecycle.command_uuid);
                }
                let at = self
                    .waiting
                    .iter()
                    .position(|m| m.uuid == lifecycle.command_uuid);
                match (at, lifecycle.state.as_str()) {
                    (Some(at), "started" | "completed") => self.taken_through(at, out),
                    (Some(at), "cancelled") => {
                        out.push(Effect::Dropped(self.waiting.remove(at).item_id));
                    }
                    _ => {}
                }
            }
            Line::RateLimit(line) => {
                let limits = rate_limits(&line.rate_limit_info);
                if !limits.is_empty() {
                    self.meta.rate_limits = limits;
                }
            }
            Line::ConversationReset(_) => {}
            Line::ToolProgress(line) => {
                let (Some(id), Some(elapsed)) =
                    (line.parent_tool_use_id, line.elapsed_time_seconds)
                else {
                    return;
                };
                self.update(&ItemId(id), out, |body| {
                    if let ItemBody::ToolStep(step) = body {
                        step.elapsed_s = Some(elapsed.max(0.0).round() as u64);
                    }
                });
            }
            Line::Unknown { kind, .. } => unrecognised(&kind),
        }
    }

    fn stream(&mut self, line: wire::StreamEventLine, at_ms: i64, out: &mut Vec<Effect>) {
        let parent = line.parent_tool_use_id;
        match line.event {
            StreamEvent::MessageStart { message } => {
                if parent.is_none()
                    && let Some(usage) = message.usage
                {
                    self.note_context(&usage);
                }
                self.stream_message.insert(parent, message.id);
            }
            StreamEvent::MessageDelta { usage } => {
                if parent.is_none()
                    && let Some(usage) = usage
                {
                    self.note_context(&usage);
                }
            }
            StreamEvent::ContentBlockStart {
                index,
                content_block,
            } => {
                let Some(message) = self.stream_message.get(&parent).cloned() else {
                    return;
                };
                self.open_block
                    .insert(parent.clone(), (message.clone(), index));
                let id = block_id(&message, index);
                match content_block {
                    Block::Text { text } => self.grow(id, text, false, &parent, at_ms, out),
                    Block::Thinking { thinking } => {
                        self.grow(id, thinking, true, &parent, at_ms, out)
                    }
                    _ => {}
                }
            }
            StreamEvent::ContentBlockDelta { index, delta } => {
                let Some(message) = self.stream_message.get(&parent) else {
                    return;
                };
                let id = block_id(message, index);
                match delta {
                    Delta::TextDelta { text } => self.grow(id, text, false, &parent, at_ms, out),
                    Delta::ThinkingDelta { thinking } => {
                        self.grow(id, thinking, true, &parent, at_ms, out)
                    }
                    Delta::Other => {}
                }
            }
            StreamEvent::ContentBlockStop { index } => {
                let Some(message) = self.stream_message.get(&parent).cloned() else {
                    return;
                };
                if self.open_block.get(&parent) == Some(&(message.clone(), index)) {
                    self.open_block.remove(&parent);
                }
                self.update(&ItemId(block_id(&message, index)), out, close_text);
            }
            StreamEvent::Other => {}
        }
    }

    /// Appends streamed text to a text or thinking item, making the item with its first text.
    /// Thinking shown as token counts only streams empty text, which makes no item.
    fn grow(
        &mut self,
        id: String,
        text: String,
        thinking: bool,
        parent: &Option<String>,
        at_ms: i64,
        out: &mut Vec<Effect>,
    ) {
        if text.is_empty() {
            return;
        }
        match self.index.get(&id) {
            Some(&at) => {
                if let ItemBody::AssistantText { text: so_far, .. }
                | ItemBody::Thinking { text: so_far, .. } = &mut self.items[at].body
                {
                    so_far.push_str(&text);
                    out.push(Effect::Event(ThreadEvent::TextDelta {
                        item_id: ItemId(id),
                        field: DeltaField::Text,
                        text,
                    }));
                }
            }
            None => {
                let body = text_body(thinking, text, true);
                let item = self.item(id, parent.as_deref(), at_ms, body);
                self.upsert(item, out);
            }
        }
    }

    fn assistant(&mut self, line: wire::MessageLine, at_ms: i64, out: &mut Vec<Effect>) {
        // A failed request's stand-in message; the result reports the same error.
        if line.is_api_error_message {
            return;
        }
        let Content::Blocks(blocks) = line.message.content else {
            return;
        };
        let parent = line.parent_tool_use_id;
        let message = match line.message.id {
            Some(id) => id,
            None => self.next_id("m"),
        };
        for block in blocks {
            let id = block_id(&message, self.block_index(&parent, &message));
            match block {
                Block::Text { text } => self.settle_text(id, text, false, &parent, at_ms, out),
                // The finished thinking block keeps only its signature; the text came streamed.
                Block::Thinking { thinking } if !thinking.is_empty() => {
                    self.settle_text(id, thinking, true, &parent, at_ms, out)
                }
                Block::ToolUse { id, name, input } => {
                    if parent.is_none() && !self.tools.contains_key(&id) {
                        self.open_calls.push(OpenCall {
                            id: id.clone(),
                            message: message.clone(),
                            movable: false,
                        });
                    }
                    self.tool_use(id, name, input, &parent, at_ms, out)
                }
                // Encrypted thinking: nothing to show.
                Block::Other { kind, .. } if kind == "redacted_thinking" => {}
                Block::Other { kind, .. } => unrecognised(&format!("block/{kind}")),
                _ => {}
            }
        }
    }

    /// The position of an `assistant` message's block in its API message. The CLI sends one
    /// message per block when the block is complete, before its `content_block_stop`.
    fn block_index(&mut self, parent: &Option<String>, message: &str) -> usize {
        let seen = self.blocks_seen.entry(message.to_string()).or_insert(0);
        let index = match self.open_block.get(parent) {
            Some((open, index)) if open == message => *index,
            _ => *seen,
        };
        *seen = (*seen).max(index + 1);
        index
    }

    /// A text or thinking block as finished, which is what counts over what was streamed.
    fn settle_text(
        &mut self,
        id: String,
        text: String,
        thinking: bool,
        parent: &Option<String>,
        at_ms: i64,
        out: &mut Vec<Effect>,
    ) {
        if self.index.contains_key(&id) {
            self.update(&ItemId(id), out, |body| {
                if let ItemBody::AssistantText {
                    text: so_far,
                    streaming,
                }
                | ItemBody::Thinking {
                    text: so_far,
                    streaming,
                } = body
                {
                    *so_far = text;
                    *streaming = false;
                }
            });
        } else if !text.is_empty() {
            let item = self.item(
                id,
                parent.as_deref(),
                at_ms,
                text_body(thinking, text, false),
            );
            self.upsert(item, out);
        }
    }

    fn tool_use(
        &mut self,
        id: String,
        name: String,
        input: Value,
        parent: &Option<String>,
        at_ms: i64,
        out: &mut Vec<Effect>,
    ) {
        if self.tools.contains_key(&id) {
            return;
        }
        let role = match name.as_str() {
            "AskUserQuestion" => Role::Question,
            "ExitPlanMode" => Role::Plan,
            "TaskCreate" | "TaskUpdate" | "TaskGet" | "TaskList" | "TodoWrite" | "TodoRead" => {
                Role::Todo
            }
            // The owner follows the main agent's; a subagent has the tool too.
            PROGRESS_TOOL if parent.is_none() => Role::Todo,
            "Agent" | "Task" => Role::Subagent,
            DRAFT_TOOL => Role::Draft,
            BATCH_TOOL => Role::Batch,
            FINISH_TOOL => Role::Finish,
            ASK_DELETE_TOOL => Role::DeleteAsk,
            SKILL_TOOL => Role::Skill,
            _ => Role::Step,
        };
        match role {
            Role::Step => {
                let (kind, title, detail) = describe(&name, &input);
                let step = ToolStep {
                    kind,
                    title,
                    detail: detail.map(|d| shortened(&d, MAX_RESULT)),
                    status: StepStatus::Running,
                    input: bounded(&input),
                    result: None,
                    duration_ms: None,
                    elapsed_s: None,
                };
                let item = self.item(
                    id.clone(),
                    parent.as_deref(),
                    at_ms,
                    ItemBody::ToolStep(step),
                );
                self.upsert(item, out);
            }
            Role::Subagent => {
                let label = text_field(&input, "description")
                    .or_else(|| text_field(&input, "subagent_type"))
                    .unwrap_or_else(|| "Subagent".into());
                let body = ItemBody::Subagent {
                    label,
                    prompt: text_field(&input, "prompt").unwrap_or_default(),
                    status: StepStatus::Running,
                    background: false,
                    latest_step: None,
                    summary: None,
                };
                let item = self.item(id.clone(), parent.as_deref(), at_ms, body);
                self.upsert(item, out);
            }
            Role::Draft => {
                let body = ItemBody::IssueDraft {
                    draft_id: None,
                    title: text_field(&input, "title").unwrap_or_default(),
                    status: StepStatus::Running,
                };
                let item = self.item(id.clone(), parent.as_deref(), at_ms, body);
                self.upsert(item, out);
            }
            Role::Batch => {
                let body = ItemBody::IssueBatch {
                    issues: issue_numbers(&input),
                    kept: None,
                    reason: text_field(&input, "reason").unwrap_or_default(),
                    status: StepStatus::Running,
                };
                let item = self.item(id.clone(), parent.as_deref(), at_ms, body);
                self.upsert(item, out);
            }
            Role::Finish => {
                let body = ItemBody::SafeToRemove {
                    summary: text_field(&input, "summary").unwrap_or_default(),
                    facts: Vec::new(),
                    still_here: Vec::new(),
                    completed: completed_work(&input),
                    how_to_test: lines_of(&input["how_to_test"]),
                    status: StepStatus::Running,
                };
                let item = self.item(id.clone(), parent.as_deref(), at_ms, body);
                self.upsert(item, out);
            }
            Role::DeleteAsk => {
                let body = ItemBody::DeleteAsk {
                    folders: Vec::new(),
                    status: StepStatus::Running,
                };
                let item = self.item(id.clone(), parent.as_deref(), at_ms, body);
                self.upsert(item, out);
            }
            Role::Skill => {
                let body = ItemBody::SkillCard {
                    skill_id: None,
                    name: text_field(&input, "name").unwrap_or_default(),
                    status: StepStatus::Running,
                };
                let item = self.item(id.clone(), parent.as_deref(), at_ms, body);
                self.upsert(item, out);
            }
            Role::Todo if name == "TodoWrite" => {
                self.todo.entries = input
                    .get("todos")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .enumerate()
                    .filter_map(|(n, todo)| {
                        let text = text_field(todo, "content")?;
                        let status = todo_status(todo.get("status")?.as_str()?)?;
                        Some((n.to_string(), TodoEntry { text, status }))
                    })
                    .collect();
                self.show_todo(at_ms, out);
            }
            _ => {}
        }
        self.tools.insert(id, ToolUse { name, input, role });
    }

    fn user(&mut self, line: wire::MessageLine, at_ms: i64, out: &mut Vec<Effect>) {
        // The user's own text, a subagent's prompt, the interrupt marker and command echoes
        // all come as user messages; only tool results and Claude Code's own word that a
        // background agent stopped matter here.
        let main = line.parent_tool_use_id.is_none();
        let blocks = match line.message.content {
            Content::Blocks(blocks) => blocks,
            Content::Text(text) => {
                if main {
                    self.task_notice(&text, out);
                }
                return;
            }
        };
        let single = blocks.len() == 1;
        for block in blocks {
            match block {
                Block::ToolResult {
                    tool_use_id,
                    content,
                    is_error,
                } => {
                    let structured = if single {
                        line.tool_use_result.as_ref()
                    } else {
                        None
                    };
                    self.tool_result(&tool_use_id, &content, is_error, structured, at_ms, out);
                    self.open_calls.retain(|call| call.id != tool_use_id);
                    self.make_way(out);
                }
                Block::Text { text } if main => self.task_notice(&text, out),
                _ => {}
            }
        }
    }

    /// Claude Code's `<task-notification>` message to the main agent, sent when a background
    /// agent stops.
    fn task_notice(&mut self, text: &str, out: &mut Vec<Effect>) {
        let Some(notice) = tag(text, "task-notification") else {
            return;
        };
        let Some(tool_use_id) = tag(notice, "tool-use-id") else {
            return;
        };
        let ended = tag(notice, "status").and_then(subagent_status);
        let summary = tag(notice, "summary").map(String::from);
        self.end_subagent(tool_use_id, ended, summary, out);
    }

    /// Records how a sub-agent stopped, when that is known, and what it said it did.
    fn end_subagent(
        &mut self,
        tool_use_id: &str,
        ended: Option<StepStatus>,
        said: Option<String>,
        out: &mut Vec<Effect>,
    ) {
        // Shell tasks end with the same notice; a sub-agent's foreground command can get it
        // before its result, which must still find the step.
        let agent = self
            .tools
            .get(tool_use_id)
            .is_some_and(|tool| tool.role == Role::Subagent);
        if !agent {
            return;
        }
        self.update(&ItemId(tool_use_id.into()), out, |body| {
            if let ItemBody::Subagent {
                status, summary, ..
            } = body
            {
                if let Some(ended) = ended {
                    *status = ended;
                }
                if said.is_some() {
                    *summary = said;
                }
            }
        });
        if ended.is_some() {
            let steps: Vec<ItemId> = self
                .background
                .values()
                .filter(|item| item.parent_id.as_ref().is_some_and(|p| p.0 == tool_use_id))
                .map(|item| item.id.clone())
                .collect();
            for id in &steps {
                self.update(id, out, close_open);
            }
            self.background.retain(|id, item| {
                id != tool_use_id && item.parent_id.as_ref().is_none_or(|p| p.0 != tool_use_id)
            });
        }
    }

    fn tool_result(
        &mut self,
        tool_use_id: &str,
        content: &Value,
        is_error: bool,
        structured: Option<&Value>,
        at_ms: i64,
        out: &mut Vec<Effect>,
    ) {
        let Some(tool) = self.tools.get(tool_use_id).cloned() else {
            return;
        };
        let item_id = ItemId(tool_use_id.into());
        match tool.role {
            Role::Step => {
                let text = content_text(content);
                let posted = (tool.name == POST_TOOL && !is_error)
                    .then(|| issue_number(&text))
                    .flatten();
                let result = if is_error {
                    ToolResult::Error {
                        message: shortened(&text, MAX_RESULT),
                    }
                } else {
                    step_result(&tool.name, &tool.input, text, structured)
                };
                self.update(&item_id, out, |body| {
                    if let ItemBody::ToolStep(step) = body {
                        if step.status != StepStatus::Denied {
                            step.status = if is_error {
                                StepStatus::Failed
                            } else {
                                StepStatus::Done
                            };
                        }
                        step.result = Some(result);
                        if posted.is_some() {
                            step.detail = posted;
                        }
                    }
                });
            }
            Role::Draft => {
                // A draft the answer does not name cannot be shown, so it counts as not made.
                let made = if is_error {
                    None
                } else {
                    draft_id_in(&content_text(content)).map(String::from)
                };
                self.update(&item_id, out, |body| {
                    if let ItemBody::IssueDraft {
                        draft_id, status, ..
                    } = body
                    {
                        *status = if made.is_some() {
                            StepStatus::Done
                        } else {
                            StepStatus::Failed
                        };
                        *draft_id = made;
                    }
                });
            }
            Role::Batch => {
                self.update(&item_id, out, |body| {
                    if let ItemBody::IssueBatch { status, .. } = body {
                        *status = if is_error {
                            StepStatus::Failed
                        } else {
                            StepStatus::Done
                        };
                    }
                });
            }
            Role::Finish => {
                let text = content_text(content);
                let found = if is_error {
                    None
                } else {
                    finish_facts_in(&text)
                };
                self.update(&item_id, out, |body| {
                    if let ItemBody::SafeToRemove {
                        facts,
                        still_here,
                        status,
                        ..
                    } = body
                    {
                        if found.is_some() {
                            *still_here = finish_still_here_in(&text);
                        }
                        *status = if found.is_some() {
                            StepStatus::Done
                        } else {
                            StepStatus::Failed
                        };
                        *facts = found.unwrap_or_default();
                    }
                });
            }
            Role::DeleteAsk => {
                let asked = if is_error {
                    Vec::new()
                } else {
                    asked_folders_in(&content_text(content))
                };
                self.update(&item_id, out, |body| {
                    if let ItemBody::DeleteAsk { folders, status } = body {
                        *status = if asked.is_empty() {
                            StepStatus::Failed
                        } else {
                            StepStatus::Done
                        };
                        *folders = asked;
                    }
                });
            }
            Role::Skill => {
                let made = if is_error {
                    None
                } else {
                    skill_id_in(&content_text(content)).map(String::from)
                };
                self.update(&item_id, out, |body| {
                    if let ItemBody::SkillCard {
                        skill_id, status, ..
                    } = body
                    {
                        *status = if made.is_some() {
                            StepStatus::Done
                        } else {
                            StepStatus::Failed
                        };
                        *skill_id = made;
                    }
                });
            }
            Role::Subagent => {
                let launched =
                    !is_error && content_text(content).starts_with("Async agent launched");
                let ended = structured
                    .and_then(|s| s.get("status"))
                    .and_then(Value::as_str)
                    .and_then(subagent_status);
                // The chat tells a call Feresa refused from a failed one by the reason.
                let refused = Some(content_text(content))
                    .filter(|text| is_error && text.contains(" hook error: Feresa "));
                self.update(&item_id, out, |body| {
                    if let ItemBody::Subagent {
                        status,
                        background,
                        summary,
                        ..
                    } = body
                    {
                        if let Some(why) = refused {
                            *summary = Some(shortened(&why, MAX_FIELD));
                        }
                        if launched {
                            *background = true;
                        } else {
                            *status = if is_error {
                                StepStatus::Failed
                            } else {
                                ended.unwrap_or(StepStatus::Done)
                            };
                        }
                    }
                });
            }
            Role::Todo if !is_error => self.todo_result(&tool, structured, at_ms, out),
            Role::Todo | Role::Question | Role::Plan => {}
        }
    }

    fn todo_result(
        &mut self,
        tool: &ToolUse,
        structured: Option<&Value>,
        at_ms: i64,
        out: &mut Vec<Effect>,
    ) {
        let field = |name: &str| {
            structured
                .and_then(|s| s.get(name))
                .or_else(|| tool.input.get(name))
                .and_then(id_text)
        };
        let turn = self.turn.as_ref().map(|turn| turn.id.clone());
        self.todo.set_in = turn.filter(|_| tool.name == PROGRESS_TOOL);
        match tool.name.as_str() {
            PROGRESS_TOOL => {
                let Some(steps) = tool.input.get("steps").and_then(Value::as_array) else {
                    return;
                };
                let done = tool.input.get("done").and_then(Value::as_bool) == Some(true);
                let current = tool.input.get("current").and_then(Value::as_u64);
                let current = current.map_or(1, |n| n as usize);
                let entry = |(at, step): (usize, &Value)| {
                    let status = match (at + 1).cmp(&current) {
                        _ if done => TodoStatus::Done,
                        Ordering::Less => TodoStatus::Done,
                        Ordering::Equal => TodoStatus::InProgress,
                        Ordering::Greater => TodoStatus::Pending,
                    };
                    let text = step.as_str()?.to_owned();
                    Some((at.to_string(), TodoEntry { text, status }))
                };
                self.todo.entries = steps.iter().enumerate().filter_map(entry).collect();
            }
            "TaskCreate" => {
                let task = structured.and_then(|s| s.get("task"));
                let Some(id) = task.and_then(|t| t.get("id")).and_then(id_text) else {
                    return;
                };
                let text = task
                    .and_then(|t| text_field(t, "subject"))
                    .or_else(|| text_field(&tool.input, "subject"))
                    .unwrap_or_default();
                let entry = TodoEntry {
                    text,
                    status: TodoStatus::Pending,
                };
                self.todo.entries.push((id, entry));
            }
            "TaskUpdate" => {
                let Some(id) = field("taskId") else {
                    return;
                };
                let status = structured
                    .and_then(|s| s.pointer("/statusChange/to"))
                    .or_else(|| tool.input.get("status"))
                    .and_then(Value::as_str);
                if status == Some("deleted") {
                    self.todo.entries.retain(|(entry_id, _)| *entry_id != id);
                } else if let Some((_, entry)) = self
                    .todo
                    .entries
                    .iter_mut()
                    .find(|(entry_id, _)| *entry_id == id)
                {
                    if let Some(status) = status.and_then(todo_status) {
                        entry.status = status;
                    }
                    if let Some(text) = text_field(&tool.input, "subject") {
                        entry.text = text;
                    }
                }
            }
            _ => return,
        }
        self.show_todo(at_ms, out);
    }

    /// Nothing the last step waits for still runs.
    fn finish_last_step(&mut self, at_ms: i64, out: &mut Vec<Effect>) {
        let runs = self
            .meta
            .background_tasks
            .iter()
            .any(|task| task.ended.is_none());
        let last = self.todo.entries.last_mut();
        if let Some((_, last)) = last.filter(|_| self.todo.set_in.is_some() && !runs)
            && last.status == TodoStatus::InProgress
        {
            last.status = TodoStatus::Done;
            self.show_todo(at_ms, out);
        }
    }

    fn show_todo(&mut self, at_ms: i64, out: &mut Vec<Effect>) {
        let turn_id = self.turn.as_ref().map(|t| t.id.clone());
        let (turn_id, at_ms) = self.todo.shown.get_or_insert((turn_id, at_ms)).clone();
        let item = Item {
            id: self.todo.id.clone(),
            turn_id,
            parent_id: None,
            at_ms,
            body: ItemBody::Todo {
                entries: self.todo.entries.iter().map(|(_, e)| e.clone()).collect(),
            },
        };
        out.push(Effect::Event(ThreadEvent::Upsert { item }));
    }

    fn result(&mut self, line: wire::ResultLine, at_ms: i64, out: &mut Vec<Effect>) {
        // Claude Code refuses to resume a conversation it no longer has with this one line, even
        // when it was given no message. The core says so in its own words, and an agent started
        // ahead of a message makes no turn of it.
        let failure = line.failed().then(|| failure_text(&line));
        let gone = failure.as_deref().is_some_and(super::is_conversation_gone);
        if self.turn.is_none() {
            if gone {
                return;
            }
            self.start_turn(None, out);
        }
        if let Some(session) = line.session_id.clone() {
            self.set_session(session, out);
        }
        let stopped = self.turn.as_ref().is_some_and(|t| t.stopped)
            || line
                .terminal_reason
                .as_deref()
                .is_some_and(|r| r.starts_with("aborted"));
        let outcome = match failure {
            None => TurnOutcome::Completed,
            Some(_) if stopped => TurnOutcome::Stopped,
            Some(text) => {
                if !gone {
                    self.notice(NoticeKind::Error, text, at_ms, out);
                }
                TurnOutcome::Failed
            }
        };
        // A stopped turn, or one that made no request, says nothing true about the context:
        // its result's usage is all zero. The last figure known stands.
        let counted = line.usage.as_ref().is_some_and(|u| u.in_context() > 0);
        if outcome != TurnOutcome::Stopped
            && counted
            && let Some(used) = self.in_context
        {
            let window = |usage: &Value| usage.get("contextWindow").and_then(Value::as_u64);
            let max = self
                .meta
                .model
                .as_ref()
                .and_then(|model| line.model_usage.get(model))
                .and_then(window)
                .or_else(|| line.model_usage.values().filter_map(window).max());
            if let Some(max_tokens) = max {
                self.meta.context = Some(ContextUse {
                    used_tokens: used,
                    max_tokens,
                });
            }
        }
        let usage = line.usage.unwrap_or_default();
        let usage = Usage {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
            cache_read_tokens: usage.cache_read_input_tokens,
            cache_write_tokens: usage.cache_creation_input_tokens,
            cost_usd: line.total_cost_usd,
            duration_ms: line.duration_ms,
        };
        if !self.tells && !gone && !self.waiting.is_empty() {
            // Nothing will say when it starts on one, so the turn's end has to do.
            self.taken(self.waiting.len() - 1, |_| true, out);
        }
        if outcome == TurnOutcome::Completed {
            self.finish_last_step(at_ms, out);
        }
        self.drop_doubted(out);
        // The turn's last word on context and limits goes out before the turn ends.
        self.flush_meta(out);
        self.close_turn(outcome, Some(usage), out);
        self.sync_status(out);
        self.ask_context_usage(out);
    }

    /// Closes what the turn left open and ends it. Nothing the turn made changes after this,
    /// except background agents and their steps still running, which carry on past it.
    fn close_turn(&mut self, outcome: TurnOutcome, usage: Option<Usage>, out: &mut Vec<Effect>) {
        // Compacting runs inside a turn; one that ended without its figures was cut short.
        self.meta.compacting = None;
        let mut agents: BTreeSet<&str> = self.background.keys().map(String::as_str).collect();
        agents.extend(
            self.items
                .iter()
                .filter(|item| {
                    matches!(
                        item.body,
                        ItemBody::Subagent {
                            status: StepStatus::Running,
                            background: true,
                            ..
                        }
                    )
                })
                .map(|item| item.id.0.as_str()),
        );
        let ids: Vec<(ItemId, bool)> = self
            .items
            .iter()
            .map(|item| {
                let agent = agents.contains(item.id.0.as_str());
                let agents_step = item
                    .parent_id
                    .as_ref()
                    .is_some_and(|parent| agents.contains(parent.0.as_str()))
                    && matches!(&item.body, ItemBody::ToolStep(step) if is_open(step.status));
                (item.id.clone(), agent || agents_step)
            })
            .collect();
        for (id, carried) in ids {
            if carried {
                let item = self.items[self.index[&id.0]].clone();
                self.background.insert(id.0, item);
            } else {
                self.update(&id, out, close_open);
            }
        }
        self.pending.clear();
        if let Some(turn) = self.turn.take() {
            out.push(Effect::Event(ThreadEvent::TurnEnded {
                turn_id: turn.id,
                outcome,
                usage,
            }));
        }
        self.items.clear();
        self.index.clear();
        self.tools.retain(|id, _| self.background.contains_key(id));
        self.open_calls.clear();
        self.stream_message.clear();
        self.open_block.clear();
        self.blocks_seen.clear();
    }

    fn system(&mut self, system: System, at_ms: i64, out: &mut Vec<Effect>) {
        match system {
            System::Init(init) => {
                if let Some(session) = init.session_id {
                    self.set_session(session, out);
                }
                if let Some(model) = init.model {
                    self.meta.model = Some(self.model_choice(model));
                    self.refresh_efforts();
                }
                if let Some(mode) = init.permission_mode {
                    self.set_mode(mode);
                }
                if init.api_key_source.is_some() {
                    self.key_source = init.api_key_source;
                }
                self.meta.account = account_kind(self.account.as_ref(), self.key_source.as_deref());
                self.meta.mcp_servers = init
                    .mcp_servers
                    .into_iter()
                    .map(|s| McpServer {
                        name: s.name,
                        status: s.status,
                    })
                    .collect();
                // Every turn opens with this line. It is the only sign of a turn Claude Code starts
                // by itself, as when a background task reports: that has no `command_lifecycle`.
                if self.turn.is_none() {
                    self.start_turn(None, out);
                }
            }
            System::Status(status) => {
                if let Some(mode) = status.permission_mode {
                    self.set_mode(mode);
                }
                if status.status.as_deref() == Some("compacting") && self.meta.compacting.is_none()
                {
                    let used = self.meta.context.as_ref().map(|c| c.used_tokens);
                    self.meta.compacting = Some(Compacting {
                        started_ms: at_ms,
                        from_tokens: self.in_context.or(used),
                        last: None,
                    });
                }
                // A success stays live until `compact_boundary` brings the figures, so the
                // finished notice replaces the live one in the same frame.
                let failed = status.compact_result.is_some_and(|r| r != "success");
                if failed {
                    self.meta.compacting = None;
                    self.notice(NoticeKind::Error, COMPACT_FAILED.into(), at_ms, out);
                }
            }
            System::TaskNotification(task) => {
                if let (Some(id), Some(status)) = (task.task_id.clone(), task.status.as_deref()) {
                    self.tasks
                        .status(&mut self.meta.background_tasks, id, status);
                }
                let Some(tool_use_id) = task.tool_use_id else {
                    return;
                };
                let ended = task.status.as_deref().and_then(subagent_status);
                self.end_subagent(&tool_use_id, ended, task.summary, out);
            }
            System::TaskProgress(task) => {
                let (Some(tool_use_id), Some(step)) = (task.tool_use_id, task.description) else {
                    return;
                };
                self.update(&ItemId(tool_use_id), out, |body| {
                    if let ItemBody::Subagent { latest_step, .. } = body {
                        *latest_step = Some(step);
                    }
                });
            }
            System::TaskStarted(task) => {
                // Only from here on can the CLI move the call, seconds after a command began.
                if task.is_backgrounded == Some(false)
                    && let Some(id) = &task.tool_use_id
                    && let Some(call) = self.open_calls.iter_mut().find(|call| call.id == *id)
                {
                    call.movable = true;
                }
                let tool = task
                    .tool_use_id
                    .as_ref()
                    .and_then(|id| self.tools.get(id))
                    .map(|tool| (tool.name.as_str(), &tool.input));
                self.tasks
                    .started(&mut self.meta.background_tasks, task, tool, at_ms);
                self.make_way(out);
            }
            System::TaskUpdated(task) => {
                if let Some(status) = task.patch.status {
                    self.tasks
                        .status(&mut self.meta.background_tasks, task.task_id, &status);
                }
            }
            System::BackgroundTasks(line) => {
                self.tasks
                    .live(&mut self.meta.background_tasks, line, at_ms);
            }
            System::CompactBoundary(raw) => {
                let number = |name: &str| {
                    raw.pointer(&format!("/compact_metadata/{name}"))
                        .and_then(Value::as_u64)
                };
                let compacted = match (number("pre_tokens"), number("post_tokens")) {
                    (Some(before), Some(after)) => Some(Compacted {
                        before,
                        after,
                        duration_ms: number("duration_ms"),
                    }),
                    _ => None,
                };
                let text = match compacted {
                    Some(Compacted { before, after, .. }) => {
                        format!("The conversation was compacted from {before} to {after} tokens.")
                    }
                    None => "The conversation was compacted.".into(),
                };
                self.meta.compacting = None;
                if let Some(Compacted { after, .. }) = compacted {
                    self.in_context = Some(after);
                    if let Some(context) = self.meta.context.as_mut() {
                        context.used_tokens = after;
                    }
                }
                let id = self.next_id("n");
                let body = ItemBody::Notice {
                    kind: NoticeKind::Compaction,
                    text,
                    compacted,
                };
                let item = self.item(id, None, at_ms, body);
                self.upsert(item, out);
            }
            System::ApiRetry(raw) => {
                let number = |name: &str| raw.get(name).and_then(Value::as_u64);
                let text = match (number("attempt"), number("max_retries")) {
                    (Some(attempt), Some(max)) => {
                        format!("The request failed; retrying ({attempt} of {max}).")
                    }
                    _ => "The request failed; retrying.".into(),
                };
                self.notice(NoticeKind::Retry, text, at_ms, out);
            }
            System::CommandsChanged(raw) => self.commands_listed(&raw, out),
            System::Noise => {}
            System::Unknown { subtype, .. } => unrecognised(&format!("system/{subtype}")),
        }
    }

    fn cli_request(&mut self, line: wire::ControlRequestLine, at_ms: i64, out: &mut Vec<Effect>) {
        let subtype = line
            .request
            .get("subtype")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if subtype == "hook_callback" {
            return self.hook_request(line, out);
        }
        if subtype != "can_use_tool" {
            // Every request needs an answer or the CLI waits for one.
            tracing::warn!(%subtype, "claude asked for something this driver does not serve");
            let error = format!("{subtype} is not supported");
            out.push(Effect::Write(control::reply_error(
                &line.request_id,
                &error,
            )));
            return;
        }
        let ask: wire::CanUseTool = match serde_json::from_value(line.request) {
            Ok(ask) => ask,
            Err(error) => {
                tracing::warn!(%error, "a permission request without the expected fields");
                let deny = control::deny("The permission request could not be read.");
                out.push(Effect::Write(control::reply(&line.request_id, deny)));
                return;
            }
        };
        let step = ask
            .tool_use_id
            .as_ref()
            .and_then(|id| self.index.get(id))
            .map(|&at| self.items[at].clone());
        let (kind, id, body) = match ask.tool_name.as_str() {
            "AskUserQuestion" => {
                let prompts = ask
                    .input
                    .get("questions")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(question_prompt)
                    .collect();
                let body = ItemBody::Question(Question {
                    prompts,
                    answers: None,
                    state: Decision::Pending,
                });
                let id = ask
                    .tool_use_id
                    .clone()
                    .unwrap_or_else(|| self.next_id("question"));
                (PendingKind::Question, id, body)
            }
            "ExitPlanMode" => {
                let body = ItemBody::PlanProposal {
                    markdown: text_field(&ask.input, "plan").unwrap_or_default(),
                    state: Decision::Pending,
                };
                let id = ask
                    .tool_use_id
                    .clone()
                    .unwrap_or_else(|| self.next_id("plan"));
                (PendingKind::Plan, id, body)
            }
            _ => {
                let (kind, title, detail) = describe(&ask.tool_name, &ask.input);
                // The step's title says what was done; the question is whether to do it.
                let title = if ask.tool_name == POST_TOOL {
                    "Post issue".to_string()
                } else {
                    title
                };
                let own = [ask.title.clone(), ask.description.clone()]
                    .into_iter()
                    .flatten()
                    .find(|t| !t.trim().is_empty());
                let (title, detail) = match own {
                    Some(own) => {
                        let told = kind == ToolKind::Command
                            || own.contains(&title)
                            || detail.as_ref().is_some_and(|d| d.contains(&title));
                        // Claude Code's words can leave out the address or tool it is about.
                        let detail = match detail {
                            _ if told => detail,
                            Some(detail) => Some(format!("{title}\n{detail}")),
                            None => Some(title),
                        };
                        (own, detail)
                    }
                    None => (title, detail),
                };
                let body = ItemBody::Approval(Approval {
                    tool_item_id: step.as_ref().map(|s| s.id.clone()),
                    kind,
                    title,
                    detail,
                    can_allow_for_session: !ask.permission_suggestions.is_empty()
                        && !ask.suppress_always_allow_rule,
                    state: Decision::Pending,
                });
                (
                    PendingKind::Tool,
                    format!("approval-{}", line.request_id),
                    body,
                )
            }
        };
        let can_allow_for_session = matches!(
            &body,
            ItemBody::Approval(Approval {
                can_allow_for_session: true,
                ..
            })
        );
        // Never under a subagent, even for its tool: a subagent's fold starts closed and the
        // user must see what waits for them. `tool_item_id` keeps the link to the step.
        let item = self.item(id.clone(), None, at_ms, body);
        self.upsert(item, out);
        if kind == PendingKind::Tool
            && let Some(tool_use_id) = &ask.tool_use_id
        {
            self.set_step_status(tool_use_id, StepStatus::Pending, out);
        }
        self.pending.push((
            ItemId(id),
            Pending {
                request_id: line.request_id,
                kind,
                input: ask.input,
                suggestions: ask.permission_suggestions,
                can_allow_for_session,
                tool_use_id: ask.tool_use_id,
            },
        ));
        self.sync_status(out);
    }

    fn hook_request(&mut self, mut line: wire::ControlRequestLine, out: &mut Vec<Effect>) {
        let id = line.request_id;
        let point = line
            .request
            .get("callback_id")
            .and_then(Value::as_str)
            .and_then(control::hook_point);
        let Some(point) = point else {
            tracing::warn!("claude ran a hook this driver did not register");
            let error = "unknown hook callback";
            out.push(Effect::Write(control::reply_error(&id, error)));
            return;
        };
        let input = line.request.get_mut("input").map(Value::take);
        match hook_ask(&id, point, input.unwrap_or_default()) {
            Ok(ask) => {
                self.hooks.push(ask.clone());
                out.push(Effect::Hook(ask));
            }
            Err(error) => {
                tracing::warn!(?point, %error, "a hook request without the expected fields");
                let answer = match point {
                    HookPoint::BeforeShell => HookAnswer::Refuse(UNREADABLE_COMMAND.into()),
                    HookPoint::BeforeWork
                    | HookPoint::AfterTool
                    | HookPoint::AfterFailure
                    | HookPoint::AgentStart => HookAnswer::Nothing,
                };
                let output = control::hook_output(point, &answer);
                out.push(Effect::Write(control::reply(&id, output)));
            }
        }
    }

    /// The CLI withdrew a request it had sent.
    fn cancel(&mut self, request_id: &str, out: &mut Vec<Effect>) {
        if self.take_hook(request_id).is_some() {
            return;
        }
        let Some(at) = self
            .pending
            .iter()
            .position(|(_, p)| p.request_id == request_id)
        else {
            return;
        };
        let (item_id, pending) = self.pending.remove(at);
        self.update(&item_id, out, |body| match body {
            ItemBody::Approval(Approval { state, .. })
            | ItemBody::Question(Question { state, .. })
            | ItemBody::PlanProposal { state, .. } => *state = Decision::Expired,
            _ => {}
        });
        if let Some(tool_use_id) = pending.tool_use_id {
            self.set_step_status(&tool_use_id, StepStatus::Running, out);
        }
        self.sync_status(out);
    }

    fn reply(&mut self, reply: wire::ControlResponse, at_ms: i64, out: &mut Vec<Effect>) {
        let at = self
            .asked
            .iter()
            .position(|(id, _)| *id == reply.request_id);
        let Some((_, asked)) = at.and_then(|at| self.asked.remove(at)) else {
            tracing::warn!(request = %reply.request_id, "a reply to no request this side sent");
            return;
        };
        if reply.subtype != "success" {
            let error = reply.error.unwrap_or_default();
            tracing::warn!(?asked, %error, "claude refused a request");
            let text = match asked {
                HostRequest::SetModel { model } => format!("Could not switch to {model}: {error}"),
                HostRequest::SetEffort { effort } => {
                    format!("Could not set the effort to {effort}: {error}")
                }
                HostRequest::SetMode { mode } => format!("Could not switch to {mode}: {error}"),
                HostRequest::Initialize => format!("Claude Code did not start properly: {error}"),
                HostRequest::RemoteControl { .. } => error,
                HostRequest::ContextUsage => {
                    out.push(Effect::Context(None));
                    return;
                }
                // The message is read once the call is over, as without it.
                HostRequest::Interrupt { .. } | HostRequest::Background => return,
                HostRequest::StopTask { task_id } => {
                    let task = self.meta.background_tasks.iter().find(|t| t.id == task_id);
                    let name = task.map_or("the task", |t| t.name.as_str());
                    format!("Could not stop {name}: {error}")
                }
            };
            self.notice(NoticeKind::Error, text, at_ms, out);
            return;
        }
        let payload = reply.response.unwrap_or(Value::Null);
        let said = |name: &str| payload.get(name).and_then(Value::as_str).map(String::from);
        match asked {
            HostRequest::Initialize => {
                self.initialized(&payload);
                self.commands_listed(&payload, out);
                if let Some(version) = said("claude_code_version") {
                    out.push(Effect::Program(version));
                }
            }
            // A stopped task leaves the live set before this reply, which says nothing more.
            HostRequest::StopTask { .. } | HostRequest::Background => {}
            HostRequest::Interrupt { waiting } => {
                if let Some(queued) = payload.get("still_queued").and_then(Value::as_array) {
                    let is_queued = |uuid: &String| queued.iter().any(|q| q.as_str() == Some(uuid));
                    let missing = waiting.into_iter().filter(|uuid| !is_queued(uuid));
                    self.doubted.extend(missing);
                }
            }
            HostRequest::SetModel { model } => {
                let chosen = if self.meta.models.iter().any(|m| m.id == model) {
                    model
                } else {
                    self.model_choice(said("model").unwrap_or(model))
                };
                self.meta.model = Some(chosen);
                self.refresh_efforts();
            }
            HostRequest::SetEffort { effort } => self.meta.effort = Some(effort),
            HostRequest::SetMode { mode } => self.set_mode(said("mode").unwrap_or(mode)),
            HostRequest::RemoteControl { enabled } => {
                self.meta.remote_control = enabled.then(|| RemoteControl {
                    url: said("session_url"),
                    name: None,
                });
            }
            HostRequest::ContextUsage => {
                let report = control::context_report(&payload);
                self.meta.compact_at = report.compact_at;
                out.push(Effect::Context(Some(report)));
            }
        }
    }

    fn initialized(&mut self, payload: &Value) {
        self.account = payload.get("account").map(|account| {
            let keep = [
                "subscriptionType",
                "apiProvider",
                "apiKeySource",
                "tokenSource",
            ];
            let kept: Map<String, Value> = keep
                .iter()
                .filter_map(|k| Some((k.to_string(), account.get(*k)?.clone())))
                .collect();
            Value::Object(kept)
        });
        self.meta.account = account_kind(self.account.as_ref(), self.key_source.as_deref());
        let list = |name: &str| {
            payload
                .get(name)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        let mut models = list("models");
        newest_under_alias(&mut models);
        self.meta.models = models
            .iter()
            .filter_map(|m| {
                let id = text_field(m, "value")?;
                let label = text_field(m, "displayName").unwrap_or_else(|| id.clone());
                Some(Choice { id, label })
            })
            .collect();
        self.resolved_models = models
            .iter()
            .filter_map(|m| Some((text_field(m, "value")?, text_field(m, "resolvedModel")?)))
            .collect();
        if let Some(model) = self.meta.model.take() {
            self.meta.model = Some(self.model_choice(model));
        }
        self.efforts_by_model.clear();
        for model in &models {
            let efforts: Vec<String> = model
                .get("supportedEffortLevels")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|e| e.as_str().map(String::from))
                .collect();
            for key in ["value", "resolvedModel"] {
                if let Some(name) = text_field(model, key) {
                    self.efforts_by_model
                        .entry(name)
                        .or_insert_with(|| efforts.clone());
                }
            }
        }
        if let Some(mode) = text_field(payload, "current_permission_mode") {
            self.set_mode(mode);
        }
        self.refresh_efforts();
    }

    fn commands_listed(&mut self, payload: &Value, out: &mut Vec<Effect>) {
        let Some(listed) = payload.get("commands").and_then(Value::as_array) else {
            return;
        };
        self.meta.slash_commands = listed
            .iter()
            .filter_map(|c| {
                Some(SlashCommand {
                    name: text_field(c, "name")?,
                    description: text_field(c, "description").unwrap_or_default(),
                })
            })
            .collect();
        out.push(Effect::Commands(self.meta.slash_commands.clone()));
    }

    fn set_mode(&mut self, mode: String) {
        if mode != PLAN_MODE {
            self.mode_before_plan = mode.clone();
        }
        self.meta.mode = Some(mode);
    }

    pub(super) fn mode_before_plan(&self) -> &str {
        &self.mode_before_plan
    }

    /// The CLI reports the running model by its full name; the picker's choices are short names
    /// that stand for one. Keeps the choice already shown when it stands for `name`, else the
    /// first named choice that does, so the picker shows the choice's label.
    fn model_choice(&self, name: String) -> String {
        if self.meta.models.iter().any(|m| m.id == name) {
            return name;
        }
        let stands_for: Vec<&str> = self
            .resolved_models
            .iter()
            .filter(|(_, resolved)| *resolved == name)
            .map(|(id, _)| id.as_str())
            .collect();
        let current = self.meta.model.as_deref();
        stands_for
            .iter()
            .find(|id| Some(**id) == current)
            .or_else(|| stands_for.iter().find(|id| **id != "default"))
            .or(stands_for.first())
            .map(|id| id.to_string())
            .unwrap_or(name)
    }

    fn refresh_efforts(&mut self) {
        let choices = |efforts: &[String]| -> Vec<Choice> {
            efforts
                .iter()
                .map(|e| Choice {
                    id: e.clone(),
                    label: capitalised(e),
                })
                .collect()
        };
        self.meta.model_efforts = self
            .meta
            .models
            .iter()
            .filter_map(|model| {
                let efforts = self.efforts_by_model.get(&model.id)?;
                (!efforts.is_empty()).then(|| ModelEfforts {
                    model: model.id.clone(),
                    efforts: choices(efforts),
                })
            })
            .collect();
        if let Some(efforts) = self
            .meta
            .model
            .as_ref()
            .and_then(|model| self.efforts_by_model.get(model))
        {
            self.meta.efforts = choices(efforts);
        }
    }

    fn set_session(&mut self, session: String, out: &mut Vec<Effect>) {
        if self.session.as_ref() != Some(&session) {
            self.session = Some(session.clone());
            out.push(Effect::Session(session));
        }
    }

    fn flush_meta(&mut self, out: &mut Vec<Effect>) {
        self.meta.background_agents = self.in_background();
        if self.sent_meta.as_ref() != Some(&self.meta) {
            self.sent_meta = Some(self.meta.clone());
            out.push(Effect::Event(ThreadEvent::Meta {
                meta: self.meta.clone(),
            }));
        }
    }

    /// Sub-agents started in the background that are still working, in this turn or carried
    /// past an earlier one. Claude Code's own live set counts once it has sent one: it also has
    /// the agents resumed by a message, and drops one that ended without a word.
    fn in_background(&self) -> u32 {
        if self.tasks.seen() {
            let agents = self
                .meta
                .background_tasks
                .iter()
                .filter(|t| {
                    t.ended.is_none() && matches!(t.kind, TaskKind::Agent | TaskKind::Workflow)
                })
                .count();
            return u32::try_from(agents).unwrap_or(u32::MAX);
        }
        let working = |item: &&Item| {
            matches!(
                item.body,
                ItemBody::Subagent {
                    status: StepStatus::Running,
                    background: true,
                    ..
                }
            )
        };
        let here = self.items.iter().filter(working).count();
        let carried = self.background.values().filter(working).count();
        u32::try_from(here + carried).unwrap_or(u32::MAX)
    }

    fn notice(&mut self, kind: NoticeKind, text: String, at_ms: i64, out: &mut Vec<Effect>) {
        let id = self.next_id("n");
        let body = ItemBody::Notice {
            kind,
            text,
            compacted: None,
        };
        let item = self.item(id, None, at_ms, body);
        self.upsert(item, out);
    }

    /// The main agent's tokens in context after its latest request. An aborted request can
    /// report all zero, which no real request does: it always has input.
    fn note_context(&mut self, usage: &wire::ApiUsage) {
        let input =
            usage.input_tokens + usage.cache_read_input_tokens + usage.cache_creation_input_tokens;
        if input > 0 {
            self.in_context = Some(usage.in_context());
        }
    }

    fn item(&self, id: String, parent: Option<&str>, at_ms: i64, body: ItemBody) -> Item {
        Item {
            id: ItemId(id),
            turn_id: self.turn.as_ref().map(|t| t.id.clone()),
            parent_id: parent.map(|p| ItemId(p.into())),
            at_ms,
            body,
        }
    }

    fn upsert(&mut self, item: Item, out: &mut Vec<Effect>) {
        out.push(Effect::Event(ThreadEvent::Upsert { item: item.clone() }));
        match self.index.get(&item.id.0) {
            Some(&at) => self.items[at] = item,
            None => {
                self.index.insert(item.id.0.clone(), self.items.len());
                self.items.push(item);
            }
        }
    }
}

/// Which kind of account pays for the session: `account` is the `initialize` reply's, and
/// `api_key_source` the latest `system/init`'s. A subscription needs a plan on a first-party
/// login with no API key in play.
pub fn account_kind(account: Option<&Value>, api_key_source: Option<&str>) -> Option<AccountKind> {
    let field = |name: &str| account.and_then(|a| a.get(name)).and_then(Value::as_str);
    let key_source = api_key_source.or(field("apiKeySource"));
    if key_source.is_some_and(|source| source != "none") {
        return Some(AccountKind::ApiKey);
    }
    account?;
    if field("subscriptionType").is_some() && field("apiProvider") == Some("firstParty") {
        Some(AccountKind::Subscription)
    } else {
        Some(AccountKind::Other)
    }
}

fn block_id(message: &str, index: usize) -> String {
    format!("{message}-{index}")
}

fn text_body(thinking: bool, text: String, streaming: bool) -> ItemBody {
    if thinking {
        ItemBody::Thinking { text, streaming }
    } else {
        ItemBody::AssistantText { text, streaming }
    }
}

/// `#12` and `"12"` count as 12.
fn number_given(issue: &Value) -> Option<u64> {
    match issue {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().trim_start_matches('#').parse().ok(),
        _ => None,
    }
}

/// The lines of text in a list, without the empty ones.
fn lines_of(list: &Value) -> Vec<String> {
    let lines = list.as_array().into_iter().flatten();
    lines
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// What a `finish_session` call says was done.
fn completed_work(input: &Value) -> Vec<Completed> {
    let completed = input["completed"].as_array().into_iter().flatten();
    completed
        .map(|one| Completed {
            issue: number_given(&one["issue"]),
            done: lines_of(&one["done"]),
        })
        .filter(|one| !one.done.is_empty())
        .collect()
}

/// The issue numbers of a `propose_issue_batch` call, once each and in Claude's order.
fn issue_numbers(input: &Value) -> Vec<u64> {
    let mut seen = BTreeSet::new();
    input
        .get("issues")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(number_given)
        .filter(|n| *n > 0 && seen.insert(*n))
        .collect()
}

fn is_open(status: StepStatus) -> bool {
    matches!(status, StepStatus::Pending | StepStatus::Running)
}

/// Closes what is still open in an item whose turn, or process, has ended.
fn close_open(body: &mut ItemBody) {
    match body {
        ItemBody::AssistantText { streaming, .. } | ItemBody::Thinking { streaming, .. } => {
            *streaming = false
        }
        ItemBody::ToolStep(ToolStep { status, .. })
        | ItemBody::Subagent { status, .. }
        | ItemBody::IssueDraft { status, .. }
        | ItemBody::IssueBatch { status, .. }
        | ItemBody::SafeToRemove { status, .. }
        | ItemBody::DeleteAsk { status, .. }
        | ItemBody::SkillCard { status, .. }
            if is_open(*status) =>
        {
            *status = StepStatus::Stopped
        }
        ItemBody::Approval(Approval { state, .. })
        | ItemBody::Question(Question { state, .. })
        | ItemBody::PlanProposal { state, .. }
            if *state == Decision::Pending =>
        {
            *state = Decision::Expired
        }
        _ => {}
    }
}

fn close_text(body: &mut ItemBody) {
    if let ItemBody::AssistantText { streaming, .. } | ItemBody::Thinking { streaming, .. } = body {
        *streaming = false;
    }
}

fn text_field(value: &Value, name: &str) -> Option<String> {
    value
        .get(name)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// The aliases Claude Code resolves to the newest model of their family.
const MODEL_FAMILIES: [&str; 4] = ["opus", "sonnet", "fable", "haiku"];

/// Picking a family's newest model picks its alias, so the chat moves to the next model of the
/// family once Claude Code has it. Claude Code lists the newest under its full name in place of
/// the alias when the account's own pick names it that way.
fn newest_under_alias(models: &mut [Value]) {
    for family in MODEL_FAMILIES {
        if models
            .iter()
            .any(|m| text_field(m, "value").as_deref() == Some(family))
        {
            continue;
        }
        let version = |m: &Value| model_version(&text_field(m, "resolvedModel")?, family);
        let mut versions: Vec<Vec<u32>> = models.iter().filter_map(version).collect();
        versions.sort();
        versions.dedup();
        // A family listed with one model alone may be all the account is allowed.
        let [.., _, newest] = versions.as_slice() else {
            continue;
        };
        let by_full_name = |m: &Value| text_field(m, "value") == text_field(m, "resolvedModel");
        if let Some(row) = models
            .iter_mut()
            .find(|m| by_full_name(m) && version(m).as_ref() == Some(newest))
        {
            row["value"] = Value::from(family);
        }
    }
}

/// The family a model id belongs to: its alias, or a full name such as `claude-opus-5-5`.
pub fn model_family(model: &str) -> Option<&'static str> {
    MODEL_FAMILIES
        .into_iter()
        .find(|family| model == *family || model_version(model, family).is_some())
}

/// The model a chat on `model` starts on: a family's model by its full name becomes the family's
/// alias when Claude Code offers it, which stands for the family's newest, as Opus 5.5 becomes
/// Opus 5.6 once Claude Code has it.
pub fn newest_of_family(model: &str, offered: &[Choice]) -> Option<&'static str> {
    let family = model_family(model)?;
    (model != family && offered.iter().any(|choice| choice.id == family)).then_some(family)
}

/// `claude-opus-5-5` is `[5, 5]` in the opus family; a date suffix, as in
/// `claude-haiku-4-5-20251001`, is left out.
fn model_version(name: &str, family: &str) -> Option<Vec<u32>> {
    let rest = name
        .strip_prefix("claude-")?
        .strip_prefix(family)?
        .strip_prefix('-')?;
    let mut parts: Vec<&str> = rest.split('-').collect();
    if parts.len() > 1
        && parts
            .last()
            .is_some_and(|last| last.len() == 8 && last.bytes().all(|b| b.is_ascii_digit()))
    {
        parts.pop();
    }
    parts.into_iter().map(|part| part.parse().ok()).collect()
}

/// An id the CLI may send as a string or a number.
fn id_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn file_name(path: &str) -> String {
    path.rsplit(['\\', '/'])
        .find(|part| !part.is_empty())
        .unwrap_or(path)
        .to_string()
}

fn capitalised(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// How every use of Feresa's own browser is titled; the chat counts them by it.
const PAGE_STEP: &str = "Browser";
const SIMULATOR_STEP: &str = "iOS simulator";
const SCREEN_STEP: &str = "Screen";
const APP_STEP: &str = "App tab";

/// The kind of a tool call, the title it is shown with and the detail under it.
fn describe(name: &str, input: &Value) -> (ToolKind, String, Option<String>) {
    let field = |key: &str| text_field(input, key);
    let file = |kind: ToolKind, key: &str| match field(key) {
        Some(path) => (kind, file_name(&path), Some(path)),
        None => (kind, name.to_string(), None),
    };
    match name {
        "Bash" | "PowerShell" => {
            let command = field("command");
            let title = field("description")
                .or_else(|| {
                    command
                        .as_deref()
                        .and_then(|c| c.lines().next())
                        .map(String::from)
                })
                .unwrap_or_else(|| name.to_string());
            (ToolKind::Command, title, command)
        }
        "Read" => file(ToolKind::Read, "file_path"),
        "NotebookRead" => file(ToolKind::Read, "notebook_path"),
        "Edit" | "MultiEdit" => file(ToolKind::Edit, "file_path"),
        "NotebookEdit" => file(ToolKind::Edit, "notebook_path"),
        "Write" => file(ToolKind::Write, "file_path"),
        "Glob" | "Grep" => (
            ToolKind::Search,
            field("pattern").unwrap_or_else(|| name.to_string()),
            field("path"),
        ),
        "LS" => (ToolKind::Search, name.to_string(), field("path")),
        "WebFetch" => (
            ToolKind::WebFetch,
            field("url").unwrap_or_else(|| name.to_string()),
            field("prompt"),
        ),
        "WebSearch" => (
            ToolKind::WebSearch,
            field("query").unwrap_or_else(|| name.to_string()),
            None,
        ),
        "ToolSearch" => (ToolKind::Other, "Load tools".into(), field("query")),
        UPDATE_TOOL => (ToolKind::Mcp, "Changed a draft".into(), None),
        POST_TOOL => (ToolKind::Mcp, "Posted issue".into(), None),
        READ_LOCAL_ISSUES_TOOL | UPDATE_LOCAL_ISSUE_TOOL => {
            let step = if name == READ_LOCAL_ISSUES_TOOL {
                "Read the issues"
            } else {
                "Updated an issue"
            };
            let issue = input.get("issue").and_then(Value::as_u64);
            let issue = issue.map(|number| format!("#{number}"));
            (ToolKind::Mcp, step.into(), issue)
        }
        MOVE_TOOL => (ToolKind::Mcp, "Move this session".into(), field("device")),
        GUIDE_TOOL => (ToolKind::Mcp, "Read Feresa's guide".into(), field("topic")),
        OPEN_FILE_TOOL => (ToolKind::Mcp, "Opened a file for you".into(), field("path")),
        PROGRESS_TOOL => (ToolKind::Mcp, "Set its steps".into(), None),
        PROGRAMS_TOOL => (ToolKind::Mcp, "Looked at what runs".into(), None),
        STOP_PROGRAM_TOOL => (ToolKind::Mcp, "Stop a program".into(), field("program")),
        PHONE_LOG_TOOL => (ToolKind::Mcp, "Read the iPhone's log".into(), field("text")),
        PAGE_OPEN_TOOL => (ToolKind::Mcp, PAGE_STEP.into(), field("url")),
        PAGE_READ_TOOL => (ToolKind::Mcp, PAGE_STEP.into(), Some("Read".into())),
        PAGE_LOOK_TOOL => (ToolKind::Mcp, PAGE_STEP.into(), Some("Screenshot".into())),
        PAGE_LOG_TOOL => (
            ToolKind::Mcp,
            PAGE_STEP.into(),
            Some("Console and network".into()),
        ),
        PAGE_RUN_TOOL => (ToolKind::Mcp, PAGE_STEP.into(), field("script")),
        SIMULATOR_OPEN_TOOL => (
            ToolKind::Mcp,
            SIMULATOR_STEP.into(),
            Some(field("simulator").map_or("Open".into(), |name| format!("Open {name}"))),
        ),
        SIMULATOR_LOOK_TOOL => (
            ToolKind::Mcp,
            SIMULATOR_STEP.into(),
            Some("Look at the screen".into()),
        ),
        SCREEN_OPEN_TOOL => (
            ToolKind::Mcp,
            SCREEN_STEP.into(),
            Some(field("device").map_or("Open".into(), |name| format!("Open {name}"))),
        ),
        SCREEN_LOOK_TOOL => (ToolKind::Mcp, SCREEN_STEP.into(), Some("Look at it".into())),
        APP_OPEN_TOOL => {
            let app = capitalised(&field("app").unwrap_or_default());
            let editor = input["editor"].as_bool().unwrap_or_default();
            let args = input["args"].as_array().into_iter().flatten();
            let said = [Some(app), editor.then(|| "editor".into()), field("folder")]
                .into_iter()
                .flatten()
                .chain(args.filter_map(|arg| arg.as_str().map(str::to_owned)))
                .chain(field("program").map(|program| format!("with {program}")));
            let said: Vec<String> = said.collect();
            (
                ToolKind::Mcp,
                APP_STEP.into(),
                Some(format!("Open {}", said.join(" "))),
            )
        }
        APP_LOOK_TOOL => (ToolKind::Mcp, APP_STEP.into(), Some("Look at it".into())),
        PAGE_ACT_TOOL | SIMULATOR_ACT_TOOL | SCREEN_ACT_TOOL | APP_ACT_TOOL => {
            let said = [field("action"), field("at"), field("to"), field("text")];
            let said: Vec<_> = said.into_iter().flatten().collect();
            let said = capitalised(&said.join(" ").replacen("_click", " click", 1));
            let step = match name {
                PAGE_ACT_TOOL => PAGE_STEP,
                SCREEN_ACT_TOOL => SCREEN_STEP,
                APP_ACT_TOOL => APP_STEP,
                _ => SIMULATOR_STEP,
            };
            (ToolKind::Mcp, step.into(), Some(said))
        }
        _ => match name
            .strip_prefix("mcp__")
            .and_then(|rest| rest.split_once("__"))
        {
            Some((server, tool)) => (ToolKind::Mcp, format!("{server}: {tool}"), None),
            None => (
                ToolKind::Other,
                name.to_string(),
                field("command").or_else(|| field("description")),
            ),
        },
    }
}

/// `#61` out of `post_issue`'s answer, `Posted d-k3x9qa as #61: <url>`.
fn issue_number(text: &str) -> Option<String> {
    let digits: String = text
        .split_once(" as #")?
        .1
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    (!digits.is_empty()).then(|| format!("#{digits}"))
}

/// A tool result's text: a plain string, or the text blocks of a list joined.
fn content_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn step_result(name: &str, input: &Value, text: String, structured: Option<&Value>) -> ToolResult {
    let field = |key: &str| structured.and_then(|s| s.get(key));
    match name {
        "Bash" | "PowerShell" => {
            let output = match field("stdout").and_then(Value::as_str) {
                Some(stdout) => {
                    let stderr = field("stderr").and_then(Value::as_str).unwrap_or_default();
                    match (stdout.is_empty(), stderr.is_empty()) {
                        (_, true) => stdout.to_string(),
                        (true, false) => stderr.to_string(),
                        (false, false) => format!("{stdout}\n{stderr}"),
                    }
                }
                None => text,
            };
            let (output, truncated) = capped(output);
            ToolResult::Command {
                output,
                exit_code: None,
                truncated,
            }
        }
        "Edit" | "MultiEdit" | "Write" => match structured.and_then(|s| file_diff(s, input)) {
            Some(file) => ToolResult::Diff { files: vec![file] },
            None => text_result(text),
        },
        "Read" => match structured
            .and_then(|s| s.pointer("/file/content"))
            .and_then(Value::as_str)
        {
            Some(content) => text_result(content.to_string()),
            None => text_result(text),
        },
        "ToolSearch" => {
            let matches: Vec<&str> = field("matches")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            text_result(matches.join(", "))
        }
        _ => text_result(text),
    }
}

fn text_result(text: String) -> ToolResult {
    let (text, truncated) = capped(text);
    ToolResult::Text { text, truncated }
}

fn capped(mut text: String) -> (String, bool) {
    let end = prefix(&text, MAX_RESULT).len();
    let cut = end < text.len();
    text.truncate(end);
    (text, cut)
}

/// The longest start of `text` that fits in `max` bytes without splitting a character.
fn prefix(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// `text` cut to about `max` bytes, saying how much was left out.
fn shortened(text: &str, max: usize) -> String {
    let kept = prefix(text, max);
    if kept.len() == text.len() {
        return text.to_string();
    }
    format!("{kept}… [{} more bytes]", text.len() - kept.len())
}

/// A copy of `value` fit to keep in an item: long strings are cut, and a value still too big
/// as a whole becomes a note of its size.
fn bounded(value: &Value) -> Value {
    fn shorten(value: &mut Value) {
        match value {
            Value::String(text) if text.len() > MAX_FIELD => *text = shortened(text, MAX_FIELD),
            Value::Array(items) => items.iter_mut().for_each(shorten),
            Value::Object(map) => map.values_mut().for_each(shorten),
            _ => {}
        }
    }
    let mut value = value.clone();
    shorten(&mut value);
    let size = value.to_string().len();
    if size > MAX_RESULT {
        Value::String(format!("[{size} bytes not kept]"))
    } else {
        value
    }
}

/// A line or block this driver does not know makes no item: the chat is no place for it. Its
/// kind is logged once, and nothing it holds, which may name the account.
fn unrecognised(kind: &str) {
    static LOGGED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let mut logged = LOGGED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if logged.insert(kind.to_string()) {
        tracing::info!(%kind, "claude sent a kind of line Feresa does not show");
    }
}

/// The text between `<name>` and `</name>`, trimmed.
fn tag<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&format!("</{name}>"))?;
    Some(text[start..start + end].trim())
}

/// The diff of an edit or write, from the CLI's structured patch; a new file has no patch and
/// is all added lines.
fn file_diff(result: &Value, input: &Value) -> Option<FileDiff> {
    let path = text_field(result, "filePath").or_else(|| text_field(input, "file_path"))?;
    let created = result.get("type").and_then(Value::as_str) == Some("create");
    let patch = result
        .get("structuredPatch")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut file = FileDiff {
        path,
        old_path: None,
        change: if created {
            FileChange::Added
        } else {
            FileChange::Modified
        },
        added: 0,
        removed: 0,
        hunks: Vec::new(),
        truncated: false,
    };
    let mut kept = 0;
    let mut kept_bytes = 0;
    let mut keep = |file: &mut FileDiff, hunk: &mut Hunk, kind: LineKind, text: &str| {
        match kind {
            LineKind::Add => file.added += 1,
            LineKind::Del => file.removed += 1,
            LineKind::Context => {}
        }
        if kept < MAX_DIFF_LINES && kept_bytes < MAX_DIFF_BYTES {
            if text.len() > MAX_DIFF_LINE {
                file.truncated = true;
            }
            let text = shortened(text, MAX_DIFF_LINE);
            kept += 1;
            kept_bytes += text.len();
            hunk.lines.push(DiffLine { kind, text });
        } else {
            file.truncated = true;
        }
    };
    if patch.is_empty() {
        let content = text_field(result, "content").or_else(|| text_field(input, "content"))?;
        let lines: Vec<&str> = content.lines().collect();
        let mut hunk = Hunk {
            old_start: 0,
            old_lines: 0,
            new_start: 1,
            new_lines: lines.len() as u32,
            lines: Vec::new(),
        };
        for line in lines {
            keep(&mut file, &mut hunk, LineKind::Add, line);
        }
        file.hunks.push(hunk);
        return Some(file);
    }
    let number = |h: &Value, key: &str| h.get(key).and_then(Value::as_u64).unwrap_or(0) as u32;
    for h in &patch {
        let mut hunk = Hunk {
            old_start: number(h, "oldStart"),
            old_lines: number(h, "oldLines"),
            new_start: number(h, "newStart"),
            new_lines: number(h, "newLines"),
            lines: Vec::new(),
        };
        for line in h
            .get("lines")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(line) = line.as_str() else { continue };
            let kind = match line.chars().next() {
                Some('+') => LineKind::Add,
                Some('-') => LineKind::Del,
                Some(' ') => LineKind::Context,
                // "\ No newline at end of file" and anything else that is not a line.
                _ => continue,
            };
            keep(&mut file, &mut hunk, kind, &line[1..]);
        }
        file.hunks.push(hunk);
    }
    Some(file)
}

fn question_prompt(question: &Value) -> QuestionPrompt {
    QuestionPrompt {
        header: text_field(question, "header").unwrap_or_default(),
        question: text_field(question, "question").unwrap_or_default(),
        multi_select: question
            .get("multiSelect")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        options: question
            .get("options")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|o| QuestionOption {
                label: text_field(o, "label").unwrap_or_default(),
                description: text_field(o, "description").unwrap_or_default(),
                preview: text_field(o, "preview"),
            })
            .collect(),
    }
}

fn todo_status(status: &str) -> Option<TodoStatus> {
    match status {
        "pending" => Some(TodoStatus::Pending),
        "in_progress" => Some(TodoStatus::InProgress),
        "completed" => Some(TodoStatus::Done),
        _ => None,
    }
}

fn subagent_status(status: &str) -> Option<StepStatus> {
    match status {
        "completed" => Some(StepStatus::Done),
        "failed" => Some(StepStatus::Failed),
        "killed" | "stopped" | "cancelled" => Some(StepStatus::Stopped),
        _ => None,
    }
}

fn failure_text(line: &wire::ResultLine) -> String {
    if let Some(text) = line.result.as_ref().and_then(Value::as_str)
        && !text.trim().is_empty()
    {
        return text.to_string();
    }
    let errors: Vec<&str> = line
        .errors
        .as_ref()
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if errors.is_empty() {
        format!("The turn failed ({}).", line.subtype)
    } else {
        errors.join("\n")
    }
}

/// The usage windows a `rate_limit_event` reports, as shares used.
fn rate_limits(info: &Value) -> Vec<RateLimit> {
    let limit = |name: &str, window: &Value| RateLimit {
        label: window_label(name),
        used_percent: window
            .get("utilization")
            .and_then(Value::as_f64)
            .map_or(0.0, |u| (u * 100.0) as f32),
        resets_ms: window
            .get("resetsAt")
            .and_then(Value::as_i64)
            .map(|s| s * 1000),
    };
    match info.get("unifiedWindows").and_then(Value::as_object) {
        Some(windows) => windows.iter().map(|(name, w)| limit(name, w)).collect(),
        None => info
            .get("rateLimitType")
            .and_then(Value::as_str)
            .map(|name| vec![limit(name, info)])
            .unwrap_or_default(),
    }
}

fn window_label(name: &str) -> String {
    match name {
        "five_hour" => "5-hour limit".into(),
        "seven_day" => "Weekly limit".into(),
        "seven_day_opus" => "Weekly limit, Opus".into(),
        "seven_day_sonnet" => "Weekly limit, Sonnet".into(),
        other => other.replace('_', " "),
    }
}

#[cfg(test)]
mod tests {
    use feresa_protocol::draft_result_text;

    use feresa_protocol::{FinishReport, FoldersAsked};

    use super::*;
    use crate::driver::Input;

    #[test]
    fn a_long_result_is_cut_on_a_character_boundary() {
        let text = "é".repeat(MAX_RESULT);
        let (cut, truncated) = capped(text);
        assert!(truncated);
        assert!(cut.len() <= MAX_RESULT);
        assert!(cut.chars().all(|c| c == 'é'));
    }

    #[test]
    fn tools_are_described_by_what_they_touch() {
        let input = serde_json::json!({"file_path": "D:\\work\\notes.md"});
        assert_eq!(
            describe("Read", &input),
            (
                ToolKind::Read,
                "notes.md".into(),
                Some("D:\\work\\notes.md".into())
            )
        );
        let mcp = describe("mcp__github__create_issue", &Value::Null);
        assert_eq!(mcp.0, ToolKind::Mcp);
        assert_eq!(mcp.1, "github: create_issue");
    }

    fn with_models(spec: &ThreadStart) -> Mapper {
        let mut mapper = Mapper::new(spec, "t");
        mapper.initialized(&serde_json::json!({"models": [
            {"value": "default", "resolvedModel": "claude-opus-5-5", "displayName": "Default (recommended)"},
            {"value": "opus", "resolvedModel": "claude-opus-5-5", "displayName": "Opus 5.5"},
            {"value": "fable", "resolvedModel": "claude-fable-5-2", "displayName": "Fable 5.2"},
        ]}));
        mapper
    }

    #[test]
    fn a_full_model_name_becomes_the_choice_that_stands_for_it() {
        let fresh = with_models(&ThreadStart::default());
        assert_eq!(fresh.model_choice("claude-opus-5-5".into()), "opus");
        assert_eq!(fresh.model_choice("claude-fable-5-2".into()), "fable");
        assert_eq!(
            fresh.model_choice("claude-other-9".into()),
            "claude-other-9"
        );

        let picked_default = with_models(&ThreadStart {
            model: Some("default".into()),
            ..ThreadStart::default()
        });
        assert_eq!(
            picked_default.model_choice("claude-opus-5-5".into()),
            "default"
        );

        let saved_by_full_name = with_models(&ThreadStart {
            model: Some("claude-fable-5-2".into()),
            ..ThreadStart::default()
        });
        assert_eq!(saved_by_full_name.meta.model.as_deref(), Some("fable"));
    }

    #[test]
    fn the_newest_of_a_family_is_offered_under_its_alias() {
        let row = |value: &str, resolved: &str| serde_json::json!({"value": value, "resolvedModel": resolved, "displayName": value});
        let mut mapper = Mapper::new(
            &ThreadStart {
                model: Some("claude-fable-5-2".into()),
                ..ThreadStart::default()
            },
            "t",
        );
        mapper.initialized(&serde_json::json!({"models": [
            row("default", "claude-opus-5-6"),
            row("opus", "claude-opus-5-6"),
            row("claude-fable-5-2", "claude-fable-5-2"),
            row("claude-opus-5-5", "claude-opus-5-5"),
            row("claude-fable-5-1", "claude-fable-5-1"),
            row("claude-haiku-4-5-20251001", "claude-haiku-4-5-20251001"),
        ]}));
        let ids: Vec<&str> = mapper.meta.models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "default",
                "opus",
                "fable",
                "claude-opus-5-5",
                "claude-fable-5-1",
                "claude-haiku-4-5-20251001",
            ]
        );
        assert_eq!(mapper.meta.model.as_deref(), Some("fable"));
        assert_eq!(model_version("claude-opus-5-6", "opus"), Some(vec![5, 6]));
        assert!(model_version("claude-opus-5", "opus") < model_version("claude-opus-5-5", "opus"));
        assert_eq!(
            model_version("claude-haiku-4-5-20251001", "haiku"),
            Some(vec![4, 5])
        );
        assert_eq!(model_version("claude-opus-5-5[1m]", "opus"), None);
        assert_eq!(model_version("claude-opus-5-5-thinking", "opus"), None);
    }

    #[test]
    fn a_full_name_starts_on_the_newest_of_its_family() {
        let offered = |ids: &[&str]| -> Vec<Choice> {
            ids.iter()
                .map(|id| Choice {
                    id: (*id).into(),
                    label: (*id).into(),
                })
                .collect()
        };
        let list = offered(&[
            "default",
            "opus",
            "claude-opus-5-5",
            "claude-opus-4-8",
            "fable",
        ]);
        assert_eq!(newest_of_family("claude-opus-5-5", &list), Some("opus"));
        assert_eq!(newest_of_family("claude-opus-4-8", &list), Some("opus"));
        assert_eq!(newest_of_family("opus", &list), None);
        assert_eq!(newest_of_family("default", &list), None);
        assert_eq!(newest_of_family("claude-other-9", &list), None);
        assert_eq!(newest_of_family("claude-opus-5-5[1m]", &list), None);
        // No alias offered: the account may not have the family's newest.
        assert_eq!(newest_of_family("claude-sonnet-5", &list), None);
        assert_eq!(model_family("claude-opus-5-5"), Some("opus"));
        assert_eq!(model_family("fable"), Some("fable"));
        assert_eq!(model_family("default"), None);
    }

    #[test]
    fn a_new_chat_is_in_auto_and_a_plan_goes_back_to_the_mode_before_it() {
        let mut mapper = Mapper::new(&ThreadStart::default(), "t");
        assert_eq!(mapper.meta.mode.as_deref(), Some("auto"));
        assert_eq!(mapper.meta.modes[0].id, "auto");
        mapper.set_mode("plan".into());
        assert_eq!(mapper.mode_before_plan(), "auto");
        mapper.set_mode("acceptEdits".into());
        mapper.set_mode("plan".into());
        assert_eq!(mapper.mode_before_plan(), "acceptEdits");

        let started_in_plan = Mapper::new(
            &ThreadStart {
                mode: Some("plan".into()),
                ..ThreadStart::default()
            },
            "t",
        );
        assert_eq!(started_in_plan.mode_before_plan(), "default");
    }

    fn message(id: &str) -> Input {
        Input::Send {
            item_id: ItemId(id.into()),
            text: id.into(),
            images: vec![],
            uuid: format!("uuid-{id}"),
        }
    }

    fn lifecycle(id: &str, state: &str) -> String {
        serde_json::json!({"type": "command_lifecycle", "command_uuid": format!("uuid-{id}"), "state": state})
            .to_string()
    }

    fn result_line() -> String {
        serde_json::json!({"type": "result", "subtype": "success", "is_error": false}).to_string()
    }

    /// What became of messages, in order: true for one it started on, false for one it dropped.
    fn left(effects: &[Effect]) -> Vec<(&str, bool)> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Taken(id) => Some((id.0.as_str(), true)),
                Effect::Dropped(id) => Some((id.0.as_str(), false)),
                _ => None,
            })
            .collect()
    }

    /// A mapper in the middle of a turn that answers `first`, with these behind it.
    fn in_a_turn(behind: &[&str]) -> Mapper {
        let mut mapper = Mapper::new(&ThreadStart::default(), "t");
        mapper.input(message("first"));
        assert_eq!(left(&mapper.line(&lifecycle("first", "queued"), 1)), []);
        assert_eq!(
            left(&mapper.line(&lifecycle("first", "started"), 1)),
            [("first", true)]
        );
        for id in behind {
            mapper.input(message(id));
            mapper.line(&lifecycle(id, "queued"), 1);
        }
        mapper
    }

    #[test]
    fn a_message_waits_past_the_end_of_a_turn_until_claude_starts_on_it() {
        let mut mapper = in_a_turn(&["second", "third"]);
        assert_eq!(left(&mapper.line(&result_line(), 2)), []);
        assert_eq!(mapper.unread().len(), 2);
        let effects = mapper.line(&lifecycle("second", "started"), 3);
        assert_eq!(left(&effects), [("second", true)]);
        assert!(
            matches!(effects[0], Effect::Event(ThreadEvent::TurnStarted { .. })),
            "the turn comes before the message it is for: {effects:?}"
        );
        assert_eq!(mapper.unread(), [ItemId("third".into())]);
        mapper.exited(4);
        assert_eq!(mapper.unread(), []);
    }

    #[test]
    fn a_message_no_start_was_said_of_stops_waiting_with_the_next_one() {
        let mut mapper = in_a_turn(&["second", "third"]);
        let effects = mapper.line(&lifecycle("third", "started"), 2);
        assert_eq!(left(&effects), [("second", true), ("third", true)]);
        assert_eq!(mapper.unread(), []);
    }

    #[test]
    fn a_cancelled_message_is_dropped_unless_claude_had_started_on_it() {
        let mut mapper = in_a_turn(&["second"]);
        assert_eq!(left(&mapper.line(&lifecycle("first", "cancelled"), 2)), []);
        let effects = mapper.line(&lifecycle("second", "cancelled"), 2);
        assert_eq!(left(&effects), [("second", false)]);
        assert_eq!(mapper.unread(), []);
    }

    #[test]
    fn a_message_an_interrupt_dropped_stops_waiting_when_the_turn_ends() {
        let mut mapper = in_a_turn(&["second", "third", "fourth"]);
        let request = mapper.input(Input::Stop).into_iter().find_map(|effect| {
            let Effect::Write(line) = effect else {
                return None;
            };
            let line: Value = serde_json::from_str(&line).unwrap();
            Some(line["request_id"].clone())
        });
        mapper.input(message("later"));
        let reply = serde_json::json!({"type": "control_response", "response": {
            "subtype": "success",
            "request_id": request.unwrap(),
            "response": {"still_queued": ["uuid-second"]},
        }});
        assert_eq!(left(&mapper.line(&reply.to_string(), 2)), []);
        // It had just started on this one, and says so only now.
        let effects = mapper.line(&lifecycle("third", "started"), 2);
        assert_eq!(left(&effects), [("second", true), ("third", true)]);
        assert_eq!(left(&mapper.line(&result_line(), 3)), [("fourth", false)]);
        assert_eq!(mapper.unread(), [ItemId("later".into())]);
    }

    /// A mapper given these messages, which Claude Code has not started on.
    fn given(messages: &[&str]) -> Mapper {
        let mut mapper = Mapper::new(&ThreadStart::default(), "t");
        for id in messages {
            mapper.input(message(id));
            mapper.line(&lifecycle(id, "queued"), 1);
        }
        mapper
    }

    fn send_now(id: &str) -> Input {
        Input::SendNow {
            item_id: ItemId(id.into()),
        }
    }

    fn calls(message: &str, ids: &[&str]) -> Vec<String> {
        ids.iter()
            .map(|id| {
                serde_json::json!({"type": "assistant", "parent_tool_use_id": null, "message": {
                    "id": message,
                    "content": [{"type": "tool_use", "id": id, "name": "Bash",
                        "input": {"command": "npm test"}}],
                }})
                .to_string()
            })
            .collect()
    }

    fn runs(id: &str, more: Value) -> String {
        let mut line = serde_json::json!({"type": "system", "subtype": "task_started",
            "task_id": format!("task-{id}"), "tool_use_id": id, "task_type": "local_bash",
            "is_backgrounded": false});
        for (name, value) in more.as_object().unwrap() {
            line[name] = value.clone();
        }
        line.to_string()
    }

    fn moved(effects: &[Effect]) -> Vec<String> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Write(line) => Some(serde_json::from_str::<Value>(line).unwrap()),
                _ => None,
            })
            .map(|line| {
                assert_eq!(line["request"]["subtype"], "background_tasks");
                line["request"]["tool_use_id"].as_str().unwrap().to_string()
            })
            .collect()
    }

    #[test]
    fn send_now_moves_what_the_turn_waits_on_to_the_background() {
        // Running since before the owner asked.
        let mut mapper = in_a_turn(&["second"]);
        mapper.line(&calls("m1", &["one"])[0], 2);
        assert_eq!(
            moved(&mapper.line(&runs("one", serde_json::json!({})), 2)),
            [""; 0]
        );
        assert_eq!(moved(&mapper.input(send_now("second"))), ["one"]);
        // Asked once.
        assert_eq!(moved(&mapper.input(send_now("second"))), [""; 0]);

        // Claude Code can move a command only once it says that it runs.
        let mut mapper = in_a_turn(&["second"]);
        mapper.line(&calls("m1", &["one"])[0], 2);
        assert_eq!(moved(&mapper.input(send_now("second"))), [""; 0]);
        assert_eq!(
            moved(&mapper.line(&runs("one", serde_json::json!({})), 2)),
            ["one"]
        );
        // Read by now, it hurries nothing more.
        mapper.line(&tool_result_line("one", "Moved.", false), 3);
        mapper.line(&lifecycle("second", "started"), 3);
        mapper.line(&calls("m2", &["two"])[0], 4);
        assert_eq!(
            moved(&mapper.line(&runs("two", serde_json::json!({})), 4)),
            [""; 0]
        );
    }

    #[test]
    fn a_call_with_others_of_its_batch_behind_it_is_not_moved_before_them() {
        let mut mapper = in_a_turn(&["second"]);
        mapper.input(send_now("second"));
        for line in calls("m1", &["build", "test"]) {
            mapper.line(&line, 2);
        }
        assert_eq!(
            moved(&mapper.line(&runs("build", serde_json::json!({})), 2)),
            [""; 0]
        );
        assert_eq!(
            moved(&mapper.line(&runs("test", serde_json::json!({})), 2)),
            ["test"]
        );
        let effects = mapper.line(&tool_result_line("test", "Moved.", false), 3);
        assert_eq!(moved(&effects), ["build"]);
    }

    #[test]
    fn nothing_is_moved_that_would_not_let_the_message_through() {
        // In the background already.
        let mut mapper = in_a_turn(&["second"]);
        mapper.input(send_now("second"));
        mapper.line(&calls("m1", &["one"])[0], 2);
        let line = runs("one", serde_json::json!({"is_backgrounded": true}));
        assert_eq!(moved(&mapper.line(&line, 2)), [""; 0]);
        // A subagent's own command.
        let line = runs("inner", serde_json::json!({"owned_by_subagent": true}));
        assert_eq!(moved(&mapper.line(&line, 2)), [""; 0]);
        // A slash command waits for the turn's end whatever makes way.
        let mut mapper = in_a_turn(&["/compact"]);
        mapper.input(send_now("/compact"));
        mapper.line(&calls("m1", &["one"])[0], 2);
        assert_eq!(
            moved(&mapper.line(&runs("one", serde_json::json!({})), 2)),
            [""; 0]
        );
    }

    /// Claude Code's answer to the interrupt it was just sent.
    fn still_queued(effects: &[Effect], ids: &[&str]) -> String {
        let asked = effects.iter().find_map(|effect| match effect {
            Effect::Write(line) => Some(serde_json::from_str::<Value>(line).unwrap()),
            _ => None,
        });
        let queued: Vec<String> = ids.iter().map(|id| format!("uuid-{id}")).collect();
        serde_json::json!({"type": "control_response", "response": {
            "subtype": "success",
            "request_id": asked.unwrap()["request_id"],
            "response": {"still_queued": queued},
        }})
        .to_string()
    }

    fn failed_line() -> String {
        serde_json::json!({"type": "result", "subtype": "success", "is_error": true,
            "terminal_reason": "api_error", "result": "Overloaded"})
        .to_string()
    }

    fn outcome(effects: &[Effect]) -> Option<TurnOutcome> {
        effects.iter().find_map(|effect| match effect {
            Effect::Event(ThreadEvent::TurnEnded { outcome, .. }) => Some(*outcome),
            _ => None,
        })
    }

    fn stopped(effects: &[Effect]) -> Vec<&str> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Stopped(Some(id)) => Some(id.0.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn only_a_stop_makes_a_turn_the_exit_cuts_off_a_stopped_one() {
        for begins in [false, true] {
            for (input, ends) in [
                (send_now("second"), TurnOutcome::Failed),
                (Input::Stop, TurnOutcome::Stopped),
            ] {
                let mut mapper = given(&["first", "second"]);
                mapper.input(input);
                if begins {
                    mapper.line(&lifecycle("first", "started"), 2);
                }
                assert_eq!(outcome(&mapper.exited(3)), Some(ends), "begins: {begins}");
            }
        }
    }

    #[test]
    fn a_stop_takes_only_the_message_its_turn_was_opened_for_and_not_started_on() {
        let mut mapper = given(&["first", "second"]);
        assert_eq!(stopped(&mapper.input(send_now("second"))), [""; 0]);
        assert_eq!(stopped(&mapper.input(Input::Stop)), ["first"]);
        assert_eq!(mapper.unread(), [ItemId("second".into())]);
        assert_eq!(stopped(&mapper.input(Input::Stop)), [""; 0]);

        let mut mapper = in_a_turn(&["second"]);
        assert_eq!(stopped(&mapper.input(Input::Stop)), [""; 0]);
        assert_eq!(mapper.unread(), [ItemId("second".into())]);

        // A turn Claude Code opened by itself is for none of them.
        let mut mapper = Mapper::new(&ThreadStart::default(), "t");
        mapper.line(&lifecycle("its own", "started"), 1);
        mapper.input(message("first"));
        assert_eq!(stopped(&mapper.input(Input::Stop)), [""; 0]);
        assert_eq!(mapper.unread(), [ItemId("first".into())]);
    }

    #[test]
    fn a_stop_ends_with_the_message_it_was_for() {
        let mut mapper = given(&["first", "second"]);
        mapper.input(Input::Stop);
        mapper.line(&lifecycle("second", "started"), 2);
        assert_eq!(outcome(&mapper.exited(3)), Some(TurnOutcome::Failed));

        // Folded into the turn that was stopped.
        let mut mapper = in_a_turn(&["second"]);
        mapper.input(Input::Stop);
        mapper.line(&lifecycle("second", "started"), 2);
        assert_eq!(outcome(&mapper.exited(3)), Some(TurnOutcome::Stopped));
    }

    #[test]
    fn a_stopped_turn_that_ends_in_an_error_is_stopped() {
        let mut mapper = in_a_turn(&["second"]);
        let asked = mapper.input(Input::Stop);
        mapper.line(&still_queued(&asked, &["second"]), 2);
        let effects = mapper.line(&failed_line(), 3);
        assert_eq!(outcome(&effects), Some(TurnOutcome::Stopped));
    }

    #[test]
    fn a_slash_command_waits_on_while_a_later_text_is_folded_in() {
        let mut mapper = in_a_turn(&["/compact", "second", "/cost"]);
        let effects = mapper.line(&lifecycle("second", "started"), 2);
        assert_eq!(left(&effects), [("second", true)]);
        mapper.line(&result_line(), 3);
        let effects = mapper.line(&lifecycle("/cost", "started"), 4);
        assert_eq!(left(&effects), [("/compact", true), ("/cost", true)]);
    }

    /// Nothing else would ever say that it has them.
    #[test]
    fn a_claude_that_says_nothing_of_its_messages_has_them_when_the_turn_ends() {
        let mut mapper = Mapper::new(&ThreadStart::default(), "t");
        mapper.input(message("first"));
        mapper.input(message("second"));
        assert_eq!(
            left(&mapper.line(&result_line(), 1)),
            [("first", true), ("second", true)]
        );
        assert_eq!(mapper.unread(), []);
    }

    fn tool_use_line(id: &str, name: &str, input: Value) -> String {
        serde_json::json!({
            "type": "assistant",
            "message": {
                "id": format!("msg-{id}"),
                "type": "message",
                "role": "assistant",
                "content": [{"type": "tool_use", "id": id, "name": name, "input": input}],
            },
            "parent_tool_use_id": null,
            "session_id": "s",
        })
        .to_string()
    }

    fn tool_result_line(id: &str, text: &str, is_error: bool) -> String {
        serde_json::json!({
            "type": "user",
            "message": {"role": "user", "content": [{
                "type": "tool_result",
                "tool_use_id": id,
                "content": [{"type": "text", "text": text}],
                "is_error": is_error,
            }]},
            "parent_tool_use_id": null,
            "session_id": "s",
        })
        .to_string()
    }

    /// The body the item `id` was last sent with.
    fn last_body(effects: &[Effect], id: &str) -> ItemBody {
        effects
            .iter()
            .rev()
            .find_map(|effect| match effect {
                Effect::Event(ThreadEvent::Upsert { item }) if item.id.0 == id => {
                    Some(item.body.clone())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no item {id} in {effects:?}"))
    }

    #[test]
    fn only_an_agent_feresa_refused_says_why() {
        let mut mapper = in_a_turn(&[]);
        let input = serde_json::json!({"description": "Explore", "prompt": "Look"});
        mapper.line(&tool_use_line("toolu_1", "Agent", input), 1);
        let why = "PreToolUse:Agent hook error: Feresa held this call.";
        let effects = mapper.line(&tool_result_line("toolu_1", why, true), 2);
        let ItemBody::Subagent {
            status, summary, ..
        } = last_body(&effects, "toolu_1")
        else {
            panic!("an agent's call is an agent");
        };
        assert_eq!(
            (status, summary.as_deref()),
            (StepStatus::Failed, Some(why))
        );
        let input = serde_json::json!({"description": "Explore", "prompt": "Look"});
        mapper.line(&tool_use_line("toolu_2", "Agent", input), 3);
        let effects = mapper.line(&tool_result_line("toolu_2", "No such agent.", true), 4);
        assert!(matches!(
            last_body(&effects, "toolu_2"),
            ItemBody::Subagent {
                status: StepStatus::Failed,
                summary: None,
                ..
            }
        ));
    }

    #[test]
    fn a_subagents_steps_leave_the_owners_list_alone() {
        let steps = serde_json::json!({"steps": ["Its", "own", "work"], "current": 1});
        let of_agent = |line: String| {
            let by_main = r#""parent_tool_use_id":null"#;
            assert!(line.contains(by_main), "{line}");
            line.replace(by_main, r#""parent_tool_use_id":"agent""#)
        };
        let mut mapper = in_a_turn(&[]);
        let agent = serde_json::json!({"description": "Look", "prompt": "Look"});
        mapper.line(&tool_use_line("agent", "Agent", agent), 1);
        let mut effects = mapper.line(&of_agent(tool_use_line("a", PROGRESS_TOOL, steps)), 2);
        effects.extend(mapper.line(&of_agent(tool_result_line("a", "Shown.", false)), 3));
        let is_list = |it: &Effect| matches!(it, Effect::Event(ThreadEvent::Upsert { item }) if item.id.0 == "t-todo");
        assert!(!effects.iter().any(is_list), "{effects:?}");
        assert!(matches!(last_body(&effects, "a"), ItemBody::ToolStep(_)));
    }

    #[test]
    fn the_steps_are_what_the_last_accepted_call_set_and_a_turn_ends_the_last_one() {
        use TodoStatus::{Done, InProgress, Pending};
        let set = |mapper: &mut Mapper, id: &str, input: Value, is_error: bool| {
            mapper.line(&tool_use_line(id, PROGRESS_TOOL, input), 1);
            mapper.line(&tool_result_line(id, "Shown.", is_error), 2)
        };
        let now = |effects: &[Effect]| match last_body(effects, "t-todo") {
            ItemBody::Todo { entries } => entries.iter().map(|it| it.status).collect::<Vec<_>>(),
            other => panic!("{other:?}"),
        };
        let at = |current: u32| serde_json::json!({"steps": ["Look", "Fix", "Test"], "current": current});
        let mut mapper = in_a_turn(&[]);
        assert_eq!(
            now(&set(&mut mapper, "a", at(2), false)),
            [Done, InProgress, Pending]
        );
        let refused = set(&mut mapper, "b", at(9), true);
        let is_list = |it: &Effect| matches!(it, Effect::Event(ThreadEvent::Upsert { item }) if item.id.0 == "t-todo");
        assert!(!refused.iter().any(is_list), "{refused:?}");
        let ended = mapper.line(&result_line(), 3);
        assert!(
            !ended.iter().any(is_list),
            "the last step was not begun: {ended:?}"
        );

        let mut mapper = in_a_turn(&[]);
        set(&mut mapper, "a", at(3), false);
        assert_eq!(now(&mapper.line(&result_line(), 3)), [Done, Done, Done]);

        let mut mapper = in_a_turn(&[]);
        let all = serde_json::json!({"steps": ["Look", "Fix", "Test"], "current": 1, "done": true});
        assert_eq!(now(&set(&mut mapper, "a", all, false)), [Done, Done, Done]);

        let mut mapper = in_a_turn(&[]);
        set(&mut mapper, "a", at(3), false);
        let failed = serde_json::json!({
            "type": "result", "subtype": "error_during_execution", "is_error": true,
        });
        let failed = mapper.line(&failed.to_string(), 3);
        assert!(!failed.iter().any(is_list), "{failed:?}");
        mapper.input(message("question"));
        mapper.line(&lifecycle("question", "started"), 4);
        let answered = mapper.line(&result_line(), 4);
        assert!(
            !answered.iter().any(is_list),
            "a turn about something else finished nothing: {answered:?}"
        );
    }

    #[test]
    fn batch_tool_becomes_issue_batch_item() {
        let mut mapper = Mapper::new(&ThreadStart::default(), "t");
        let input = serde_json::json!({"issues": [14, "#15", "16", 14, 0, "x"], "reason": "All in the chat start."});
        let effects = mapper.line(&tool_use_line("toolu_1", BATCH_TOOL, input.clone()), 1);
        let running = ItemBody::IssueBatch {
            issues: vec![14, 15, 16],
            kept: None,
            reason: "All in the chat start.".into(),
            status: StepStatus::Running,
        };
        assert_eq!(last_body(&effects, "toolu_1"), running);
        let effects = mapper.line(&tool_result_line("toolu_1", "Shown.", false), 2);
        let ItemBody::IssueBatch { status, issues, .. } = last_body(&effects, "toolu_1") else {
            panic!("not a batch");
        };
        assert_eq!((status, issues), (StepStatus::Done, vec![14, 15, 16]));

        mapper.line(&tool_use_line("toolu_2", BATCH_TOOL, input), 3);
        let effects = mapper.line(&tool_result_line("toolu_2", "No.", true), 4);
        let ItemBody::IssueBatch { status, .. } = last_body(&effects, "toolu_2") else {
            panic!("not a batch");
        };
        assert_eq!(status, StepStatus::Failed);
    }

    #[test]
    fn propose_skill_becomes_a_card_that_finds_its_proposal() {
        let mut mapper = Mapper::new(&ThreadStart::default(), "t");
        let card = |skill_id: Option<&str>, status| ItemBody::SkillCard {
            skill_id: skill_id.map(str::to_owned),
            name: "pdf-tables".into(),
            status,
        };
        let input = serde_json::json!({"name": "pdf-tables", "source": "github.com/acme/skills"});
        let effects = mapper.line(&tool_use_line("toolu_1", SKILL_TOOL, input.clone()), 1);
        assert_eq!(
            last_body(&effects, "toolu_1"),
            card(None, StepStatus::Running)
        );
        let answer = feresa_protocol::skill_result_text("s-k3x9qa");
        let effects = mapper.line(&tool_result_line("toolu_1", &answer, false), 2);
        assert_eq!(
            last_body(&effects, "toolu_1"),
            card(Some("s-k3x9qa"), StepStatus::Done)
        );

        mapper.line(&tool_use_line("toolu_2", SKILL_TOOL, input), 3);
        let effects = mapper.line(&tool_result_line("toolu_2", &answer, true), 4);
        assert_eq!(
            last_body(&effects, "toolu_2"),
            card(None, StepStatus::Failed)
        );
    }

    #[test]
    fn ask_to_delete_becomes_a_card_with_what_feresa_shows() {
        let mut mapper = Mapper::new(&ThreadStart::default(), "t");
        let input = serde_json::json!({"folders": ["D:/r/a", "D:/r/b"]});
        let body = |status, folders: &[String]| ItemBody::DeleteAsk {
            folders: folders.to_vec(),
            status,
        };
        let asked = FoldersAsked {
            shown: vec![r"D:\r\a".into()],
            stay: vec![r"D:\r\b: another session works in it".into()],
        };
        let effects = mapper.line(&tool_use_line("toolu_1", ASK_DELETE_TOOL, input.clone()), 1);
        assert_eq!(
            last_body(&effects, "toolu_1"),
            body(StepStatus::Running, &[])
        );
        let effects = mapper.line(&tool_result_line("toolu_1", &asked.text(), false), 2);
        assert_eq!(
            last_body(&effects, "toolu_1"),
            body(StepStatus::Done, &asked.shown)
        );

        mapper.line(&tool_use_line("toolu_2", ASK_DELETE_TOOL, input), 3);
        let effects = mapper.line(&tool_result_line("toolu_2", &asked.text(), true), 4);
        assert_eq!(
            last_body(&effects, "toolu_2"),
            body(StepStatus::Failed, &[])
        );
    }

    #[test]
    fn finish_tool_becomes_a_card_with_feresas_facts() {
        let mut mapper = Mapper::new(&ThreadStart::default(), "t");
        let input = serde_json::json!({
            "summary": "Built.",
            "completed": [{"issue": "#12", "done": ["A button", " "]}, {"done": ["No issue"]}, {"issue": 13, "done": []}],
            "how_to_test": ["Press it."],
        });
        let here = vec![r"D:\r\a".to_owned()];
        let body = |status, facts: &[String]| ItemBody::SafeToRemove {
            summary: "Built.".into(),
            facts: facts.to_vec(),
            still_here: if facts.is_empty() {
                Vec::new()
            } else {
                here.clone()
            },
            completed: vec![
                Completed {
                    issue: Some(12),
                    done: vec!["A button".into()],
                },
                Completed {
                    issue: None,
                    done: vec!["No issue".into()],
                },
            ],
            how_to_test: vec!["Press it.".into()],
            status,
        };
        let mut report = FinishReport {
            safe: true,
            left: Vec::new(),
            facts: vec!["All work is committed".into()],
            still_here: here.clone(),
        };
        let effects = mapper.line(&tool_use_line("toolu_1", FINISH_TOOL, input.clone()), 1);
        assert_eq!(
            last_body(&effects, "toolu_1"),
            body(StepStatus::Running, &[])
        );
        let effects = mapper.line(&tool_result_line("toolu_1", &report.text(), false), 2);
        assert_eq!(
            last_body(&effects, "toolu_1"),
            body(StepStatus::Done, &report.facts)
        );

        report.safe = false;
        mapper.line(&tool_use_line("toolu_2", FINISH_TOOL, input), 3);
        let effects = mapper.line(&tool_result_line("toolu_2", &report.text(), false), 4);
        assert_eq!(
            last_body(&effects, "toolu_2"),
            body(StepStatus::Failed, &[])
        );
    }

    #[test]
    fn draft_tool_becomes_issue_draft_item() {
        let mut mapper = Mapper::new(&ThreadStart::default(), "t");
        let input = serde_json::json!({"title": "Crash on save", "body": "Steps."});
        let effects = mapper.line(&tool_use_line("toolu_1", DRAFT_TOOL, input.clone()), 1);
        assert_eq!(
            last_body(&effects, "toolu_1"),
            ItemBody::IssueDraft {
                draft_id: None,
                title: "Crash on save".into(),
                status: StepStatus::Running,
            }
        );
        let answer = draft_result_text("d-k3x9qa");
        let effects = mapper.line(&tool_result_line("toolu_1", &answer, false), 2);
        assert_eq!(
            last_body(&effects, "toolu_1"),
            ItemBody::IssueDraft {
                draft_id: Some("d-k3x9qa".into()),
                title: "Crash on save".into(),
                status: StepStatus::Done,
            }
        );

        mapper.line(&tool_use_line("toolu_2", DRAFT_TOOL, input), 3);
        let effects = mapper.line(
            &tool_result_line("toolu_2", "That chat does not exist.", true),
            4,
        );
        assert_eq!(
            last_body(&effects, "toolu_2"),
            ItemBody::IssueDraft {
                draft_id: None,
                title: "Crash on save".into(),
                status: StepStatus::Failed,
            }
        );

        let input = serde_json::json!({"title": "Left open"});
        mapper.line(&tool_use_line("toolu_3", DRAFT_TOOL, input), 5);
        let effects = mapper.exited(6);
        assert!(matches!(
            last_body(&effects, "toolu_3"),
            ItemBody::IssueDraft {
                status: StepStatus::Stopped,
                ..
            }
        ));
    }

    #[test]
    fn post_tool_is_a_step_titled_posted_issue() {
        let mut mapper = Mapper::new(&ThreadStart::default(), "t");
        let draft = serde_json::json!({"draft": "d-k3x9qa"});
        let effects = mapper.line(&tool_use_line("toolu_1", POST_TOOL, draft.clone()), 1);
        let ItemBody::ToolStep(step) = last_body(&effects, "toolu_1") else {
            panic!("not a step");
        };
        assert_eq!(
            (step.kind, step.title.as_str(), step.detail, step.status),
            (ToolKind::Mcp, "Posted issue", None, StepStatus::Running)
        );
        let posted = "Posted d-k3x9qa as #61: https://github.com/o/r/issues/61";
        let effects = mapper.line(&tool_result_line("toolu_1", posted, false), 2);
        let ItemBody::ToolStep(step) = last_body(&effects, "toolu_1") else {
            panic!("not a step");
        };
        assert_eq!(step.title, "Posted issue");
        assert_eq!(step.detail.as_deref(), Some("#61"));
        assert_eq!(step.status, StepStatus::Done);

        mapper.line(&tool_use_line("toolu_2", POST_TOOL, draft.clone()), 3);
        let effects = mapper.line(
            &tool_result_line("toolu_2", "GitHub is not available.", true),
            4,
        );
        let ItemBody::ToolStep(step) = last_body(&effects, "toolu_2") else {
            panic!("not a step");
        };
        assert_eq!((step.detail, step.status), (None, StepStatus::Failed));

        let effects = mapper.line(&tool_use_line("toolu_3", UPDATE_TOOL, draft), 5);
        let ItemBody::ToolStep(step) = last_body(&effects, "toolu_3") else {
            panic!("not a step");
        };
        assert_eq!(step.title, "Changed a draft");
    }

    #[test]
    fn an_app_that_is_opened_is_shown_with_all_it_runs() {
        use serde_json::json;
        let shown = |name: &str, input: Value| {
            let mut mapper = Mapper::new(&ThreadStart::default(), "t");
            let effects = mapper.line(&tool_use_line("toolu_1", name, input), 1);
            let ItemBody::ToolStep(step) = last_body(&effects, "toolu_1") else {
                panic!("not a step");
            };
            (step.title, step.detail.unwrap_or_default())
        };
        let step = |detail: &str| ("App tab".to_owned(), detail.to_owned());
        assert_eq!(
            shown(APP_OPEN_TOOL, json!({"app": "godot"})),
            step("Open Godot")
        );
        let all = json!({
            "app": "godot",
            "folder": "D:\\game",
            "editor": true,
            "args": ["--verbose", "a.tscn"],
            "program": "D:\\godot.exe",
        });
        assert_eq!(
            shown(APP_OPEN_TOOL, all),
            step(r"Open Godot editor D:\game --verbose a.tscn with D:\godot.exe")
        );
        assert_eq!(
            shown(APP_ACT_TOOL, json!({"action": "right_click", "at": "1,2"})),
            step("Right click 1,2")
        );
    }

    #[test]
    fn adding_an_id_kind_does_not_rename_the_others() {
        let mut plain = Mapper::new(&ThreadStart::default(), "t");
        let mut more = Mapper::new(&ThreadStart::default(), "t");
        for _ in 0..3 {
            more.next_id("new");
            assert_eq!(more.next_id("n"), plain.next_id("n"));
            assert_eq!(more.next_id("r"), plain.next_id("r"));
        }
        assert_eq!(plain.next_id("n"), "t-n4");
    }

    #[test]
    fn an_unanswered_context_request_is_replaced_by_the_next() {
        let mut mapper = Mapper::new(&ThreadStart::default(), "t");
        mapper.input(Input::ContextUsage);
        mapper.input(Input::SetMode {
            mode: "plan".into(),
        });
        mapper.input(Input::ContextUsage);
        let context_asks = mapper
            .asked
            .iter()
            .filter(|(_, asked)| matches!(asked, HostRequest::ContextUsage))
            .count();
        assert_eq!(context_asks, 1);
        assert_eq!(mapper.asked.len(), 2);
    }
}
