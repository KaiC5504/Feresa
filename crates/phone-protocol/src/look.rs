use serde::{Deserialize, Serialize};

/// What the phone shows live of a chat's session, one thing at a time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "at", rename_all = "snake_case")]
pub enum Look {
    /// The session's terminals, and one of them; without `terminal_id` the one used last.
    Terminal {
        thread_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        terminal_id: Option<String>,
    },
    /// The session's web pages, and one of them; without `page_id` the one in front on the PC. It is
    /// laid out in this many points, `scale` pixels each, for as long as it is looked at.
    Page {
        thread_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page_id: Option<String>,
        width: u32,
        height: u32,
        scale: f32,
    },
}

impl Look {
    pub fn thread_id(&self) -> &str {
        match self {
            Look::Terminal { thread_id, .. } | Look::Page { thread_id, .. } => thread_id,
        }
    }
}
