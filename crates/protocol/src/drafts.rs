//! Issues Claude drafts in a chat, kept by the core until they are posted or discarded.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{GithubLink, ProjectId, ThreadId};

/// The MCP server each Claude chat is given, and its tools as Claude Code names them.
pub const MCP_SERVER: &str = "feresa";
pub const DRAFT_TOOL: &str = "mcp__feresa__draft_issue";
pub const UPDATE_TOOL: &str = "mcp__feresa__update_draft_issue";
pub const POST_TOOL: &str = "mcp__feresa__post_issue";
pub const BATCH_TOOL: &str = "mcp__feresa__propose_issue_batch";
pub const MOVE_TOOL: &str = "mcp__feresa__move_session";
pub const FINISH_TOOL: &str = "mcp__feresa__finish_session";
pub const GUIDE_TOOL: &str = "mcp__feresa__guide";
pub const PHONE_LOG_TOOL: &str = "mcp__feresa__phone_log";
pub const ASK_DELETE_TOOL: &str = "mcp__feresa__ask_to_delete";
pub const OPEN_FILE_TOOL: &str = "mcp__feresa__open_file";
pub const PROGRESS_TOOL: &str = "mcp__feresa__set_progress";
pub const PROGRAMS_TOOL: &str = "mcp__feresa__list_programs";
pub const STOP_PROGRAM_TOOL: &str = "mcp__feresa__stop_program";

const DRAFTED: &str = "Drafted ";

/// What `draft_issue` answers Claude; its first line is how the chat finds the draft again.
pub fn draft_result_text(id: &str) -> String {
    drafted_text(
        id,
        "The owner sees it as a card in this chat and can edit, post or discard it. \
         Post it with post_issue only when they ask.",
    )
}

/// `draft_issue`'s answer with what became of the draft.
pub fn drafted_text(id: &str, then: &str) -> String {
    format!("{DRAFTED}{id}.\n{then}")
}

/// The draft's id in a `draft_issue` answer.
pub fn draft_id_in(text: &str) -> Option<&str> {
    let rest = text.lines().next()?.strip_prefix(DRAFTED)?;
    let id = rest.strip_suffix('.').unwrap_or(rest);
    (!id.is_empty() && !id.contains(char::is_whitespace)).then_some(id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum DraftState {
    Draft,
    Posted,
    Discarded,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct IssueDraft {
    pub id: String,
    pub project_id: ProjectId,
    /// The chat whose Claude drafted it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_id: Option<ThreadId>,
    pub title: String,
    /// Markdown.
    pub body: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub assignees: Vec<String>,
    pub state: DraftState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub posted: Option<GithubLink>,
    pub created_ms: i64,
    pub updated_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DraftIdParams {
    pub draft_id: String,
}

/// From Feresa's MCP server, on Claude's `draft_issue`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DraftCreateParams {
    pub thread_id: ThreadId,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub assignees: Vec<String>,
}

/// Only the fields given change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DraftUpdateParams {
    pub draft_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub labels: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub assignees: Option<Vec<String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_id_comes_back_out_of_the_answer() {
        assert_eq!(
            draft_id_in(&draft_result_text("d-k3x9qa")),
            Some("d-k3x9qa")
        );
        assert_eq!(draft_id_in("Posted d-k3x9qa as #61."), None);
        assert_eq!(draft_id_in("Drafted ."), None);
        assert_eq!(draft_id_in(""), None);
    }
}
