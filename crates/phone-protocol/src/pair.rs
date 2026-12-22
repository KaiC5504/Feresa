use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use serde::{Deserialize, Serialize};

const PREFIX: &str = "feresa:";

/// What the PC's code says: how to reach it, and the secret that proves its screen was read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairCode {
    /// The PC's public key.
    #[serde(rename = "k")]
    pub pc: String,
    #[serde(rename = "r", default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<String>,
    /// Addresses on the PC's own network.
    #[serde(rename = "a", default, skip_serializing_if = "Vec::is_empty")]
    pub addrs: Vec<String>,
    #[serde(rename = "s")]
    pub secret: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotACode;

impl fmt::Display for NotACode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("That is not a Feresa code.")
    }
}

impl std::error::Error for NotACode {}

impl PairCode {
    pub fn to_text(&self) -> String {
        let json = serde_json::to_vec(self).expect("a code is plain JSON");
        format!("{PREFIX}{}", BASE64.encode(json))
    }

    pub fn parse(text: &str) -> Result<PairCode, NotACode> {
        let body = text.trim().strip_prefix(PREFIX).ok_or(NotACode)?;
        let json = BASE64.decode(body).map_err(|_| NotACode)?;
        serde_json::from_slice(&json).map_err(|_| NotACode)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PairRequest {
    pub version: u32,
    pub secret: String,
    /// The phone's name, as the PC lists it.
    pub name: String,
    /// 32 bytes in base64: the key that scrambles what goes through Apple.
    pub push_key: String,
    pub app: AppInfo,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PairReply {
    Paired {
        version: u32,
        pc_name: String,
    },
    /// The code ran out, was used, or is not the one on screen.
    #[serde(other)]
    Refused,
}

/// What the PC must know about the app to have Apple reach it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct AppInfo {
    pub bundle_id: String,
    pub team_id: String,
    pub apple: AppleService,
    pub version: String,
}

/// Which of Apple's push services takes the app's tokens: its test one for builds from a Mac.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum AppleService {
    Test,
    #[serde(other)]
    Live,
}
