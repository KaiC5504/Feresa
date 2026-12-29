//! A chat without a project that becomes one. Its Claude proposes it, for a card in the chat; only
//! the owner's click makes the project.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{ProjectId, ThreadId};

pub const PROJECT_TOOL: &str = "mcp__feresa__propose_project";

const PROPOSED: &str = "Proposed ";

/// What `propose_project` answers Claude; its first line is how the chat finds the proposal again.
pub fn project_result_text(id: &str) -> String {
    format!(
        "{PROPOSED}{id}.\nThe owner sees it as a card in this chat, with the name, the folder and the files, and creates the project there. \
         Nothing is made before that. Tell them so in one sentence. When the name, the plan or the first message changes, call propose_project again."
    )
}

/// The proposal's id in a `propose_project` answer.
pub fn project_proposal_id_in(text: &str) -> Option<&str> {
    let id = text
        .lines()
        .next()?
        .strip_prefix(PROPOSED)?
        .strip_suffix('.')?;
    (!id.is_empty() && !id.contains(char::is_whitespace)).then_some(id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ProjectProposalState {
    Open,
    Created,
    Dismissed,
    /// The chat proposed again, on a card of its own.
    Replaced,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct ProjectProposal {
    pub id: String,
    /// Goes up with every change, so a window can tell an older answer from a newer one.
    pub revision: u32,
    pub thread_id: ThreadId,
    pub name: String,
    /// The first message of the new project's first session.
    pub prompt: String,
    pub state: ProjectProposalState,
    /// The folder the project's own folder would go in.
    pub parent: String,
    /// What is in the chat's folder now and comes along, a folder with a slash at the end. Empty
    /// once the proposal is closed.
    pub files: Vec<String>,
    /// The project it became.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    /// The folder of the project it became.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// From Feresa's MCP server, on Claude's `propose_project`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ProjectProposeParams {
    pub thread_id: ThreadId,
    pub name: String,
    pub prompt: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ProjectProposalParams {
    pub proposal_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ProjectCreateParams {
    pub proposal_id: String,
    /// The project's name, and its folder's.
    pub name: String,
    /// The folder its own folder goes in.
    pub parent: String,
    /// Make it a git repository, with the files as its first commit.
    pub git: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_id_comes_back_out_of_the_answer() {
        assert_eq!(
            project_proposal_id_in(&project_result_text("p-k3x9qa")),
            Some("p-k3x9qa")
        );
        assert_eq!(project_proposal_id_in("Proposed ."), None);
        assert_eq!(
            project_proposal_id_in("Write PLAN.md in the chat's folder first."),
            None
        );
    }
}
