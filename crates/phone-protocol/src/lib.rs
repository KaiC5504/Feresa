//! What the iPhone and the core say to each other. It only grows: a field or a kind the other
//! side does not know is passed over, so a phone and a PC of different ages still talk.

mod about;
mod ask;
pub mod card;
mod chat;
mod device;
mod files;
mod frame;
mod home;
mod log;
mod look;
mod page;
mod pair;
mod push;
mod rewind;
mod start;
mod terminal;

pub use about::*;
pub use ask::*;
pub use chat::*;
pub use device::*;
pub use files::*;
pub use frame::*;
pub use home::*;
pub use log::*;
pub use look::*;
pub use page::*;
pub use pair::*;
pub use push::*;
pub use rewind::*;
pub use start::*;
pub use terminal::*;

#[cfg(feature = "uniffi")]
uniffi::setup_scaffolding!();

/// Each side says its own, so the older one knows that it is.
pub const VERSION: u32 = 1;
/// Open only while the PC shows a code.
pub const PAIR_ALPN: &[u8] = b"feresa/phone-pair/1";
pub const PHONE_ALPN: &[u8] = b"feresa/phone/1";
/// The PC closes a connection with this code when it does not know the phone, or was told to forget it.
pub const CLOSE_NOT_PAIRED: u32 = 1;
/// How much of a picture one request carries, before base64. Small enough that an answer behind it
/// does not wait long.
pub const PICTURE_PART: usize = 192 << 10;
/// What one message may bring along.
pub const MOST_PICTURES: usize = 10;
pub const MOST_PICTURE_BYTES: usize = 10 << 20;
pub const MOST_VIDEOS: usize = 10;
