//! What the core keeps for the window's web pages: history, bookmarks and the list of downloads.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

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
