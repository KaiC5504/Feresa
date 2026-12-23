//! Chrome's cookies, brought over when the owner presses the button of Feresa's own extension.
//! Chrome starts the installed `feresa.exe` for it (`hand_over`), which passes what it is given to
//! the window that runs (`desk`). `setup` puts the extension where Chrome can load it.

pub mod desk;
pub mod hand_over;
mod message;
pub mod setup;

use std::io::{self, Read, Write};
use std::path::Path;

use feresa_helper_protocol as helper;
use serde::{Deserialize, Serialize};

/// Chrome makes the id from the `key` in the extension's manifest.
pub const EXTENSION: &str = "chrome-extension://bagpilkcmeoacejghlknphbfdmbmcjke/";

/// What Chrome lets an extension send at most.
const MOST: usize = 64 * 1024 * 1024;

/// What the extension shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Reply {
    Copied(Copied),
    Refused(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Copied {
    pub came: usize,
    pub missed: usize,
}

pub fn pipe_name(data_dir: &Path) -> String {
    helper::pipe_name(data_dir).replace("feresa-helper-", "feresa-cookies-")
}

/// Chrome's own framing: the length in the PC's byte order, then the message.
fn read_message(from: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut length = [0; 4];
    from.read_exact(&mut length)?;
    let length = u32::from_ne_bytes(length) as usize;
    if length > MOST {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut message = vec![0; length];
    from.read_exact(&mut message)?;
    Ok(message)
}

fn write_message(to: &mut impl Write, message: &[u8]) -> io::Result<()> {
    let length = u32::try_from(message.len()).map_err(io::Error::other)?;
    to.write_all(&length.to_ne_bytes())?;
    to.write_all(message)?;
    to.flush()
}

fn is_same_file(one: &Path, other: &Path) -> bool {
    match (one.canonicalize(), other.canonicalize()) {
        (Ok(one), Ok(other)) => one.as_os_str().eq_ignore_ascii_case(other.as_os_str()),
        _ => false,
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

#[cfg(test)]
mod tests;
