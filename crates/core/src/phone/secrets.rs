//! The keys of the phone link, in one file that only this Windows account can read.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::{fs, io, ptr, slice};

use anyhow::Context;
use base64::Engine;
use base64::engine::general_purpose::{STANDARD as BASE64, STANDARD_NO_PAD};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

const FILE: &str = "phone.keys";
const DAMAGED: &str = "phone.keys.damaged";

/// 32 secret bytes. It has no `Debug`, so it cannot end up in a log.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Key(pub [u8; 32]);

/// The owner's key for sending pushes, from their Apple developer account.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AppleKey {
    pub key_id: String,
    pub file_name: String,
    pub pem: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    /// This PC's own key on the link.
    link: Option<Key>,
    /// Each phone's push key, by the phone's id.
    phones: BTreeMap<String, Key>,
    apple: Option<AppleKey>,
}

pub(crate) struct Secrets {
    path: PathBuf,
    kept: Mutex<Kept>,
    /// Held while the file is written, which readers of `kept` need not wait for.
    writing: Mutex<()>,
}

impl Secrets {
    /// Reads what is kept in `data_dir`; the file is first made by the first change. A damaged
    /// one is set aside and the keys start over. An error means the file may well be whole, so
    /// nothing may be written over it.
    pub fn open(data_dir: &Path) -> anyhow::Result<Secrets> {
        let path = data_dir.join(FILE);
        let kept = match fs::read(&path) {
            Ok(sealed) => match unseal(&sealed) {
                Ok(kept) => kept,
                Err(err) => {
                    tracing::error!("{err:#}");
                    fs::rename(&path, data_dir.join(DAMAGED))
                        .context("setting the damaged phone keys aside")?;
                    Kept::default()
                }
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => Kept::default(),
            Err(err) => return Err(err).context("reading the phone keys"),
        };
        Ok(Secrets {
            path,
            kept: Mutex::new(kept),
            writing: Mutex::default(),
        })
    }

    pub fn link(&self) -> Option<Key> {
        self.lock().link
    }

    pub fn set_link(&self, key: Key) -> anyhow::Result<()> {
        self.change(|kept| kept.link = Some(key))
    }

    pub fn push_key(&self, phone: &str) -> Option<Key> {
        self.lock().phones.get(phone).copied()
    }

    pub fn set_push_key(&self, phone: &str, key: Key) -> anyhow::Result<()> {
        self.change(|kept| {
            kept.phones.insert(phone.to_owned(), key);
        })
    }

    pub fn forget(&self, phone: &str) -> anyhow::Result<()> {
        self.change(|kept| {
            kept.phones.remove(phone);
        })
    }

    pub fn apple(&self) -> Option<AppleKey> {
        self.lock().apple.clone()
    }

    pub fn set_apple(&self, key: AppleKey) -> anyhow::Result<()> {
        self.change(|kept| kept.apple = Some(key))
    }

    pub fn forget_apple(&self) -> anyhow::Result<()> {
        self.change(|kept| kept.apple = None)
    }

    /// Written before it counts, so what a caller was told is kept is on the disk.
    fn change(&self, change: impl FnOnce(&mut Kept)) -> anyhow::Result<()> {
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        let mut next = self.lock().clone();
        change(&mut next);
        let sealed = protect(&serde_json::to_vec(&next)?).context("locking the phone keys")?;
        write_whole(&self.path, &sealed).context("saving the phone keys")?;
        *self.lock() = next;
        Ok(())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Key {
    pub fn random() -> anyhow::Result<Key> {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes)
            .map_err(|err| anyhow::anyhow!("the system gave no random bytes: {err}"))?;
        Ok(Key(bytes))
    }

    /// What the other end of the link knows the holder of this key by.
    pub fn public(&self) -> String {
        iroh::SecretKey::from_bytes(&self.0).public().to_string()
    }

    /// Takes either alphabet, padded or not: the phone's side of this is not all Rust.
    pub fn from_base64(text: &str) -> Option<Key> {
        let plain = text.trim_end_matches('=').replace('-', "+");
        let bytes = STANDARD_NO_PAD.decode(plain.replace('_', "/")).ok()?;
        bytes.try_into().ok().map(Key)
    }
}

impl Serialize for Key {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&BASE64.encode(self.0))
    }
}

impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Key, D::Error> {
        let text = String::deserialize(deserializer)?;
        Key::from_base64(&text).ok_or_else(|| serde::de::Error::custom("not a key"))
    }
}

fn unseal(sealed: &[u8]) -> anyhow::Result<Kept> {
    let json = unprotect(sealed).context("unlocking the phone keys")?;
    // What is wrong with it is left out: an error of serde's may quote what it read.
    serde_json::from_slice(&json).map_err(|_| anyhow::anyhow!("the phone keys are damaged"))
}

/// Whether `pem` is a private key as Apple issues them for pushes: P-256, in PKCS#8.
pub(crate) fn is_apple_key(pem: &str) -> bool {
    let body = pem
        .trim()
        .strip_prefix("-----BEGIN PRIVATE KEY-----")
        .and_then(|rest| rest.strip_suffix("-----END PRIVATE KEY-----"));
    let Some(body) = body else { return false };
    let body: String = body.split_ascii_whitespace().collect();
    BASE64.decode(body).is_ok_and(|der| {
        let rng = SystemRandom::new();
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &der, &rng).is_ok()
    })
}

/// A stop in the middle leaves the old file, never half of the new one.
fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = path.with_extension("keys.tmp");
    let mut file = fs::File::create(&temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temp, path)
}

fn protect(plain: &[u8]) -> io::Result<Vec<u8>> {
    let input = blob(plain)?;
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` points at `plain`, which outlives the call, and the rest may be null.
    let ok = unsafe {
        CryptProtectData(
            &input,
            ptr::null(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    taken(ok, output)
}

fn unprotect(sealed: &[u8]) -> io::Result<Vec<u8>> {
    let input = blob(sealed)?;
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: as in `protect`.
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    taken(ok, output)
}

fn blob(bytes: &[u8]) -> io::Result<CRYPT_INTEGER_BLOB> {
    let length = u32::try_from(bytes.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
    Ok(CRYPT_INTEGER_BLOB {
        cbData: length,
        pbData: bytes.as_ptr().cast_mut(),
    })
}

fn taken(ok: i32, output: CRYPT_INTEGER_BLOB) -> io::Result<Vec<u8>> {
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: on success Windows hands over `cbData` bytes at `pbData`, to be freed with LocalFree.
    unsafe {
        let bytes = slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_read_in_either_alphabet() {
        let key = Key([0xfb; 32]);
        let plain = BASE64.encode(key.0);
        let for_urls = plain.replace('+', "-").replace('/', "_");
        for text in [&plain, &for_urls, for_urls.trim_end_matches('=')] {
            assert!(Key::from_base64(text) == Some(key), "{text}");
        }
        assert!(Key::from_base64("AAAA").is_none());
    }

    #[test]
    fn secrets_survive_reopening_and_are_not_plain_text() {
        let dir = tempfile::tempdir().unwrap();
        let secrets = Secrets::open(dir.path()).unwrap();
        assert!(!dir.path().join(FILE).exists());
        let (link, push) = (Key::random().unwrap(), Key::random().unwrap());
        secrets.set_link(link).unwrap();
        secrets.set_push_key("phone", push).unwrap();
        let apple = AppleKey {
            key_id: "ABCDE12345".into(),
            file_name: "AuthKey_ABCDE12345.p8".into(),
            pem: "the owner's own".into(),
        };
        secrets.set_apple(apple.clone()).unwrap();

        let again = Secrets::open(dir.path()).unwrap();
        assert!(again.link() == Some(link));
        assert!(again.push_key("phone") == Some(push));
        assert!(again.apple() == Some(apple));
        let raw = fs::read(dir.path().join(FILE)).unwrap();
        for plain in ["the owner's own", "ABCDE12345", &BASE64.encode(link.0)] {
            let found = raw
                .windows(plain.len())
                .any(|part| part == plain.as_bytes());
            assert!(!found, "the file shows a secret");
        }

        again.forget("phone").unwrap();
        assert!(
            Secrets::open(dir.path())
                .unwrap()
                .push_key("phone")
                .is_none()
        );
    }

    #[test]
    fn a_damaged_file_is_set_aside_and_the_keys_start_over() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        for damaged in [b"not sealed".to_vec(), protect(b"not keys").unwrap()] {
            fs::write(&file, &damaged).unwrap();
            let secrets = Secrets::open(dir.path()).unwrap();
            assert!(!file.exists());
            assert_eq!(fs::read(dir.path().join(DAMAGED)).unwrap(), damaged);
            let link = Key::random().unwrap();
            secrets.set_link(link).unwrap();
            assert!(Secrets::open(dir.path()).unwrap().link() == Some(link));
        }
    }

    #[test]
    fn a_file_that_cannot_be_read_is_left_as_it_is() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = tempfile::tempdir().unwrap();
        let link = Key::random().unwrap();
        Secrets::open(dir.path()).unwrap().set_link(link).unwrap();
        let file = dir.path().join(FILE);
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(&file);
        let held = held.unwrap();
        assert!(Secrets::open(dir.path()).is_err());
        drop(held);
        assert!(Secrets::open(dir.path()).unwrap().link() == Some(link));
    }

    #[test]
    fn only_a_p256_private_key_is_apples() {
        let rng = SystemRandom::new();
        let made = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let made = made.as_ref();
        let pem = |der: &[u8]| {
            format!(
                "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
                BASE64.encode(der)
            )
        };
        assert!(is_apple_key(&pem(made)));
        assert!(!is_apple_key(&BASE64.encode(made)));
        assert!(!is_apple_key(&pem(&made[..100])));

        // Apple also names the curve inside the key, which ring's own keys leave out.
        let (private, public) = (&made[36..68], &made[made.len() - 65..]);
        let mut der = vec![0x30, 0x81, 0x93, 2, 1, 0, 0x30, 0x13];
        der.extend([6, 7, 0x2a, 0x86, 0x48, 0xce, 0x3d, 2, 1]);
        let curve = [6, 8, 0x2a, 0x86, 0x48, 0xce, 0x3d, 3, 1, 7];
        der.extend(curve);
        der.extend([4, 0x79, 0x30, 0x77, 2, 1, 1, 4, 0x20]);
        der.extend(private);
        der.extend([0xa0, 10]);
        der.extend(curve);
        der.extend([0xa1, 0x44, 3, 0x42, 0]);
        der.extend(public);
        assert!(is_apple_key(&pem(&der)));
    }
}
