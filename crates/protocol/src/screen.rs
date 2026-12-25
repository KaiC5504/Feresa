//! What a Screen tab and the device whose screen it shows say to each other. The window connects to its own core at
//! `/screen/<device id>`; each `ScreenAsk` and `ScreenTold` is one text frame.
//!
//! Pictures and sound come as binary frames, told apart by their first byte:
//! - `SCREEN_PICTURE`, then 1 for a key frame or 0, the picture's number (`u32`, little-endian) and H.264 in Annex B.
//! - `SCREEN_SOUND`, then 48 kHz stereo samples, `i16` little-endian.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub const SCREEN_PICTURE: u8 = 1;
pub const SCREEN_SOUND: u8 = 2;

/// The core closes the connection with one of these; the reason is for the owner.
pub const SCREEN_AWAY: u16 = 4000;
/// One of the two needs a newer Feresa.
pub const SCREEN_UPDATE: u16 = 4001;
/// The device lacks Feresa's part for this. A connection to `/screen/<device id>/setup` puts it in, once accepted
/// there, and closes with `SCREEN_SET_UP` or, with the reason, `SCREEN_AWAY`.
pub const SCREEN_NOT_SET_UP: u16 = 4002;
pub const SCREEN_SET_UP: u16 = 4003;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ScreenButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "ask", rename_all = "snake_case")]
pub enum ScreenAsk {
    /// The first one. The size and rate are those of the screen it is shown on; they count while the device's own
    /// screen is off, which it is unless `own_screen`.
    Start {
        width: u32,
        height: u32,
        hz: u32,
        own_screen: bool,
        /// What this device is called there.
        from: String,
    },
    OwnScreen {
        on: bool,
    },
    /// Whether anybody looks; without, no pictures and no sound come.
    Watch {
        on: bool,
    },
    /// The picture of this number is on the screen here.
    Shown {
        seq: u32,
    },
    KeyFrame,
    /// Parts of the width and the height, from 0 to 1.
    Move {
        x: f32,
        y: f32,
    },
    Button {
        button: ScreenButton,
        down: bool,
    },
    /// 120 is one notch; up and right are positive.
    Wheel {
        x: i32,
        y: i32,
    },
    /// By its place on the keyboard, as a `KeyboardEvent`'s `code`.
    Key {
        code: String,
        down: bool,
    },
    /// Typed as it is, whatever the keyboard there.
    Type {
        text: String,
    },
    /// No key or button is held any more.
    LetGo,
    /// One of the above from Claude. It is dropped while the lock screen or an admin prompt is in view, which is
    /// looked at there right before it, as word of that may still be on its way here.
    FromClaude {
        input: Box<ScreenAsk>,
    },
    Clipboard {
        text: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "told", rename_all = "snake_case")]
pub enum ScreenTold {
    /// The pictures from here on have this size.
    Ready {
        width: u32,
        height: u32,
        hz: u32,
        own_screen: bool,
    },
    /// The mouse pointer, which is not in the pictures: a PNG in base64 and the point in it that points; without one
    /// it is hidden.
    Pointer {
        png: Option<String>,
        x: u32,
        y: u32,
    },
    /// Whether the lock screen or an admin prompt is in view: told once after the first `Ready`, then as it changes.
    Guarded {
        on: bool,
    },
    Clipboard {
        text: String,
    },
    /// Of the last second. `delay_ms` is from taking a picture to hearing that it is on the screen.
    Pace {
        pictures: u32,
        delay_ms: f32,
        mbit: f32,
        skipped: u32,
    },
    /// Why it ends, in words for the owner.
    Ended {
        why: String,
    },
}
