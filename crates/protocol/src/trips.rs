//! What Claude's commands keep failing on, for causes that can be fixed once.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{SessionId, ThreadId};

pub const FIXED_TOOL: &str = "mcp__feresa__failure_fixed";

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
    /// The folders of the project that have one of that name, an empty one for its own. Empty when
    /// none has; absent when it was not looked for, or is in many.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub found_in: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<TripFix>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct TripFix {
    pub state: TripFixState,
    /// Absent once it is deleted, and when Feresa installed what was missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    /// What was done, once it is fixed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TripFixState {
    Working,
    NeedsYou,
    /// Claude ended before it was fixed.
    Stopped,
    Fixed,
    /// It failed again after it was fixed.
    DidNotHold,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TripFixing {
    pub session_id: SessionId,
}

/// From Feresa's MCP server, on the `failure_fixed` of a session started to fix one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct TripFixedParams {
    pub thread_id: ThreadId,
    pub done: String,
    /// What every chat is told when a command fails on it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
}

/// Whether Feresa has what comes on the list fixed without a click.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
pub struct TripsByItself {
    pub on: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TripInstalled {
    /// Chats find it only once Feresa's programs have started anew.
    pub after_restart: bool,
}
