use serde::{Deserialize, Serialize};

use crate::{Ask, AskState};

/// One session on Home. A session is in the first group that fits it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct HomeSession {
    pub session_id: String,
    /// The chat a tap opens: one that waits, else one that runs, else the newest.
    pub thread_id: String,
    pub title: String,
    pub project: String,
    pub group: Group,
    pub mark: Mark,
    /// What it does now ("Editing queue.rs"), or how it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    /// Everything of its that waits, oldest first.
    #[serde(default)]
    pub asks: Vec<Ask>,
    /// When its latest activity was.
    pub at_ms: i64,
}

impl HomeSession {
    pub fn waiting(&self) -> impl Iterator<Item = &Ask> {
        self.asks
            .iter()
            .filter(|ask| ask.state == AskState::Pending)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum Group {
    NeedsYou,
    Working,
    /// Finished or failed since the owner last looked.
    Unread,
    #[serde(other)]
    Quiet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum Mark {
    NeedsYou,
    Running,
    Finished,
    Failed,
    #[serde(other)]
    Idle,
}
