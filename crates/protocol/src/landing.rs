//! A chat's pull request that Feresa merges once its checks have passed, and the command of the
//! project that runs after a merge.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{CheckState, ProjectId, SessionId, ThreadId};

pub const AFTER_MERGE_TOOL: &str = "mcp__feresa__propose_after_merge";

const SUGGESTED: &str = "Suggested ";

/// What `propose_after_merge` answers Claude; its first line is how the chat finds the card again.
pub fn after_merge_result_text(id: &str) -> String {
    format!(
        "{SUGGESTED}{id}.\nThe owner sees it as a card in this chat and approves or declines it there. \
         Until then what they approved before keeps running after a merge. Tell them so in one sentence."
    )
}

/// The card's id in a `propose_after_merge` answer.
pub fn after_merge_id_in(text: &str) -> Option<&str> {
    let id = text
        .lines()
        .next()?
        .strip_prefix(SUGGESTED)?
        .strip_suffix('.')?;
    (!id.is_empty() && !id.contains(char::is_whitespace)).then_some(id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AfterMergeStep {
    /// It may wait for other pull requests to be merged first.
    Due,
    Runs,
    /// The project's iPhone app is built and installed.
    Installs,
    /// The app could not be installed yet, such as on a locked iPhone. Feresa tries it again.
    Away,
}

/// One of GitHub's checks of a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct LandingCheck {
    pub name: String,
    pub state: CheckState,
    /// It failed before on the same commits, and runs once more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub again: bool,
}

/// A pull request that waits for its checks, or the command that runs after its merge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct Landing {
    pub session_id: SessionId,
    /// Absent for work that went to the main branch without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pull: Option<u32>,
    /// It was merged just now. What follows comes right after, so a window shows this for a moment.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub merged: bool,
    /// It was not merged, or the command failed, and its Claude was told: what the bar says of
    /// that. What follows comes right after, as with `merged`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub failed: Option<String>,
    /// The checks that have ended, out of `total`; both are 0 until GitHub lists some.
    pub done: u32,
    pub total: u32,
    /// Those of the pull request. Empty until GitHub was asked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<LandingCheck>>", optional)]
    pub checks: Vec<LandingCheck>,
    /// Once it is merged: how far the project's command is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub after: Option<AfterMergeStep>,
    /// Why GitHub cannot be asked about it, such as `gh` being signed out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub trouble: Option<String>,
    /// With `Away`: what the install said last, which is what the owner can do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub needs: Option<String>,
    /// The command that runs, once it has started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub run: Option<AfterMergeRun>,
}

/// A command that runs after a merge. All it printed comes from `landing.output`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AfterMergeRun {
    pub command: String,
    /// What it does, in the words the owner approved or wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub about: Option<String>,
    pub started_ms: i64,
    /// How far it is. Absent until it has ended well once, as only an earlier run tells.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pace: Option<AfterMergePace>,
    /// The line it printed last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last: Option<String>,
    /// What it says of itself, in place of `about` and `pace`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub stage: Option<AfterMergeStage>,
    /// It has ended well.
    #[serde(default)]
    pub done: bool,
}

/// What a command is at, by its own words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AfterMergeStage {
    pub title: String,
    /// How much of `total` is done; both are 0 when it did not say.
    #[serde(default)]
    pub done: u32,
    #[serde(default)]
    pub total: u32,
    /// It does something once more that failed at first.
    #[serde(default)]
    pub again: bool,
}

/// Where a command is in the run before, found by the lines both printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AfterMergePace {
    /// How long the run before took.
    pub whole_ms: u64,
    /// How far into that run the newest line they share came.
    pub reached_ms: u64,
    /// When this run printed that line.
    pub since_ms: i64,
    /// How far into that run the next such line came, or its end. This run is not past it yet.
    pub next_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct LandingChanged {
    pub session_id: SessionId,
    /// Absent once it waits no more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub now: Option<Landing>,
}

/// From Feresa's MCP server, on Claude's `merge_when_passed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct LandingAskParams {
    pub thread_id: ThreadId,
    /// The merge commit's first line.
    pub subject: String,
    pub body: String,
    /// Do not merge it after all.
    #[serde(default)]
    pub cancel: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct LandingAnswer {
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct LandingCancelParams {
    pub session_id: SessionId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct LandingOutputParams {
    pub session_id: SessionId,
    /// Which run, as `AfterMergeRun` has it: a bar can still show one that ended while the next
    /// runs. Absent for the one that runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub started_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AfterMergeState {
    Open,
    Approved,
    Declined,
    /// A newer suggestion for the project took its place.
    Replaced,
}

/// How a project's iPhone app gets on the owner's iPhone after a merge.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AppInstall {
    /// For Git Bash, in a fresh checkout of what was merged.
    pub command: String,
    /// The files and folders the app is built from, named from the project's folder with `/`
    /// between the parts. It is installed only when one of them changed; none means always.
    pub paths: Vec<String>,
}

/// A command a chat suggests to run after a merge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AfterMerge {
    pub id: String,
    /// Goes up with every change, so a window can tell an older answer from a newer one.
    pub revision: u32,
    pub thread_id: ThreadId,
    pub project_id: ProjectId,
    /// The project's name.
    pub project: String,
    /// For Git Bash.
    pub command: String,
    pub why: String,
    /// What the bar says while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub about: Option<String>,
    /// What runs until this is approved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub before: Option<String>,
    /// Only for the command that installs the project's iPhone app: as in `AppInstall`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub app_paths: Option<Vec<String>>,
    /// The paths that go with `before`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub app_paths_before: Option<Vec<String>>,
    pub state: AfterMergeState,
}

/// From Feresa's MCP server, on Claude's `propose_after_merge`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AfterMergeProposeParams {
    pub thread_id: ThreadId,
    pub command: String,
    pub why: String,
    /// What the command does, for the bar while it runs. An install has its own words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub about: Option<String>,
    /// Makes it the command that installs the project's iPhone app: as in `AppInstall`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub app_paths: Option<Vec<String>>,
    /// The name of the project it is for. Absent for the chat's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AfterMergeParams {
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AfterMergeDecideParams {
    pub id: String,
    pub approve: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_id_comes_back_out_of_the_answer() {
        assert_eq!(
            after_merge_id_in(&after_merge_result_text("a-k3x9qa")),
            Some("a-k3x9qa")
        );
        assert_eq!(after_merge_id_in("Suggested ."), None);
        assert_eq!(after_merge_id_in("The command is empty."), None);
    }
}
