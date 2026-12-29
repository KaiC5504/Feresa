//! Issues Feresa keeps itself, for a project without a GitHub remote. They show as GitHub's do, so
//! they come in the same types; what tells one is its `url`, which is empty.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{ProjectId, ThreadId};

pub const READ_ISSUE_TOOL: &str = "mcp__feresa__read_issue";
pub const READ_LOCAL_ISSUES_TOOL: &str = "mcp__feresa__read_local_issues";
pub const UPDATE_LOCAL_ISSUE_TOOL: &str = "mcp__feresa__update_local_issue";

/// Told to the window when one was made, changed or posted, by the owner or by Claude.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct LocalIssueChanged {
    pub project_id: ProjectId,
    pub number: u32,
}

/// One issue Feresa keeps. Every device counts its own, so the title tells two of a number apart.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct KeptIssue {
    pub number: u32,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct LocalIssueFollowParams {
    pub project_id: ProjectId,
    pub issue: KeptIssue,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct LocalIssuePostParams {
    pub project_id: ProjectId,
    pub number: u32,
}

/// From Feresa's MCP server, on Claude's `read_local_issues`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct LocalIssuesReadParams {
    /// The chat whose project they are of.
    pub thread_id: ThreadId,
    /// One issue in full, rather than the list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub issue: Option<u32>,
    #[serde(default)]
    pub closed: bool,
}

/// From Feresa's MCP server, on Claude's `update_local_issue`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct LocalIssueUpdateParams {
    pub thread_id: ThreadId,
    pub issue: u32,
    /// Markdown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// `false` closes it, `true` opens it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<bool>,
}

/// What Claude reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct LocalIssueText {
    pub text: String,
}
