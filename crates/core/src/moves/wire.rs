//! What two cores say to each other over a link. Each stream carries one thing: an ask, a
//! part of a move followed by its bytes, a command to run (`crate::runs`), or files
//! (`crate::devices::files`). The other side answers on it, saying now and then that it is still
//! working on the answer.
//!
//! Every message goes with the version of the link it is written in. Of another version only a
//! `Hello` and the offer of a newer Feresa (`crate::updates`) are understood, so their JSON must
//! stay readable to every version.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::time::Duration;

use feresa_link::{LINK_VERSION, Stream, frame};
use feresa_protocol::{
    DefaultBranch, DefaultBranchState, DeviceFolders, DeviceKind, GithubRepo, MoveId, SessionId,
    ThreadId,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::{Instant, MissedTickBehavior, interval, timeout};

use super::carried::Hashes;
use super::work::Work;
use crate::check_up::Findings;
use crate::devices::files::{Batch, Compare, Placed};
use crate::phone::Told;
use crate::runs::Run;
use crate::store::moves::MoveState;
use crate::updates::wire::Offer;

/// The most JSON bytes of one message.
const MAX_MESSAGE: u64 = 4 << 20;
/// The most characters of a text of another device that the owner may read.
const MAX_LINE: usize = 300;
/// The most names of files that were left out.
const MAX_LEFT_OUT: usize = 200;
/// The most lines of what a check of a device found.
const MAX_FINDINGS: usize = 60;
/// The most characters of the name of a part or of its move.
const MAX_PART_NAME: usize = 100;
/// How long a part may stand still before it is given up.
pub(crate) const STANDSTILL: Duration = Duration::from_secs(30);
/// How often a device that is still working on its answer says so.
pub(crate) const STILL_WORKING: Duration = Duration::from_secs(3);
const CHUNK: usize = 256 << 10;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ask {
    Hello(Hello),
    Check(Check),
    Prepare(Box<Prepare>),
    Install {
        move_id: MoveId,
    },
    Go {
        move_id: MoveId,
    },
    Cancel {
        move_id: MoveId,
    },
    WhatOf {
        move_id: MoveId,
    },
    Epochs(Vec<(SessionId, u64)>),
    /// Whether a heavy command of the asking device would do well there.
    Room,
    /// What a project there has of some files that git does not carry.
    Compare(Compare),
    /// How the default branch of a project there compares with `origin`'s.
    DefaultBranch {
        called: String,
        project: ProjectMarks,
        /// Bring it up to date first.
        update: bool,
    },
    /// What is in a folder there, or in the owner's Downloads.
    Folders {
        path: Option<String>,
    },
    /// How things stand with the owner's phones.
    Phones(Box<Told>),
    /// Whether the device is ready for work.
    CheckUp,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Hello(Hello),
    Checked(Found),
    Prepared(Prepared),
    Installed {
        left_out: Vec<String>,
        /// How the default branch there compares with `origin`, in sentences for the owner.
        #[serde(default)]
        latest: Option<String>,
    },
    Live,
    Cancelled {
        /// What stays of the move there, in sentences for the owner.
        left: Vec<String>,
    },
    MoveIs(MoveState),
    Epochs(Vec<(SessionId, u64)>),
    Room {
        spare: bool,
    },
    /// Of the files asked about, those that are there.
    Compared(Hashes),
    /// As `Compared`, for a device that has said which keys were picked.
    ComparedAll {
        files: Hashes,
        /// The files git does not carry that the device did not ask about.
        others: Vec<String>,
    },
    DefaultBranch(DefaultBranch),
    /// The project is not there, and would go into this folder.
    NotThere {
        folder: String,
    },
    Folders(DeviceFolders),
    Phones(Box<Told>),
    CheckedUp(Findings),
    /// The bytes of the announced files may follow.
    SendThem,
    Placed(Placed),
    /// Why not, in words for the owner of the device that asked.
    Refused(String),
}

/// What a device says of itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    pub version: u32,
    pub name: String,
    #[serde(default, deserialize_with = "kind_or_default")]
    pub kind: DeviceKind,
    /// When its Feresa was built. One that says so takes newer ones in.
    #[serde(default)]
    pub built_ms: Option<i64>,
    /// Where it can be reached.
    #[serde(default)]
    pub addresses: Vec<SocketAddr>,
}

/// A kind only a later version knows is no reason to understand nothing of its `Hello`.
fn kind_or_default<'de, D: Deserializer<'de>>(kind: D) -> Result<DeviceKind, D::Error> {
    let kind = Value::deserialize(kind)?;
    Ok(serde_json::from_value(kind).unwrap_or_default())
}

/// What tells a project apart on another device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectMarks {
    pub name: String,
    pub path: String,
    pub github: Option<GithubRepo>,
    /// The commits its history starts from.
    pub roots: Vec<String>,
}

/// Asks whether a session could move there, changing nothing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Check {
    /// What the owner of the asking device calls the other one, for its refusals.
    pub called: String,
    pub session_id: SessionId,
    pub epoch: u64,
    pub project: ProjectMarks,
    /// Where the owner wants the project, should it not be there.
    pub folder: Option<String>,
    /// The version of Claude Code that has written the conversations.
    pub claude: String,
    /// The bytes the session's files take.
    pub work_bytes: u64,
    /// And its project's history, which is sent only when the project is not there.
    pub project_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Found {
    /// The project is there and has these commits.
    Here { tips: Vec<String> },
    /// It is not, and would go into this folder.
    Missing { folder: String },
}

/// Announces a move, before any of its parts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Prepare {
    pub move_id: MoveId,
    pub session_id: SessionId,
    pub title: String,
    /// The name of the session's project.
    pub project: String,
    pub called: String,
    /// The session's epoch once it is handed over.
    pub epoch: u64,
    pub marks: ProjectMarks,
    pub folder: Option<String>,
    /// `origin`'s address without a login, and its default branch: for a project sent whole.
    pub origin: Option<String>,
    pub origin_head: Option<String>,
    pub work: Work,
    pub parts: Vec<Announced>,
    pub note: Note,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Announced {
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
}

/// What Claude is told once the session runs there.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Note {
    /// The chat that goes on.
    pub thread_id: Option<ThreadId>,
    pub old_folder: String,
    pub stopped: Vec<String>,
    pub left_out: Vec<String>,
    /// Wholly ignored folders, which stay behind.
    pub folders: Vec<String>,
    pub continue_with: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Prepared {}

/// One file of a move. Its bytes follow it on the stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub move_id: MoveId,
    pub name: String,
    pub bytes: u64,
    /// In hex.
    pub sha256: String,
}

impl Part {
    /// Reads the whole file, so it is not for the async threads.
    pub fn of(move_id: MoveId, name: &str, file: &Path) -> io::Result<Part> {
        let (bytes, sha256) = hash_of(file)?;
        Ok(Part {
            move_id,
            name: name.to_owned(),
            bytes,
            sha256,
        })
    }
}

/// The size of the file and its hash in hex.
pub(crate) fn hash_of(file: &Path) -> io::Result<(u64, String)> {
    let mut file = File::open(file)?;
    let mut hash = Sha256::new();
    let mut bytes = 0;
    let mut chunk = vec![0; CHUNK];
    loop {
        let read = file.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        hash.update(&chunk[..read]);
        bytes += read as u64;
    }
    Ok((bytes, hex(&hash.finalize())))
}

/// Where the parts of an incoming move are kept; `None` for an id no move of ours would have.
pub fn staging(data_dir: &Path, move_id: &MoveId) -> Option<PathBuf> {
    is_plain_name(&move_id.0).then(|| data_dir.join("incoming").join(&move_id.0))
}

/// Whether a file of that name stays in its folder and is a file at all: Windows drops a dot at
/// the end, and opens a device for `nul` and its like, whatever extension follows.
pub(crate) fn is_plain_name(name: &str) -> bool {
    let of_a_device = || {
        let stem = name.split('.').next().unwrap_or_default();
        let stem = stem.to_ascii_lowercase();
        let numbered = |kind| {
            stem.strip_prefix(kind)
                .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
        };
        ["con", "prn", "aux", "nul"].contains(&stem.as_str()) || numbered("com") || numbered("lpt")
    };
    (1..=MAX_PART_NAME).contains(&name.len())
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        && !name.ends_with('.')
        && !of_a_device()
}

/// The first message on a stream.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Opening {
    Ask(Ask),
    Part(Part),
    /// The rest of the stream is the run's own.
    Run(Run),
    /// The answers are `crate::updates::wire::Said`.
    Update(Box<Offer>),
    /// The rest of the stream is the files' own.
    Files(Box<Batch>),
    /// A window there wants to work with the sessions here. Once `Received` is the answer, the
    /// stream carries what a window and its core say to each other, one frame each.
    Window,
    /// A window there wants to show this device's screen. Once `Received` is the answer, the stream
    /// goes to the service with the screen (`feresa_screen`). With `set_up` it only asks here to put
    /// that service in.
    Screen {
        set_up: bool,
    },
}

/// What comes back. Anything but `Working` is the last.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Reply {
    Working,
    Answer(Answer),
    /// The part is here, whole, or all the files are.
    Received,
    /// The service with this device's screen is not here.
    NotSetUp,
}

impl Reply {
    /// What the owner hears when the device called `name` did not answer what it was asked.
    pub(crate) fn refusal(self, name: &str) -> String {
        match self {
            Reply::Answer(Answer::Refused(why)) => why,
            _ => format!("{name} gave an answer that makes no sense."),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Message<T> {
    version: u32,
    said: T,
}

pub(crate) async fn write<T: Serialize>(stream: &mut Stream, said: &T) -> io::Result<()> {
    let message = Message {
        version: LINK_VERSION,
        said,
    };
    frame::write(&mut stream.send, &message).await
}

async fn read(stream: &mut Stream) -> io::Result<Message<Value>> {
    let read = frame::read(&mut (&mut stream.recv).take(MAX_MESSAGE)).await;
    read.map_err(|err: io::Error| cut_short(err.kind(), err))
}

fn understand<T: DeserializeOwned>(said: Value) -> io::Result<T> {
    serde_json::from_value(said).map_err(|err| cut_short(ErrorKind::InvalidData, err))
}

/// An error about a message can quote all of it.
fn cut_short(kind: ErrorKind, err: impl fmt::Display) -> io::Error {
    io::Error::new(kind, one_line(&err.to_string()))
}

/// Reads what stays the same in every version.
pub(crate) async fn read_any<T: DeserializeOwned>(stream: &mut Stream) -> io::Result<T> {
    understand(read(stream).await?.said)
}

/// `None` for something of another version that is not the same in every one.
pub(crate) async fn read_opening(stream: &mut Stream) -> io::Result<Option<Opening>> {
    let Message { version, said } = read(stream).await?;
    if version == LINK_VERSION {
        let mut opening = understand(said)?;
        if let Opening::Ask(Ask::Prepare(prepare)) = &mut opening {
            for text in [
                &mut prepare.title,
                &mut prepare.project,
                &mut prepare.called,
                &mut prepare.note.old_folder,
            ] {
                *text = one_line(text);
            }
            for names in [
                &mut prepare.note.stopped,
                &mut prepare.note.left_out,
                &mut prepare.note.folders,
            ] {
                *names = lines(names);
            }
        }
        if let Opening::Ask(Ask::Check(check)) = &mut opening {
            check.called = one_line(&check.called);
        }
        return Ok(Some(opening));
    }
    let opening = understand(said).ok();
    let in_every = |it: &Opening| matches!(it, Opening::Ask(Ask::Hello(_)) | Opening::Update(_));
    Ok(opening.filter(in_every))
}

/// The next reply of the device called `device`.
pub(crate) async fn read_reply(stream: &mut Stream, device: &str) -> io::Result<Reply> {
    let Message { version, said } = read(stream).await?;
    let reply = understand(said);
    if version != LINK_VERSION && !matches!(reply, Ok(Reply::Answer(Answer::Hello(_)))) {
        let behind = if version < LINK_VERSION {
            device
        } else {
            "this device"
        };
        let why = format!("Update Feresa on {behind} first.");
        return Ok(Reply::Answer(Answer::Refused(why)));
    }
    let mut reply = reply?;
    if let Reply::Answer(answer) = &mut reply {
        match answer {
            Answer::Refused(text)
            | Answer::Checked(Found::Missing { folder: text })
            | Answer::NotThere { folder: text } => *text = one_line(text),
            Answer::Installed { left_out, latest } => {
                *left_out = lines(left_out);
                *latest = latest.as_deref().map(one_line);
            }
            Answer::Cancelled { left } => *left = lines(left),
            Answer::CheckedUp(found) => {
                found.lines.truncate(MAX_FINDINGS);
                for line in &mut found.lines {
                    let more = [&mut line.todo, &mut line.command];
                    let more = more.into_iter().filter_map(Option::as_mut);
                    for text in [&mut line.what, &mut line.says].into_iter().chain(more) {
                        *text = one_line(text);
                    }
                }
            }
            Answer::DefaultBranch(it) => {
                it.branch = it.branch.as_deref().map(one_line);
                it.remote = one_line(&it.remote);
                if let DefaultBranchState::Unchecked { why }
                | DefaultBranchState::Behind {
                    held: Some(why), ..
                } = &mut it.state
                {
                    *why = one_line(why);
                }
            }
            _ => {}
        }
    }
    Ok(reply)
}

fn lines(names: &[String]) -> Vec<String> {
    let names = names.iter().take(MAX_LEFT_OUT);
    names.map(|name| one_line(name)).collect()
}

pub(crate) fn one_line(text: &str) -> String {
    clean(text, MAX_LINE)
}

/// At most `max` characters of a text of another device, on one line.
pub(crate) fn clean(text: &str, max: usize) -> String {
    let breaks = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    let line = text.replace(breaks, " ");
    let cut: String = line.trim().chars().take(max).collect();
    cut.trim_end().to_owned()
}

/// What `work` came to; a time-out is one more way for it to fail.
pub(crate) async fn within<T>(
    limit: Duration,
    work: impl Future<Output = io::Result<T>>,
) -> io::Result<T> {
    timeout(limit, work).await?
}

/// Runs `work` to its end, saying on `stream` now and then that it is still going on.
pub(crate) async fn while_working<T>(stream: &mut Stream, work: impl Future<Output = T>) -> T {
    let mut work = pin!(work);
    let mut working = interval(STILL_WORKING);
    working.set_missed_tick_behavior(MissedTickBehavior::Delay);
    working.reset();
    loop {
        tokio::select! {
            done = &mut work => return done,
            _ = working.tick() => {
                let _ = timeout(STANDSTILL, write(stream, &Reply::Working)).await;
            }
        }
    }
}

/// Why a part did not leave this device whole.
pub(crate) enum NotSent {
    /// The file could not be read.
    Unread(io::Error),
    /// The other device stopped taking it.
    Stopped(io::Error),
}

/// Sends that many bytes of the file, telling `progress` how many are on their way. Answers their
/// hash in hex.
pub(crate) async fn send_file(
    stream: &mut Stream,
    bytes: u64,
    file: &Path,
    progress: impl Fn(u64),
) -> Result<String, NotSent> {
    let opened = file.to_owned();
    let opening = blocking(move || File::open(opened)).await;
    let mut file = opening.map_err(NotSent::Unread)?;
    let mut hash = Sha256::new();
    let mut sent = 0;
    while sent < bytes {
        let want = chunk(bytes - sent);
        let reading = blocking(move || {
            let mut chunk = vec![0; want];
            file.read_exact(&mut chunk)?;
            hash.update(&chunk);
            Ok((file, hash, chunk))
        });
        let chunk;
        (file, hash, chunk) = reading.await.map_err(NotSent::Unread)?;
        let mut left = &chunk[..];
        while !left.is_empty() {
            let written = in_time(stream.send.write(left)).await?;
            if written == 0 {
                return Err(NotSent::Stopped(ErrorKind::WriteZero.into()));
            }
            left = &left[written..];
            sent += written as u64;
            progress(sent);
        }
    }
    in_time(stream.send.flush()).await?;
    Ok(hex(&hash.finalize()))
}

async fn in_time<T>(step: impl Future<Output = io::Result<T>>) -> Result<T, NotSent> {
    within(STANDSTILL, step).await.map_err(NotSent::Stopped)
}

/// Takes in the bytes that follow `part` and keeps them in `staging` under its name, once they
/// are what it says. An earlier part of that name is replaced. `progress` is told how many of its
/// bytes are here.
pub(crate) async fn receive_part(
    from: &mut Stream,
    part: &Part,
    staging: &Path,
    progress: impl Fn(u64),
) -> Result<Arrived, String> {
    if !is_plain_name(&part.name) {
        return Err("A part of the move has a name that cannot be used.".into());
    }
    // No name of a part has a tilde.
    let unfinished = Unfinished(staging.join(format!("{}~{}", part.name, uuid::Uuid::now_v7())));
    receive_file(from, part.bytes, &part.sha256, &unfinished.0, progress).await?;
    Ok(Arrived {
        unfinished,
        path: staging.join(&part.name),
    })
}

/// Takes the next `bytes` into a new file at `path`. One that is not what `sha256` says, or not
/// all there, stays for the caller to delete.
pub(crate) async fn receive_file(
    from: &mut Stream,
    bytes: u64,
    sha256: &str,
    path: &Path,
    progress: impl Fn(u64),
) -> Result<(), String> {
    let arrived = receive_hashed(from, bytes, path, progress).await?;
    if arrived.eq_ignore_ascii_case(sha256) {
        Ok(())
    } else {
        Err("What was sent arrived damaged.".into())
    }
}

/// As `receive_file`, answering the hash of what came in hex.
pub(crate) async fn receive_hashed(
    from: &mut Stream,
    bytes: u64,
    path: &Path,
    progress: impl Fn(u64),
) -> Result<String, String> {
    let arrived = write_down(from, bytes, path, progress).await;
    arrived.map_err(|err| {
        tracing::warn!("a file of {bytes} bytes did not arrive: {err}");
        match err.kind() {
            ErrorKind::StorageFull | ErrorKind::FileTooLarge => {
                "There is not enough room on the other device.".into()
            }
            _ => "What was sent did not arrive.".into(),
        }
    })
}

/// Writes the bytes to a new file at `path` and answers their hash. Says now and then that they
/// keep coming: the sender only sees them leave, and much can be on its way when the last has.
async fn write_down(
    from: &mut Stream,
    bytes: u64,
    path: &Path,
    progress: impl Fn(u64),
) -> io::Result<String> {
    let path = path.to_owned();
    let mut writing = blocking(move || {
        let file = File::create_new(path)?;
        // Takes the room now, so a part there is no room for fails before it is sent.
        file.set_len(bytes)?;
        Ok((file, Sha256::new()))
    })
    .await?;
    let mut missing = bytes;
    let mut last_word = Instant::now();
    while missing > 0 {
        let mut chunk = vec![0; chunk(missing)];
        let mut filled = 0;
        while filled < chunk.len() {
            let read = timeout(STANDSTILL, from.recv.read(&mut chunk[filled..])).await??;
            if read == 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }
            filled += read;
        }
        missing -= filled as u64;
        writing = blocking(move || {
            let (mut file, mut hash) = writing;
            hash.update(&chunk);
            file.write_all(&chunk)?;
            Ok((file, hash))
        })
        .await?;
        progress(bytes - missing);
        if last_word.elapsed() >= STILL_WORKING {
            timeout(STANDSTILL, write(from, &Reply::Working)).await??;
            last_word = Instant::now();
        }
    }
    let (file, hash) = writing;
    // The sender may delete its copy once it hears that this one is here.
    while_working(from, blocking(move || file.sync_all())).await?;
    Ok(hex(&hash.finalize()))
}

/// A part that is here and is what was sent, but not under its name yet.
pub(crate) struct Arrived {
    unfinished: Unfinished,
    path: PathBuf,
}

impl Arrived {
    pub(crate) fn keep(self) -> io::Result<()> {
        fs::rename(&self.unfinished.0, &self.path)
    }
}

/// A file that is deleted again unless it was given its name.
struct Unfinished(PathBuf);

impl Drop for Unfinished {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn chunk(left: u64) -> usize {
    left.min(CHUNK as u64) as usize
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    tokio::task::spawn_blocking(f).await?
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::io::{duplex, split};

    use super::*;

    /// A stream on which the other device has said `message`.
    async fn said(message: Value) -> Stream {
        let (ours, theirs) = duplex(16 << 20);
        let (_, mut send) = split(theirs);
        frame::write(&mut send, &message).await.unwrap();
        let (recv, send) = split(ours);
        Stream {
            send: Box::new(send),
            recv: Box::new(recv),
        }
    }

    #[tokio::test]
    async fn an_error_quotes_little_of_a_message() {
        let long = "x".repeat(1 << 20);
        for message in [
            json!({"version": long, "said": null}),
            json!({"version": LINK_VERSION, "said": {"ask": {"epochs": long}}}),
            json!({"version": LINK_VERSION, "said": {(long.as_str()): 1}}),
        ] {
            let err = read_opening(&mut said(message.clone()).await).await;
            assert!(err.unwrap_err().to_string().len() < 1000);
            let err = read_reply(&mut said(message).await, "Laptop").await;
            assert!(err.unwrap_err().to_string().len() < 1000);
        }
    }

    #[tokio::test]
    async fn what_reaches_the_owner_is_cleaned() {
        let long = format!("Fix\r\nit\u{0}\u{2028} {}", "x".repeat(5000));
        let is_clean = |text: &str| {
            assert!(text.starts_with("Fix  it"), "{text}");
            assert!(!text.contains(['\u{0}', '\n', '\r', '\u{2028}']), "{text}");
            assert!(text.chars().count() <= 300, "{text}");
        };
        let prepare = json!({"ask": {"prepare": {
            "move_id": "m", "session_id": "s", "title": long, "project": long, "called": long,
            "epoch": 1, "marks": {"name": "app", "path": "C:\\app", "github": null, "roots": []},
            "folder": null, "origin": null, "origin_head": null, "parts": [],
            "work": {"branch": "main", "line": "", "head": "", "staged": "", "work": "", "base": null},
            "note": {"thread_id": null, "old_folder": long, "stopped": [long],
                "left_out": vec![long.clone(); 700], "folders": [long], "continue_with": null},
        }}});
        let message = json!({"version": LINK_VERSION, "said": prepare});
        match read_opening(&mut said(message).await).await.unwrap() {
            Some(Opening::Ask(Ask::Prepare(prepare))) => {
                is_clean(&prepare.title);
                is_clean(&prepare.project);
                is_clean(&prepare.called);
                is_clean(&prepare.note.old_folder);
                is_clean(&prepare.note.stopped[0]);
                is_clean(&prepare.note.folders[0]);
                assert_eq!(prepare.note.left_out.len(), 200);
            }
            other => panic!("{other:?}"),
        }

        let answer = json!({"answer": {"installed": {
            "left_out": vec![long.clone(); 700], "latest": long,
        }}});
        let message = json!({"version": LINK_VERSION, "said": answer});
        match read_reply(&mut said(message).await, "Laptop")
            .await
            .unwrap()
        {
            Reply::Answer(Answer::Installed { left_out, latest }) => {
                is_clean(&latest.unwrap());
                assert_eq!(left_out.len(), 200);
                left_out.iter().for_each(|name| is_clean(name));
            }
            other => panic!("{other:?}"),
        }

        let message = json!({"version": LINK_VERSION, "said": {"answer": {"refused": long}}});
        match read_reply(&mut said(message).await, "Laptop")
            .await
            .unwrap()
        {
            Reply::Answer(Answer::Refused(why)) => is_clean(&why),
            other => panic!("{other:?}"),
        }
    }
}
