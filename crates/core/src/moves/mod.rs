//! Moving a session to another of the owner's devices.

mod carried;
pub mod conversations;
mod exchange;
pub mod ignored;
pub mod records;
pub mod work;

use std::path::Path;

pub use self::carried::{FilesUndo, FilesUndone, Hashes, Packed};

/// Kinds of file that hold a signing key or a certificate, which never leave the device.
const KEY_KINDS: [&str; 7] = ["p8", "p12", "pfx", "jks", "keystore", "pem", "key"];

/// Goes by what follows the last dot, so that a file named just `.pem` counts too, which
/// `Path::extension` does not see.
pub(crate) fn is_signing_key(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.rsplit_once('.'))
        .is_some_and(|(_, kind)| KEY_KINDS.contains(&kind.to_ascii_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_known_by_what_follows_the_last_dot() {
        for key in [
            "a.pem", "a.b.KEY", "x/.key", ".pem", ".p8", "a/.PFX", "..jks",
        ] {
            assert!(is_signing_key(Path::new(key)), "{key}");
        }
        for other in [
            "key",
            "pem",
            "a.key/readme",
            "a.keys",
            ".env",
            ".key.txt",
            "key.",
        ] {
            assert!(!is_signing_key(Path::new(other)), "{other}");
        }
    }
}
