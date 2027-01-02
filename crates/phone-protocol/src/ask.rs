use serde::{Deserialize, Serialize};

/// Something in a chat that waits for the owner, or did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Ask {
    pub session_id: String,
    pub thread_id: String,
    pub item_id: String,
    pub session_title: String,
    pub project: String,
    pub at_ms: i64,
    pub state: AskState,
    pub kind: AskKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum AskState {
    Pending,
    /// For a question or a plan: answered or approved.
    Allowed,
    AllowedForSession,
    Denied,
    /// Nobody can answer it any more.
    #[serde(other)]
    Expired,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AskKind {
    Permission {
        title: String,
        /// The full command, path or tool name, as the PC's own card shows it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        /// `detail` is the command itself, which says all that `title` does.
        #[serde(default)]
        command: bool,
        #[serde(default)]
        can_allow_for_session: bool,
        /// Of a command Feresa itself held, which a separate Claude then reads for the owner.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        held: Option<HeldCommand>,
    },
    Question {
        prompts: Vec<Prompt>,
        /// One list of picked or typed answers for each prompt, once answered.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answers: Option<Vec<Vec<String>>>,
    },
    Plan {
        markdown: String,
    },
    /// Newer than this side: it can only be answered on the PC.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct HeldCommand {
    /// Why it was held. The permission's `detail` is this, a blank line and the command.
    pub why: String,
    #[serde(default)]
    pub check: HeldCheck,
}

/// What the separate Claude makes of a held command. Advice only: it allows nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HeldCheck {
    Reading,
    Said {
        verdict: HeldVerdict,
        why: String,
    },
    /// The command still waits; `Request::CheckHeld` has it read again.
    Failed {
        problem: String,
    },
    /// Newer than this side, which then only shows the command.
    #[default]
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum HeldVerdict {
    LooksFine,
    DontAllow,
    /// Also one this side does not know.
    #[serde(other)]
    NotSure,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Prompt {
    pub header: String,
    pub question: String,
    #[serde(default)]
    pub multi_select: bool,
    pub options: Vec<PromptOption>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PromptOption {
    pub label: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Answer {
    Allow,
    AllowForSession,
    Deny,
    Question {
        answers: Vec<Vec<String>>,
    },
    Plan {
        approve: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feedback: Option<String>,
    },
    /// To a card's `Proposal`, by its id: the card may show another one by the time this comes.
    Proposal {
        id: String,
        approve: bool,
    },
}

/// What an answer came to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Answered {
    /// What the item ended on, whoever answered it; never `Pending`.
    pub state: AskState,
    /// Whether this answer decided it, not one given elsewhere before it.
    pub yours: bool,
}
