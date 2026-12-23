//! The browser's sign-ins, kept in files only this Windows account can read. Chromium forgets every
//! cookie without an end date when it closes.

use std::collections::HashSet;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use std::{process, thread};

use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::PCWSTR;

const TRIES: u32 = 5;
const TRY_EVERY: Duration = Duration::from_millis(50);
/// Far longer than any save takes.
const LEFT_BEHIND_AFTER: Duration = Duration::from_secs(600);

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
    /// The cookies Chromium would forget.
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

/// The cookies in an answer of `Network.getAllCookies` that can be put back.
pub fn listed(answer: &Value) -> Result<Vec<Cookie>, Unreadable> {
    let mut cookies = every(answer)?;
    cookies.retain(|cookie| !is_nameless(cookie));
    Ok(cookies)
}

pub fn every(answer: &Value) -> Result<Vec<Cookie>, Unreadable> {
    Vec::deserialize(&answer["cookies"]).map_err(|_| Unreadable)
}

/// Kept apart for a page without an address of its own. The protocol does not say which page, and
/// without that the cookie would come back as every page's.
pub fn is_nameless(cookie: &Cookie) -> bool {
    cookie.0["partitionKeyOpaque"] == true
}

/// Those of `cookies` that `own` has in no version, older or newer.
pub fn missing_in(mut cookies: Vec<Cookie>, own: &[Cookie]) -> Vec<Cookie> {
    let own: Vec<Value> = own.iter().map(delete_params).collect();
    cookies.retain(|cookie| !own.contains(&delete_params(cookie)));
    cookies
}

/// How many of `cookies` are in an answer of `Network.getAllCookies` as they are.
pub fn arrived(cookies: &[Cookie], answer: &Value) -> Result<usize, Unreadable> {
    let there = every(answer)?;
    let there: HashSet<_> = there.iter().map(exactly).collect();
    let came = cookies.iter().filter(|one| !is_nameless(one));
    Ok(came.filter(|one| there.contains(&exactly(one))).count())
}

/// What makes a cookie this one and no other, and its value.
fn exactly(Cookie(cookie): &Cookie) -> ([Option<&str>; 5], bool) {
    let partition = &cookie["partitionKey"];
    (
        [
            cookie["name"].as_str(),
            cookie["value"].as_str(),
            cookie["domain"].as_str(),
            cookie["path"].as_str(),
            partition["topLevelSite"].as_str(),
        ],
        partition["hasCrossSiteAncestor"] == true,
    )
}

/// Whether `host` gets this cookie, at any path. A dot in front stands for every name under it.
pub fn is_sent_to(cookie: &Cookie, host: &str) -> bool {
    let domain = cookie.0["domain"].as_str().unwrap_or_default();
    match domain.strip_prefix('.') {
        Some(parent) => host
            .strip_suffix(parent)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.')),
        None => host == domain,
    }
}

/// The host of the site at an address, none for a local file.
pub fn host_of(site: &str) -> Result<Option<String>, String> {
    match Url::parse(site) {
        Ok(url) if url.scheme() == "file" => Ok(None),
        Ok(url) if url.has_host() => Ok(url.host_str().map(str::to_string)),
        _ => Err("That is not the address of a site.".into()),
    }
}

/// Who sends a request, as far as a site limits its cookies by that.
#[derive(Clone, Debug, Default)]
pub struct Sender {
    /// `None` when nobody knows, and then no cookie goes that only some may send.
    pub from: Option<Url>,
    /// A page itself goes there, and no frame in it.
    pub is_top: bool,
}

/// The cookies in an answer of `Network.getCookies` as one request's header.
pub fn header(answer: &Value, url: &Url, sender: &Sender) -> Result<Option<String>, Unreadable> {
    let mut cookies = listed(answer)?;
    let from = sender.from.as_ref();
    let is_own = from.is_some_and(|from| is_same_site(from, url));
    cookies.retain(|Cookie(cookie)| {
        let may_go = match cookie["sameSite"].as_str() {
            Some("None") => true,
            Some("Strict") => is_own,
            // One that says nothing counts as `Lax`.
            _ => is_own || sender.is_top,
        };
        // Kept apart for one site inside another, and the page has no way to name which.
        cookie.get("partitionKey").is_none() && may_go
    });
    // The order a browser sends them in, which some sites count on.
    let length = |Cookie(cookie): &Cookie| cookie["path"].as_str().map_or(0, str::len);
    cookies.sort_by_key(|cookie| std::cmp::Reverse(length(cookie)));
    let pairs = cookies.iter().filter_map(|Cookie(cookie)| {
        let (name, value) = (cookie["name"].as_str()?, cookie["value"].as_str()?);
        Some(if name.is_empty() {
            value.to_string()
        } else {
            format!("{name}={value}")
        })
    });
    let all = pairs.collect::<Vec<_>>().join("; ");
    Ok((!all.is_empty()).then_some(all))
}

/// Stricter than a browser, which also takes two names under one domain for the same site.
pub fn is_same_site(one: &Url, other: &Url) -> bool {
    let (Some(a), Some(b)) = (one.host_str(), other.host_str()) else {
        return false;
    };
    let is_under = |name: &str, of: &str| {
        name.strip_suffix(of)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    };
    one.scheme() == other.scheme() && (is_under(a, b) || is_under(b, a))
}

/// What `Network.deleteCookies` needs to delete this cookie and no other.
pub fn delete_params(cookie: &Cookie) -> Value {
    let mut params = json!({});
    for key in ["name", "domain", "path", "partitionKey"] {
        if let Some(value) = cookie.0.get(key) {
            params[key] = value.clone();
        }
    }
    params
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
    for key in ["sameSite", "partitionKey", "sourceScheme", "sourcePort"] {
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
    clear_left_behind(path, LEFT_BEHIND_AFTER);
    let temp = beside(path);
    let written = write_through(&temp, &sealed).and_then(|()| fs::rename(&temp, path));
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written
}

/// A missing file holds no cookies; any other failure is `Unreadable`, and then `set_aside` comes
/// before the next save.
pub fn load(path: &Path) -> Result<Vec<Cookie>, Unreadable> {
    let sealed = match patiently(|| fs::read(path)) {
        Ok(sealed) => sealed,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(Unreadable),
    };
    let mut plain = unseal(&sealed).map_err(|_| Unreadable)?;
    let cookies = serde_json::from_slice(&plain).map_err(|_| Unreadable);
    wipe(&mut plain);
    cookies
}

/// Moves an unreadable file out of the way of the next save, over the one set aside before it. When
/// this fails the file is still in place, and a save would destroy it.
pub fn set_aside(path: &Path) -> io::Result<()> {
    match patiently(|| fs::rename(path, aside(path))) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        moved => moved,
    }
}

/// Where `set_aside` puts it. It may still hold sign-ins, so clearing cookies has to delete it too.
pub fn aside(path: &Path) -> PathBuf {
    path.with_extension("unreadable.bin")
}

/// Stands beside the copy from before it goes into a new browser until that has it for good.
pub fn restoring(copy: &Path) -> PathBuf {
    copy.with_extension("restoring")
}

/// Tries again for a moment: a virus scanner or a backup program can hold a file that long.
fn patiently<T>(mut attempt: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for _ in 0..TRIES {
        match attempt() {
            Err(err) if err.kind() != io::ErrorKind::NotFound => thread::sleep(TRY_EVERY),
            done => return done,
        }
    }
    attempt()
}

/// A name no other save uses: during an update the old window and the new one both save.
fn beside(path: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    path.with_extension(format!(
        "{}.{}.tmp",
        process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Deletes the temp files of saves whose program died. A young one may be another window's save.
pub fn clear_left_behind(path: &Path, after: Duration) {
    let (Some(dir), Some(stem)) = (path.parent(), path.file_stem()) else {
        return;
    };
    let ours = format!("{}.", stem.to_string_lossy());
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let is_old = || {
            let made = entry.metadata().and_then(|meta| meta.modified()).ok();
            made.and_then(|made| made.elapsed().ok())
                .is_some_and(|age| age >= after)
        };
        if name.starts_with(&ours) && name.ends_with(".tmp") && is_old() {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// On the disk before the rename, or a power cut could leave the new name on an empty file.
fn write_through(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

pub(super) fn seal(plain: &[u8]) -> io::Result<Vec<u8>> {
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

pub(super) fn unseal(sealed: &[u8]) -> io::Result<Vec<u8>> {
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

/// Copies what Windows allocated, then wipes and frees it.
///
/// # Safety
/// `out` must come from a call of the two above that succeeded, and be taken once.
unsafe fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    unsafe {
        let theirs = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let bytes = theirs.to_vec();
        wipe(theirs);
        LocalFree(Some(HLOCAL(out.pbData.cast())));
        bytes
    }
}

/// Volatile, since the compiler drops ordinary writes to memory that is about to be freed.
pub(super) fn wipe(bytes: &mut [u8]) {
    for byte in bytes {
        // SAFETY: `byte` is a valid, exclusive reference.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::fs::OpenOptionsExt;
    use std::time::SystemTime;

    use serde_json::json;

    use super::*;

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// Opens the file the way a program that shares it with nobody does.
    fn hold(path: &Path) -> File {
        File::options().read(true).share_mode(0).open(path).unwrap()
    }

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
        assert_eq!(names_in(path.parent().unwrap()), ["sign-ins.bin"]);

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
        let held = hold(&path);
        assert!(save(&path, &[]).is_err());
        drop(held);
        assert_eq!(load(&path).unwrap(), some());
        assert_eq!(names_in(dir.path()), ["sign-ins.bin"]);
    }

    #[test]
    fn a_save_onto_a_folder_fails_and_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sign-ins.bin");
        fs::create_dir(&path).unwrap();
        assert!(save(&path, &some()).is_err());
        assert_eq!(names_in(dir.path()), ["sign-ins.bin"]);
    }

    #[test]
    fn two_savers_at_once_never_leave_half_a_list() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sign-ins.bin");
        let list = |len: usize| -> Vec<Cookie> {
            (0..len)
                .map(|n| cookie(json!({ "name": format!("made-up-{n}") })))
                .collect()
        };
        let lists = [list(3), list(300)];
        save(&path, &lists[0]).unwrap();
        thread::scope(|scope| {
            let savers = lists.each_ref().map(|list| {
                let path = &path;
                scope.spawn(move || {
                    for _ in 0..100 {
                        save(path, list).unwrap();
                    }
                })
            });
            while savers.iter().any(|saver| !saver.is_finished()) {
                let loaded = load(&path).expect("a whole file at every moment");
                assert!(lists.contains(&loaded), "{} cookies", loaded.len());
            }
        });
        assert_eq!(names_in(dir.path()), ["sign-ins.bin"]);
    }

    #[test]
    fn a_save_clears_what_a_dead_one_left_and_nothing_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let long_ago = SystemTime::now() - LEFT_BEHIND_AFTER * 2;
        for (name, made) in [
            ("sign-ins.11.0.tmp", long_ago),
            ("sign-ins.22.0.tmp", SystemTime::now()),
            ("feresa.db.11.tmp", long_ago),
        ] {
            let file = File::create(dir.path().join(name)).unwrap();
            file.set_modified(made).unwrap();
        }
        save(&dir.path().join("sign-ins.bin"), &some()).unwrap();
        assert_eq!(
            names_in(dir.path()),
            ["feresa.db.11.tmp", "sign-ins.22.0.tmp", "sign-ins.bin"]
        );
    }

    #[test]
    fn a_file_held_for_a_moment_still_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sign-ins.bin");
        save(&path, &some()).unwrap();
        let held = hold(&path);
        thread::scope(|scope| {
            scope.spawn(move || {
                feresa_testing::pause_blocking(
                    Duration::from_millis(60),
                    "the file is let go while it is waited for",
                );
                drop(held);
            });
            assert_eq!(load(&path).unwrap(), some());
        });
    }

    #[test]
    fn an_unreadable_file_set_aside_outlives_the_next_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sign-ins.bin");
        for damaged in ["first", "second"] {
            fs::write(&path, damaged).unwrap();
            assert_eq!(load(&path), Err(Unreadable));
            set_aside(&path).unwrap();
            save(&path, &some()).unwrap();
            assert_eq!(fs::read_to_string(aside(&path)).unwrap(), damaged);
            assert_eq!(load(&path).unwrap(), some());
        }
        assert_eq!(
            names_in(dir.path()),
            ["sign-ins.bin", "sign-ins.unreadable.bin"]
        );
    }

    #[test]
    fn a_file_that_cannot_be_set_aside_says_so_and_a_missing_one_is_fine() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sign-ins.bin");
        set_aside(&path).unwrap();
        save(&path, &some()).unwrap();
        let _held = hold(&path);
        assert!(set_aside(&path).is_err());
    }

    #[test]
    fn wiped_bytes_are_zero() {
        let mut bytes = *b"made-up-value";
        wipe(&mut bytes);
        assert_eq!(bytes, [0; 13]);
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
    fn the_scheme_and_port_it_came_from_are_kept() {
        let from = json!({ "sourceScheme": "NonSecure", "sourcePort": 5173 });
        let params = set_params(&cookie(from));
        assert_eq!(params["sourceScheme"], "NonSecure");
        assert_eq!(params["sourcePort"], 5173);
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

    #[test]
    fn a_site_is_sent_its_own_cookies_and_its_parents() {
        let sent = |domain: &str| is_sent_to(&cookie(json!({ "domain": domain })), "www.a.com");
        for domain in ["www.a.com", ".www.a.com", ".a.com"] {
            assert!(sent(domain), "{domain}");
        }
        for domain in [
            "a.com",
            ".b.www.a.com",
            "b.a.com",
            ".w.a.com",
            ".ww.a.com",
            "a",
            "",
        ] {
            assert!(!sent(domain), "{domain}");
        }
    }

    #[test]
    fn only_a_site_or_a_local_file_can_be_said_to_be_cleared() {
        assert_eq!(host_of("http://a.example:81"), Ok(Some("a.example".into())));
        assert_eq!(host_of("file:///D:/a.html"), Ok(None));
        for other in ["about:blank", "null", "", "http://xn--a.example"] {
            assert!(host_of(other).is_err(), "{other}");
        }
    }

    #[test]
    fn a_list_leaves_out_what_could_not_be_put_back_and_an_error_is_not_an_empty_list() {
        let answer = json!({ "cookies": [
            cookie(json!({ "partitionKeyOpaque": true })).0,
            cookie(json!({ "partitionKeyOpaque": false })).0,
            cookie(json!({})).0,
        ]});
        assert_eq!(listed(&answer).unwrap().len(), 2);
        assert_eq!(listed(&json!({ "cookies": [] })).unwrap(), []);
        assert_eq!(listed(&json!({})), Err(Unreadable));
        assert_eq!(listed(&Value::Null), Err(Unreadable));
    }

    #[test]
    fn a_cookie_the_browser_has_is_missing_in_no_version() {
        let old = |name: &str| cookie(json!({ "name": name, "value": "old" }));
        let own = [
            cookie(json!({ "name": "a", "value": "new" })),
            cookie(json!({ "name": "b", "path": "/in" })),
        ];
        let missing = missing_in(vec![old("a"), old("b"), old("c")], &own);
        assert_eq!(missing, [old("b"), old("c")]);
    }

    #[test]
    fn only_a_cookie_that_is_there_as_it_was_has_arrived() {
        let key =
            |ancestor| json!({ "topLevelSite": "https://b.com", "hasCrossSiteAncestor": ancestor });
        let asked = [
            cookie(json!({ "name": "same" })),
            cookie(json!({ "name": "older", "value": "new" })),
            cookie(json!({ "name": "gone" })),
            cookie(json!({ "name": "inside", "partitionKey": key(true) })),
            cookie(json!({ "name": "nameless", "partitionKeyOpaque": true })),
        ];
        let there = [
            cookie(json!({ "name": "same" })).0,
            cookie(json!({ "name": "older", "value": "old" })).0,
            cookie(json!({ "name": "inside", "partitionKey": key(false) })).0,
            cookie(json!({ "name": "nameless" })).0,
        ];
        assert_eq!(arrived(&asked, &json!({ "cookies": there })), Ok(1));
        assert_eq!(arrived(&asked, &json!({})), Err(Unreadable));
    }

    #[test]
    fn deleting_names_the_cookie_and_never_its_value() {
        let key = json!({ "topLevelSite": "https://b.com", "hasCrossSiteAncestor": true });
        let params = delete_params(&cookie(json!({ "path": "/in", "partitionKey": key })));
        assert_eq!(
            params,
            json!({ "name": "made-up-name", "domain": "a.com", "path": "/in", "partitionKey": key })
        );
    }

    #[test]
    fn a_download_sends_what_a_browser_would() {
        let answer = json!({ "cookies": [
            { "name": "a", "value": "1", "path": "/" },
            { "name": "b", "value": "2", "path": "/deep", "sameSite": "Lax" },
            { "name": "c", "value": "3", "path": "/", "sameSite": "Strict" },
            { "name": "d", "value": "4", "path": "/", "partitionKey": { "topLevelSite": "https://a.com" } },
            { "name": "e", "value": "5", "path": "/", "partitionKeyOpaque": true },
            { "name": "", "value": "6", "path": "/", "sameSite": "None" },
        ] });
        let url = |text: &str| Url::parse(text).unwrap();
        let sent = |answer: &Value, from: Option<&str>, is_top| {
            let from = from.map(url);
            header(
                answer,
                &url("https://a.com/deep/x.zip"),
                &Sender { from, is_top },
            )
        };
        let all = |from, is_top| sent(&answer, from, is_top).unwrap().unwrap();
        for own in ["https://a.com/", "https://www.a.com/x"] {
            for is_top in [true, false] {
                assert_eq!(all(Some(own), is_top), "b=2; a=1; c=3; 6", "{own}");
            }
        }
        for other in [
            Some("https://b.com/"),
            Some("http://a.com/"),
            Some("https://ba.com/"),
            None,
        ] {
            assert_eq!(all(other, true), "b=2; a=1; 6", "{other:?}");
            assert_eq!(all(other, false), "6", "{other:?}, from a frame");
        }
        assert_eq!(sent(&json!({ "cookies": [] }), None, true), Ok(None));
        assert_eq!(sent(&json!({}), None, true), Err(Unreadable));
    }
}
