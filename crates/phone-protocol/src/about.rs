use serde::{Deserialize, Serialize};

use crate::{Compacted, Mark};

/// What a chat's sheet says of it: everything but its rows and its changed files.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
#[serde(default)]
pub struct About {
    /// A turn is under way, which `Stop` ends.
    pub can_stop: bool,
    /// An agent is on its way for the chat, so none has the messages that wait; never true from an
    /// older PC.
    pub starting: bool,
    /// The chat failed, and `Retry` carries on from there.
    pub can_retry: bool,
    /// The agent's latest list of steps.
    pub plan: Vec<PlanStep>,
    /// What runs in the background now.
    pub tasks: Vec<RunningTask>,
    /// By the ids of `models` and `modes`; absent until the agent has said.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    pub models: Vec<ModelChoice>,
    pub modes: Vec<Choice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<ContextUse>,
    pub limits: Vec<Limit>,
    /// The session's chats, this one included, oldest first.
    pub chats: Vec<ChatLink>,
    /// The chat can go back to one of the owner's messages now.
    pub can_rewind: bool,
    /// Another chat can go on from one of the replies.
    pub can_fork: bool,
    /// Such a chat can also have a session with a worktree of its own.
    pub can_fork_session: bool,
    /// The chat was taken back, which can be undone until the next message is sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rewound: Option<Rewound>,
    /// Present while the agent compacts the conversation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compacting: Option<Compacting>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Rewound {
    pub messages: u32,
    pub files: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Compacting {
    pub started_ms: i64,
    /// Tokens in the context when it started, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_tokens: Option<u64>,
    /// The last one on that PC, which the estimate is scaled by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<Compacted>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PlanStep {
    pub text: String,
    pub state: PlanState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum PlanState {
    Working,
    Done,
    #[serde(other)]
    Pending,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RunningTask {
    pub id: String,
    pub kind: TaskKind,
    pub name: String,
    pub started_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum TaskKind {
    Agent,
    Command,
    Monitor,
    Workflow,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Choice {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ModelChoice {
    pub id: String,
    pub label: String,
    /// The efforts it takes.
    #[serde(default)]
    pub efforts: Vec<Choice>,
}

/// Tokens in the context, and where it is compacted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ContextUse {
    pub used: u64,
    pub limit: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Limit {
    pub label: String,
    pub used_percent: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ChatLink {
    pub thread_id: String,
    pub title: String,
    pub mark: Mark,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ChangedFile {
    pub path: String,
    pub change: FileChange,
    pub added: u32,
    pub removed: u32,
    #[serde(default)]
    pub binary: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum FileChange {
    Added,
    Deleted,
    Renamed,
    #[serde(other)]
    Modified,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Diff {
    pub hunks: Vec<Hunk>,
    /// Too long to send whole.
    #[serde(default)]
    pub cut: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Hunk {
    pub old_start: u32,
    pub new_start: u32,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct DiffLine {
    pub kind: LineKind,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    Add,
    Del,
    #[serde(other)]
    Context,
}
