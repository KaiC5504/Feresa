//! The browser's sign-ins, kept in files only this Windows account can read. WebView2 forgets every
//! cookie without an end date when it closes.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::PCWSTR;

/// A cookie as the DevTools protocol lists it. It signs the owner in, so printing it shows nothing of
/// it and it is not `Serialize`: that keeps it out of logs and of anything sent to the interface.
#[derive(PartialEq, Deserialize)]
#[serde(transparent)]
pub struct Cookie(Value);

impl fmt::Debug for Cookie {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Cookie")
    }
}

/// The file is there but its cookies cannot be had. It carries no reason: a parser's message can
/// quote what it read.
#[derive(Debug, PartialEq)]
pub struct Unreadable;

pub struct Kept {
    /// The cookies WebView2 would forget.
    pub sessions: PathBuf,
    /// Every cookie, for when the browser folder is gone.
    pub copy: PathBuf,
}

impl Kept {
    pub fn new(data_dir: &Path, backup_dir: &Path) -> Self {
        Self {
            sessions: data_dir.join("browser").join("sign-ins.bin"),
            copy: backup_dir.join("sign-ins.bin"),
        }
    }
}

pub fn ends_with_browser(cookie: &Cookie) -> bool {
    cookie.0["session"] == true
}

/// What `Network.setCookie` needs to make the same cookie again.
pub fn set_params(cookie: &Cookie) -> Value {
    let Cookie(from) = cookie;
    let domain = from["domain"].as_str().unwrap_or_default();
    let host = domain.trim_start_matches('.');
    let path = from["path"].as_str().unwrap_or("/");
    let secure = from["secure"] == true;
    let scheme = if secure { "https" } else { "http" };
    let mut params = json!({
        "name": from["name"],
        "value": from["value"],
        "url": format!("{scheme}://{host}{path}"),
        "path": path,
        "secure": secure,
        "httpOnly": from["httpOnly"] == true,
    });
    // Naming the domain of a host-only cookie would send it to every subdomain too.
    if domain.starts_with('.') {
        params["domain"] = json!(domain);
    }
    // The protocol lists a session cookie with `expires` at -1, but makes one only when it is left out.
    if !ends_with_browser(cookie) {
        params["expires"] = from["expires"].clone();
    }
    for key in ["sameSite", "partitionKey"] {
        if let Some(value) = from.get(key) {
            params[key] = value.clone();
        }
    }
    params
}

pub fn save(path: &Path, cookies: &[Cookie]) -> io::Result<()> {
    let list: Vec<&Value> = cookies.iter().map(|cookie| &cookie.0).collect();
    let sealed = seal(&serde_json::to_vec(&list)?)?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = beside(path);
    let written = write_through(&temp, &sealed).and_then(|()| fs::rename(&temp, path));
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written
}

/// A missing file holds no cookies; any other failure is `Unreadable`.
pub fn load(path: &Path) -> Result<Vec<Cookie>, Unreadable> {
    let sealed = match fs::read(path) {
        Ok(sealed) => sealed,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(Unreadable),
    };
    let plain = unseal(&sealed).map_err(|_| Unreadable)?;
    serde_json::from_slice(&plain).map_err(|_| Unreadable)
}

fn beside(path: &Path) -> PathBuf {
    path.with_extension("tmp")
}

/// On the disk before the rename, or a power cut could leave the new name on an empty file.
fn write_through(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn seal(plain: &[u8]) -> io::Result<Vec<u8>> {
    let input = blob(plain)?;
    let mut sealed = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` points at `plain`, which outlives the call and is only read.
    unsafe {
        CryptProtectData(
            &input,
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut sealed,
        )?;
        Ok(take(sealed))
    }
}

fn unseal(sealed: &[u8]) -> io::Result<Vec<u8>> {
    let input = blob(sealed)?;
    let mut plain = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` points at `sealed`, which outlives the call and is only read.
    unsafe {
        CryptUnprotectData(
            &input,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut plain,
        )?;
        Ok(take(plain))
    }
}

fn blob(bytes: &[u8]) -> io::Result<CRYPT_INTEGER_BLOB> {
    Ok(CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(bytes.len()).map_err(io::Error::other)?,
        pbData: bytes.as_ptr().cast_mut(),
    })
}

/// Copies what Windows allocated and frees it.
///
/// # Safety
/// `out` must come from a call of the two above that succeeded, and be taken once.
unsafe fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    unsafe {
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(out.pbData.cast())));
        bytes
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn cookie(changes: Value) -> Cookie {
        let mut cookie = json!({
            "name": "made-up-name",
            "value": "made-up-value",
            "domain": "a.com",
            "path": "/",
            "expires": -1,
            "size": 25,
            "httpOnly": true,
            "secure": true,
            "session": true,
            "priority": "Medium",
        });
        for (key, value) in changes.as_object().unwrap() {
            cookie[key] = value.clone();
        }
        serde_json::from_value(cookie).unwrap()
    }

    fn some() -> Vec<Cookie> {
        vec![
            cookie(json!({})),
            cookie(json!({ "domain": ".b.com", "value": "żółć \"quoted\"" })),
        ]
    }

    #[test]
    fn a_saved_file_loads_the_same_and_holds_no_readable_value() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("browser").join("sign-ins.bin");
        save(&path, &some()).unwrap();
        assert_eq!(load(&path).unwrap(), some());

        let bytes = fs::read(&path).unwrap();
        for text in ["made-up-value", "made-up-name", "a.com", "domain"] {
            let found = bytes
                .windows(text.len())
                .any(|part| part == text.as_bytes());
            assert!(!found, "{text} can be read in the file");
        }
        assert!(!beside(&path).exists());

        save(&path, &[]).unwrap();
        assert_eq!(load(&path).unwrap(), []);
    }

    #[test]
    fn a_missing_file_loads_as_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(&dir.path().join("sign-ins.bin")).unwrap(), []);
        assert_eq!(load(&dir.path().join("gone").join("a.bin")).unwrap(), []);
    }

    #[test]
    fn a_damaged_file_is_unreadable_not_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sign-ins.bin");
        save(&path, &some()).unwrap();
        let whole = fs::read(&path).unwrap();
        let mut flipped = whole.clone();
        flipped[whole.len() / 2] ^= 1;

        let damaged = [
            Vec::new(),
            b"[]".to_vec(),
            whole[..whole.len() / 2].to_vec(),
            flipped,
            seal(b"{}").unwrap(),
            seal(b"[{}").unwrap(),
        ];
        for bytes in damaged {
            fs::write(&path, bytes).unwrap();
            assert_eq!(load(&path), Err(Unreadable));
        }

        assert_eq!(load(dir.path()), Err(Unreadable));
    }

    #[test]
    fn a_save_that_fails_leaves_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sign-ins.bin");
        save(&path, &some()).unwrap();
        fs::create_dir(beside(&path)).unwrap();
        assert!(save(&path, &[]).is_err());
        assert_eq!(load(&path).unwrap(), some());
    }

    #[test]
    fn a_cookie_printed_for_debugging_shows_no_value() {
        assert_eq!(format!("{:?}", cookie(json!({}))), "Cookie");
        assert_eq!(format!("{:?}", some()), "[Cookie, Cookie]");
    }

    #[test]
    fn only_a_cookie_without_an_end_date_ends_with_the_browser() {
        assert!(ends_with_browser(&cookie(json!({}))));
        let dated = json!({ "session": false, "expires": 1_900_000_000.5 });
        assert!(!ends_with_browser(&cookie(dated)));
    }

    #[test]
    fn a_host_only_cookie_carries_its_address_and_no_domain() {
        let secure = set_params(&cookie(json!({ "path": "/in" })));
        assert_eq!(
            secure,
            json!({
                "name": "made-up-name",
                "value": "made-up-value",
                "url": "https://a.com/in",
                "path": "/in",
                "secure": true,
                "httpOnly": true,
            })
        );

        let plain = json!({ "domain": "localhost", "secure": false, "httpOnly": false });
        let plain = set_params(&cookie(plain));
        assert_eq!(plain["url"], "http://localhost/");
        assert_eq!(plain["secure"], false);
        assert_eq!(plain["httpOnly"], false);
    }

    #[test]
    fn a_cookie_for_a_whole_domain_carries_it() {
        let params = set_params(&cookie(json!({ "domain": ".a.com" })));
        assert_eq!(params["domain"], ".a.com");
        assert_eq!(params["url"], "https://a.com/");
    }

    #[test]
    fn only_a_cookie_with_an_end_date_carries_expires() {
        let session = set_params(&cookie(json!({})));
        assert_eq!(session.get("expires"), None);
        let dated = json!({ "session": false, "expires": 1_900_000_000.5 });
        assert_eq!(set_params(&cookie(dated))["expires"], 1_900_000_000.5);
    }

    #[test]
    fn same_site_is_kept_and_left_out_when_the_site_did_not_say() {
        let params = set_params(&cookie(json!({ "sameSite": "None" })));
        assert_eq!(params["sameSite"], "None");
        assert_eq!(set_params(&cookie(json!({}))).get("sameSite"), None);
    }

    #[test]
    fn a_partition_is_kept_with_its_cross_site_ancestor() {
        for ancestor in [true, false] {
            let key = json!({ "topLevelSite": "https://b.com", "hasCrossSiteAncestor": ancestor });
            let params = set_params(&cookie(json!({ "partitionKey": key })));
            assert_eq!(params["partitionKey"], key);
        }
        assert_eq!(set_params(&cookie(json!({}))).get("partitionKey"), None);
    }

    #[test]
    fn a_host_prefixed_cookie_keeps_what_its_name_demands() {
        let params = set_params(&cookie(json!({ "name": "__Host-made-up" })));
        assert_eq!(params["secure"], true);
        assert_eq!(params["path"], "/");
        assert_eq!(params["url"], "https://a.com/");
        assert_eq!(params.get("domain"), None);
    }

    #[test]
    fn the_copy_is_kept_beside_the_backups() {
        let kept = Kept::new(Path::new(r"C:\data"), Path::new(r"C:\backups"));
        assert_eq!(kept.sessions, Path::new(r"C:\data\browser\sign-ins.bin"));
        assert_eq!(kept.copy, Path::new(r"C:\backups\sign-ins.bin"));
    }
}
