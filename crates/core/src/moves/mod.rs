//! Moving a session to another of the owner's devices.

mod carried;
pub mod conversations;
pub mod ignored;
pub mod records;
pub mod work;

use std::path::Path;

pub use self::carried::{FilesUndo, FilesUndone};

/// Kinds of file that hold a signing key or a certificate, which never leave the device.
const KEY_KINDS: [&str; 7] = ["p8", "p12", "pfx", "jks", "keystore", "pem", "key"];

pub(crate) fn is_signing_key(path: &Path) -> bool {
    path.extension()
        .and_then(|kind| kind.to_str())
        .is_some_and(|kind| KEY_KINDS.contains(&kind.to_ascii_lowercase().as_str()))
}
