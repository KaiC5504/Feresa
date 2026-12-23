//! What the iPhone and the core say to each other. It only grows: a field or a kind the other
//! side does not know is passed over, so a phone and a PC of different ages still talk.

mod ask;
pub mod card;
mod chat;
mod frame;
mod home;
mod log;
mod pair;
mod push;

pub use ask::*;
pub use chat::*;
pub use frame::*;
pub use home::*;
pub use log::*;
pub use pair::*;
pub use push::*;

#[cfg(feature = "uniffi")]
uniffi::setup_scaffolding!();

/// Each side says its own, so the older one knows that it is.
pub const VERSION: u32 = 1;
/// Open only while the PC shows a code.
pub const PAIR_ALPN: &[u8] = b"feresa/phone-pair/1";
pub const PHONE_ALPN: &[u8] = b"feresa/phone/1";
/// The PC closes a connection with this code when it does not know the phone, or was told to forget it.
pub const CLOSE_NOT_PAIRED: u32 = 1;
