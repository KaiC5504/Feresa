use std::collections::HashMap;
use std::fmt;

use feresa_phone_protocol::card::Card;
use feresa_phone_protocol::{
    Answer, CardToken, ChatPage, HomeSession, IssueLink, NotifyTrouble, TerminalPage, TerminalTab,
    WebPages,
};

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
    /// All of them, whenever anything about one changes.
    fn transfers_changed(&self, transfers: Vec<Transfer>);
    /// Of the terminals `look` asked for.
    fn terminals_changed(&self, terminals: TerminalsView);
    /// Of the web pages `look` asked for.
    fn pages_changed(&self, pages: PagesView);
    /// How the page that is looked at looks now; `None` until the one just turned to has come.
    fn picture_changed(&self, picture: Option<PagePicture>);
}

/// The terminals of the chat's session that is looked at.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TerminalsView {
    pub thread_id: String,
    /// Oldest first; `None` until the PC has said.
    pub tabs: Option<Vec<TerminalTab>>,
    pub shown: Option<TerminalPage>,
    /// Why the PC would not tell of them.
    pub trouble: Option<PhoneError>,
}

/// The web pages of the chat's session that is looked at.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PagesView {
    pub thread_id: String,
    /// `None` until the PC has said.
    pub pages: Option<WebPages>,
    /// Why the PC would not tell of them.
    pub trouble: Option<PhoneError>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PagePicture {
    pub page_id: String,
    /// In points.
    pub width: f32,
    pub height: f32,
    /// A JPEG.
    pub data: Vec<u8>,
}

/// A file to send, which the phone moves to a place of its own.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct NewFile {
    pub path: String,
    pub name: String,
    pub modified_ms: Option<u64>,
}

/// Files that go to the PC or came from it, together.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Transfer {
    pub id: String,
    /// The one they go to or came from.
    pub device: String,
    pub incoming: bool,
    /// The first of them, as they were called where they came from.
    pub first: String,
    /// All of them, `first` included.
    pub names: Vec<String>,
    pub count: u32,
    pub bytes: u64,
    /// How much of it is on the other side.
    pub moved: u64,
    /// When it began, and once it is over when that was.
    pub at_ms: i64,
    /// The folder on the PC they go into, by its whole path; `None` is its Downloads, until the
    /// PC has said where that is.
    pub folder: Option<String>,
    pub state: TransferState,
    /// What came, by the names it has in the folder of `receive_into`.
    pub files: Vec<String>,
    /// What else the owner should know, in whole sentences.
    pub notes: Vec<String>,
    /// It has come and `took_in` was not called for it yet.
    pub fresh: bool,
    /// The chat of the message these are the videos of, whose `send_id` is the `id`. It counts as
    /// moving until the message is through too.
    #[uniffi(default = None)]
    pub chat: Option<String>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum TransferState {
    /// For the PC, or for those before it.
    Waiting,
    Moving,
    Done,
    /// Why it will not go through, in a sentence. Nothing of it is left on either side.
    Failed {
        why: String,
    },
}

/// A picture to send, already as small as it should go.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct NewPicture {
    pub media_type: String,
    pub data: Vec<u8>,
}

/// The videos that go with a message.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct NewVideos {
    /// The message's, a UUID the app makes, so that it can keep something of them by it.
    pub send_id: String,
    /// Those on the PC already, by what `SentVideos` calls them. They come before the files.
    pub again: Vec<String>,
    pub files: Vec<NewFile>,
}

/// A message the chat's page does not show yet.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct WaitingMessage {
    pub send_id: String,
    /// The one it waits for.
    pub device: String,
    pub thread_id: String,
    /// The chat's, as it was when the message was written.
    pub title: String,
    pub project: String,
    pub text: String,
    pub pictures: u32,
    /// How far they are is told by the transfer with this `send_id`.
    pub videos: u32,
    pub at_ms: i64,
    /// It makes the session it goes to.
    pub starts: bool,
    /// It can be taken back, as the PC surely does not have it.
    pub can_change: bool,
    /// Why the PC would not take it; it is not sent again by itself.
    pub refused: Option<String>,
}

/// What a new session is to run on.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SessionPicks {
    /// The one it is to run on; `None` is the only one there is.
    pub device: Option<String>,
    pub project_id: String,
    /// Its name, to show while the PC is away.
    pub project: String,
    pub worktree: bool,
    pub issue: Option<IssueLink>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub mode: Option<String>,
}

/// A message the PC does not have, to be changed and sent again.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TakenBack {
    pub text: String,
    pub pictures: Vec<NewPicture>,
    /// As in `NewVideos`.
    pub again: Vec<String>,
    /// Now the app's own, in the system's folder for temporary files.
    pub videos: Vec<NewFile>,
    /// Of one that was to start a session.
    pub picks: Option<SessionPicks>,
}

/// One of the owner's devices that this phone reaches by itself.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PairedDevice {
    pub id: String,
    pub name: String,
    pub laptop: bool,
    pub link: LinkState,
    /// It tells of every change, so what is shown of it is how things are now.
    pub current: bool,
    /// When it last said how things are there.
    pub seen_ms: Option<i64>,
    /// It could not be reached, and has not told of its sessions since. Known from the start, while
    /// `link` only says that it is being tried.
    pub off: bool,
    /// Why it cannot notify this phone, as it last said; `None` when it can or has not said.
    pub notify_trouble: Option<NotifyTrouble>,
}

/// The Live card of one device.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DeviceCard {
    pub device: String,
    /// `None` when nothing waits or works there.
    pub card: Option<Card>,
}

/// The Live card that a device may push changes to.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DeviceToken {
    pub device: String,
    pub card: CardToken,
}

/// What every device says, as one.
#[derive(Debug, Default, Clone, PartialEq, uniffi::Record)]
pub struct HomeView {
    /// By group; in the first the one that has waited longest leads, in the others the newest.
    pub sessions: Vec<HomeSession>,
    /// The device of each session, by its id, when there are several.
    pub on: HashMap<String, String>,
    /// The first is the one whose code was read.
    pub devices: Vec<PairedDevice>,
    /// The best way there is to any of them.
    pub link: LinkState,
    /// The first device's.
    pub pc_name: String,
    /// When a device last said that this is how things are; `None` until one first has.
    pub seen_ms: Option<i64>,
    /// A device tells of every change there.
    pub current: bool,
    /// Messages of every chat the PC does not have, oldest first.
    pub waiting: Vec<WaitingMessage>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LinkState {
    Unpaired,
    #[default]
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

/// Its text is for the owner, and is Swift's `description`. `device` is the name of the one it is
/// about, when there are several.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Error)]
#[uniffi::export(Display)]
pub enum PhoneError {
    NotPaired,
    NotACode,
    CodeRefused,
    OutOfReach { device: Option<String> },
    NotFound,
    UpdatePc { device: Option<String> },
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
            Self::OutOfReach { .. } => "out of reach",
            Self::NotFound => "not found",
            Self::UpdatePc { .. } => "the PC is too old",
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
            Self::OutOfReach { device } => {
                let device = device.as_deref().unwrap_or("Your PC");
                return write!(f, "{device} can't be reached right now.");
            }
            Self::NotFound => "That is no longer there.",
            Self::UpdatePc { device } => {
                let device = device.as_deref().unwrap_or("your PC");
                return write!(f, "Update Feresa on {device} to do this.");
            }
            Self::UpdatePhone => "Update Feresa on your iPhone to do this.",
            Self::Failed { message } => message,
        })
    }
}

impl std::error::Error for PhoneError {}
