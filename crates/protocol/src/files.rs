use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{SessionId, ThreadId};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FilesFolderParams {
    pub session_id: SessionId,
    /// From the session's folder, with `/` between the parts; `""` for that folder.
    pub folder: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FolderListing {
    /// Folders first, each kind by name.
    pub entries: Vec<FolderEntry>,
    /// How many more the folder holds than are listed.
    pub more: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FolderEntry {
    pub name: String,
    pub folder: bool,
    /// By a rule of git's that names it; what is inside an ignored folder does not say so.
    pub ignored: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FilesNamedParams {
    pub session_id: SessionId,
    /// As a chat writes them: from the session's folder, or absolute.
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FileReadParams {
    pub session_id: SessionId,
    pub path: String,
    /// The `version` the window has already; a file still at it answers `same`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub known: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FileRead {
    /// Changes with the file's bytes.
    pub version: String,
    pub content: FileContent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FileContent {
    Same,
    /// Every line ends with `\n`, whatever it ends with in the file.
    Text {
        text: String,
    },
    Image {
        media_type: String,
        data_base64: String,
    },
    Other,
    TooBig {
        bytes: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FileWriteParams {
    pub session_id: SessionId,
    pub path: String,
    pub text: String,
    /// The version `text` was made from; absent for a file that is no longer there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FileWritten {
    pub version: String,
}

/// From Feresa's MCP server, on Claude's `open_file`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FileAskParams {
    pub thread_id: ThreadId,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub line: Option<u32>,
    /// What the owner is asked to do there.
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct FileAsked {
    pub session_id: SessionId,
    pub thread_id: ThreadId,
    /// From the session's folder, with `/` between the parts.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub line: Option<u32>,
    pub message: String,
}
