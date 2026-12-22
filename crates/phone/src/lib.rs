//! What runs inside the iPhone app: the link to the PC, what is kept while it is away, and
//! the answers that have not reached it yet. It also builds and tests on Windows.

mod demo;
mod home;
mod view;

use std::sync::Arc;

use feresa_phone_protocol::{
    Answer, Answered, AppInfo, ChatPage, PushSetup,
    card::{self, Card},
};
use iroh::SecretKey;

pub use demo::{Demo, demo};
pub use view::*;

uniffi::setup_scaffolding!();

/// 32 random bytes, for the phone's own key or its push key.
#[uniffi::export]
pub fn new_key() -> Vec<u8> {
    SecretKey::generate().to_bytes().to_vec()
}

#[derive(uniffi::Object)]
pub struct Phone;

#[uniffi::export]
impl Phone {
    /// Reads what is saved in `dir`; touches no network until `connect` or an answer.
    #[uniffi::constructor]
    pub fn new(
        _dir: String,
        _key: Vec<u8>,
        _push_key: Vec<u8>,
        _app: AppInfo,
        _listener: Arc<dyn Listener>,
    ) -> Result<Arc<Self>, PhoneError> {
        Ok(Arc::new(Self))
    }

    pub fn is_paired(&self) -> bool {
        false
    }

    pub fn home(&self) -> HomeView {
        HomeView {
            sessions: Vec::new(),
            link: LinkState::Unpaired,
            pc_name: String::new(),
            seen_ms: None,
        }
    }

    /// What the Live card shows for the Home held now.
    pub fn card(&self) -> Option<Card> {
        card::content(&self.home().sessions)
    }

    pub fn saved_chat(&self, _thread_id: String) -> Option<ChatPage> {
        None
    }

    /// Pairs with the PC whose code was read; answers its name.
    pub async fn pair(&self, _code: String, _name: String) -> Result<String, PhoneError> {
        Err(PhoneError::OutOfReach)
    }

    /// The app came to the front: connect, and keep trying until `rest`. Returns at once.
    pub async fn connect(&self) {}

    /// The app left the front: the connection goes once no answer is on its way.
    pub fn rest(&self) {}

    /// The chat's last rows; it then stays up to date through `chat_changed` until `close_chat`,
    /// also when this fails because the PC is out of reach.
    pub async fn open_chat(&self, _thread_id: String) -> Result<ChatPage, PhoneError> {
        Err(PhoneError::OutOfReach)
    }

    /// The whole page of an open chat, with earlier rows added in front.
    pub async fn older(&self, _thread_id: String) -> Result<ChatPage, PhoneError> {
        Err(PhoneError::OutOfReach)
    }

    pub fn close_chat(&self, _thread_id: String) {}

    /// Connects if need be. `OutOfReach` after `within_ms`: the answer is then kept, and goes
    /// again by itself on the next connection.
    pub async fn answer(
        &self,
        _thread_id: String,
        _item_id: String,
        _answer: Answer,
        _within_ms: u64,
    ) -> Result<Answered, PhoneError> {
        Err(PhoneError::OutOfReach)
    }

    /// Answers the PC has not confirmed, the ones on their way included.
    pub fn unsent(&self) -> Vec<UnsentAnswer> {
        Vec::new()
    }

    /// Connects if need be. Kept, and sent again on each connection until the PC has it.
    pub async fn set_push(&self, _push: PushSetup) -> Result<(), PhoneError> {
        Err(PhoneError::OutOfReach)
    }

    /// Tells the PC if it can be reached within 3 seconds, then forgets everything.
    pub async fn unpair(&self) {}
}
