use serde::{Deserialize, Serialize};

use crate::{About, Ask, Mark};

/// A chat's rows from item `first_item` on; earlier ones are asked for with `OlderRows`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ChatPage {
    pub thread_id: String,
    pub session_id: String,
    pub title: String,
    pub project: String,
    pub mark: Mark,
    pub first_item: u32,
    pub rows: Vec<Row>,
    /// Absent from an older PC, and from a page of earlier rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<About>,
    /// What the owner had read before the chat was opened with this page; absent from an older PC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<ReadMark>,
}

/// How far the owner has read what the agent said.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct ReadMark {
    /// Everything said up to then is read.
    pub to_ms: i64,
    /// Rows read too, though something before them is not.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Row {
    /// Stays the same while the row changes.
    pub id: String,
    pub at_ms: i64,
    /// The row in one line, for a phone that cannot draw its body.
    pub title: String,
    pub body: RowBody,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RowBody {
    You {
        text: String,
        #[serde(default)]
        pictures: u32,
        /// The same pictures by id, for `Picture`.
        #[serde(default)]
        picture_ids: Vec<String>,
        /// Files and folders sent along, by path.
        #[serde(default)]
        files: Vec<String>,
        /// Not yet taken by the agent.
        #[serde(default)]
        queued: bool,
        /// Queued, but the agent has it already and reads it after its next step.
        #[serde(default)]
        given: bool,
        /// Missing until a turn has started on it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        worked: Option<Worked>,
    },
    Reply {
        /// Markdown.
        text: String,
        #[serde(default)]
        streaming: bool,
        /// The turn it was said in; the last reply of one is an answer.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn: Option<String>,
    },
    /// A run of steps, folded to its row's title.
    Steps {
        steps: Vec<Step>,
    },
    Ask {
        ask: Ask,
    },
    Notice {
        text: String,
        #[serde(default)]
        error: bool,
        #[serde(default)]
        kind: NoticeKind,
        /// What a finished compaction did, when known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compacted: Option<Compacted>,
    },
    /// Something Claude put to the owner. Only one with a `proposal` can be decided here.
    Card {
        card: PcCard,
    },
    /// Drawn as its row's title.
    #[serde(other)]
    Unknown,
}

/// How long the agent worked on a message, over all the turns up to the next one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Worked {
    /// In the turns that have ended.
    pub ms: u64,
    /// When the turn under way started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_ms: Option<i64>,
    /// How the last turn ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Stopped,
    Failed,
    #[serde(other)]
    Completed,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    Compaction,
    /// Feresa's own word to the owner.
    Info,
    #[default]
    #[serde(other)]
    Other,
}

/// Tokens in the context before and after a compaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Compacted {
    pub before: u64,
    pub after: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PcCard {
    pub kind: PcCardKind,
    /// What it is ("Draft issue"); the row's title says it with what it is about.
    pub label: String,
    pub title: String,
    /// Markdown.
    #[serde(default)]
    pub text: String,
    /// Folders, facts or labels, each on a line of its own.
    #[serde(default)]
    pub lines: Vec<String>,
    /// How it stands, or where it is decided.
    #[serde(default)]
    pub note: String,
    /// An older PC tells it only in the note.
    #[serde(default)]
    pub state: PcCardState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal: Option<Proposal>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum PcCardState {
    #[default]
    Open,
    /// Posted or approved.
    Done,
    /// Discarded, declined or gone.
    #[serde(other)]
    Closed,
}

/// A command the owner approves or declines. The card's title, lines and note go with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Proposal {
    /// Names this very command in `Answer::Proposal`; absent when it cannot be decided here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default)]
    pub why: String,
    /// What runs until this is approved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now: Option<CardCommand>,
    pub new: CardCommand,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CardCommand {
    /// What is said above it; may be empty.
    #[serde(default)]
    pub label: String,
    pub command: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum PcCardKind {
    DraftIssue,
    IssueBatch,
    SafeToRemove,
    /// Asked to be removed, but something would be lost.
    NotSafe,
    Folders,
    Skill,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Step {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub state: StepState,
    /// Nothing but a thought.
    #[serde(default)]
    pub thought: bool,
    #[serde(default)]
    pub kind: StepKind,
}

/// What a step does, for its icon.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    Thought,
    Command,
    Read,
    Edit,
    Write,
    Search,
    Web,
    Agent,
    Plan,
    /// A tool of an MCP server, also Feresa's.
    Mcp,
    /// Also from an older PC.
    #[default]
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    Running,
    Failed,
    /// Feresa kept it from running, which is no failure.
    Held,
    /// An agent that works on in the background, after the turn too.
    Background,
    #[serde(other)]
    Done,
}
