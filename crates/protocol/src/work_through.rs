//! Claude working through a project's open issues by itself, one session each.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{GithubLabel, GithubLink, ProjectId, SessionId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum WorkState {
    On,
    /// What is being worked on is finished; nothing else starts.
    Stopping,
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum WorkIssueState {
    Waiting,
    Working,
    NeedsYou,
    /// Its session is safe to remove.
    Done,
    /// Not worked on, or not to its end; `note` says why.
    Left,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct WorkIssue {
    pub link: GithubLink,
    pub labels: Vec<GithubLabel>,
    pub state: WorkIssueState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub session_id: Option<SessionId>,
    /// The pull request it was merged with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub merged_in: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct WorkThrough {
    pub project_id: ProjectId,
    pub state: WorkState,
    /// How many sessions work at the same time.
    pub at_once: u8,
    /// In the order they are taken.
    pub issues: Vec<WorkIssue>,
    /// Why the next issue has not started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub held: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct WorkThroughParams {
    pub project_id: ProjectId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct WorkThroughStartParams {
    pub project_id: ProjectId,
    pub issues: Vec<u32>,
    pub at_once: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct WorkThroughChanged {
    pub project_id: ProjectId,
    /// Absent once it was cleared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub now: Option<WorkThrough>,
}
