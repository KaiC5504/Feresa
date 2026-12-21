use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::FileChange;

/// What a session changed against `base`, committed or not.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Changes {
    pub is_git: bool,
    pub base: String,
    pub files: Vec<ChangedFile>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ChangedFile {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub old_path: Option<String>,
    pub change: FileChange,
    pub added: u32,
    pub removed: u32,
    pub binary: bool,
    /// Changed in the working folder and not yet committed.
    pub uncommitted: bool,
}
