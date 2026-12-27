//! What a chat's Claude asks of a Windows app in its session's tab, which the core passes to the
//! window, and which of these apps the chats' commands run.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{SessionId, ThreadId};

pub const APP_OPEN_TOOL: &str = "mcp__feresa__app_open";
pub const APP_LOOK_TOOL: &str = "mcp__feresa__app_look";
pub const APP_ACT_TOOL: &str = "mcp__feresa__app_act";

/// An app whose windows Feresa lays over a session's tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AppKind {
    Godot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AppDeed {
    Click,
    DoubleClick,
    RightClick,
    Drag,
    Hover,
    Scroll,
    Type,
    Press,
    Close,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "tool", rename_all = "snake_case")]
pub enum AppTask {
    Open {
        app: AppKind,
        /// The project's; without it, the session's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        folder: Option<String>,
        /// The app's editor instead of the project itself.
        #[serde(default)]
        editor: bool,
        #[serde(default)]
        args: Vec<String>,
        /// The app's exe; without it, the one Feresa knows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        program: Option<String>,
    },
    Look {
        /// Its number in the last answer's list; without it, the one in front.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        window: Option<u32>,
    },
    /// Places are `x,y` in the last picture.
    Act {
        action: AppDeed,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        at: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        to: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        text: Option<String>,
        /// How long a key or the mouse button is held.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        ms: Option<u32>,
    },
}

/// From Feresa's MCP server, on one of Claude's app tools.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AppUseParams {
    pub thread_id: ThreadId,
    pub task: AppTask,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AppAsked {
    pub id: u64,
    pub thread_id: ThreadId,
    pub session_id: SessionId,
    pub task: AppTask,
}

/// One of these apps that a chat's command runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AppProgram {
    pub thread_id: ThreadId,
    pub session_id: SessionId,
    pub app: AppKind,
    pub pid: u32,
    /// The full path of its exe.
    pub program: String,
    /// What Claude said the command is for.
    pub what: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AppPrograms {
    pub programs: Vec<AppProgram>,
}
