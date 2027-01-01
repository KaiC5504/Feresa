use serde::{Deserialize, Serialize};

/// The web pages of a chat's session.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
#[serde(default)]
pub struct WebPages {
    /// Feresa's window, which the pages live in, is open on the PC.
    pub window: bool,
    pub tabs: Vec<PageTab>,
    /// The one that is shown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shown: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
#[serde(default)]
pub struct PageTab {
    pub id: String,
    pub title: String,
    pub url: String,
    pub loading: bool,
    pub can_back: bool,
    pub can_forward: bool,
    /// What the chat's Claude does in it, or did last; absent when it does not use it. While it
    /// does and `taken` is not set, only `TakeOver` is taken from the phone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claude: Option<String>,
    /// The owner has it, until they give it back to Claude.
    pub taken: bool,
    /// Where Claude points, in points of the page's picture.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pointer: Option<PagePoint>,
    /// The field that is typed in; the phone shows its keyboard while there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<PageField>,
    /// What the browser asks outside of the page's picture; the page may stand still until then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ask: Option<PageAsk>,
    /// Why it could not be loaded, in a sentence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trouble: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PagePoint {
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum PageField {
    /// Of several lines, so Return makes a new one.
    Lines,
    Secret,
    Number,
    Email,
    Url,
    Search,
    #[default]
    #[serde(other)]
    Text,
}

/// `id` names it in the answer; the next one has another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PageAsk {
    pub id: String,
    pub what: PageAskKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PageAskKind {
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
        options: Vec<PageOption>,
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
        of: PageMoment,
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
    /// From a newer PC.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum PageMoment {
    Date,
    Time,
    DateTime,
    Month,
    Week,
}

/// Answered by its place in the list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
#[serde(default)]
pub struct PageOption {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub chosen: bool,
    pub disabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum PageReply {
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
    /// The ids of files whose parts were sent before, as `Request::PageFilePart`. A folder has one.
    Files {
        files: Vec<String>,
    },
}

/// Points are those of the page's picture.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "act", rename_all = "snake_case")]
pub enum PageAct {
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
    /// Into the field that is typed in.
    Type {
        text: String,
    },
    Press {
        key: PageKey,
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
    /// To the `PageAsk` with this id.
    Answer {
        ask: String,
        reply: PageReply,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum PageKey {
    Enter,
    Backspace,
    Tab,
    Escape,
}
