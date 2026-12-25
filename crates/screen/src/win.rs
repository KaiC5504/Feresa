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

/// The service, its pipe and where its settings are.
const SERVICE: &str = "FeresaScreen";
const PIPE: &str = r"\\.\pipe\feresa-screen";
const SETTINGS: &str = r"SOFTWARE\Feresa\Screen";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn text_of(wide: &[u16]) -> String {
    let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..end])
}
