use serde::{Deserialize, Serialize};

/// Another of the owner's devices that takes this phone as well, and how to reach it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OtherDevice {
    /// Its public key on the link that phones use.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub laptop: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<String>,
    /// Addresses on its own network.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub addrs: Vec<String>,
}
