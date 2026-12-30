//! The iPhones paired with this PC, and the key it reaches them through Apple with.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::FilesSent;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct PhoneStatus {
    /// The code to scan, while one is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<PhoneCode>,
    /// Oldest first.
    pub phones: Vec<PairedPhone>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push_key: Option<PushKey>,
    /// Why phones cannot reach this PC now, in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// A square QR code, drawn by the window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct PhoneCode {
    /// Modules along one side, without a quiet zone.
    pub size: u32,
    /// `size * size` characters, row by row: `1` is dark.
    pub modules: String,
    pub expires_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct PairedPhone {
    pub id: String,
    pub name: String,
    pub paired_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen_ms: Option<i64>,
    pub link: PhoneLink,
    /// The files that wait for it or are on their way, or how the last ones went.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<FilesSent>,
    /// Why this device cannot notify it now; absent when it can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify_trouble: Option<NotifyTrouble>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum NotifyTrouble {
    /// The owner switched notifications off on the phone; no fault.
    SwitchedOff,
    NoKey,
    /// Apple does not take the push key; `PushKey::problem` says why.
    KeyRefused,
    /// iOS does not let Feresa notify.
    Denied,
    /// The owner has not answered iOS yet.
    NotAsked,
    /// The phone has not said where to send them.
    NoToken,
    /// Apple has not been reached for a while; it is tried again by itself.
    AppleAway,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum PhoneLink {
    /// Not connected now.
    Away,
    /// Connected straight, on the PC's own network.
    SameNetwork,
    /// Connected straight, over the internet.
    Internet,
    /// Connected through a relay, which cannot read what passes.
    Relay,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct PushKey {
    pub file_name: String,
    /// What Apple last said was wrong with it, in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct PhoneRemoveParams {
    pub phone_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct PhoneSendFilesParams {
    pub phone_id: String,
    /// Full paths.
    pub files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct PhoneStopFilesParams {
    pub phone_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct PhoneSetPushKeyParams {
    /// Apple's `.p8` file.
    pub path: String,
    /// The key's id; read from a file still named `AuthKey_<id>.p8` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub key_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum PhoneLogLevel {
    Info,
    Warn,
    Error,
}

/// Which lines of the phones' logs to read; what is absent does not matter.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(optional_fields)]
pub struct PhoneLogParams {
    /// One phone's name or id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<i64>,
    /// This one and the graver ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<PhoneLogLevel>,
    /// The part of the app, such as `chat` or `link`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
    /// Words the line has, in any case.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The newest this many.
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct PhoneLogEntry {
    /// The phone's name.
    pub phone: String,
    /// By the phone's clock.
    pub at_ms: i64,
    pub level: PhoneLogLevel,
    pub part: String,
    /// The app's version and build.
    pub version: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct PhoneLogPage {
    /// Oldest first.
    pub entries: Vec<PhoneLogEntry>,
    /// Older ones match too.
    pub more: bool,
}
