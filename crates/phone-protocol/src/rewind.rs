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
    /// What goes back into the box in place of `text` when all the message's files are videos
    /// from a phone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub videos: Option<SentVideos>,
    /// Those that can go back too; empty when none changed.
    #[serde(default)]
    pub files: Vec<RewindFile>,
    /// Why the files stay as they are, when they do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stay: Option<String>,
}

/// A message with videos that are on the PC already.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SentVideos {
    /// The message without them.
    pub text: String,
    /// What the next message calls each in its `videos`, in the order of the row's files.
    pub names: Vec<String>,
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
