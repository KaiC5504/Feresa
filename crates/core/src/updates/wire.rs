//! What two devices say about a new version. They run different versions when they do, so unlike
//! the rest of the link these messages only ever grow: no field or variant goes or changes its
//! meaning, and a new field has a default. The version in the message around them is not looked at.

use feresa_protocol::AtWork;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The first message, from the device that has the newer version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    /// The system it was built for, as `system` names it.
    pub system: String,
    /// As `tools/update.ps1` wrote it.
    pub manifest: Value,
    /// Everything it is made of.
    pub files: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// `programs/<name>` or `window/<path>`, with `/`.
    pub path: String,
    pub bytes: u64,
    /// In hex.
    pub sha256: String,
}

/// What the other device answers. Only `Working` and `Want` are followed by another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Said {
    /// Nothing new, but still at it.
    Working,
    /// Send these, one right after the other in this order.
    Want { files: Vec<String> },
    /// That version or a newer one is in.
    Has { built_ms: i64 },
    /// It is there, whole, and goes in once that device is idle.
    Waits { built_ms: i64, work: AtWork },
    /// Why not, in a sentence.
    Refused(String),
}

/// Builds for one are of no use to another.
pub fn system(dev: bool) -> String {
    use std::env::consts::{ARCH, OS};
    format!("{OS}-{ARCH}{}", if dev { "-dev" } else { "" })
}
