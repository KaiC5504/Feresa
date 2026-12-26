//! What survives the app being closed. A file is written whole beside its place and then
//! renamed into it; one that cannot be read counts as missing.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};
use std::time::{Duration, SystemTime};

use feresa_phone_protocol::{Answer, ChatPage, HomeSession, PushSetup, StartOptions};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::files::{self, SavedFiles};
use crate::log::Unwritten;
use crate::messages::SavedMessage;
use crate::state::{Shared, State};

const PAIRING: &str = "pairing.json";
const HOME: &str = "home.json";
const OUTBOX: &str = "outbox.json";
const PUSH: &str = "push.json";
const LOG: &str = "log.jsonl";
const CHATS: &str = "chats";
const MESSAGES: &str = "messages.json";
/// What a new session can start with.
const START: &str = "start.json";
/// Pictures of messages that are not with the PC yet.
const OUTGOING: &str = "outgoing";
/// Pictures in chats, as the PC sent them.
const PICTURES: &str = "pictures";
const FILES: &str = "files.json";
/// Files on their way in either direction.
pub const MOVING: &str = "moving";
const SAVED_CHATS: usize = 20;
const SAVED_PICTURES: usize = 100;
/// How long a change that can be asked for again waits for more to be written with it.
const SOON: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pairing {
    /// The PC's public key.
    pub pc: String,
    #[serde(default)]
    pub relay: Option<String>,
    #[serde(default)]
    pub addrs: Vec<String>,
    pub name: String,
    #[serde(default)]
    pub laptop: bool,
    /// The devices that told of this one, by their keys; absent when its own code was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<Vec<String>>,
}

#[derive(Default, Serialize, Deserialize)]
pub struct SavedHome {
    pub sessions: Vec<HomeSession>,
    pub seen_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedAnswer {
    pub answer_id: String,
    pub thread_id: String,
    pub item_id: String,
    pub answer: Answer,
    pub at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedPush {
    pub setup: PushSetup,
    /// The PC has it.
    pub confirmed: bool,
}

#[derive(Default)]
pub struct Saved {
    pub pairing: Option<Pairing>,
    pub home: SavedHome,
    pub outbox: Vec<SavedAnswer>,
    pub push: Option<SavedPush>,
    /// With their pictures, unless some could not be read.
    pub messages: Vec<(SavedMessage, Option<Vec<Vec<u8>>>)>,
    pub log: Vec<u8>,
    pub files: SavedFiles,
}

pub fn load(dir: &Path) -> Saved {
    // iOS can end the app halfway through forgetting a pairing.
    if matches!(dir.join(PAIRING).try_exists(), Ok(false)) {
        erase_all_but(dir, &[PUSH, LOG]);
    }
    let files: SavedFiles = read(&dir.join(FILES)).unwrap_or_default();
    files::drop_left(dir, &files);
    let outbox: Vec<Value> = read(&dir.join(OUTBOX)).unwrap_or_default();
    Saved {
        pairing: read(&dir.join(PAIRING)),
        home: read(&dir.join(HOME)).unwrap_or_default(),
        // One by one, so that an answer this version does not know takes no other with it.
        outbox: outbox
            .into_iter()
            .filter_map(|kept| serde_json::from_value(kept).ok())
            .collect(),
        push: read(&dir.join(PUSH)),
        messages: load_messages(dir),
        log: fs::read(dir.join(LOG)).unwrap_or_default(),
        files,
    }
}

fn load_messages(dir: &Path) -> Vec<(SavedMessage, Option<Vec<Vec<u8>>>)> {
    let messages: Vec<Value> = read(&dir.join(MESSAGES)).unwrap_or_default();
    let messages = messages.into_iter();
    messages
        .filter_map(|message| serde_json::from_value(message).ok())
        .map(|message: SavedMessage| {
            let pictures = message.pictures.iter().map(|picture| {
                let bytes = fs::read(outgoing_path(dir, &picture.picture_id)).ok()?;
                (bytes.len() as u64 == picture.size).then_some(bytes)
            });
            let pictures = pictures.collect();
            (message, pictures)
        })
        .collect()
}

fn outgoing_path(dir: &Path, picture_id: &str) -> PathBuf {
    named(&dir.join(OUTGOING), picture_id, "bin")
}

/// Before its message is kept, so that a kept message always has its pictures.
pub fn put_outgoing(dir: &Path, picture_id: &str, bytes: &[u8]) -> std::io::Result<()> {
    fs::create_dir_all(dir.join(OUTGOING))?;
    fs::write(outgoing_path(dir, picture_id), bytes)
}

pub fn load_picture(dir: &Path, picture_id: &str) -> Option<Vec<u8>> {
    fs::read(named(&dir.join(PICTURES), picture_id, "bin")).ok()
}

pub fn put_picture(dir: &Path, picture_id: &str, bytes: &[u8]) {
    let pictures = dir.join(PICTURES);
    let path = named(&pictures, picture_id, "bin");
    let beside = path.with_extension("tmp");
    let _ = fs::create_dir_all(&pictures);
    if fs::write(&beside, bytes).is_ok() {
        let _ = fs::rename(&beside, path);
    }
    keep_the_newest(&pictures, SAVED_PICTURES);
}

/// `false` when it could not be written, as on a full phone.
pub fn put_files(dir: &Path, files: &SavedFiles) -> bool {
    serde_json::to_vec(files).is_ok_and(|bytes| put_bytes(&dir.join(FILES), &bytes))
}

pub fn load_start(dir: &Path) -> Option<StartOptions> {
    read(&dir.join(START))
}

pub fn put_start(dir: &Path, options: &StartOptions) {
    put(&dir.join(START), Some(options));
}

/// Removes everything a pairing left.
pub fn erase(dir: &Path) {
    erase_all_but(dir, &[]);
}

fn erase_all_but(dir: &Path, kept: &[&str]) {
    // The log first: what is left of it once the pairing is gone counts as written since.
    for file in [LOG, PAIRING, HOME, OUTBOX, PUSH, MESSAGES, START, FILES] {
        if !kept.contains(&file) {
            let _ = fs::remove_file(dir.join(file));
        }
    }
    for folder in [CHATS, OUTGOING, PICTURES, MOVING] {
        let _ = fs::remove_dir_all(dir.join(folder));
    }
}

pub fn load_chat(dir: &Path, thread_id: &str) -> Option<ChatPage> {
    let page: ChatPage = read(&chat_path(dir, thread_id))?;
    (page.thread_id == thread_id).then_some(page)
}

fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// Ids come from the PC: one that could leave the folder, or differs from another only by
/// case, goes by its hash.
fn chat_path(dir: &Path, thread_id: &str) -> PathBuf {
    named(&dir.join(CHATS), thread_id, "json")
}

pub fn named(folder: &Path, id: &str, extension: &str) -> PathBuf {
    let plain = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_';
    let name = if (16..=64).contains(&id.len()) && id.bytes().all(plain) {
        id.to_owned()
    } else {
        let hash = Sha256::digest(id);
        let hex: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
        format!("id-{hex}")
    };
    folder.join(format!("{name}.{extension}"))
}

/// What has changed since it was last written.
#[derive(Default)]
pub struct Unsaved {
    /// Everything on disk belongs to a pairing that is over.
    pub forget: bool,
    pub pairing: bool,
    pub home: bool,
    pub outbox: bool,
    pub push: bool,
    pub messages: bool,
    pub log: bool,
    pub files: bool,
    pub chats: Vec<String>,
    /// Must not be lost if iOS ends the app right now.
    pub urgent: bool,
}

impl Unsaved {
    fn any(&self) -> bool {
        self.forget
            || self.pairing
            || self.home
            || self.outbox
            || self.push
            || self.messages
            || self.log
            || self.files
            || !self.chats.is_empty()
    }

    pub fn chat(&mut self, thread_id: &str) {
        if !self.chats.iter().any(|id| id == thread_id) {
            self.chats.push(thread_id.to_owned());
        }
    }
}

/// Runs on a thread of its own until the phone is dropped, and writes what is left first.
pub fn keep_saving(shared: Arc<Shared>, dir: PathBuf) {
    loop {
        {
            let state = shared.lock();
            let state = shared
                .unsaved
                .wait_while(state, |state| !state.over && !state.unsaved.any())
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let _ = shared
                .unsaved
                .wait_timeout_while(state, SOON, |state| !state.over && !state.unsaved.urgent)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        let disk = shared.disk.lock().unwrap_or_else(PoisonError::into_inner);
        let (work, over) = {
            let mut state = shared.lock();
            (Work::take(&mut state, shared.now_ms()), state.over)
        };
        work.write(&dir);
        drop(disk);
        shared.lock().drop_closed_chats();
        if over {
            return;
        }
    }
}

struct Work {
    forget: bool,
    pairing: Option<Option<Pairing>>,
    home: Option<SavedHome>,
    outbox: Option<Vec<SavedAnswer>>,
    push: Option<Option<SavedPush>>,
    messages: Option<Vec<SavedMessage>>,
    log: Option<Unwritten>,
    files: Option<SavedFiles>,
    chats: Vec<(String, Option<ChatPage>)>,
}

impl Work {
    fn take(state: &mut State, now_ms: i64) -> Self {
        let unsaved = std::mem::take(&mut state.unsaved);
        Self {
            forget: unsaved.forget,
            pairing: unsaved.pairing.then(|| state.pairing.clone()),
            home: unsaved.home.then(|| state.home_to_save(now_ms)),
            outbox: unsaved.outbox.then(|| state.outbox_to_save()),
            push: unsaved.push.then(|| state.push_to_save()),
            messages: unsaved.messages.then(|| state.messages_to_save()),
            log: unsaved.log.then(|| state.log_unwritten()),
            files: unsaved.files.then(|| state.files.to_save()),
            chats: unsaved
                .chats
                .into_iter()
                .map(|id| {
                    let page = state.chat_to_save(&id);
                    (id, page)
                })
                .collect(),
        }
    }

    fn write(self, dir: &Path) {
        if self.forget {
            erase(dir);
        }
        if let Some(pairing) = &self.pairing {
            put(&dir.join(PAIRING), pairing.as_ref());
        }
        if let Some(home) = &self.home {
            put(&dir.join(HOME), Some(home));
        }
        if let Some(outbox) = &self.outbox {
            put(&dir.join(OUTBOX), Some(outbox));
        }
        if let Some(push) = &self.push {
            put(&dir.join(PUSH), push.as_ref());
        }
        if let Some(messages) = &self.messages {
            put(&dir.join(MESSAGES), Some(messages));
            drop_sent_pictures(dir, messages);
        }
        if let Some(log) = &self.log {
            write_log(&dir.join(LOG), log);
        }
        if let Some(files) = &self.files {
            // The list on disk may still name what this one no longer does.
            if put_files(dir, files) {
                files::drop_left(dir, files);
            }
        }
        for (id, page) in &self.chats {
            put(&chat_path(dir, id), page.as_ref());
        }
        if !self.chats.is_empty() {
            keep_the_newest(&dir.join(CHATS), SAVED_CHATS);
        }
    }
}

/// A failed write leaves the last whole file in place; the next change writes it again.
fn put<T: Serialize>(path: &Path, value: Option<&T>) {
    let Some(value) = value else {
        let _ = fs::remove_file(path);
        return;
    };
    if let Ok(bytes) = serde_json::to_vec(value) {
        put_bytes(path, &bytes);
    }
}

fn write_log(path: &Path, log: &Unwritten) {
    match log {
        Unwritten::All(bytes) if bytes.is_empty() => {
            let _ = fs::remove_file(path);
        }
        Unwritten::All(bytes) => {
            put_bytes(path, bytes);
        }
        // Opening the file would make one where a log turned off has just removed it.
        Unwritten::More(bytes) if bytes.is_empty() => {}
        Unwritten::More(bytes) => {
            let file = fs::File::options().create(true).append(true).open(path);
            let _ = file.and_then(|mut file| file.write_all(bytes));
        }
    }
}

fn put_bytes(path: &Path, bytes: &[u8]) -> bool {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let beside = path.with_extension("tmp");
    fs::write(&beside, bytes).is_ok() && fs::rename(&beside, path).is_ok()
}

fn drop_sent_pictures(dir: &Path, messages: &[SavedMessage]) {
    let kept: Vec<PathBuf> = messages
        .iter()
        .flat_map(|message| &message.pictures)
        .map(|picture| outgoing_path(dir, &picture.picture_id))
        .collect();
    let Ok(files) = fs::read_dir(dir.join(OUTGOING)) else {
        return;
    };
    for file in files.flatten().map(|file| file.path()) {
        if !kept.contains(&file) {
            let _ = fs::remove_file(file);
        }
    }
}

fn keep_the_newest(folder: &Path, most: usize) {
    let Ok(files) = fs::read_dir(folder) else {
        return;
    };
    let mut files: Vec<(SystemTime, PathBuf)> = files
        .flatten()
        .filter_map(|file| Some((file.metadata().ok()?.modified().ok()?, file.path())))
        .collect();
    files.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    for (_, path) in files.iter().skip(most) {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use feresa_phone_protocol::Mark;

    use super::*;

    fn page(thread_id: &str) -> ChatPage {
        ChatPage {
            thread_id: thread_id.into(),
            session_id: "s".into(),
            title: String::new(),
            project: String::new(),
            mark: Mark::Idle,
            first_item: 0,
            rows: Vec::new(),
            about: None,
            read: None,
        }
    }

    #[test]
    fn an_id_never_leaves_the_folder_or_shares_a_file() {
        let dir = Path::new("base");
        let ids = [
            "../../pairing",
            "..\\up",
            "",
            "con",
            "/etc/x",
            "0193a7f0-aaaa-7bbb-8ccc-0123456789ab",
            "0193A7F0-AAAA-7BBB-8CCC-0123456789AB",
        ];
        let mut paths: Vec<PathBuf> = ids.iter().map(|id| chat_path(dir, id)).collect();
        for path in &paths {
            assert_eq!(path.parent(), Some(dir.join(CHATS).as_path()));
            let name = path.file_name().unwrap().to_str().unwrap();
            assert!(!name.contains(['/', '\\', ':']), "{name}");
        }
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), ids.len());
    }

    #[test]
    fn the_newest_chats_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let start = SystemTime::now() - Duration::from_secs(1000);
        for n in 0..SAVED_CHATS + 3 {
            let id = format!("0193a7f0-0000-7000-8000-{n:012}");
            let path = chat_path(dir.path(), &id);
            put(&path, Some(&page(&id)));
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(start + Duration::from_secs(n as u64))
                .unwrap();
        }
        keep_the_newest(&dir.path().join(CHATS), SAVED_CHATS);
        let kept =
            |n: usize| load_chat(dir.path(), &format!("0193a7f0-0000-7000-8000-{n:012}")).is_some();
        assert!(!kept(0) && !kept(2) && kept(3) && kept(SAVED_CHATS + 2));
    }

    #[test]
    fn a_file_that_makes_no_sense_counts_as_missing() {
        let dir = tempfile::tempdir().unwrap();
        for file in [PAIRING, HOME, OUTBOX, PUSH, MESSAGES] {
            fs::write(dir.path().join(file), b"{\"half").unwrap();
        }
        let saved = load(dir.path());
        assert!(saved.pairing.is_none() && saved.push.is_none());
        assert!(saved.home.sessions.is_empty() && saved.outbox.is_empty());
        assert!(saved.messages.is_empty());
    }
}
