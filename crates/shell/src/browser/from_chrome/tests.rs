use std::env;
use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;
use std::sync::mpsc::channel;
use std::thread;

use serde_json::{Value, json};

use super::desk::Desk;
use super::hand_over::{asked_by, pass};
use super::message::cookies_in;
use super::{Copied, EXTENSION, Reply, pipe_name, read_message, setup, write_message};
use crate::browser::cookies::{self, Cookie, set_params};
use crate::icons::Ink;

fn listed(more: Value) -> Value {
    let mut cookie = json!({
        "name": "made-up", "value": "v", "domain": "a.com", "path": "/", "hostOnly": true,
        "secure": true, "httpOnly": true, "sameSite": "unspecified", "session": true, "storeId": "0",
    });
    for (key, value) in more.as_object().unwrap() {
        cookie[key] = value.clone();
    }
    cookie
}

fn message(cookies: &[Value]) -> Vec<u8> {
    serde_json::to_vec(&json!({ "cookies": cookies })).unwrap()
}

fn one(more: Value) -> Value {
    let cookies = cookies_in(&message(&[listed(more)])).unwrap();
    assert!(!cookies::is_nameless(&cookies[0]));
    set_params(&cookies[0])
}

fn framed(message: &[u8]) -> Vec<u8> {
    let mut framed = Vec::new();
    write_message(&mut framed, message).unwrap();
    framed
}

/// What the extension is told of `message`.
fn passed(pipe: &str, message: &[u8]) -> Reply {
    let mut told = Vec::new();
    pass(&mut Cursor::new(framed(message)), &mut told, pipe).unwrap();
    serde_json::from_slice(&read_message(&mut Cursor::new(told)).unwrap()).unwrap()
}

fn scratch() -> (tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let pipe = pipe_name(dir.path());
    (dir, pipe)
}

fn all_came(cookies: Vec<Cookie>) -> Reply {
    Reply::Copied(Copied {
        came: cookies.len(),
        missed: 0,
    })
}

#[test]
fn a_cookie_of_one_host_and_one_of_a_domain_stay_apart() {
    let host = one(json!({}));
    assert_eq!(host["url"], "https://a.com/");
    assert_eq!(host.get("domain"), None);
    let domain = one(json!({ "domain": ".a.com", "hostOnly": false, "secure": false }));
    assert_eq!(domain["domain"], ".a.com");
    assert_eq!(domain["url"], "http://a.com/");
    assert_eq!(domain["sourceScheme"], "Unset");
}

#[test]
fn an_end_date_a_same_site_and_a_partition_come_along() {
    let plain = one(json!({}));
    for key in ["expires", "sameSite", "partitionKey"] {
        assert_eq!(plain.get(key), None, "{key}");
    }
    assert_eq!(
        one(json!({ "session": false, "expirationDate": 1_900_000_000.5 }))["expires"],
        1_900_000_000.5
    );
    for (chrome, protocol) in [
        ("no_restriction", "None"),
        ("lax", "Lax"),
        ("strict", "Strict"),
    ] {
        assert_eq!(one(json!({ "sameSite": chrome }))["sameSite"], protocol);
    }
    let key = json!({ "topLevelSite": "https://b.com", "hasCrossSiteAncestor": true });
    assert_eq!(one(json!({ "partitionKey": key }))["partitionKey"], key);
}

#[test]
fn a_partition_without_its_site_is_never_a_cookie_of_every_page() {
    let cookies = cookies_in(&message(&[listed(json!({ "partitionKey": {} }))])).unwrap();
    assert!(cookies::is_nameless(&cookies[0]));
}

#[test]
fn one_broken_cookie_refuses_the_whole_message() {
    let mut broken = listed(json!({}));
    broken.as_object_mut().unwrap().remove("domain");
    assert!(cookies_in(&message(&[listed(json!({})), broken])).is_err());
    assert!(cookies_in(b"{\"cookies\":[").is_err());
}

#[test]
fn a_copy_reaches_the_window_and_its_answer_the_extension() {
    let (_dir, pipe) = scratch();
    let mut desk = Desk::open(&pipe).unwrap();
    let window = thread::spawn(move || desk.take(&env::current_exe().unwrap(), all_came));
    let two = message(&[listed(json!({})), listed(json!({ "name": "other" }))]);
    assert_eq!(
        passed(&pipe, &two),
        Reply::Copied(Copied { came: 2, missed: 0 })
    );
    window.join().unwrap().unwrap();
}

#[test]
fn a_program_that_is_not_feresas_is_turned_away() {
    let (dir, pipe) = scratch();
    let other = dir.path().join("feresa.exe");
    fs::write(&other, "another program").unwrap();
    let mut desk = Desk::open(&pipe).unwrap();
    let window = thread::spawn(move || desk.take(&other, |_| panic!("it was let in")));
    let reply = passed(&pipe, &message(&[listed(json!({}))]));
    assert!(matches!(reply, Reply::Refused(_)), "{reply:?}");
    window.join().unwrap().unwrap();
}

#[test]
fn a_cut_off_or_broken_message_changes_nothing_and_the_next_one_works() {
    let (_dir, pipe) = scratch();
    let mut desk = Desk::open(&pipe).unwrap();
    let (tell, came) = channel();
    let window = thread::spawn(move || {
        for _ in 0..3 {
            let _ = desk.take(&env::current_exe().unwrap(), |cookies| {
                tell.send(cookies.len()).unwrap();
                all_came(cookies)
            });
        }
    });
    let good = message(&[listed(json!({}))]);

    // Chrome's side ends early: nothing is passed on at all.
    let mut cut = framed(&good);
    cut.truncate(cut.len() - 1);
    assert!(pass(&mut Cursor::new(cut), &mut Vec::new(), &pipe).is_err());

    // The program ends in the middle of passing it on.
    let sealed = framed(&cookies::seal(&good).unwrap());
    let mut pipe_end = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&pipe)
        .unwrap();
    pipe_end.write_all(&sealed[..sealed.len() - 1]).unwrap();
    drop(pipe_end);

    let broken = passed(&pipe, &good[..good.len() - 2]);
    assert!(matches!(broken, Reply::Refused(_)), "{broken:?}");
    assert_eq!(
        passed(&pipe, &good),
        Reply::Copied(Copied { came: 1, missed: 0 })
    );
    window.join().unwrap();
    assert_eq!(came.iter().collect::<Vec<_>>(), [1]);
}

#[test]
fn a_caller_gone_before_the_window_looks_does_not_block_the_next() {
    let (_dir, pipe) = scratch();
    let mut desk = Desk::open(&pipe).unwrap();
    drop(
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&pipe)
            .unwrap(),
    );
    let me = env::current_exe().unwrap();
    desk.take(&me, |_| panic!("nobody asked")).unwrap();
    let window = thread::spawn(move || desk.take(&me, all_came));
    let reply = passed(&pipe, &message(&[listed(json!({}))]));
    assert_eq!(reply, Reply::Copied(Copied { came: 1, missed: 0 }));
    window.join().unwrap().unwrap();
}

#[test]
fn with_feresa_closed_the_extension_is_told_to_open_it() {
    let (_dir, pipe) = scratch();
    let reply = passed(&pipe, &message(&[]));
    assert_eq!(
        reply,
        Reply::Refused("Open Feresa, then press again.".into())
    );
}

#[test]
fn a_message_longer_than_chrome_sends_is_refused_before_it_is_read() {
    let mut huge = u32::MAX.to_ne_bytes().to_vec();
    huge.push(b'{');
    assert!(read_message(&mut Cursor::new(huge)).is_err());
}

#[test]
fn only_a_start_that_names_an_extension_is_chromes() {
    let args = |all: &[&str]| {
        asked_by(
            all.iter()
                .map(|arg| arg.to_string())
                .collect::<Vec<_>>()
                .into_iter(),
        )
    };
    assert_eq!(args(&["feresa.exe"]), None);
    assert_eq!(args(&["feresa.exe", "--after-update=1"]), None);
    assert_eq!(
        args(&["feresa.exe", EXTENSION, "--parent-window=0"]).as_deref(),
        Some(EXTENSION)
    );
}

#[test]
fn the_folder_holds_an_extension_that_asks_for_this_builds_program() {
    let dir = tempfile::tempdir().unwrap();
    let program = Path::new(r"C:\Feresa\feresa.exe");
    for dev in [false, true] {
        let host = setup::write(dir.path(), program, dev, Ink::White).unwrap();
        let host: Value = serde_json::from_slice(&fs::read(host).unwrap()).unwrap();
        let name = setup::program_name(dev);
        assert_eq!(host["name"], name);
        assert_eq!(host["path"], r"C:\Feresa\feresa.exe");
        assert_eq!(host["allowed_origins"], json!([EXTENSION]));
        let folder = setup::folder(dir.path());
        let popup = fs::read_to_string(folder.join("popup.js")).unwrap();
        assert!(popup.contains(&format!("\"{name}\"")));
        let manifest: Value =
            serde_json::from_slice(&fs::read(folder.join("manifest.json")).unwrap()).unwrap();
        let icons = manifest["icons"].as_object().unwrap().values();
        for icon in icons.chain(
            manifest["action"]["default_icon"]
                .as_object()
                .unwrap()
                .values(),
        ) {
            assert!(folder.join(icon.as_str().unwrap()).exists(), "{icon}");
        }
    }
}

/// Chrome names an extension by its key: the first half of the key's SHA-256, in the letters a to p.
#[test]
fn the_id_is_that_of_the_key_in_the_manifest() {
    use base64::Engine;
    use base64::prelude::BASE64_STANDARD;
    use sha2::{Digest, Sha256};

    let manifest: Value = serde_json::from_str(include_str!("extension/manifest.json")).unwrap();
    let key = BASE64_STANDARD
        .decode(manifest["key"].as_str().unwrap())
        .unwrap();
    let id: String = Sha256::digest(key)[..16]
        .iter()
        .flat_map(|byte| [byte >> 4, byte & 15])
        .map(|half| char::from(b'a' + half))
        .collect();
    assert_eq!(EXTENSION, format!("chrome-extension://{id}/"));
}
