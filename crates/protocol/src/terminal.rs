use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{SessionId, TerminalId};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Terminal {
    pub id: TerminalId,
    pub session_id: SessionId,
    pub title: String,
    pub shell: String,
    /// The host it is on, by its name in this PC's SSH settings; absent is this PC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub host: Option<String>,
    pub status: TerminalStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub exit_code: Option<i32>,
    pub created_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum TerminalStatus {
    Running,
    Exited,
}

/// `scrollback` is the output kept from before the attach; `terminal.output` carries on from
/// where it ends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TerminalAttach {
    pub terminal: Terminal,
    pub scrollback: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TerminalOutput {
    pub terminal_id: TerminalId,
    pub data: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct TerminalRemoved {
    pub terminal_id: TerminalId,
}
