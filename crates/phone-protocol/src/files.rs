use serde::{Deserialize, Serialize};

/// The most files of one batch.
pub const MOST_FILES: usize = 2_000;
/// How much of a file one request carries, before base64.
pub const FILE_PART: usize = crate::PICTURE_PART;

/// A file of a batch, named by its place in it from here on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileInfo {
    pub name: String,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_ms: Option<u64>,
}

/// Files the PC has for the phone, which fetches them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfferedFiles {
    pub batch_id: String,
    pub files: Vec<FileInfo>,
}

/// A folder of the PC and the folders in it, for picking where files go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PcFolders {
    pub path: String,
    /// By name.
    pub folders: Vec<String>,
    /// Home, Desktop, Documents and Downloads, as far as they are there.
    pub places: Vec<PcPlace>,
    /// Such as `C:\`.
    pub drives: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PcPlace {
    pub name: String,
    pub path: String,
}
