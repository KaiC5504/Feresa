//! What the core keeps for the window's web pages: history, bookmarks and the list of downloads. And
//! what a chat's Claude asks of those pages, which the core passes to the window.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{ImageInput, SessionId, ThreadId};

pub const PAGE_OPEN_TOOL: &str = "mcp__feresa__browser_open";
pub const PAGE_READ_TOOL: &str = "mcp__feresa__browser_read";
pub const PAGE_ACT_TOOL: &str = "mcp__feresa__browser_act";
pub const PAGE_LOOK_TOOL: &str = "mcp__feresa__browser_screenshot";
pub const PAGE_RUN_TOOL: &str = "mcp__feresa__browser_script";
pub const PAGE_LOG_TOOL: &str = "mcp__feresa__browser_log";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct PageVisit {
    pub url: String,
    pub title: String,
    pub visited_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
    pub created_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct PageSuggestion {
    pub url: String,
    pub title: String,
    pub bookmarked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum DownloadState {
    Done,
    Cancelled,
    Failed,
}

/// A download that has ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DownloadRecord {
    pub id: String,
    pub url: String,
    pub path: String,
    pub started_ms: i64,
    pub state: DownloadState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct BrowserVisitParams {
    pub url: String,
    pub title: String,
    /// The page of an earlier visit has another title now: nothing is counted, and a page that is
    /// not in the history stays out of it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub retitles: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct BrowserHistoryParams {
    /// Part of a title or address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub query: Option<String>,
    /// Only visits before this time: the last entry's `visited_ms` asks for the next page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub before_ms: Option<i64>,
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct BrowserSuggestParams {
    pub query: String,
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct BrowserForgetParams {
    /// Only this page's history; without it, all history and the list of downloads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct BrowserSetBookmarkParams {
    pub url: String,
    pub title: String,
    pub on: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum PageDeed {
    Click,
    Hover,
    Type,
    Press,
    Select,
    Scroll,
    Wait,
    Back,
    Forward,
    Reload,
    Close,
}

/// `page` is the end of a page's id; without it, the page that chat used last.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "tool", rename_all = "snake_case")]
pub enum PageTask {
    /// In a new tab, or in `page`.
    Open {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        page: Option<String>,
    },
    Read {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        page: Option<String>,
        /// The line to go on from.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        from: Option<u32>,
    },
    Act {
        action: PageDeed,
        /// An element's ref, or `x,y` in a screenshot.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        at: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        page: Option<String>,
    },
    Screenshot {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        page: Option<String>,
    },
    Script {
        script: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        page: Option<String>,
    },
    Log {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        page: Option<String>,
    },
}

/// From Feresa's MCP server, on one of Claude's browser tools.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct BrowserUseParams {
    pub thread_id: ThreadId,
    pub task: PageTask,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct BrowserAsked {
    pub id: u64,
    pub thread_id: ThreadId,
    pub session_id: SessionId,
    pub task: PageTask,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct PageAnswer {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub image: Option<ImageInput>,
    /// The task was not done, and the text says why.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub failed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct BrowserAnswerParams {
    pub id: u64,
    pub answer: PageAnswer,
}
