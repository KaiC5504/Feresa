use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::rpc::is_false;
use crate::{ItemId, KeptIssue, OutsideVerdict, TurnId, TurnOutcome};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct Item {
    pub id: ItemId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<ItemId>,
    pub at_ms: i64,
    pub body: ItemBody,
}

/// What a session did, in Claude's words: for one of its issues, or for none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Completed {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub issue: Option<u64>,
    pub done: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ItemBody {
    UserMessage {
        text: String,
        images: Vec<ImageRef>,
        mentions: Vec<String>,
        /// Sent as attachments, each also an `@` reference at the end of `text`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<FileAttachment>,
        queued: bool,
        /// Queued for a session that does not run here, and sent by itself once it does.
        #[serde(default, skip_serializing_if = "is_false")]
        held_back: bool,
        /// Queued, but the agent has it already and reads it after its next step.
        #[serde(default, skip_serializing_if = "is_false")]
        given: bool,
        /// Missing until a turn has started on it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        worked: Option<Worked>,
    },
    AssistantText {
        text: String,
        streaming: bool,
    },
    Thinking {
        text: String,
        streaming: bool,
    },
    ToolStep(ToolStep),
    Approval(Approval),
    Question(Question),
    PlanProposal {
        markdown: String,
        state: Decision,
    },
    Todo {
        entries: Vec<TodoEntry>,
    },
    Subagent {
        label: String,
        prompt: String,
        /// `running` while the agent works, in the background too.
        status: StepStatus,
        /// Started in the background: its step returned at once and the agent works on.
        #[serde(default, skip_serializing_if = "is_false")]
        background: bool,
        /// The latest step the agent reported, as Claude Code words it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        latest_step: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        summary: Option<String>,
    },
    Notice {
        kind: NoticeKind,
        /// What the notice says; a compaction's figures, when known, are in `compacted`.
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        compacted: Option<Compacted>,
    },
    /// Claude's `draft_issue` call; the draft itself is kept by the core under `draft_id`,
    /// which is known once the call has answered.
    IssueDraft {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        draft_id: Option<String>,
        title: String,
        status: StepStatus,
    },
    /// Claude's `propose_issue_batch` call: issues it judged one session can work on together,
    /// which the owner starts from the card.
    IssueBatch {
        issues: Vec<u64>,
        /// Those of them Feresa itself kept when this was proposed. Absent when the numbers are
        /// GitHub's, so a project that gets its remote later does not change what they mean.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        kept: Option<Vec<KeptIssue>>,
        reason: String,
        status: StepStatus,
    },
    /// Claude's `finish_session` call; `done` only when Feresa found the session safe to remove.
    SafeToRemove {
        /// Claude's own line on what the session did.
        summary: String,
        /// What Feresa found.
        facts: Vec<String>,
        /// Folders Claude was stopped from deleting that are still there.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<String>>", optional)]
        still_here: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<Completed>>", optional)]
        completed: Vec<Completed>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(as = "Option<Vec<String>>", optional)]
        how_to_test: Vec<String>,
        status: StepStatus,
    },
    /// Claude's `ask_to_delete` call: folders not known to be the session's, which only the
    /// owner's click deletes. Feresa's answer tells which `folders` it asks about.
    DeleteAsk {
        folders: Vec<String>,
        status: StepStatus,
    },
    /// Claude's `propose_skill` call; the core keeps the proposal under `skill_id`, which is known
    /// once the call has answered.
    SkillCard {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        skill_id: Option<String>,
        name: String,
        status: StepStatus,
    },
    /// Claude's `propose_project` call; the core keeps the proposal under `proposal_id`, which is
    /// known once the call has answered.
    ProjectCard {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        proposal_id: Option<String>,
        name: String,
        status: StepStatus,
    },
    /// Claude's `propose_after_merge` call; the core keeps the suggestion under `suggestion_id`,
    /// which is known once the call has answered.
    AfterMergeCard {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        suggestion_id: Option<String>,
        command: String,
        status: StepStatus,
    },
    /// Something an agent sent that had no item of its own, kept as it arrived. Stored chats
    /// still hold these; the interface does not show them.
    Other {
        label: String,
        raw: serde_json::Value,
    },
}

/// A file or folder sent with a message; Claude gets it as an `@` reference.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FileAttachment {
    /// As the reference is written: from the chat's folder when inside it, otherwise in full.
    pub path: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub folder: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct ImageRef {
    pub id: String,
    pub media_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct ToolStep {
    pub kind: ToolKind,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub status: StepStatus,
    pub input: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<ToolResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// How long the call has been running, as Claude Code last reported while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_s: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Command,
    Read,
    Edit,
    Write,
    Search,
    WebFetch,
    WebSearch,
    Mcp,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Pending,
    Running,
    Done,
    Failed,
    Denied,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToolResult {
    Text {
        text: String,
        truncated: bool,
    },
    Command {
        output: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        exit_code: Option<i32>,
        truncated: bool,
    },
    Diff {
        files: Vec<FileDiff>,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FileDiff {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub old_path: Option<String>,
    pub change: FileChange,
    pub added: u32,
    pub removed: u32,
    pub hunks: Vec<Hunk>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum FileChange {
    Added,
    Modified,
    Deleted,
    Renamed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Hunk {
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DiffLine {
    pub kind: LineKind,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    Context,
    Add,
    Del,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct Approval {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_item_id: Option<ItemId>,
    pub kind: ToolKind,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub can_allow_for_session: bool,
    pub state: Decision,
    /// Of a command Feresa itself held, which a separate Claude then reads for the owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<HeldCommand>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct HeldCommand {
    /// Why it was held. The approval's `detail` is this, a blank line and the command.
    pub why: String,
    pub check: HeldCheck,
}

/// What the separate Claude makes of a held command. Advice only: it allows nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HeldCheck {
    Reading,
    /// Never `NotSure`: what it cannot tell it advises against.
    Said {
        verdict: OutsideVerdict,
        why: String,
    },
    /// The command still waits, and the owner can have it read again.
    Failed {
        problem: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Pending,
    Allowed,
    AllowedForSession,
    Denied,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Question {
    pub prompts: Vec<QuestionPrompt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub answers: Option<Vec<Vec<String>>>,
    pub state: Decision,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct QuestionPrompt {
    pub header: String,
    pub question: String,
    pub multi_select: bool,
    pub options: Vec<QuestionOption>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct QuestionOption {
    pub label: String,
    pub description: String,
    /// What picking it would look like, in Markdown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub preview: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TodoEntry {
    pub text: String,
    pub status: TodoStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    Pending,
    InProgress,
    Done,
}

/// How long the agent worked on a message, over all the turns up to the next one. Turns that
/// background agents wake it for count too; the time between turns does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct Worked {
    /// In the turns that have ended.
    pub ms: u64,
    /// When the turn under way started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_ms: Option<i64>,
    /// How the last turn ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<TurnOutcome>,
}

/// A finished compaction, as Claude Code reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Compacted {
    /// Tokens in the context before and after.
    pub before: u64,
    pub after: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    Compaction,
    Retry,
    RateLimit,
    Resumed,
    Error,
    Info,
}
