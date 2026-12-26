use serde::{Deserialize, Serialize};

/// What taking a chat back to before a message would do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RewindCheck {
    /// The owner's messages that would leave the chat, this one included.
    pub messages: u32,
    /// The whole message, for the box it goes back to: its row can be cut, and lacks the
    /// references its files were sent as.
    #[serde(default)]
    pub text: String,
    /// Those that can go back too; empty when none changed.
    #[serde(default)]
    pub files: Vec<RewindFile>,
    /// Why the files stay as they are, when they do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stay: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct RewindFile {
    pub path: String,
    /// It was not there before the message, so it goes.
    pub removed: bool,
    /// Changed outside the chat too, which would be lost.
    pub own: bool,
}
