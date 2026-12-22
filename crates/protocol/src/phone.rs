//! The iPhones paired with this PC, and the key it reaches them through Apple with.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
pub struct PhoneStatus {
    /// The code to scan, while one is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub code: Option<PhoneCode>,
    /// Oldest first.
    pub phones: Vec<PairedPhone>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub push_key: Option<PushKey>,
    /// Why phones cannot reach this PC now, in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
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
pub struct PairedPhone {
    pub id: String,
    pub name: String,
    pub paired_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_seen_ms: Option<i64>,
    pub link: PhoneLink,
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
pub struct PhoneSetPushKeyParams {
    /// Apple's `.p8` file.
    pub path: String,
    /// The key's id; read from a file still named `AuthKey_<id>.p8` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub key_id: Option<String>,
}
