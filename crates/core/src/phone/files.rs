//! Files between this PC and a phone. The phone does the moving in both directions, a part at a
//! time, so either way goes on where it was after the connection was gone.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_phone_protocol::{
    FILE_PART, FileInfo, MOST_FILES, OfferedFiles, PcFolders, PcPlace, Reply, Request,
};
use feresa_protocol::{
    DeviceId, DevicePlaceKind, FilesSent, FilesSentState, PhoneStatus, RpcError, ThreadId,
};
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;

use super::acts::replied;
use super::answers::refused;
use super::once::once;
use super::{lock, tell, videos};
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

#[derive(Default)]
pub(super) struct Files {
    /// By phone.
    offers: Mutex<HashMap<String, Offer>>,
    offers_changed: watch::Sender<()>,
    /// The one batch each phone is sending.
    arriving: Mutex<HashMap<String, Arc<Arriving>>>,
    /// What the last batch of each phone came to, for one that did not hear it.
    placed: Mutex<HashMap<String, Ended>>,
}

/// The last files the owner sent to a phone.
struct Offer {
    batch: Offered,
    state: FilesSentState,
    told: Instant,
}

impl Offer {
    fn waiting(batch: Offered) -> Offer {
        Offer {
            batch,
            state: FilesSentState::Waiting,
            told: Instant::now(),
        }
    }

    fn is_open(&self) -> bool {
        use FilesSentState::{Sending, Waiting};
        matches!(self.state, Waiting | Sending { .. })
    }
}

/// What the phone is still to fetch, or only the batch with that id.
fn open<'a>(
    offers: &'a mut HashMap<String, Offer>,
    phone: &str,
    batch_id: Option<&str>,
) -> Option<&'a mut Offer> {
    let offer = offers.get_mut(phone).filter(|offer| offer.is_open())?;
    let is_it = batch_id.is_none_or(|id| offer.batch.batch_id == id);
    is_it.then_some(offer)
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
            count: offer.batch.files.len() as u32,
            to: "the Feresa folder".into(),
            whole_project: false,
            state: offer.state.clone(),
        })
    }

    /// What the phone is to fetch.
    pub fn offered(&self, phone: &str) -> Option<OfferedFiles> {
        let mut offers = lock(&self.offers);
        let batch = &open(&mut offers, phone, None)?.batch;
        let files = batch.files.iter().map(|file| FileInfo {
            name: file.name.clone(),
            bytes: file.bytes,
            modified_ms: file.modified_ms,
        });
        Some(OfferedFiles {
            batch_id: batch.batch_id.clone(),
            files: files.collect(),
        })
    }

    pub fn changes(&self) -> watch::Receiver<()> {
        self.offers_changed.subscribe()
    }

    /// The phone's last connection went.
    pub fn left(&self, phone: &str) {
        if let Some(offer) = open(&mut lock(&self.offers), phone, None) {
            offer.state = FilesSentState::Waiting;
        }
    }

    /// Ends the phone's offer, if it still is this one.
    fn end(&self, phone: &str, batch_id: Option<&str>, state: FilesSentState) -> bool {
        let ended = open(&mut lock(&self.offers), phone, batch_id).map(|it| it.state = state);
        ended.is_some()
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

pub(super) fn placing_key(phone: &str, batch_id: &str) -> String {
    format!("{phone}/files/{batch_id}")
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
        offers.insert(phone, Offer::waiting(offered));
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
        match open(&mut lock(&asked.phones.files.offers), &id, None) {
            Some(offer) => prefs::set(db, &key, &offer.batch),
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
        let mut batch = match open(&mut offers, phone, None) {
            Some(offer) if offer.state != FilesSentState::Waiting => {
                let why = format!("Files are on their way to {name} already.");
                return Err(conflict(why));
            }
            Some(offer) => offer.batch.clone(),
            None => Offered {
                batch_id: uuid::Uuid::now_v7().to_string(),
                files: Vec::new(),
            },
        };
        for file in new {
            if batch.files.iter().all(|have| have.path != file.path) {
                batch.files.push(file);
            }
        }
        if batch.files.len() > MOST_FILES {
            return Err(bad_request(format!(
                "That is {} files, and {MOST_FILES} can go at once.",
                batch.files.len()
            )));
        }
        let batch_id = batch.batch_id.clone();
        offers.insert(phone.to_owned(), Offer::waiting(batch));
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
        let mut offers = lock(&files.offers);
        let offer = open(&mut offers, phone, Some(batch_id))?;
        let waits = offer.state == FilesSentState::Waiting;
        waits.then_some(offer.batch.files.len() as u32)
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

/// Does what a phone asks about files; a request that is not one of these comes back. Parts are
/// taken in the order they were sent, each once `before` is over.
pub(super) fn ask(
    core: &Arc<Core>,
    phone: &str,
    request: Request,
    before: &mut Option<oneshot::Receiver<()>>,
) -> Result<BoxFuture<'static, Reply>, Request> {
    let (core, phone) = (core.clone(), phone.to_owned());
    Ok(match request {
        Request::Folders { path } => folders(path).boxed(),
        Request::BringFiles {
            batch_id,
            folder,
            files,
        } => replied(async move { bring(&core, phone, batch_id, To::Folder(folder), files).await }),
        Request::BringVideos {
            send_id,
            thread_id,
            files,
        } => replied(async move {
            let own = videos::folder(&core.config.data_dir, &ThreadId(thread_id), &send_id)?;
            bring(&core, phone, send_id, To::Own(own), files).await
        }),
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
            let key = placing_key(&phone, &batch_id);
            let working = core.clone();
            let placing = async move { place(&working, &phone, batch_id).await };
            once(&core, key, placing).boxed()
        }
        Request::DropFiles { batch_id } => async move {
            let files = &core.phones.files;
            if is_id(&batch_id) {
                if files.let_go(&phone, &batch_id) {
                    let staging = arriving_from(&core, &phone).join(&batch_id);
                    let _ = tokio::fs::remove_dir_all(staging).await;
                } else {
                    // Videos going into place can be deleted only once they are there.
                    let key = placing_key(&phone, &batch_id);
                    let placing = lock(&core.phones.doing).get(&key).cloned();
                    if let Some(placing) = placing {
                        placing.await;
                    }
                }
                videos::let_go(&core, &batch_id).await;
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
        other => return Err(other),
    })
}

async fn folders(path: Option<String>) -> Reply {
    if let Some(path) = &path
        && let Ok(false) = tokio::fs::try_exists(path).await
    {
        return refused(not_found("That folder is not there any more."));
    }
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

/// Where a batch goes.
enum To {
    /// One of the owner's, or Downloads.
    Folder(Option<String>),
    /// One of Feresa's own, which nothing else is put into.
    Own(PathBuf),
}

/// Whether an earlier core has put all of them there.
fn are_there(folder: &Path, files: &[Coming]) -> bool {
    files.iter().all(|file| {
        let about = folder.join(&file.path).symlink_metadata();
        about.is_ok_and(|about| about.is_file() && about.len() == file.bytes)
    })
}

async fn bring(
    core: &Arc<Core>,
    phone: String,
    batch_id: String,
    into: To,
    files: Vec<FileInfo>,
) -> Result<Reply, RpcError> {
    if !is_id(&batch_id) {
        return Err(bad_request("Those files have no id."));
    }
    let coming = files.into_iter().map(|file| Coming {
        path: file.name,
        bytes: file.bytes,
        modified_ms: file.modified_ms,
        replaces: None,
        picked: false,
    });
    let coming: Vec<Coming> = coming.collect();
    if let Some(ended) = lock(&core.phones.files.placed).get(&phone)
        && ended.batch_id == batch_id
    {
        return Ok(Reply::Held {
            folder: ended.folder.clone(),
            bytes: coming.iter().map(|file| file.bytes).collect(),
        });
    }
    let held = |batch: &Arriving| Reply::Held {
        folder: batch.folder(),
        bytes: lock(&batch.held).clone(),
    };
    let known = core.phones.files.arriving(&phone, &batch_id);
    if let Some(batch) = known.filter(|known| known.batch.files == coming) {
        return Ok(held(&batch));
    }
    let downloads = || {
        Some(
            paths::place(DevicePlaceKind::Downloads)?
                .to_str()?
                .to_owned(),
        )
    };
    let (folder, into_own) = match into {
        To::Folder(folder) => (folder.or_else(downloads), None),
        To::Own(own) => (Some(own.display().to_string()), Some(own)),
    };
    let Some(folder) = folder else {
        return Err(bad_request("Pick a folder for them."));
    };
    let batch = Batch {
        called: core.devices.own_name(),
        to: Goal::Folder(folder.clone()),
        files: coming,
    };
    if let Some(own) = into_own.clone() {
        // Before a name is looked up: one from outside could lead anywhere.
        if let Some(why) = batches::refused(&batch, &own) {
            return Err(bad_request(why));
        }
        let files = batch.files.clone();
        if blocking(move || are_there(&own, &files)).await? {
            let bytes = batch.files.iter().map(|file| file.bytes).collect();
            let reply = Reply::Placed {
                placed: batch.files.len() as u32,
                notes: Vec::new(),
            };
            let ended = Ended {
                batch_id,
                folder: folder.clone(),
                reply,
            };
            lock(&core.phones.files.placed).insert(phone, ended);
            return Ok(Reply::Held { folder, bytes });
        }
    }
    let from = arriving_from(core, &phone);
    let (own, files) = (from.join(&batch_id), batch.files.clone());
    let has = blocking(move || held_in(&own, &files)).await?;
    let here = has.iter().sum();
    let landing = match into_own {
        Some(own) => {
            let folder = own.clone();
            on_disk(move || fs::create_dir_all(folder)).await?;
            batches::landing_in(core, &batch, own, here).await
        }
        None => batches::landing(core, &batch, here).await,
    };
    let landing = landing.map_err(bad_request)?;
    let before = lock(&core.phones.files.arriving).get(&phone).cloned();
    let placing = before.filter(|before| before.placing.load(Ordering::Relaxed));
    let placing = placing.map(|before| before.batch_id.clone());
    let id = batch_id.clone();
    let staging = on_disk(move || {
        // Whatever it was sending before is let go of, and with it what had arrived.
        clear(&from, |other| {
            other == id || Some(other) == placing.as_deref()
        });
        Staging::kept(from.join(&id))
    });
    let batch = Arc::new(Arriving {
        batch_id,
        held: Mutex::new(has),
        batch,
        landing,
        staging: staging.await?.into(),
        placing: AtomicBool::new(false),
    });
    let reply = held(&batch);
    lock(&core.phones.files.arriving).insert(phone, batch);
    Ok(reply)
}

pub(super) async fn on_disk<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Result<T, RpcError> {
    blocking(work).await?.map_err(|err| internal(err.into()))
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
    let written = on_disk(move || {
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
    written.await?;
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
    let hashes = on_disk(move || {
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
        Ok(hashes) => hashes,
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
        let mut offers = lock(&files.offers);
        open(&mut offers, phone, Some(batch_id)).and_then(|offer| {
            let files = &offer.batch.files;
            let before: u64 = files.iter().take(file).map(|file| file.bytes).sum();
            Some((files.get(file)?.clone(), before, offer.batch.total()))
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
        let Some(offer) = open(&mut offers, phone, Some(batch_id)) else {
            return gone();
        };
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
    let modified_ms = batches::modified_ms(&about);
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
        let Some(offer) = offers
            .get_mut(phone)
            .filter(|it| it.batch.batch_id == batch_id)
        else {
            return Reply::Done {};
        };
        if matches!(offer.state, FilesSentState::Done { .. }) {
            return Reply::Done {};
        }
        if !offer.is_open() {
            return refused(not_found("Those files were called off."));
        }
        if offer.batch.files.len() != count as usize {
            // It does not know yet that more have joined them.
            return refused(unavailable("There are more files now."));
        }
        offer.state = FilesSentState::Done {
            ended_ms: now_ms(),
            placed: count,
            notes: Vec::new(),
        };
    }
    changed(core, phone).await;
    Reply::Done {}
}
