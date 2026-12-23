use std::fmt;

use feresa_phone_protocol::{Answer, ChatPage, HomeSession};

/// What Swift is told. Calls come one at a time, off the main thread, and never while a call
/// into `Phone` holds anything, so a listener may call back.
#[uniffi::export(with_foreign)]
pub trait Listener: Send + Sync {
    fn home_changed(&self, home: HomeView);
    /// The whole page of a chat that is open.
    fn chat_changed(&self, page: ChatPage);
    fn chat_gone(&self, thread_id: String);
    fn link_changed(&self, link: LinkState);
    /// An answer that was kept and sent again is lost: the PC would not take it.
    fn answer_refused(&self, thread_id: String, item_id: String, error: PhoneError);
    /// The PC would not take a message; it is among the chat's `waiting_messages` still.
    fn message_refused(&self, thread_id: String, error: PhoneError);
}

/// A picture to send, already as small as it should go.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct NewPicture {
    pub media_type: String,
    pub data: Vec<u8>,
}

/// A message the chat's page does not show yet.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct WaitingMessage {
    pub send_id: String,
    pub text: String,
    pub pictures: u32,
    /// Why the PC would not take it; it is not sent again by itself.
    pub refused: Option<String>,
}

/// A refused message, to be changed and sent again.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TakenBack {
    pub text: String,
    pub pictures: Vec<NewPicture>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct HomeView {
    /// By group; in the first the one that has waited longest leads, in the others the newest.
    pub sessions: Vec<HomeSession>,
    pub link: LinkState,
    pub pc_name: String,
    /// When the PC last said that this is how things are; `None` until it first has.
    pub seen_ms: Option<i64>,
    /// The PC tells of every change, so this is how things are now.
    pub current: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LinkState {
    Unpaired,
    Connecting,
    Connected {
        path: LinkPath,
    },
    /// The last try did not reach the PC; the next one comes by itself.
    Away,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LinkPath {
    SameNetwork,
    Internet,
    Relay,
}

/// An answer the PC has not confirmed yet.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct UnsentAnswer {
    pub thread_id: String,
    pub item_id: String,
    pub answer: Answer,
}

/// Its text is for the owner, and is Swift's `description`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Error)]
#[uniffi::export(Display)]
pub enum PhoneError {
    NotPaired,
    NotACode,
    CodeRefused,
    OutOfReach,
    NotFound,
    UpdatePc,
    UpdatePhone,
    Failed { message: String },
}

impl PhoneError {
    /// For the log, without the words of `Failed`, which can come from anywhere.
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::NotPaired => "not paired",
            Self::NotACode => "not a code",
            Self::CodeRefused => "code refused",
            Self::OutOfReach => "out of reach",
            Self::NotFound => "not found",
            Self::UpdatePc => "the PC is too old",
            Self::UpdatePhone => "the phone is too old",
            Self::Failed { .. } => "failed",
        }
    }
}

impl fmt::Display for PhoneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotPaired => "This iPhone is not paired with a PC.",
            Self::NotACode => "That is not a Feresa code.",
            Self::CodeRefused => "That code no longer works. Show a new one on your PC.",
            Self::OutOfReach => "Your PC can't be reached right now.",
            Self::NotFound => "That is no longer there.",
            Self::UpdatePc => "Update Feresa on your PC to do this.",
            Self::UpdatePhone => "Update Feresa on your iPhone to do this.",
            Self::Failed { message } => message,
        })
    }
}

impl std::error::Error for PhoneError {}
