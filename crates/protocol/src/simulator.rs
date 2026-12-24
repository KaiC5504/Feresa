//! What a chat's Claude asks of the iOS simulator in its session's tab, which the core passes to the
//! window, and which commands reach the Mac, where a simulator runs.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{SessionId, ThreadId};

pub const SIMULATOR_OPEN_TOOL: &str = "mcp__feresa__simulator_open";
pub const SIMULATOR_LOOK_TOOL: &str = "mcp__feresa__simulator_look";
pub const SIMULATOR_ACT_TOOL: &str = "mcp__feresa__simulator_act";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SimulatorDeed {
    Tap,
    Swipe,
    Type,
    Press,
    Turn,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "tool", rename_all = "snake_case")]
pub enum SimulatorTask {
    Open {
        /// A name or udid; without it, the one in the session's tab or the project's own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        simulator: Option<String>,
    },
    Look {},
    /// Places are `x,y` in the last picture.
    Act {
        action: SimulatorDeed,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        at: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        to: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        text: Option<String>,
    },
}

/// From Feresa's MCP server, on one of Claude's simulator tools.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SimulatorUseParams {
    pub thread_id: ThreadId,
    pub task: SimulatorTask,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct SimulatorAsked {
    pub id: u64,
    pub thread_id: ThreadId,
    pub session_id: SessionId,
    pub task: SimulatorTask,
}

/// A connection to the Mac that a chat's command has open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct MacCommand {
    pub thread_id: ThreadId,
    pub session_id: SessionId,
    /// This PC's end of it, by which the Mac knows it too.
    pub port: u16,
    /// What Claude said the command is for.
    pub what: String,
}

/// What Feresa closes on the Mac when a chat's command has it running there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum MacProgram {
    /// Simulator.app, which shows on the Mac's own screen.
    Simulator,
    /// Android's.
    Emulator,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct MacClosed {
    pub thread_id: ThreadId,
    pub what: MacProgram,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct MacCommands {
    pub commands: Vec<MacCommand>,
}
