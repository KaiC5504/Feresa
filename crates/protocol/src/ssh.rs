//! Tabs on a host reached over SSH: its folders and files, beside a terminal on it.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SshFolderParams {
    pub host: String,
    /// Absent is the folder a sign-in starts in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SshFolder {
    /// In full, from the host's root.
    pub path: String,
    /// Folders first, then by name.
    pub entries: Vec<SshEntry>,
    /// How many more there are than `entries` holds.
    pub left_out: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SshEntry {
    pub name: String,
    /// A link counts as what it leads to.
    pub folder: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SshPathParams {
    pub host: String,
    pub path: String,
}

/// What is inside a file, as far as it can be shown.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SshFile {
    Text {
        text: String,
        size: u64,
    },
    Picture {
        media_type: String,
        /// Base64.
        data: String,
        size: u64,
    },
    TooBig {
        size: u64,
    },
    /// Neither text nor a picture.
    Other {
        size: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SshSendParams {
    pub host: String,
    pub folder: String,
    /// Files of this PC.
    pub paths: Vec<String>,
    /// The owner agreed to replace the files of the same name.
    pub replace: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SshSent {
    /// The names already in the folder; with any, nothing was sent.
    pub there: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SshTransferParams {
    pub id: String,
}

/// A file on its way to or from a host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SshTransfer {
    pub id: String,
    pub host: String,
    pub name: String,
    pub way: SshWay,
    /// The folder on the host the file is in or goes to.
    pub folder: String,
    pub done: u64,
    pub total: u64,
    pub state: SshTransferState,
    /// Why it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SshWay {
    /// To this PC's Downloads.
    Save,
    /// To the host.
    Send,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SshTransferState {
    Running,
    Done,
    Failed,
    Stopped,
}
