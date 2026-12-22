//! Moving a session to another of the owner's devices.

pub mod wire;

use std::sync::Arc;

use feresa_protocol::DeviceId;

use crate::Core;
use wire::{Answer, Ask};

/// Answers what the paired device `from` asks about a move.
pub(crate) async fn answer(_core: Arc<Core>, _from: DeviceId, _ask: Ask) -> Answer {
    Answer::Refused("The other device does not take sessions.".into())
}
