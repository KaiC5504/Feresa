use std::io::{self, Read};

use feresa_service::Service;

mod agent;
mod desk;
mod display;
mod encode;
mod input;
mod install;
mod keys;
mod service;
mod sound;
mod video;

pub use agent::run as agent;
pub use install::{install, is_set_up, remove, set_up};
pub use service::{connect, run as service};

static SERVICE: Service = Service {
    name: "FeresaScreen",
    title: "Feresa screen",
    about: "Shows this device's screen on your other devices that are paired in Feresa.",
    argument: "screen-service",
    pipe: r"\\.\pipe\feresa-screen",
};
/// Where its settings are.
const SETTINGS: &str = r"SOFTWARE\Feresa\Screen";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn text_of(wide: &[u16]) -> String {
    let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..end])
}

/// What the service and the part with the picture say to each other: a length, and as many bytes.
fn read_frame(from: &mut impl Read, most: usize) -> io::Result<Vec<u8>> {
    let mut len = [0; 4];
    from.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len > most {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![0; len];
    from.read_exact(&mut bytes)?;
    Ok(bytes)
}
