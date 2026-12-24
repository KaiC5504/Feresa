use serde::{Deserialize, Serialize};

use crate::{Choice, ModelChoice};

/// What a new session can start with, set to the owner's last picks.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
#[serde(default)]
pub struct StartOptions {
    pub projects: Vec<StartProject>,
    /// By the ids of `models` and `modes`; absent until the owner has picked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    pub models: Vec<ModelChoice>,
    pub modes: Vec<Choice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct StartProject {
    pub id: String,
    pub name: String,
    /// Whether its sessions can have a worktree.
    #[serde(default)]
    pub is_git: bool,
    /// Whether it has issues to start from.
    #[serde(default)]
    pub has_issues: bool,
}

/// An open issue a session can start from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct OpenIssue {
    pub number: u32,
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub labels: Vec<String>,
    /// A session works on it already.
    #[serde(default)]
    pub has_session: bool,
    /// The first message the window would start it with.
    pub message: String,
}

/// The session the first message of `Request::Start` goes to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct NewSession {
    /// Both UUIDs made by the phone, so that it can show the chat before the PC has it.
    pub session_id: String,
    pub thread_id: String,
    pub project_id: String,
    /// In a git worktree of its own, as a session from an issue always is.
    #[serde(default)]
    pub worktree: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<IssueLink>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct IssueLink {
    pub number: u32,
    pub title: String,
    pub url: String,
}
