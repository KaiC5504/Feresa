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
