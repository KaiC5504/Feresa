//! Claude working through a project's open issues by itself, which the owner ticked or it picked.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{GithubLabel, GithubLink, ProjectId, SessionId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum WorkState {
    /// Claude picks the first issues, or has picked them and the owner has yet to press Start.
    Proposed,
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
#[ts(optional_fields)]
pub struct WorkIssue {
    pub link: GithubLink,
    pub labels: Vec<GithubLabel>,
    pub state: WorkIssueState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    /// The pull request it was merged with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_in: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Why Claude picked it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// Those of one group share a session. Absent on an issue the owner ticked, which has its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<WorkGroup>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct WorkGroup {
    /// Counts on through the whole run.
    pub number: u32,
    /// Why its issues go together, or by themselves.
    pub why: String,
}

/// How Claude picks the issues of a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct WorkPick {
    /// It goes on picking until the owner stops it when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub how_many: Option<u8>,
    /// Rare and low priority ones too.
    pub low_too: bool,
    /// Claude is picking now.
    pub under_way: bool,
    /// How many issues it picked from the last time, once GitHub has said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picked_from: Option<u32>,
    /// How many rare or low priority ones were left out then.
    pub left_out: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct WorkThrough {
    pub project_id: ProjectId,
    pub state: WorkState,
    /// How many sessions work at the same time.
    pub at_once: u8,
    /// In the order they are taken.
    pub issues: Vec<WorkIssue>,
    /// Why the next issue has not started, or why Claude picked none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub held: Option<String>,
    /// Absent when the owner ticked the issues.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pick: Option<WorkPick>,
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
#[ts(optional_fields)]
pub struct WorkThroughPickParams {
    pub project_id: ProjectId,
    /// Until the owner stops it when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub how_many: Option<u8>,
    /// Rare and low priority ones too.
    pub low_too: bool,
    pub at_once: u8,
    /// Issues Claude must not pick, such as those the owner took out of its last list.
    pub without: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct WorkThroughStartPickedParams {
    pub project_id: ProjectId,
    /// Those of Claude's list the owner left in.
    pub issues: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct WorkThroughChanged {
    pub project_id: ProjectId,
    /// Absent once it was cleared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub now: Option<WorkThrough>,
}
