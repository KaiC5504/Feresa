//! What Claude's commands keep failing on, for causes that can be fixed once.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Stands for one cause on the device that counts it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(transparent)]
pub struct TripId(pub String);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TripIdParams {
    pub trip_id: TripId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TripKind {
    PythonLibrary,
    NodePackage,
    Program,
    /// A file or folder that is not there.
    Path,
    /// Another shell's way of writing, given to Bash.
    NotBash,
    /// The same, given to PowerShell.
    NotPowershell,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct Trip {
    pub id: TripId,
    pub kind: TripKind,
    /// The library, program, path or piece of a command.
    pub name: String,
    /// The project it is missing in; absent when it is missing on the whole device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub times: u32,
    pub chats: u32,
    pub since_ms: i64,
    /// The command `trips.install` runs; absent when Feresa has no fix to offer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TripInstalled {
    /// Chats find it only once Feresa's programs have started anew.
    pub after_restart: bool,
}
