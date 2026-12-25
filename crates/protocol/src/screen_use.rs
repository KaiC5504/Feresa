//! What a chat's Claude asks of another device's screen, which the core passes to the window that shows it.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{SessionId, ThreadId};

pub const SCREEN_OPEN_TOOL: &str = "mcp__feresa__screen_open";
pub const SCREEN_LOOK_TOOL: &str = "mcp__feresa__screen_look";
pub const SCREEN_ACT_TOOL: &str = "mcp__feresa__screen_act";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ScreenDeed {
    Click,
    DoubleClick,
    RightClick,
    Drag,
    Scroll,
    Type,
    Press,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "tool", rename_all = "snake_case")]
pub enum ScreenTask {
    Open {
        /// A name; without it, the one in the session's tab or the only one paired.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        device: Option<String>,
    },
    Look {},
    /// Places are `x,y` in the last picture.
    Act {
        action: ScreenDeed,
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

/// From Feresa's MCP server, on one of Claude's screen tools.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ScreenUseParams {
    pub thread_id: ThreadId,
    pub task: ScreenTask,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct ScreenAsked {
    pub id: u64,
    pub thread_id: ThreadId,
    pub session_id: SessionId,
    pub task: ScreenTask,
}
