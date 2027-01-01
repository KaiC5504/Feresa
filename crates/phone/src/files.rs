//! Files that go to the PC and that come from it. What moves is kept in a folder of its own until
//! it is whole on the other side, so that it goes on where it was on the next connection.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_phone_protocol::{
    FILE_PART, Failure, FileInfo, LogLevel, MOST_FILES, OfferedFiles, Reply, Request,
};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tokio::time::sleep;
use uuid::Uuid;

use crate::device::Device;
use crate::link::{Link, What};
use crate::saved;
use crate::state::{Shared, State};
use crate::{
    LinkPath, LinkState, NewFile, Phone, PhoneError, Transfer, TransferState, failed, lock,
};

/// What is over stays listed until there are more than these.
const LISTED: usize = 50;
/// Parts on their way at once. On a slow way an answer would wait behind them.
const NEAR_AT_ONCE: usize = 4;
const FAR_AT_ONCE: usize = 1;
const SOON: Duration = Duration::from_secs(1);
/// What iOS and Windows both take in one name.
const LONGEST_NAME: usize = 200;
/// The app's own for files it has yet to hand over, which it empties when it starts.
const BACK: &str = "outgoing";
const UNREADABLE: &str = "They could not be read on your iPhone any more.";

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub id: String,
    pub incoming: bool,
    pub infos: Vec<FileInfo>,
    pub at_ms: i64,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub over: Option<Over>,
    /// The PC knows that all of it is here.
    #[serde(default)]
    pub told: bool,
    /// The names in the app's folder of what came, chosen before the first is put there.
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub fresh: bool,
    /// They are the videos of the message in this chat whose `send_id` is the `id`, and stay on
    /// the phone until the PC has the message too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
    #[serde(skip)]
    moved: u64,
    #[serde(skip)]
    moving: bool,
    /// Every part of it is here.
    #[serde(skip)]
    whole: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Over {
    Done,
    Failed(String),
}

impl Kept {
    fn new(id: String, incoming: bool, infos: Vec<FileInfo>, at_ms: i64) -> Kept {
        Kept {
            id,
            incoming,
            infos,
            at_ms,
            ..Kept::default()
        }
    }

    fn bytes(&self) -> u64 {
        self.infos.iter().map(|info| info.bytes).sum()
    }

    fn view(&self, device: &str) -> Transfer {
        let bytes = self.bytes();
        Transfer {
            id: self.id.clone(),
            device: device.to_owned(),
            incoming: self.incoming,
            first: self
                .infos
                .first()
                .map(|info| info.name.clone())
                .unwrap_or_default(),
            names: self.infos.iter().map(|info| info.name.clone()).collect(),
            count: self.infos.len() as u32,
            bytes,
            moved: match self.over {
                Some(Over::Done) => bytes,
                _ => self.moved.min(bytes),
            },
            at_ms: self.at_ms,
            folder: self.folder.clone(),
            state: match &self.over {
                Some(Over::Done) if self.chat.is_some() => TransferState::Moving,
                Some(Over::Done) => TransferState::Done,
                Some(Over::Failed(why)) => TransferState::Failed { why: why.clone() },
                None if self.moving => TransferState::Moving,
                None => TransferState::Waiting,
            },
            files: match self.over {
                Some(Over::Done) => self.files.clone(),
                _ => Vec::new(),
            },
            notes: self.notes.clone(),
            fresh: self.fresh,
            chat: self.chat.clone(),
        }
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct SavedFiles {
    /// Oldest first.
    pub kept: Vec<Kept>,
    /// Those called off, which the PC may not know yet.
    #[serde(default)]
    pub dropped: Vec<String>,
}

#[derive(Default)]
pub struct Files {
    saved: SavedFiles,
    /// Where what comes from the PC goes.
    pub into: Option<PathBuf>,
    /// The batch the PC has for this phone, as told on this connection.
    offered: Option<String>,
    /// Whether it was told on this connection.
    heard: bool,
}

impl Files {
    pub fn new(mut saved: SavedFiles, dir: &Path) -> Files {
        for kept in saved.kept.iter_mut().filter(|kept| kept.over.is_none()) {
            if kept.incoming && kept.told {
                kept.moved = kept.bytes();
            } else if kept.incoming {
                let has = |at| part_path(dir, &kept.id, at).metadata().ok();
                let has: Vec<Option<u64>> = (0..kept.infos.len())
                    .map(|at| Some(has(at)?.len()))
                    .collect();
                kept.moved = has.iter().flatten().sum();
                let mut both = has.iter().zip(&kept.infos);
                kept.whole = both.all(|(has, info)| *has == Some(info.bytes));
            }
        }
        Files {
            saved,
            ..Files::default()
        }
    }

    pub fn to_save(&self) -> SavedFiles {
        self.saved.clone()
    }

    pub fn views(&self, device: &str) -> Vec<Transfer> {
        let kept = self.saved.kept.iter().rev();
        kept.map(|kept| kept.view(device)).collect()
    }

    /// The pairing is over. Where files go is the phone's own.
    pub fn clear(&mut self) {
        self.saved = SavedFiles::default();
        self.offered = None;
        self.heard = false;
    }

    fn find(&mut self, id: &str) -> Option<&mut Kept> {
        self.saved.kept.iter_mut().find(|kept| kept.id == id)
    }

    /// How a transfer ended, if it has; `None` when there is none.
    pub fn over(&self, id: &str) -> Option<Option<Over>> {
        let kept = self.saved.kept.iter().find(|kept| kept.id == id)?;
        Some(kept.over.clone())
    }

    /// The next one to move in this direction.
    fn next(&self, incoming: bool) -> Option<String> {
        if incoming && self.into.is_none() {
            return None;
        }
        let next = self.saved.kept.iter().find(|kept| {
            kept.incoming == incoming
                && kept.over.is_none()
                && (!incoming
                    || kept.told
                    || kept.whole
                    || self.offered.as_deref() == Some(&*kept.id))
        });
        next.map(|kept| kept.id.clone())
    }

    /// Drops what the PC has called off. One that moves right now hears it as its own answer,
    /// with the reason.
    fn drop_called_off(&mut self) {
        if !self.heard {
            return;
        }
        let offered = self.offered.as_ref();
        self.saved.kept.retain(|kept| {
            !kept.incoming
                || kept.over.is_some()
                || kept.told
                || kept.whole
                || kept.moving
                || offered == Some(&kept.id)
        });
    }

    /// Takes what went well off the list, apart from what the app has yet to take in and the videos
    /// of a message that the PC does not have yet.
    fn clear_done(&mut self) {
        self.saved
            .kept
            .retain(|kept| kept.over != Some(Over::Done) || kept.fresh || kept.chat.is_some());
    }

    /// The oldest of those that are over make room.
    fn trim(&mut self) {
        let over = |kept: &Kept| kept.over.is_some() && !kept.fresh && kept.chat.is_none();
        let mut extra = self.saved.kept.len().saturating_sub(LISTED);
        self.saved.kept.retain(|kept| {
            let goes = extra > 0 && over(kept);
            extra -= usize::from(goes);
            !goes
        });
    }
}

fn folder_of(dir: &Path, id: &str) -> PathBuf {
    saved::named(&dir.join(saved::MOVING), id, "d")
}

fn part_path(dir: &Path, id: &str, at: usize) -> PathBuf {
    folder_of(dir, id).join(at.to_string())
}

/// Deletes the files of transfers that are over or were never kept.
pub fn drop_left(dir: &Path, files: &SavedFiles) {
    let kept: Vec<PathBuf> = files
        .kept
        .iter()
        .filter(|kept| kept.over.is_none() || kept.chat.is_some())
        .map(|kept| folder_of(dir, &kept.id))
        .collect();
    let moving = dir.join(saved::MOVING);
    saved::drop_all_but(&kept, &moving, |folder| fs::remove_dir_all(folder));
}

impl State {
    pub fn files_changed(&mut self) {
        self.files.trim();
        self.news.files = true;
        self.unsaved.files = true;
        self.unsaved.urgent = true;
    }

    /// What the PC has for this phone now.
    pub fn take_offer(&mut self, offer: Option<OfferedFiles>) {
        let now_ms = self.now_ms();
        for id in self.files.saved.dropped.clone() {
            self.tell_dropped(id);
        }
        let files = &mut self.files;
        files.heard = true;
        let offer = offer.filter(|offer| !files.saved.dropped.contains(&offer.batch_id));
        files.offered = offer.as_ref().map(|offer| offer.batch_id.clone());
        files.drop_called_off();
        let Some(OfferedFiles {
            batch_id,
            files: infos,
        }) = offer
        else {
            return self.files_changed();
        };
        match files.find(&batch_id) {
            Some(kept) if kept.over.is_none() => {
                kept.whole &= kept.infos == infos;
                kept.infos = infos;
            }
            // The PC did not hear how it ended.
            Some(kept) => match kept.over {
                Some(Over::Done) => {
                    let files = kept.infos.len() as u32;
                    self.ask(Request::FilesFetched { batch_id, files }, What::Nothing);
                }
                _ => self.call_off(batch_id),
            },
            None => {
                let text = format!("offered {batch_id}, files: {}", infos.len());
                let kept = Kept::new(batch_id, true, infos, now_ms);
                files.saved.kept.push(kept);
                self.note(LogLevel::Info, "files", &text);
            }
        }
        self.files_changed();
    }

    /// The connection went, and with it what the PC said.
    pub fn files_unlinked(&mut self) {
        self.files.offered = None;
        self.files.heard = false;
    }

    /// Has the PC let go of a batch, now or on the next connection.
    fn call_off(&mut self, id: String) {
        if !self.files.saved.dropped.contains(&id) {
            self.files.saved.dropped.push(id.clone());
        }
        self.tell_dropped(id);
    }

    fn tell_dropped(&self, id: String) {
        let batch_id = id.clone();
        self.ask(Request::DropFiles { batch_id }, What::Dropped(id));
    }

    /// The PC knows that it was called off.
    pub fn dropped(&mut self, id: &str) {
        self.files.saved.dropped.retain(|dropped| dropped != id);
        self.files_changed();
    }

    pub fn took_in(&mut self, id: &str) {
        if self.change_transfer(id, |kept| kept.fresh = false) {
            self.files_changed();
        }
    }

    pub fn drop_transfer(&mut self, id: &str) {
        let kept = &mut self.files.saved.kept;
        let Some(at) = kept.iter().position(|kept| kept.id == id) else {
            return;
        };
        if kept.remove(at).over.is_none() {
            self.note(LogLevel::Info, "files", &format!("called off {id}"));
            self.call_off(id.to_owned());
        }
        self.files_changed();
    }

    pub fn clear_done(&mut self) {
        self.files.clear_done();
        self.files_changed();
    }

    /// It stopped moving, for now or for good.
    fn stopped(&mut self, id: &str, why: Option<Stop>) {
        self.change_transfer(id, |kept| kept.moving = false);
        match why {
            Some(Stop::CalledOff) => {
                self.note(
                    LogLevel::Info,
                    "files",
                    &format!("called off by the PC {id}"),
                );
                self.files.saved.kept.retain(|kept| kept.id != id);
            }
            Some(Stop::Failed(why)) if self.files.find(id).is_some() => {
                self.call_off(id.to_owned());
                self.end_transfer(id, Over::Failed(why), |_| ());
                self.settle_videos(id);
            }
            // It may have been called off meanwhile.
            _ => self.files.drop_called_off(),
        }
        self.files_changed();
    }

    /// After a start: the app may have been ended with only one of the two lists saved.
    pub fn match_videos(&mut self) {
        let sent: Vec<String> = self
            .messages
            .iter()
            .filter(|message| !message.saved.videos.is_empty())
            .map(|message| message.saved.send_id.clone())
            .collect();
        let kept = &mut self.files.saved.kept;
        let left = kept.extract_if(.., |kept| kept.chat.is_some() && !sent.contains(&kept.id));
        let left: Vec<String> = left.map(|kept| kept.id).collect();
        for id in left {
            self.call_off(id);
        }
        for id in sent {
            self.settle_videos(&id);
        }
    }

    /// Their message is with the PC.
    pub fn videos_through(&mut self, send_id: &str) {
        let before = self.files.saved.kept.len();
        let theirs = |kept: &Kept| kept.chat.is_some() && kept.id == send_id;
        self.files.saved.kept.retain(|kept| !theirs(kept));
        if self.files.saved.kept.len() != before {
            self.files_changed();
        }
    }

    /// Their message waits for the owner now, so nothing of them moves any more.
    pub fn videos_refused(&mut self, send_id: &str) {
        if matches!(self.files.over(send_id), Some(None | Some(Over::Done))) {
            let why = "The message was not sent.".into();
            self.end_transfer(send_id, Over::Failed(why), |_| ());
        }
    }

    /// Their message goes from here, and the PC keeps nothing of them.
    pub fn let_videos_go(&mut self, send_id: &str) -> Option<Kept> {
        let kept = &mut self.files.saved.kept;
        let at = kept.iter().position(|kept| kept.id == send_id)?;
        let kept = kept.remove(at);
        self.call_off(send_id.to_owned());
        self.files_changed();
        Some(kept)
    }

    /// The message's videos as a device gets them that has none of them yet.
    pub fn videos_anew(&self, send_id: &str) -> Option<Kept> {
        let mut kept = self.files.saved.kept.iter();
        let kept = kept.find(|kept| kept.id == send_id)?;
        let (id, infos) = (kept.id.clone(), kept.infos.clone());
        Some(Kept {
            chat: kept.chat.clone(),
            ..Kept::new(id, false, infos, kept.at_ms)
        })
    }

    pub fn take_over_videos(&mut self, videos: Kept) {
        // Called off when the message left this device before, they would be dropped again.
        self.files.saved.dropped.retain(|id| *id != videos.id);
        self.files.saved.kept.push(videos);
        self.files_changed();
    }

    /// Where they are on the phone, still to be moved out of there with `hand_back`.
    pub fn take_back_videos(&mut self, send_id: &str) -> Vec<NewFile> {
        let kept = self.let_videos_go(send_id);
        let infos = kept.map(|kept| kept.infos).unwrap_or_default();
        let video = |info: FileInfo| NewFile {
            path: String::new(),
            name: info.name,
            modified_ms: info.modified_ms,
        };
        infos.into_iter().map(video).collect()
    }

    /// `false` when the owner has called it off.
    fn change_transfer(&mut self, id: &str, change: impl FnOnce(&mut Kept)) -> bool {
        let Some(kept) = self.files.find(id) else {
            return false;
        };
        change(kept);
        self.news.files = true;
        true
    }

    fn end_transfer(&mut self, id: &str, over: Over, change: impl FnOnce(&mut Kept)) {
        let now_ms = self.now_ms();
        let (level, how) = match over {
            Over::Done => (LogLevel::Info, "done"),
            Over::Failed(_) => (LogLevel::Warn, "failed"),
        };
        let ended = self.change_transfer(id, |kept| {
            kept.moving = false;
            kept.at_ms = now_ms;
            kept.over = Some(over);
            change(kept);
        });
        if ended {
            self.note(level, "files", &format!("{how} {id}"));
            self.files_changed();
        }
    }
}

/// Why moving a transfer stopped before its end.
enum Stop {
    /// The connection went; the next one goes on.
    Lost,
    /// Trying again soon may work.
    Soon,
    /// The owner called it off.
    Gone,
    /// It was called off on the PC.
    CalledOff,
    Failed(String),
}

type Step<T> = Result<T, Stop>;

/// Moves what there is to move in one direction, one transfer at a time, for as long as there is
/// a connection.
pub async fn keep_moving(shared: Arc<Shared>, incoming: bool) {
    loop {
        let (link, id) = shared
            .until(|state| {
                let is_on = matches!(state.link_state, LinkState::Connected { .. });
                let link = state.link.clone().filter(|_| is_on)?;
                Some((link, state.files.next(incoming)?))
            })
            .await;
        let begun = |kept: &mut Kept| kept.moving = true;
        if !shared.with(|state| state.change_transfer(&id, begun)) {
            continue;
        }
        let moving = Moving {
            shared: &shared,
            link: &link,
            id: &id,
            incoming,
        };
        let moved = match incoming {
            true => moving.fetch().await,
            false => moving.send().await,
        };
        let again = matches!(moved, Err(Stop::Lost | Stop::Soon));
        shared.with(|state| state.stopped(&id, moved.err()));
        if again {
            sleep(SOON).await;
        }
    }
}

struct Moving<'a> {
    shared: &'a Arc<Shared>,
    link: &'a Link,
    id: &'a str,
    incoming: bool,
}

/// A reply on its way, and how many bytes of a file it is about.
struct Asked {
    reply: oneshot::Receiver<Reply>,
    bytes: u64,
}

impl Moving<'_> {
    fn ask(&self, request: Request, bytes: u64) -> Asked {
        let (tell, reply) = oneshot::channel();
        self.link.ask(request, What::File(tell));
        Asked { reply, bytes }
    }

    async fn reply(&self, asked: Asked) -> Step<Reply> {
        match asked.reply.await {
            Err(_) => Err(Stop::Lost),
            Ok(Reply::Failed { code, message }) => Err(match code {
                Failure::NotFound if self.incoming => Stop::CalledOff,
                Failure::Unavailable | Failure::NotFound => Stop::Soon,
                Failure::Unsupported => Stop::Failed(self.shared.lock().too_old().to_string()),
                Failure::Other => Stop::Failed(message),
            }),
            Ok(reply) => Ok(reply),
        }
    }

    fn at_once(&self) -> usize {
        match self.link.path() {
            Some((LinkPath::SameNetwork, _)) => NEAR_AT_ONCE,
            _ => FAR_AT_ONCE,
        }
    }

    fn odd(&self) -> Stop {
        Stop::Failed(self.shared.lock().odd().to_string())
    }

    /// The transfer as it is now.
    fn kept(&self) -> Step<Kept> {
        let mut state = self.shared.lock();
        state.files.find(self.id).cloned().ok_or(Stop::Gone)
    }

    fn moved(&self, moved: u64) -> Step<()> {
        let there = self
            .shared
            .with(|state| state.change_transfer(self.id, |kept| kept.moved = moved));
        there.then_some(()).ok_or(Stop::Gone)
    }

    async fn send(&self) -> Step<()> {
        let kept = self.kept()?;
        let files = kept.infos.clone();
        let bring = match kept.chat.clone() {
            Some(thread_id) => Request::BringVideos {
                send_id: self.id.to_owned(),
                thread_id,
                files,
            },
            None => Request::BringFiles {
                batch_id: self.id.to_owned(),
                folder: kept.folder.clone(),
                files,
            },
        };
        let Reply::Held {
            folder,
            bytes: held,
        } = self.reply(self.ask(bring, 0)).await?
        else {
            return Err(self.odd());
        };
        if held.len() != kept.infos.len() {
            return Err(self.odd());
        }
        self.shared.with(|state| {
            state.change_transfer(self.id, |kept| kept.folder = Some(folder));
            state.files_changed();
        });
        let mut moved = held.iter().sum();
        self.moved(moved)?;
        let mut asked = VecDeque::new();
        for (n, (info, held)) in kept.infos.iter().zip(held).enumerate() {
            let path = part_path(&self.shared.dir, self.id, n);
            let mut at = held;
            while at < info.bytes {
                if asked.len() >= self.at_once()
                    && let Some(first) = asked.pop_front()
                {
                    self.count(first, &mut moved).await?;
                }
                let part = read_part(&path, at, info.bytes);
                let part = part.map_err(|_| Stop::Failed(UNREADABLE.into()))?;
                let bytes = part.len() as u64;
                let request = Request::FilePart {
                    batch_id: self.id.to_owned(),
                    file: n as u32,
                    at,
                    data: BASE64.encode(part),
                };
                asked.push_back(self.ask(request, bytes));
                at += bytes;
            }
        }
        while let Some(first) = asked.pop_front() {
            self.count(first, &mut moved).await?;
        }
        let batch_id = self.id.to_owned();
        let placing = self.ask(Request::PlaceFiles { batch_id }, 0);
        let Reply::Placed { placed, notes } = self.reply(placing).await? else {
            return Err(self.odd());
        };
        let missed = kept.chat.is_some() && (placed as usize) < kept.infos.len();
        if placed == 0 || missed {
            return Err(Stop::Failed(notes.join(" ")));
        }
        self.shared.with(|state| {
            state.end_transfer(self.id, Over::Done, |kept| kept.notes = notes);
            state.settle_videos(self.id);
        });
        Ok(())
    }

    async fn count(&self, asked: Asked, moved: &mut u64) -> Step<()> {
        let bytes = asked.bytes;
        self.reply(asked).await?;
        *moved += bytes;
        self.moved(*moved)
    }

    async fn fetch(&self) -> Step<()> {
        if !self.kept()?.told {
            if self.shared.lock().files.offered.as_deref() == Some(self.id) {
                self.fetch_all().await?;
            }
            let batch_id = self.id.to_owned();
            let files = self.kept()?.infos.len() as u32;
            let told = self.ask(Request::FilesFetched { batch_id, files }, 0);
            self.reply(told).await?;
            self.shared.with(|state| {
                state.change_transfer(self.id, |kept| kept.told = true);
                state.files_changed();
            });
        }
        self.land()
    }

    async fn fetch_all(&self) -> Step<()> {
        {
            // What is saved meanwhile may not name this folder yet, and would delete it.
            let _disk = lock(&self.shared.disk);
            let folder = folder_of(&self.shared.dir, self.id);
            fs::create_dir_all(folder).map_err(unwritten)?;
        }
        let mut before = 0;
        let mut n = 0;
        // More files can join them until the PC knows that this phone has them.
        while let Some(info) = self.kept()?.infos.get(n).cloned() {
            self.fetch_file(n, &info, before).await?;
            before += info.bytes;
            n += 1;
        }
        let has_all = |kept: &mut Kept| kept.whole = kept.infos.len() == n;
        self.shared
            .with(|state| state.change_transfer(self.id, has_all));
        Ok(())
    }

    async fn fetch_file(&self, n: usize, info: &FileInfo, before: u64) -> Step<()> {
        let path = part_path(&self.shared.dir, self.id, n);
        let mut file = open_part(&path).map_err(unwritten)?;
        let mut has = file.metadata().map_err(unwritten)?.len();
        if has > info.bytes {
            file.set_len(0).map_err(unwritten)?;
            has = 0;
        }
        self.moved(before + has)?;
        file.seek(SeekFrom::Start(has)).map_err(unwritten)?;
        let mut at = has;
        let mut asked: VecDeque<Asked> = VecDeque::new();
        while has < info.bytes {
            while at < info.bytes && asked.len() < self.at_once() {
                let bytes = (info.bytes - at).min(FILE_PART as u64);
                let request = Request::FetchPart {
                    batch_id: self.id.to_owned(),
                    file: n as u32,
                    at,
                };
                asked.push_back(self.ask(request, bytes));
                at += bytes;
            }
            let Some(first) = asked.pop_front() else {
                break;
            };
            let bytes = first.bytes;
            let Reply::FilePart { data } = self.reply(first).await? else {
                return Err(self.odd());
            };
            let part = BASE64.decode(data).map_err(|_| self.odd())?;
            if part.len() as u64 != bytes {
                return Err(self.odd());
            }
            file.write_all(&part).map_err(unwritten)?;
            has += bytes;
            self.moved(before + has)?;
        }
        Ok(())
    }

    fn land(&self) -> Step<()> {
        // Held so that an unpairing does not delete them halfway.
        let _disk = lock(&self.shared.disk);
        let kept = self.kept()?;
        let into = self.shared.lock().files.into.clone().ok_or(Stop::Soon)?;
        let parts = folder_of(&self.shared.dir, self.id);
        let landed = land(&parts, &into, &kept.infos, kept.files, |names| {
            let files = self.shared.with(|state| {
                state.change_transfer(self.id, |kept| kept.files = names.to_vec());
                state.files.to_save()
            });
            saved::put_files(&self.shared.dir, &files);
        });
        landed.map_err(unwritten)?;
        self.shared.with(|state| {
            state.end_transfer(self.id, Over::Done, |kept| kept.fresh = true);
        });
        Ok(())
    }
}

/// Puts what has come into the app's folder, beside whatever has its name there. `names` are those
/// chosen when the app was ended halfway: a part that is gone has landed under its name. `keep`
/// saves them before anything is put there.
fn land(
    parts: &Path,
    into: &Path,
    infos: &[FileInfo],
    mut names: Vec<String>,
    mut keep: impl FnMut(&[String]),
) -> io::Result<()> {
    fs::create_dir_all(into)?;
    let mut again = names.len() == infos.len();
    if !again {
        names.clear();
        for info in infos {
            let name = free_name(into, &usable_name(&info.name), &names);
            names.push(name);
        }
        keep(&names);
    }
    for (n, info) in infos.iter().enumerate() {
        let part = parts.join(n.to_string());
        if again && !part.try_exists()? {
            continue;
        }
        while !claim(&into.join(&names[n]), again)? {
            names[n] = free_name(into, &usable_name(&info.name), &names);
            again = false;
            keep(&names);
        }
        keep_time(&part, info.modified_ms);
        let to = into.join(&names[n]);
        if let Err(err) = fs::rename(&part, &to) {
            let _ = fs::remove_file(&to);
            return Err(err);
        }
    }
    Ok(())
}

/// Takes a name with an empty file, which nothing else can then take. `again` when that may have
/// been done before.
fn claim(path: &Path, again: bool) -> io::Result<bool> {
    match File::create_new(path) {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == ErrorKind::AlreadyExists => {
            let there = path.symlink_metadata();
            Ok(again && there.is_ok_and(|it| it.is_file() && it.len() == 0))
        }
        Err(err) => Err(err),
    }
}

fn unwritten(err: io::Error) -> Stop {
    Stop::Failed(match err.kind() {
        ErrorKind::StorageFull => "Your iPhone has not enough room for them.".into(),
        _ => format!("They could not be saved on your iPhone: {err}"),
    })
}

/// `folder` is the id of the folder it belongs to, and `folders` those it lies in, from that one on.
pub async fn give_to_page(
    device: &Device,
    path: PathBuf,
    name: &str,
    folder: Option<String>,
    folders: &[String],
) -> Result<String, PhoneError> {
    let file_id = folder.unwrap_or_else(|| Uuid::now_v7().to_string());
    let folders: Vec<String> = folders.iter().map(|one| usable_name(one)).collect();
    let unread = |_| failed(UNREADABLE);
    let bytes = path.metadata().map_err(unread)?.len();
    let mut at = 0;
    loop {
        let part = read_part(&path, at, bytes).map_err(unread)?;
        let next = at + part.len() as u64;
        let request = Request::PageFilePart {
            file_id: file_id.clone(),
            folders: folders.clone(),
            name: usable_name(name),
            at,
            data: BASE64.encode(part),
        };
        device.act(request).await?;
        at = next;
        if at == bytes {
            return Ok(file_id);
        }
    }
}

/// `UnexpectedEof` when the file is shorter than it was.
fn read_part(path: &Path, at: u64, bytes: u64) -> io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(at))?;
    let mut part = vec![0; (bytes - at).min(FILE_PART as u64) as usize];
    file.read_exact(&mut part)?;
    Ok(part)
}

fn open_part(path: &Path) -> io::Result<File> {
    File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
}

/// Renames it, or copies it to another drive.
fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    if fs::rename(from, to).is_err() {
        if let Err(err) = fs::copy(from, to) {
            let _ = fs::remove_file(to);
            return Err(err);
        }
        let _ = fs::remove_file(from);
    }
    Ok(())
}

fn keep_time(path: &Path, modified_ms: Option<u64>) {
    let at = modified_ms.and_then(|ms| UNIX_EPOCH.checked_add(Duration::from_millis(ms)));
    if let Some(at) = at {
        let file = File::options().write(true).open(path);
        let _ = file.and_then(|file| file.set_modified(at));
    }
}

/// A name that stays in its folder and that Windows takes too.
fn usable_name(name: &str) -> String {
    let swap = |c: char| match c {
        c if c.is_control() || r#"/\:*?"<>|"#.contains(c) => '-',
        c => c,
    };
    let name: String = name.chars().map(swap).collect();
    let name = name.trim_end_matches(['.', ' ']).trim_start();
    if name.is_empty() {
        return "File".into();
    }
    if is_taken_by_windows(name) {
        return usable_name(&format!("_{name}"));
    }
    if name.len() <= LONGEST_NAME {
        return name.to_owned();
    }
    let (stem, kind) = match name.rsplit_once('.') {
        Some((stem, kind)) if kind.len() <= 16 => (stem, format!(".{kind}")),
        _ => (name, String::new()),
    };
    let end = stem.floor_char_boundary(LONGEST_NAME - kind.len());
    format!("{}{kind}", &stem[..end])
}

/// Windows opens a device for `nul` and its like, whatever follows the first dot, and `.git` and
/// `git~1` are git's own folder.
fn is_taken_by_windows(name: &str) -> bool {
    let name = name.to_lowercase();
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let port = ["com", "lpt"].iter().find_map(|it| stem.strip_prefix(it));
    port.is_some_and(|port| port.chars().count() == 1 && port.contains(|c: char| c.is_numeric()))
        || ["con", "prn", "aux", "nul", "conin$", "conout$"].contains(&stem)
        || name == ".git"
        || name.starts_with("git~")
}

/// `others` are taken too.
fn free_name(folder: &Path, name: &str, others: &[String]) -> String {
    let numbered = |n: usize| match name.rsplit_once('.') {
        _ if n == 1 => name.to_owned(),
        Some((stem, kind)) if !stem.is_empty() => format!("{stem} ({n}).{kind}"),
        _ => format!("{name} ({n})"),
    };
    (1..)
        .map(numbered)
        .find(|name| {
            let is_it = |other: &String| other.to_lowercase() == name.to_lowercase();
            folder.join(name).symlink_metadata().is_err() && !others.iter().any(is_it)
        })
        .unwrap_or_default()
}

/// Takes in the videos of a message that is about to be kept; answers their names on the PC. With
/// `shared.disk` held.
pub fn take_videos(
    shared: &Shared,
    send_id: &str,
    thread_id: &str,
    videos: Vec<NewFile>,
) -> Result<Vec<String>, PhoneError> {
    if videos.is_empty() {
        return Ok(Vec::new());
    }
    let mut infos = move_in(&shared.dir, send_id, &videos)?;
    let mut names: Vec<String> = Vec::new();
    for info in &mut infos {
        // Of the folder they come from, only the names count.
        info.name = free_name(Path::new(""), &info.name, &names);
        names.push(info.name.clone());
    }
    let mut kept = Kept::new(send_id.to_owned(), false, infos, shared.lock().now_ms());
    kept.chat = Some(thread_id.to_owned());
    list(shared, kept, &videos)?;
    Ok(names)
}

/// With both folders' `Shared::disk` held.
pub fn copy_videos(from: &Path, to: &Path, videos: &Kept) -> io::Result<()> {
    fs::create_dir_all(folder_of(to, &videos.id))?;
    for at in 0..videos.infos.len() {
        fs::copy(
            part_path(from, &videos.id, at),
            part_path(to, &videos.id, at),
        )?;
    }
    Ok(())
}

/// Gives the app the files of a message that was taken back; `videos` are those of
/// `take_back_videos`. With `Shared::disk` held.
pub fn hand_back(dir: &Path, send_id: &str, videos: &mut Vec<NewFile>) {
    let own = folder_of(dir, send_id);
    let back = std::env::temp_dir().join(BACK);
    let _ = fs::create_dir_all(&back);
    let mut n = 0;
    videos.retain_mut(|video| {
        let to = back.join(format!("{send_id}-{n}"));
        let from = own.join(n.to_string());
        n += 1;
        video.path = to.to_string_lossy().into_owned();
        move_file(&from, &to).is_ok()
    });
    let _ = fs::remove_dir_all(own);
}

/// Moves the files to a place of the phone's own, or none of them.
fn move_in(dir: &Path, id: &str, files: &[NewFile]) -> Result<Vec<FileInfo>, PhoneError> {
    let own = folder_of(dir, id);
    let take = || {
        fs::create_dir_all(&own)?;
        let infos = files.iter().enumerate().map(|(n, file)| {
            let to = part_path(dir, id, n);
            move_file(Path::new(&file.path), &to)?;
            Ok(FileInfo {
                name: usable_name(&file.name),
                bytes: to.metadata()?.len(),
                modified_ms: file.modified_ms,
            })
        });
        infos.collect::<io::Result<Vec<_>>>()
    };
    take().map_err(|err| {
        move_out(dir, id, files);
        failed(format!("The files could not be read: {err}"))
    })
}

/// Back to where the app had them, so that it can try again.
fn move_out(dir: &Path, id: &str, files: &[NewFile]) {
    for (n, file) in files.iter().enumerate() {
        let _ = move_file(&part_path(dir, id, n), Path::new(&file.path));
    }
    let _ = fs::remove_dir_all(folder_of(dir, id));
}

/// Lists a transfer whose files were moved in.
fn list(shared: &Shared, kept: Kept, files: &[NewFile]) -> Result<(), PhoneError> {
    let id = kept.id.clone();
    let (count, bytes) = (kept.infos.len(), kept.bytes());
    let text = format!("to send {id}, files: {count}, bytes: {bytes}");
    let listed = shared.with(|state| {
        state.files.saved.kept.push(kept);
        state.note(LogLevel::Info, "files", &text);
        state.files_changed();
        state.files.to_save()
    });
    // The app may be ended at any moment, and has no copy of its own any more.
    if saved::put_files(&shared.dir, &listed) {
        return Ok(());
    }
    shared.with(|state| {
        state.files.saved.kept.retain(|kept| kept.id != id);
        state.files_changed();
    });
    move_out(&shared.dir, &id, files);
    Err(failed("Your iPhone could not save them."))
}

/// Moves the files to a place of the phone's own and lists them.
fn take_in(
    shared: &Shared,
    files: Vec<NewFile>,
    folder: Option<String>,
    id: Option<String>,
) -> Result<String, PhoneError> {
    let id = match id.as_deref().map(Uuid::parse_str) {
        Some(Ok(id)) => id,
        Some(Err(err)) => return Err(failed(err)),
        None => Uuid::now_v7(),
    };
    let id = id.to_string();
    if files.is_empty() || files.len() > MOST_FILES {
        let count = files.len();
        return Err(failed(format!(
            "That is {count} files, and 1 to {MOST_FILES} can go at once."
        )));
    }
    let _disk = lock(&shared.disk);
    {
        let state = shared.lock();
        if state.pairing.is_none() {
            return Err(PhoneError::NotPaired);
        }
        if state.files.saved.kept.iter().any(|kept| kept.id == id) {
            return Ok(id);
        }
    }
    let infos = move_in(&shared.dir, &id, &files)?;
    let mut kept = Kept::new(id.clone(), false, infos, shared.lock().now_ms());
    kept.folder = folder;
    list(shared, kept, &files)?;
    Ok(id)
}

impl Device {
    /// Newest first.
    pub fn transfers(&self) -> Vec<Transfer> {
        let state = self.shared.lock();
        state.files.views(&state.device_id())
    }
}

#[uniffi::export]
impl Phone {
    /// Takes the files in and sends them once those before them are through, into `folder` on the
    /// device or its Downloads; answers the transfer's id. It goes on by itself on every
    /// connection. With an `id`, a UUID, the same files handed over again are sent once.
    pub async fn send_files(
        &self,
        device: Option<String>,
        files: Vec<NewFile>,
        folder: Option<String>,
        id: Option<String>,
    ) -> Result<String, PhoneError> {
        let device = self.all.one(device.as_deref())?;
        let taken = device.attempt(|shared| async move { take_in(&shared, files, folder, id) });
        taken.await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_stays_in_its_folder_and_suits_windows() {
        for (name, usable) in [
            ("IMG_1.HEIC", "IMG_1.HEIC"),
            ("../../up.txt", "..-..-up.txt"),
            ("a/b\\c:d?.pdf", "a-b-c-d-.pdf"),
            ("dots...", "dots"),
            ("..", "File"),
            (" ", "File"),
            ("aux.txt", "_aux.txt"),
            ("COM1", "_COM1"),
            ("console.log", "console.log"),
            (".git", "_.git"),
            ("git~1", "_git~1"),
        ] {
            assert_eq!(usable_name(name), usable);
        }
        let long = usable_name(&format!("{}.jpeg", "ä".repeat(300)));
        assert!(
            long.len() <= LONGEST_NAME && long.ends_with("ä.jpeg"),
            "{long}"
        );
    }

    #[test]
    fn a_taken_name_gets_a_number() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(free_name(dir.path(), "a.b.zip", &[]), "a.b.zip");
        for taken in ["a.b.zip", "a.b (2).zip", ".env"] {
            fs::write(dir.path().join(taken), "x").unwrap();
        }
        assert_eq!(free_name(dir.path(), "a.b.zip", &[]), "a.b (3).zip");
        assert_eq!(free_name(dir.path(), ".env", &[]), ".env (2)");
        let others = ["New.txt".to_owned()];
        assert_eq!(free_name(dir.path(), "new.txt", &others), "new (2).txt");
    }

    const ID: &str = "0193a7f0-aaaa-7bbb-8ccc-0123456789ab";

    fn infos(names: &[&str]) -> Vec<FileInfo> {
        let info = |name: &&str| FileInfo {
            name: (*name).into(),
            bytes: 3,
            modified_ms: None,
        };
        names.iter().map(info).collect()
    }

    #[test]
    fn clearing_takes_only_what_is_done_with() {
        let kept = |id: &str, over, fresh, chat: Option<&str>| Kept {
            over,
            fresh,
            chat: chat.map(Into::into),
            ..Kept::new(id.into(), fresh, infos(&["a"]), 0)
        };
        let mut files = Files::default();
        files.saved.kept = vec![
            kept("done", Some(Over::Done), false, None),
            kept("not taken in", Some(Over::Done), true, None),
            kept("a message's", Some(Over::Done), false, Some("chat")),
            kept("failed", Some(Over::Failed("why".into())), false, None),
            kept("waiting", None, false, None),
        ];
        files.clear_done();
        let left: Vec<&str> = files
            .saved
            .kept
            .iter()
            .map(|kept| kept.id.as_str())
            .collect();
        assert_eq!(left, ["not taken in", "a message's", "failed", "waiting"]);
    }

    #[test]
    fn a_landing_that_was_cut_off_loses_and_replaces_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (parts, into) = (dir.path().join("parts"), dir.path().join("into"));
        fs::create_dir(&parts).unwrap();
        fs::create_dir(&into).unwrap();
        fs::write(into.join("b"), "the owner's").unwrap();
        let infos = infos(&["a", "b", "c", "d"]);
        for (n, text) in ["aaa", "bbb", "ccc", "ddd"].iter().enumerate() {
            fs::write(parts.join(n.to_string()), text).unwrap();
        }
        // Cut off with the first in its place, and the name of the second just taken.
        let names = ["a", "b (2)", "c", "d"].map(String::from).to_vec();
        fs::rename(parts.join("0"), into.join("a")).unwrap();
        fs::write(into.join("b (2)"), "").unwrap();
        // Meanwhile the owner moved the first away, and saved another file as the third.
        fs::rename(into.join("a"), dir.path().join("mine")).unwrap();
        fs::write(into.join("c"), "the owner's too").unwrap();
        let mut kept = names.clone();
        land(&parts, &into, &infos, names, |names| kept = names.to_vec()).unwrap();
        assert_eq!(kept, ["a", "b (2)", "c (2)", "d"]);
        let text = |name: &str| fs::read_to_string(into.join(name)).unwrap();
        assert_eq!(["b", "c"].map(text), ["the owner's", "the owner's too"]);
        assert_eq!(["b (2)", "c (2)", "d"].map(text), ["bbb", "ccc", "ddd"]);
        assert!(!into.join("a").exists(), "it came twice");
        assert_eq!(fs::read_dir(&parts).unwrap().count(), 0);
    }

    #[test]
    fn the_names_are_kept_before_anything_lands() {
        let dir = tempfile::tempdir().unwrap();
        let (parts, into) = (dir.path().join("parts"), dir.path().join("into"));
        fs::create_dir(&parts).unwrap();
        for n in ["0", "1"] {
            fs::write(parts.join(n), "one").unwrap();
        }
        let mut kept = Vec::new();
        let keep = |names: &[String]| {
            assert_eq!(fs::read_dir(&into).unwrap().count(), 0);
            kept = names.to_vec();
        };
        land(&parts, &into, &infos(&["a", "A"]), Vec::new(), keep).unwrap();
        assert_eq!(kept, ["a", "A (2)"]);
        assert_eq!(fs::read_dir(&into).unwrap().count(), 2);
    }

    /// As the app finds them when it starts.
    fn started(dir: &Path, change: impl FnOnce(&mut Kept)) -> Files {
        let mut kept = Kept::new(ID.into(), true, infos(&["a", "b"]), 1);
        change(&mut kept);
        let saved = SavedFiles {
            kept: vec![kept],
            dropped: Vec::new(),
        };
        let bytes = serde_json::to_vec(&saved).unwrap();
        let mut files = Files::new(serde_json::from_slice(&bytes).unwrap(), dir);
        files.into = Some(dir.join("into"));
        files.heard = true;
        files.drop_called_off();
        files
    }

    #[test]
    fn what_the_pc_has_no_more_stays_only_when_all_of_it_is_here() {
        let dir = tempfile::tempdir().unwrap();
        let parts = folder_of(dir.path(), ID);
        fs::create_dir_all(&parts).unwrap();
        // One of them has landed, so its part is gone.
        fs::write(parts.join("1"), "bbb").unwrap();
        let next = |files: Files| files.next(true);
        assert_eq!(next(started(dir.path(), |_| ())), None);
        let told = |kept: &mut Kept| kept.told = true;
        assert_eq!(next(started(dir.path(), told)).as_deref(), Some(ID));
        fs::write(parts.join("0"), "aaa").unwrap();
        assert_eq!(next(started(dir.path(), |_| ())).as_deref(), Some(ID));
        fs::write(parts.join("0"), "a").unwrap();
        assert_eq!(next(started(dir.path(), |_| ())), None);
    }
}
