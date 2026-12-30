use serde::{Deserialize, Serialize};

/// Where and how the phone wants to be told; sent whole whenever any of it changes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
#[serde(default)]
pub struct PushSetup {
    /// For ordinary notifications, in hex; absent when the owner has not allowed them.
    pub device_token: Option<String>,
    /// Starts a card.
    pub start_token: Option<String>,
    /// Changes and ends the card on screen.
    pub card: Option<CardToken>,
    /// Whether iOS lets Feresa show cards.
    pub cards_allowed: bool,
    pub notify: bool,
    pub sound: bool,
    pub show_card: bool,
    /// What iOS lets Feresa notify; absent from an app too old to say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub leave: Option<NotifyLeave>,
}

/// What the owner chose in iOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum NotifyLeave {
    Allowed,
    Denied,
    NotAsked,
    #[serde(other)]
    Unknown,
}

/// Why a device cannot notify the phone now. Each is a name and nothing more: an older phone could
/// not read one that carries something.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(rename_all = "snake_case")]
pub enum NotifyTrouble {
    /// The owner wants none; no fault.
    SwitchedOff,
    /// The device has no push key.
    NoKey,
    /// Apple does not take the device's push key.
    KeyRefused,
    /// iOS does not let Feresa notify.
    Denied,
    /// The owner has not answered iOS yet.
    NotAsked,
    /// The phone has not said where to send them.
    NoToken,
    /// The device has not reached Apple for a while; it keeps trying.
    AppleAway,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CardToken {
    /// The card's `id` attribute, given by whichever side started it.
    pub card_id: String,
    pub token: String,
    pub started_ms: i64,
}

/// An ordinary notification's text, scrambled in the push and put back on the phone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub title: String,
    pub body: String,
    /// The device it comes from, when the phone has more than one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
}

/// The notification kinds the app registers: one with Allow and Deny, one that only opens.
pub const NOTE_ASK: &str = "ASK";
pub const NOTE_OPEN: &str = "OPEN";
