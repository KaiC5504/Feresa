//! Files between this PC and a phone. The phone does the moving in both directions, a part at a
//! time, so either way goes on where it was after the connection was gone.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_phone_protocol::{
    FILE_PART, FileInfo, MOST_FILES, OfferedFiles, PcFolders, PcPlace, Reply, Request,
};
use feresa_protocol::{
    DeviceId, DevicePlaceKind, FilesSent, FilesSentState, PhoneStatus, RpcError,
};
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;

use super::answers::refused;
use super::once::once;
use super::{lock, tell};
use crate::Core;
use crate::devices::files::{self as batches, Batch, Coming, Goal, Landing, Staging};
use crate::meanwhile::{Moment, reached};
use crate::moves::wire::{Answer, hash_of};
use crate::paths;
use crate::router::{bad_request, blocking, conflict, internal, not_found, unavailable};
use crate::store::{is_id, now_ms, prefs};

/// How often the windows hear how much a phone has.
const TOLD_EVERY: Duration = Duration::from_millis(500);
/// A phone that is connected and has not begun by then is not looking.
const LOOKS_WITHIN: Duration = Duration::from_secs(5);
const KEPT: &str = "phone.files.";
/// In the data folder: what phones are sending, by phone and batch. It outlives this core, so
/// that a phone goes on where it was.
const ARRIVING: &str = "files-from-phones";
/// So much of a file at a time is surely on the disk, also when the power goes.
const SURE: u64 = 64 * FILE_PART as u64;

pub(super) struct Files {
    /// By phone.
    offers: Mutex<HashMap<String, Offer>>,
    offers_changed: watch::Sender<()>,
    /// The one batch each phone is sending.
    arriving: Mutex<HashMap<String, Arc<Arriving>>>,
    /// What the last batch of each phone came to, for one that did not hear it.
    placed: Mutex<HashMap<String, Ended>>,
}

impl Default for Files {
    fn default() -> Files {
        Files {
            offers: Mutex::default(),
            offers_changed: watch::Sender::new(()),
            arriving: Mutex::default(),
            placed: Mutex::default(),
        }
    }
}

/// The last files the owner sent to a phone.
struct Offer {
    batch_id: String,
    /// `None` once it is over.
    open: Option<Offered>,
    count: u32,
    state: FilesSentState,
    told: Instant,
}

#[derive(Clone, Serialize, Deserialize)]
struct Offered {
    batch_id: String,
    files: Vec<OfferedFile>,
}

#[derive(Clone, Serialize, Deserialize)]
struct OfferedFile {
    path: String,
    name: String,
    bytes: u64,
    modified_ms: Option<u64>,
}

impl Offered {
    fn total(&self) -> u64 {
        self.files.iter().map(|file| file.bytes).sum()
    }
}

struct Ended {
    batch_id: String,
    folder: String,
    reply: Reply,
}

struct Arriving {
    batch_id: String,
    batch: Batch,
    landing: Landing,
    staging: Arc<Staging>,
    /// How much of each file is here.
    held: Mutex<Vec<u64>>,
    /// They are going into place, which nothing stops.
    placing: AtomicBool,
}

impl Arriving {
    fn folder(&self) -> String {
        self.landing.folder.display().to_string()
    }
}

impl Files {
    pub fn shown(&self, phone: &str) -> Option<FilesSent> {
        let offers = lock(&self.offers);
        let offer = offers.get(phone)?;
        Some(FilesSent {
            count: offer.count,
            to: "the Feresa folder".into(),
            whole_project: false,
            state: offer.state.clone(),
        })
    }

    /// What the phone is to fetch.
    pub fn offered(&self, phone: &str) -> Option<OfferedFiles> {
        let offers = lock(&self.offers);
        let open = offers.get(phone)?.open.as_ref()?;
        let files = open.files.iter().map(|file| FileInfo {
            name: file.name.clone(),
            bytes: file.bytes,
            modified_ms: file.modified_ms,
        });
        Some(OfferedFiles {
            batch_id: open.batch_id.clone(),
            files: files.collect(),
        })
    }

    pub fn changes(&self) -> watch::Receiver<()> {
        self.offers_changed.subscribe()
    }

    /// The phone's last connection went.
    pub fn left(&self, phone: &str) {
        if let Some(offer) = lock(&self.offers).get_mut(phone)
            && offer.open.is_some()
        {
            offer.state = FilesSentState::Waiting;
        }
    }

    /// Ends the phone's offer, if it still is this one.
    fn end(&self, phone: &str, batch_id: Option<&str>, state: FilesSentState) -> bool {
        let mut offers = lock(&self.offers);
        let Some(offer) = offers.get_mut(phone) else {
            return false;
        };
        let is_it = |open: &mut Offered| batch_id.is_none_or(|id| open.batch_id == id);
        if offer.open.take_if(is_it).is_none() {
            return false;
        }
        offer.state = state;
        true
    }

    fn arriving(&self, phone: &str, batch_id: &str) -> Option<Arc<Arriving>> {
        let arriving = lock(&self.arriving);
        let batch = arriving.get(phone)?;
        (batch.batch_id == batch_id).then(|| batch.clone())
    }

    /// The phone called off what it was sending. `false` when that is going into place.
    pub(super) fn let_go(&self, phone: &str, batch_id: &str) -> bool {
        let mut arriving = lock(&self.arriving);
        match arriving.get(phone) {
            Some(batch) if batch.batch_id != batch_id => true,
            Some(batch) if batch.placing.load(Ordering::Relaxed) => false,
            _ => {
                arriving.remove(phone);
                true
            }
        }
    }
}

fn arriving_from(core: &Core, phone: &str) -> PathBuf {
    core.config.data_dir.join(ARRIVING).join(phone)
}

/// Deletes what is in a folder, apart from what `stays`.
fn clear(folder: &Path, stays: impl Fn(&str) -> bool) {
    let Ok(inside) = fs::read_dir(folder) else {
        return;
    };
    for one in inside.flatten() {
        if !one.file_name().to_str().is_some_and(&stays)
            && let Err(err) = fs::remove_dir_all(one.path())
        {
            tracing::warn!("cannot delete files a phone sent: {err}");
        }
    }
}

/// How much of each file an earlier connection, or an earlier core, left here.
fn held_in(folder: &Path, files: &[Coming]) -> Vec<u64> {
    let length = |(at, file): (usize, &Coming)| {
        let has = folder
            .join(at.to_string())
            .metadata()
            .map_or(0, |about| about.len());
        if has > file.bytes { 0 } else { has }
    };
    let mut held: Vec<u64> = files.iter().enumerate().map(length).collect();
    // The last one was being written, and its end may be missing after a power cut.
    if let Some(last) = held.iter_mut().rfind(|has| **has > 0) {
        *last -= *last % SURE;
    }
    held
}

/// Reads what waited for phones when the core last ran.
pub(super) async fn load(core: &Arc<Core>, phones: Vec<String>) -> anyhow::Result<()> {
    let (from, known) = (core.config.data_dir.join(ARRIVING), phones.clone());
    let clearing = move || clear(&from, |phone| known.iter().any(|known| known == phone));
    tokio::task::spawn_blocking(clearing).await?;
    let read = move |db: &mut _| {
        let kept = phones.into_iter().filter_map(|phone| {
            let kept = prefs::get::<Offered>(db, &format!("{KEPT}{phone}")).transpose()?;
            Some(kept.map(|offered| (phone, offered)))
        });
        kept.collect::<anyhow::Result<Vec<_>>>()
    };
    let kept = core.store.call(read).await?;
    let mut offers = lock(&core.phones.files.offers);
    for (phone, offered) in kept {
        let offer = Offer {
            batch_id: offered.batch_id.clone(),
            count: offered.files.len() as u32,
            open: Some(offered),
            state: FilesSentState::Waiting,
            told: Instant::now(),
        };
        offers.insert(phone, offer);
    }
    Ok(())
}

/// Tells the phone and the windows, and keeps for the next start what still waits.
async fn changed(core: &Arc<Core>, phone: &str) -> PhoneStatus {
    core.phones.files.offers_changed.send_replace(());
    let (asked, id) = (core.clone(), phone.to_owned());
    let kept = core.store.call(move |db| {
        // As it is by now, as another change may have got here first.
        let key = format!("{KEPT}{id}");
        let offers = lock(&asked.phones.files.offers);
        match offers.get(&id).and_then(|offer| offer.open.as_ref()) {
            Some(open) => prefs::set(db, &key, open),
            None => prefs::remove(db, &key),
        }
    });
    if let Err(err) = kept.await {
        tracing::error!("cannot keep which files wait for a phone: {err:#}");
    }
    core.phones.announce(core).await
}

/// The phone was removed.
pub(super) async fn forget(core: &Arc<Core>, phone: &str) {
    let files = &core.phones.files;
    lock(&files.offers).remove(phone);
    lock(&files.arriving).remove(phone);
    lock(&files.placed).remove(phone);
    let from = arriving_from(core, phone);
    let _ = tokio::task::spawn_blocking(move || clear(&from, |_| false)).await;
    changed(core, phone).await;
}

/// Has files ready for a phone.
pub(crate) async fn send(
    core: &Arc<Core>,
    phone: &str,
    paths: Vec<String>,
) -> Result<PhoneStatus, RpcError> {
    let name = {
        let mut state = core.phones.lock();
        let known = state.paired(phone);
        let known = known.ok_or_else(|| not_found("That iPhone is not paired any more."))?;
        known.phone.name.clone()
    };
    if paths.is_empty() {
        return Err(bad_request("Pick a file to send."));
    }
    let looking = move || {
        let looked = paths.into_iter().map(|path| {
            let coming = batches::look_at(&path)?;
            Ok(OfferedFile {
                path,
                name: coming.path,
                bytes: coming.bytes,
                modified_ms: coming.modified_ms,
            })
        });
        looked.collect::<Result<Vec<_>, String>>()
    };
    let new = blocking(looking).await?.map_err(bad_request)?;
    let batch_id = {
        let mut offers = lock(&core.phones.files.offers);
        let before = offers.get(phone).and_then(|offer| {
            let is_moving = matches!(offer.state, FilesSentState::Sending { .. });
            Some((offer.open.clone()?, is_moving))
        });
        let mut open = match before {
            Some((_, true)) => {
                let why = format!("Files are on their way to {name} already.");
                return Err(conflict(why));
            }
            Some((open, false)) => open,
            None => Offered {
                batch_id: uuid::Uuid::now_v7().to_string(),
                files: Vec::new(),
            },
        };
        for file in new {
            if open.files.iter().all(|have| have.path != file.path) {
                open.files.push(file);
            }
        }
        if open.files.len() > MOST_FILES {
            return Err(bad_request(format!(
                "That is {} files, and {MOST_FILES} can go at once.",
                open.files.len()
            )));
        }
        let batch_id = open.batch_id.clone();
        let offer = Offer {
            batch_id: batch_id.clone(),
            count: open.files.len() as u32,
            open: Some(open),
            state: FilesSentState::Waiting,
            told: Instant::now(),
        };
        offers.insert(phone.to_owned(), offer);
        batch_id
    };
    let status = changed(core, phone).await;
    let (telling, phone) = (core.clone(), phone.to_owned());
    core.phones
        .spawn(async move { say_they_wait(&telling, &phone, &batch_id).await });
    Ok(status)
}

/// Notifies the owner on a phone that does not begin by itself.
async fn say_they_wait(core: &Arc<Core>, phone: &str, batch_id: &str) {
    let files = &core.phones.files;
    let waiting = || {
        let offers = lock(&files.offers);
        let offer = offers.get(phone)?;
        let open = offer.open.as_ref()?;
        let waits = open.batch_id == batch_id && offer.state == FilesSentState::Waiting;
        waits.then_some(offer.count)
    };
    if core.phones.is_connected(phone) {
        let mut changes = files.changes();
        let begun = async { while waiting().is_some() && changes.changed().await.is_ok() {} };
        let _ = tokio::time::timeout(LOOKS_WITHIN, begun).await;
    }
    if let Some(count) = waiting() {
        tell::files_wait(core, phone, count).await;
    }
}

pub(crate) async fn stop(core: &Arc<Core>, phone: &str) -> PhoneStatus {
    if core.phones.files.end(phone, None, FilesSentState::Stopped) {
        return changed(core, phone).await;
    }
    core.phones.status()
}

/// Does what a phone asks about files; `None` for a request that is not one of these. Parts are
/// taken in the order they were sent, each once `before` is over.
pub(super) fn ask(
    core: &Arc<Core>,
    phone: &str,
    request: Request,
    before: &mut Option<oneshot::Receiver<()>>,
) -> Option<BoxFuture<'static, Reply>> {
    let (core, phone) = (core.clone(), phone.to_owned());
    Some(match request {
        Request::Folders { path } => folders(path).boxed(),
        Request::BringFiles {
            batch_id,
            folder,
            files,
        } => async move { bring(&core, phone, batch_id, folder, files).await }.boxed(),
        Request::FilePart {
            batch_id,
            file,
            at,
            data,
        } => {
            let (done, next) = oneshot::channel::<()>();
            let before = before.replace(next);
            async move {
                if let Some(before) = before {
                    let _ = before.await;
                }
                let taken = take_part(&core, &phone, &batch_id, file as usize, at, data).await;
                drop(done);
                taken.map_or_else(refused, |()| Reply::Done {})
            }
            .boxed()
        }
        Request::PlaceFiles { batch_id } => {
            let key = format!("{phone}/files/{batch_id}");
            let working = core.clone();
            let placing = async move { place(&working, &phone, batch_id).await };
            once(&core, key, placing).boxed()
        }
        Request::DropFiles { batch_id } => async move {
            let files = &core.phones.files;
            if is_id(&batch_id) && files.let_go(&phone, &batch_id) {
                let staging = arriving_from(&core, &phone).join(&batch_id);
                let _ = tokio::fs::remove_dir_all(staging).await;
            }
            let why = "It was stopped on the iPhone.".into();
            if files.end(&phone, Some(&batch_id), FilesSentState::Failed { why }) {
                changed(&core, &phone).await;
            }
            Reply::Done {}
        }
        .boxed(),
        Request::FetchPart { batch_id, file, at } => {
            async move { give_part(&core, &phone, &batch_id, file as usize, at).await }.boxed()
        }
        Request::FilesFetched { batch_id, files } => {
            async move { fetched(&core, &phone, &batch_id, files).await }.boxed()
        }
        _ => return None,
    })
}

async fn folders(path: Option<String>) -> Reply {
    match batches::folders_here(path).await {
        Answer::Folders(here) => Reply::Folders(PcFolders {
            path: here.path,
            folders: here.folders,
            places: here
                .places
                .into_iter()
                .map(|place| PcPlace {
                    name: match place.kind {
                        DevicePlaceKind::Home => "Home",
                        DevicePlaceKind::Desktop => "Desktop",
                        DevicePlaceKind::Documents => "Documents",
                        DevicePlaceKind::Downloads => "Downloads",
                    }
                    .into(),
                    path: place.path,
                })
                .collect(),
            drives: here.drives,
        }),
        Answer::Refused(why) => refused(bad_request(why)),
        _ => refused(bad_request("That folder could not be opened.")),
    }
}

async fn bring(
    core: &Arc<Core>,
    phone: String,
    batch_id: String,
    folder: Option<String>,
    files: Vec<FileInfo>,
) -> Reply {
    if !is_id(&batch_id) {
        return refused(bad_request("Those files have no id."));
    }
    let coming = files.into_iter().map(|file| Coming {
        path: file.name,
        bytes: file.bytes,
        modified_ms: file.modified_ms,
        replaces: None,
    });
    let coming: Vec<Coming> = coming.collect();
    if let Some(ended) = lock(&core.phones.files.placed).get(&phone)
        && ended.batch_id == batch_id
    {
        return Reply::Held {
            folder: ended.folder.clone(),
            bytes: coming.iter().map(|file| file.bytes).collect(),
        };
    }
    let held = |batch: &Arriving| Reply::Held {
        folder: batch.folder(),
        bytes: lock(&batch.held).clone(),
    };
    let known = core.phones.files.arriving(&phone, &batch_id);
    if let Some(batch) = known.filter(|known| known.batch.files == coming) {
        return held(&batch);
    }
    let downloads = || paths::place(DevicePlaceKind::Downloads);
    let Some(folder) = folder.or_else(|| downloads()?.to_str().map(Into::into)) else {
        return refused(bad_request("Pick a folder for them."));
    };
    let batch = Batch {
        called: core.devices.own_name(),
        to: Goal::Folder(folder),
        files: coming,
    };
    let from = arriving_from(core, &phone);
    let (own, files) = (from.join(&batch_id), batch.files.clone());
    let has = match blocking(move || held_in(&own, &files)).await {
        Ok(has) => has,
        Err(err) => return refused(err),
    };
    let landing = match batches::landing(core, &batch, has.iter().sum()).await {
        Ok(landing) => landing,
        Err(why) => return refused(bad_request(why)),
    };
    let before = lock(&core.phones.files.arriving).get(&phone).cloned();
    let placing = before.filter(|before| before.placing.load(Ordering::Relaxed));
    let placing = placing.map(|before| before.batch_id.clone());
    let id = batch_id.clone();
    let staging = blocking(move || {
        // Whatever it was sending before is let go of, and with it what had arrived.
        clear(&from, |other| {
            other == id || Some(other) == placing.as_deref()
        });
        Staging::kept(from.join(&id))
    });
    let staging = match staging.await {
        Ok(Ok(made)) => made,
        Ok(Err(err)) => return refused(internal(err.into())),
        Err(err) => return refused(err),
    };
    let batch = Arc::new(Arriving {
        batch_id,
        held: Mutex::new(has),
        batch,
        landing,
        staging: staging.into(),
        placing: AtomicBool::new(false),
    });
    let reply = held(&batch);
    lock(&core.phones.files.arriving).insert(phone, batch);
    reply
}

async fn take_part(
    core: &Core,
    phone: &str,
    batch_id: &str,
    file: usize,
    at: u64,
    data: String,
) -> Result<(), RpcError> {
    let batch = core.phones.files.arriving(phone, batch_id);
    let batch = batch.ok_or_else(|| not_found("Those files were not announced."))?;
    let part = BASE64.decode(data).ok();
    let part = part.filter(|part| (1..=FILE_PART).contains(&part.len()));
    let part = part.ok_or_else(|| bad_request("That is not a part of a file."))?;
    let bytes = batch.batch.files.get(file).map(|file| file.bytes);
    let end = at.checked_add(part.len() as u64);
    let Some((end, bytes)) = end.zip(bytes).filter(|(end, bytes)| end <= bytes) else {
        return Err(bad_request("That is not a part of a file."));
    };
    if lock(&batch.held)[file] != at {
        return Err(unavailable("A part of a file is missing."));
    }
    let writing = batch.clone();
    let written = blocking(move || {
        let path = writing.staging.file(file);
        let mut to = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)?;
        to.seek(SeekFrom::Start(at))?;
        to.write_all(&part)?;
        if end == bytes || end / SURE > at / SURE {
            to.sync_data()?;
        }
        Ok(())
    });
    let written: io::Result<()> = written.await?;
    written.map_err(|err| internal(err.into()))?;
    let mut held = lock(&batch.held);
    held[file] = held[file].max(end);
    Ok(())
}

pub(super) async fn place(core: &Arc<Core>, phone: &str, batch_id: String) -> Reply {
    let files = &core.phones.files;
    if let Some(ended) = lock(&files.placed).get(phone)
        && ended.batch_id == batch_id
    {
        return ended.reply.clone();
    }
    let Some(arriving) = files.arriving(phone, &batch_id) else {
        return refused(not_found("Those files were not announced."));
    };
    let sizes = arriving.batch.files.iter().map(|file| file.bytes);
    if !sizes.eq(lock(&arriving.held).iter().copied()) {
        return refused(unavailable("A part of a file is missing."));
    }
    let reading = arriving.clone();
    let hashes = blocking(move || {
        let hashes = reading.batch.files.iter().enumerate().map(|(at, file)| {
            let staged = reading.staging.file(at);
            if file.bytes == 0 {
                File::create(&staged)?;
            }
            Ok(hash_of(&staged)?.1)
        });
        hashes.collect::<io::Result<Vec<String>>>()
    });
    let hashes = match hashes.await {
        Ok(Ok(hashes)) => hashes,
        Ok(Err(err)) => return refused(internal(err.into())),
        Err(err) => return refused(err),
    };
    reached(Moment::Placing).await;
    let is_it = |arriving: &HashMap<String, Arc<Arriving>>, it: &Arc<Arriving>| {
        arriving.get(phone).is_some_and(|now| Arc::ptr_eq(now, it))
    };
    {
        let now = lock(&files.arriving);
        if !is_it(&now, &arriving) {
            return refused(not_found("Those files were called off."));
        }
        arriving.placing.store(true, Ordering::Relaxed);
    }
    reached(Moment::Placing).await;
    let from = DeviceId(phone.to_owned());
    let batch = arriving.batch.clone();
    let landing = arriving.landing.clone();
    let staging = arriving.staging.clone();
    let said = batches::place_all(core.clone(), from, batch, landing, staging, hashes).await;
    let reply = Reply::Placed {
        placed: said.placed.len() as u32,
        notes: batches::notes("this PC", &said),
    };
    let ended = Ended {
        batch_id,
        folder: arriving.folder(),
        reply: reply.clone(),
    };
    lock(&files.placed).insert(phone.to_owned(), ended);
    {
        let mut now = lock(&files.arriving);
        if is_it(&now, &arriving) {
            now.remove(phone);
        }
    }
    let staging = arriving_from(core, phone).join(&arriving.batch_id);
    if let Err(err) = tokio::fs::remove_dir_all(staging).await {
        tracing::warn!("cannot delete files a phone sent: {err}");
    }
    reply
}

async fn give_part(core: &Arc<Core>, phone: &str, batch_id: &str, file: usize, at: u64) -> Reply {
    let files = &core.phones.files;
    let gone = || refused(not_found("Those files are not for this iPhone any more."));
    let asked = {
        let offers = lock(&files.offers);
        let open = offers.get(phone).and_then(|offer| offer.open.as_ref());
        open.filter(|open| open.batch_id == batch_id)
            .and_then(|open| Some((open.files.get(file)?.clone(), open)))
            .map(|(asked, open)| {
                let before: u64 = open.files[..file].iter().map(|file| file.bytes).sum();
                (asked, before, open.total())
            })
    };
    let Some((asked, before, total)) = asked else {
        return gone();
    };
    let name = asked.name.clone();
    let part = match blocking(move || read_part(&asked, at)).await {
        Ok(Ok(part)) => part,
        Ok(Err(err)) => {
            let why = match err.kind() {
                ErrorKind::NotFound => format!("{name} is not there any more."),
                ErrorKind::InvalidData => {
                    format!("{name} changed while it was being sent. Try again.")
                }
                _ => {
                    tracing::warn!("cannot read a file for a phone: {err}");
                    format!("{name} could not be read.")
                }
            };
            let failed = FilesSentState::Failed { why: why.clone() };
            if files.end(phone, Some(batch_id), failed) {
                changed(core, phone).await;
            }
            return refused(bad_request(why));
        }
        Err(err) => return refused(err),
    };
    let now = before + at + part.len() as u64;
    let tell = {
        let mut offers = lock(&files.offers);
        match offers.get_mut(phone) {
            Some(offer)
                if offer
                    .open
                    .as_ref()
                    .is_some_and(|it| it.batch_id == batch_id) =>
            {
                let (sent, begins) = match offer.state {
                    FilesSentState::Sending { sent, .. } => (sent.max(now), false),
                    _ => (now, true),
                };
                offer.state = FilesSentState::Sending { sent, total };
                let tell = begins || offer.told.elapsed() >= TOLD_EVERY;
                if tell {
                    offer.told = Instant::now();
                }
                begins.then(|| files.offers_changed.send_replace(()));
                tell
            }
            _ => return gone(),
        }
    };
    if tell {
        core.phones.announce(core).await;
    }
    Reply::FilePart {
        data: BASE64.encode(part),
    }
}

/// `InvalidData` is a file that is not as it was when it was offered.
fn read_part(asked: &OfferedFile, at: u64) -> io::Result<Vec<u8>> {
    let mut file = File::open(Path::new(&asked.path))?;
    let about = file.metadata()?;
    let modified = about.modified().ok();
    let since = modified.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    let modified_ms = since.and_then(|it| u64::try_from(it.as_millis()).ok());
    if about.len() != asked.bytes || modified_ms != asked.modified_ms || at > asked.bytes {
        return Err(ErrorKind::InvalidData.into());
    }
    file.seek(SeekFrom::Start(at))?;
    let mut part = Vec::new();
    file.take(FILE_PART as u64).read_to_end(&mut part)?;
    Ok(part)
}

async fn fetched(core: &Arc<Core>, phone: &str, batch_id: &str, count: u32) -> Reply {
    {
        let mut offers = lock(&core.phones.files.offers);
        // One an earlier core knew: it is over, and was not called off as far as is known.
        let Some(offer) = offers.get_mut(phone).filter(|it| it.batch_id == batch_id) else {
            return Reply::Done {};
        };
        match &offer.open {
            Some(open) if open.files.len() != count as usize => {
                // It does not know yet that more have joined them.
                return refused(unavailable("There are more files now."));
            }
            Some(_) => {}
            None if matches!(offer.state, FilesSentState::Done { .. }) => return Reply::Done {},
            None => return refused(not_found("Those files were called off.")),
        }
        offer.open = None;
        offer.state = FilesSentState::Done {
            ended_ms: now_ms(),
            placed: count,
            notes: Vec::new(),
        };
    }
    changed(core, phone).await;
    Reply::Done {}
}
