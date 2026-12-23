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
    },
    Reply {
        /// Markdown.
        text: String,
        #[serde(default)]
        streaming: bool,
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
    },
    /// Something Claude put to the owner that is decided on the PC, and only read here.
    Card {
        card: PcCard,
    },
    /// Drawn as its row's title.
    #[serde(other)]
    Unknown,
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    Running,
    Failed,
    #[serde(other)]
    Done,
}
