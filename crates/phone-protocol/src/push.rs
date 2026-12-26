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
