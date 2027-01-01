//! What the core keeps for the window's web pages: history, bookmarks and the list of downloads. And
//! what a chat's Claude or the owner's phone asks of those pages, which the core passes to the window.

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
#[ts(optional_fields)]
pub struct BrowserHistoryParams {
    /// Part of a title or address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// Only visits before this time: the last entry's `visited_ms` asks for the next page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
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
#[ts(optional_fields)]
pub enum PageTask {
    /// In a new tab, or in `page`.
    Open {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page: Option<String>,
    },
    Read {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page: Option<String>,
        /// The line to go on from.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<u32>,
    },
    Act {
        action: PageDeed,
        /// An element's ref, or `x,y` in a screenshot.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page: Option<String>,
    },
    Screenshot {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page: Option<String>,
    },
    Script {
        script: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page: Option<String>,
    },
    Log {
        #[serde(default, skip_serializing_if = "Option::is_none")]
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

/// A phone looks at a session's pages, and at one of them; without `page` at the one in front or used
/// last. The window tells of them with `browser.looked` and `browser.picture` until the look is over.
/// One with an `id` it knows takes the place of that one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct PageLook {
    pub id: u64,
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub page: Option<String>,
    /// The size the page is laid out at meanwhile.
    pub width: u32,
    pub height: u32,
    /// Pixels of the picture to each of those.
    pub scale: f32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct PageLookOver {
    pub id: u64,
}

/// The phone has the last picture of the page, and can take another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct PageSeen {
    pub id: u64,
    pub page: String,
}

/// Points are those of the page as the phone sees it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
pub struct PageSpot {
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum PageFieldKind {
    Text,
    /// Of several lines.
    Lines,
    Secret,
    Number,
    Email,
    Url,
    Search,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct LookedPage {
    pub id: String,
    pub title: String,
    pub url: String,
    pub loading: bool,
    pub can_back: bool,
    pub can_forward: bool,
    /// What a chat's Claude does in it, as the tab says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude: Option<String>,
    /// The owner took it over.
    pub taken: bool,
    /// Where Claude points, only in the page that is shown, as is `field`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer: Option<PageSpot>,
    /// What can be typed into, once it has the focus.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<PageFieldKind>,
    /// What the browser asks outside of the page's picture, only in the page that is shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<LookedAsk>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<String>,
}

/// `id` names it in the answer; the next one has another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct LookedAsk {
    pub id: String,
    pub what: LookedAskKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(optional_fields)]
pub enum LookedAskKind {
    /// An alert or a question of the page. Without `no` there is only the one button.
    Words {
        title: String,
        text: String,
        yes: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        no: Option<String>,
        /// It has a field to write in, which holds this at first.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
    },
    /// The site wants a user name and a password.
    SignIn { title: String, text: String },
    /// A drop-down list, or one to pick several in. Answered by `Pick`, or `Picks` when `several`.
    List {
        title: String,
        options: Vec<ListOption>,
        #[serde(default)]
        several: bool,
    },
    Files {
        several: bool,
        /// Endings such as `.pdf` and types such as `image/*`; any file when empty.
        accepts: Vec<String>,
        /// It wants a whole folder.
        #[serde(default)]
        folder: bool,
    },
    /// A date or a time. All are written as HTML does, such as `2027-W05` for a week. Answered by
    /// `Text`, which is empty to clear the field.
    Moment {
        title: String,
        of: MomentKind,
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<String>,
        /// For a time it can be before `min`: then the time goes over midnight.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<String>,
        /// In days, weeks, months or seconds; any value will do without it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<f64>,
        /// What the steps are counted from, when it is not the start of 1970 or of the day.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from: Option<String>,
        /// It cannot be cleared.
        required: bool,
    },
    /// Written as `#rrggbb`. Answered by `Text`.
    Color { title: String, value: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum MomentKind {
    Date,
    Time,
    DateTime,
    Month,
    Week,
}

/// Answered by its place in the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct ListOption {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub chosen: bool,
    pub disabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct BrowserLookedParams {
    pub id: u64,
    pub pages: Vec<LookedPage>,
    /// The page the pictures are of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub shown: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct BrowserPictureParams {
    pub id: u64,
    pub page: String,
    pub width: f32,
    pub height: f32,
    /// A JPEG in base64.
    pub data: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum OwnerKey {
    Enter,
    Backspace,
    Tab,
    Escape,
}

/// What the owner does with a page from their phone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "deed", rename_all = "snake_case")]
pub enum OwnerDeed {
    /// In a new tab, whose id is the answer's text. An address or words to search for, as in `go`.
    Open {
        url: String,
    },
    Tap {
        x: f32,
        y: f32,
    },
    /// The finger at `x`, `y` moved the page by this much.
    Scroll {
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
    },
    Type {
        text: String,
    },
    Press {
        key: OwnerKey,
    },
    Go {
        url: String,
    },
    Back {},
    Forward {},
    Reload {},
    Close {},
    TakeOver {},
    GiveBack {},
    /// To the `LookedAsk` with this id.
    Answer {
        ask: String,
        reply: OwnerReply,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum OwnerReply {
    /// Put away without an answer.
    No {},
    Yes {},
    Text {
        text: String,
    },
    SignIn {
        user: String,
        password: String,
    },
    Pick {
        at: u32,
    },
    /// All that are picked now; the others are let go.
    Picks {
        at: Vec<u32>,
    },
    /// Whole paths on this PC.
    Files {
        paths: Vec<String>,
    },
}

/// Only for a page of this session. `page` is absent in `open` alone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct OwnerAsked {
    pub id: u64,
    pub session_id: SessionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub page: Option<String>,
    pub deed: OwnerDeed,
}
