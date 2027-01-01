//! What Feresa's Windows services share: an administrator puts one in and takes it out, Windows runs it with full
//! rights, and whoever is signed in reaches it over a pipe.
#![cfg(windows)]

mod pipe;
mod put_in;
mod run;

pub use pipe::{Rights, connect};
pub use put_in::{ask_admin, folder_in_programs, make_private, once_free};
pub use run::{Runs, run, stopped};

pub struct Service {
    pub name: &'static str,
    /// The name and the line the owner sees in Windows' list of services.
    pub title: &'static str,
    pub about: &'static str,
    /// What its program is started with.
    pub argument: &'static str,
    pub pipe: &'static str,
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
