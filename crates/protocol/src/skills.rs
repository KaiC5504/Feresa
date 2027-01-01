//! Skills Claude proposes in a chat. Feresa keeps a copy of the files, scans it and has a separate
//! Claude that can only read review it; only the owner approves.

use std::fmt;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{FileChange, FileDiff, ThreadId};

pub const SKILL_TOOL: &str = "mcp__feresa__propose_skill";

const PROPOSED: &str = "Proposed ";

/// What `propose_skill` answers Claude; its first line is how the chat finds the proposal again.
pub fn skill_result_text(id: &str) -> String {
    format!(
        "{PROPOSED}{id}.\nThe owner sees it as a card in this chat, with Feresa's scan and the review of a separate Claude. \
         Only they approve or reject it, on the card. Tell them so in one sentence, without judging the skill, and do not use it before."
    )
}

/// The proposal's id in a `propose_skill` answer.
pub fn skill_id_in(text: &str) -> Option<&str> {
    let id = text
        .lines()
        .next()?
        .strip_prefix(PROPOSED)?
        .strip_suffix('.')?;
    (!id.is_empty() && !id.contains(char::is_whitespace)).then_some(id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SkillState {
    Open,
    Approved,
    Rejected,
    /// The chat proposed the same skill again with other files, on a card of its own.
    Replaced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SkillPlace {
    AllProjects,
    /// The folder the chat works in.
    ThisProject,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SkillApproval {
    /// For exactly the files it has.
    Files,
    /// By its name, so its files may change.
    Name,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SkillVerdict {
    Good,
    LookCloser,
    DoNotApprove,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct SkillFinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SkillReview {
    Running {
        started_ms: i64,
    },
    Done {
        verdict: SkillVerdict,
        reason: String,
        findings: Vec<SkillFinding>,
    },
    /// There is no verdict, and `message` says why.
    Failed {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct SkillFile {
    /// From the skill's folder, with `/` between folders.
    pub path: String,
    pub bytes: u64,
    /// Against the installed skill, where the owner approved that one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub change: Option<FileChange>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct SkillProposal {
    pub id: String,
    /// Goes up with every change, so a window can tell an older answer from a newer one.
    pub revision: u32,
    pub thread_id: ThreadId,
    pub name: String,
    /// Where Claude says it came from.
    pub source: String,
    pub state: SkillState,
    /// Where the skill is installed already, which makes this an update of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<SkillPlace>,
    /// How the owner approved the installed files. Without it they are not what the owner last saw,
    /// so every file is shown and none has a `change`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<SkillApproval>,
    /// Where it went, once approved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<SkillPlace>,
    pub files: Vec<SkillFile>,
    /// Stands for exactly these files; the skill lock checks it again.
    pub fingerprint: String,
    /// The warning signs Feresa's own scan found.
    pub signs: Vec<SkillFinding>,
    pub review: SkillReview,
}

/// From Feresa's MCP server, on Claude's `propose_skill`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SkillProposeParams {
    pub thread_id: ThreadId,
    /// Its folder's name in the quarantine.
    pub name: String,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SkillIdParams {
    pub skill_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SkillFileParams {
    pub skill_id: String,
    pub path: String,
}

/// Neither `text` nor `diff` for a file that is not text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct SkillFileShown {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// For a file an update changes or removes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<FileDiff>,
    /// Only its beginning is here.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct SkillApproveParams {
    pub skill_id: String,
    /// The name and the files as the card shows them. What the core has on disk is anybody's to
    /// change, and nothing else than what the owner saw may be approved.
    pub name: String,
    pub fingerprint: String,
    /// Needed where the owner approves with one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<SkillPin>,
    pub place: SkillPlace,
    /// The owner's own skill: later changes to its files need no new approval.
    pub own: bool,
}

/// As the owner typed it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(transparent)]
#[ts(type = "string")]
pub struct SkillPin(pub String);

/// Kept out of every log.
impl fmt::Debug for SkillPin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SkillPin")
    }
}

/// What shows that it is the owner who approves a skill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SkillProof {
    Pin,
    /// Nothing but the press itself, which any program running as the owner can do too.
    Button,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct SkillLockState {
    /// Whether this device has a skill lock that takes approvals from Feresa.
    pub here: bool,
    /// Missing until the owner has set approving up, and no skill can be approved before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<SkillProof>,
    /// After too many wrong PINs, none is taken before this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked_until_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct SkillLockSetParams {
    pub proof: SkillProof,
    /// The new one, with `SkillProof::Pin`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<SkillPin>,
    /// The one until now, where there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_pin: Option<SkillPin>,
    /// Sets it up again behind the Windows admin prompt, for an owner who forgot the PIN.
    pub reset: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_id_comes_back_out_of_the_answer() {
        assert_eq!(
            skill_id_in(&skill_result_text("s-k3x9qa")),
            Some("s-k3x9qa")
        );
        assert_eq!(skill_id_in("Proposed ."), None);
        assert_eq!(skill_id_in("There is no skill lock here."), None);
    }
}
