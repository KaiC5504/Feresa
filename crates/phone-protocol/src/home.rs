use serde::{Deserialize, Serialize};

use crate::{Ask, AskState};

/// One session on Home. A session is in the first group that fits it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct HomeSession {
    pub session_id: String,
    /// The chat a tap opens: one that waits, else one that runs, else the newest.
    pub thread_id: String,
    pub title: String,
    pub project: String,
    /// The project's own icon, for `ProjectIcon`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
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
    /// The branch its folder is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The issues it was started from.
    #[serde(default)]
    pub issues: Vec<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull: Option<PullMark>,
    /// How far the agent at work is through its own list of steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<PlanProgress>,
    /// The device it went to, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_to: Option<String>,
    /// How many times it changed hands between devices, so that of two copies the phone holds it
    /// can tell the newer one. `None` from a Feresa that does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epoch: Option<u64>,
    /// It works only in that it waits for this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits: Option<Waits>,
    /// Its work is done and checked, and `DeleteSession` may delete it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub safe_to_remove: bool,
}

/// What a session waits for while its agent rests. One of the two is there.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Waits {
    /// Words that go after "Waits for": a command's name, "2 agents", "the checks of #12".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub what: Option<String>,
    /// When the agent wakes by itself, with nothing else to wait for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PlanProgress {
    pub done: u32,
    /// Never 0.
    pub steps: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PullMark {
    pub number: u32,
    pub state: PullState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum PullState {
    /// Its checks are running.
    Checking,
    Passed,
    Failed,
    Merged,
    Closed,
    /// Without checks, or not known to have any.
    #[serde(other)]
    Open,
}

impl HomeSession {
    pub fn waiting(&self) -> impl Iterator<Item = &Ask> {
        self.asks
            .iter()
            .filter(|ask| ask.state == AskState::Pending)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum Group {
    NeedsYou,
    Working,
    /// Finished or failed since the owner last looked.
    Unread,
    #[default]
    #[serde(other)]
    Quiet,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum Mark {
    NeedsYou,
    Running,
    Finished,
    Failed,
    #[default]
    #[serde(other)]
    Idle,
}
