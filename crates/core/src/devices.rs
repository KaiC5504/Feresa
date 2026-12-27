//! The owner's other devices: pairing with them, which are online, and carrying what this one
//! and they say to each other.
//!
//! What is known of them changes only under the database lock, where the windows are told too, so
//! they hear of changes in the order they happened.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use feresa_link::{Incoming, LINK_VERSION, Link, LinkEvent, PeerId, Stream};
use feresa_protocol::{
    Device, DeviceId, DeviceKind, Devices as DeviceList, FilesSent, FoundDevice, OnDevicesChanged,
    Pairing as PairingShown, RpcError,
};
use rusqlite::Connection;
use tokio::sync::{Semaphore, mpsc, oneshot, watch};
use tokio::task::JoinSet;
use tokio::time::timeout;
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

use crate::moves::wire::{self, Answer, Ask, Hello, NotSent, Opening, Part, Reply};
use crate::router::{Router, bad_request, conflict, internal, not_found};
use crate::runs::{self, Run};
use crate::store::devices::{self as store, PairedDevice};
use crate::store::moves;
use crate::store::{now_ms, prefs};
use crate::{Core, moves as moving, updates};

pub(crate) mod files;
mod pairing;
pub(crate) mod screen;
pub(crate) mod versions;
pub(crate) mod window;

use pairing::{Pairing, asked_to_pair};
pub(crate) use pairing::{confirm_digits, pick, pick_address, start_pairing, stop_pairing};
pub use screen::{ScreenPart, SystemScreen};
use versions::Versions;

const KEY_FILE: &str = "device.key";
const NAME: &str = "device.name";
const RUNS_FOLDER: &str = "device.runs_folder";
const RUNS_LEFT: &str = "device.runs_left";
/// The most characters of a device's name.
const MAX_NAME: usize = 60;
/// The most addresses kept for a device.
const MAX_ADDRESSES: usize = 8;

/// How long a device may say nothing before it counts as out of reach.
pub(crate) const SILENCE: Duration = Duration::from_secs(10);
/// The longest wait for an answer from a device that keeps saying it is working on it.
const LONGEST_ANSWER: Duration = Duration::from_secs(15 * 60);
const OPENING_THE_LINK: Duration = Duration::from_secs(10);
/// A little over what the link itself allows.
const CLOSING_THE_LINK: Duration = Duration::from_millis(3500);
/// How long a stop waits for what is being done for other devices.
const FINISHING: Duration = Duration::from_secs(10);
/// The most streams of other devices served at the same time.
const SERVED: usize = 32;

pub struct Devices {
    kind: DeviceKind,
    state: Mutex<State>,
    /// Held while the link is being opened, so there is never a second one.
    opening: tokio::sync::Mutex<()>,
    serving: Arc<Semaphore>,
    pub(crate) files: files::Files,
    /// Screens that are shown here, or on another device, through this core.
    screens: AtomicU32,
    /// What a window of another device asks through.
    router: OnceLock<Arc<Router>>,
}

#[derive(Default)]
struct State {
    name: String,
    link: Option<Arc<dyn Link>>,
    /// True once the core is stopping: no link opens any more, and no task starts.
    closing: watch::Sender<bool>,
    /// What is being done for other devices, which a stop lets finish.
    serving: JoinSet<()>,
    /// Everything else, which ends with the link.
    minding: JoinSet<()>,
    /// As the database has them.
    paired: Vec<PairedDevice>,
    /// They could be read. Until then none may be told that it is not paired.
    is_read: bool,
    online: HashSet<DeviceId>,
    found: Vec<FoundDevice>,
    pairing: Option<Pairing>,
    versions: Versions,
    /// The latest batch of files to each device.
    files: HashMap<DeviceId, FilesSent>,
    /// Where commands of other devices run here.
    runs_folder: PathBuf,
    /// Where they ran before, for as long as Feresa's files may still be there.
    runs_left: Vec<PathBuf>,
    /// Numbers the presses of Pair a device, and the tries.
    count: u64,
}

/// The device did not answer: it is off, asleep, not paired any more, or makes no sense.
#[derive(Debug)]
pub struct Unreachable(io::Error);

impl fmt::Display for Unreachable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the device did not answer: {}", self.0)
    }
}

impl std::error::Error for Unreachable {}

impl State {
    fn is_closing(&self) -> bool {
        *self.closing.borrow()
    }

    fn serve(&mut self, work: impl Future<Output = ()> + Send + 'static) {
        if !self.is_closing() {
            while self.serving.try_join_next().is_some() {}
            self.serving.spawn(work);
        }
    }

    fn mind(&mut self, work: impl Future<Output = ()> + Send + 'static) {
        if !self.is_closing() {
            while self.minding.try_join_next().is_some() {}
            self.minding.spawn(work);
        }
    }

    fn link(&self) -> io::Result<Arc<dyn Link>> {
        let none = || io::Error::new(ErrorKind::NotConnected, "the link is not open");
        self.link.clone().ok_or_else(none)
    }

    fn named(&self, id: &DeviceId) -> &str {
        let known = self.paired.iter().find(|it| it.id == *id);
        known.map_or("The other device", |it| &it.name)
    }

    fn set_paired(&self) {
        let peers = self.paired.iter().filter_map(|device| {
            let id = peer(&device.id).ok()?;
            Some((id, device.addresses.clone()))
        });
        if let Some(link) = self.link.as_ref().filter(|_| self.is_read) {
            link.set_paired(peers.collect());
        }
    }

    fn reload(&mut self, db: &Connection) -> anyhow::Result<()> {
        let paired = store::list(db)?;
        let reached = |all: &[PairedDevice]| -> Vec<_> {
            let reached = all.iter().map(|it| (it.id.clone(), it.addresses.clone()));
            reached.collect()
        };
        let moved = reached(&paired) != reached(&self.paired);
        self.paired = paired;
        let was_read = std::mem::replace(&mut self.is_read, true);
        if moved || !was_read {
            self.set_paired();
        }
        Ok(())
    }
}

impl Devices {
    /// A list that cannot be read is logged: the core runs without other devices.
    /// `runs_folder` is where other devices' commands run until the owner picks a folder.
    pub(crate) fn load(
        db: &Connection,
        kind: DeviceKind,
        built_ms: Option<i64>,
        runs_folder: PathBuf,
    ) -> Devices {
        let known = || {
            let paired = store::list(db)?;
            let versions = Versions::load(db, &paired)?;
            let picked = (prefs::get(db, RUNS_FOLDER)?, prefs::get(db, RUNS_LEFT)?);
            anyhow::Ok((prefs::get(db, NAME)?, paired, versions, picked))
        };
        let known = known();
        let is_read = known.is_ok();
        let (name, paired, mut versions, picked) = known.unwrap_or_else(|err| {
            tracing::error!("cannot read the paired devices: {err:#}");
            (None, Vec::new(), Versions::default(), (None, None))
        });
        versions.own = built_ms;
        Devices {
            kind,
            state: Mutex::new(State {
                name: name.unwrap_or_else(name_of_this_computer),
                paired,
                is_read,
                versions,
                runs_folder: picked.0.unwrap_or(runs_folder),
                runs_left: picked.1.unwrap_or_default(),
                ..State::default()
            }),
            opening: tokio::sync::Mutex::default(),
            serving: Arc::new(Semaphore::new(SERVED)),
            files: files::Files::default(),
            screens: AtomicU32::new(0),
            router: OnceLock::new(),
        }
    }

    /// Opens the link, in the background, if this device has ever paired.
    pub(crate) fn start(core: &Arc<Core>, router: Arc<Router>) {
        let _ = core.devices.router.set(router);
        files::remove_unfinished(&core.config.data_dir);
        let opening = core.clone();
        core.devices.state().serve(async move {
            if let Err(err) = open_link(&opening, false).await {
                tracing::error!("the link to other devices did not open: {err:#}");
            }
        });
    }

    /// Returns once the core is stopping.
    async fn closing(&self) {
        let mut closing = self.state().closing.subscribe();
        let _ = closing.wait_for(|closing| *closing).await;
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn list(&self) -> DeviceList {
        self.listed(&self.state())
    }

    pub(crate) fn runs_folder(&self) -> PathBuf {
        self.state().runs_folder.clone()
    }

    pub(crate) fn runs_left(&self) -> Vec<PathBuf> {
        self.state().runs_left.clone()
    }

    fn listed(&self, state: &State) -> DeviceList {
        let addresses = state.link.as_ref().map(|it| it.addresses());
        DeviceList {
            id: state.link.as_ref().map(|it| device_id(it.id())),
            name: state.name.clone(),
            kind: self.kind,
            linked: state.link.is_some(),
            built_ms: state.versions.own,
            runs_folder: Some(state.runs_folder.display().to_string()),
            addresses: addresses
                .unwrap_or_default()
                .iter()
                .map(ToString::to_string)
                .collect(),
            devices: state.paired.iter().map(|it| shown(state, it)).collect(),
            pairing: state.pairing.as_ref().map(|pairing| PairingShown {
                until_ms: pairing.until_ms,
                found: state.found.clone(),
                confirm: pairing.confirm.clone(),
                failed: pairing.failed.clone(),
            }),
        }
    }

    /// The paired device the owner calls that, as in "the laptop"; `None` also when two are
    /// called it.
    pub fn by_name(&self, name: &str) -> Option<Device> {
        let plain = |name: &str| {
            let name = name.trim().to_lowercase();
            name.strip_prefix("the ").unwrap_or(&name).trim().to_owned()
        };
        let state = self.state();
        let mut called = state
            .paired
            .iter()
            .filter(|it| plain(&it.name) == plain(name));
        match (called.next(), called.next()) {
            (Some(one), None) => Some(shown(&state, one)),
            _ => None,
        }
    }

    /// Fails once the device has said nothing for ten seconds. One that is still working on its
    /// answer says so meanwhile, and is waited for.
    pub async fn ask(&self, to: &DeviceId, ask: Ask) -> Result<Answer, Unreachable> {
        let asking = async {
            let mut stream = self.open(to, &Opening::Ask(ask)).await?;
            loop {
                match self.reply(&mut stream, to, SILENCE).await? {
                    Reply::Working => {}
                    Reply::Answer(answer) => return Ok(answer),
                    Reply::Received | Reply::NotSetUp => {
                        return Err(ErrorKind::InvalidData.into());
                    }
                }
            }
        };
        let answer = timeout(LONGEST_ANSWER, asking).await;
        answer
            .unwrap_or_else(|_| Err(ErrorKind::TimedOut.into()))
            .map_err(Unreachable)
    }

    /// Sends one file of a move, telling `progress` how many of its bytes are on their way.
    /// Returns once the other device has all of it; fails after 30 s without progress. The error
    /// is a sentence for the owner.
    pub async fn send_part(
        &self,
        to: &DeviceId,
        part: Part,
        file: &Path,
        progress: impl Fn(u64),
    ) -> anyhow::Result<()> {
        let sending = async {
            let mut stream = self.open(to, &Opening::Part(part.clone())).await?;
            let sent = match wire::send_file(&mut stream, part.bytes, file, progress).await {
                Err(NotSent::Unread(err)) => {
                    tracing::error!("cannot read a file to send: {err}");
                    return Ok(Some("A file of the move could not be read.".into()));
                }
                Err(NotSent::Stopped(err)) if err.kind() == ErrorKind::TimedOut => {
                    return Err(err);
                }
                sent => sent.is_ok(),
            };
            loop {
                // One that refuses a part stops reading it, and its answer says why.
                match (sent, self.reply(&mut stream, to, wire::STANDSTILL).await?) {
                    (_, Reply::Working) => {}
                    (_, Reply::Answer(Answer::Refused(why))) => return Ok(Some(why)),
                    (true, Reply::Received) => return Ok(None),
                    _ => return Err(ErrorKind::InvalidData.into()),
                }
            }
        };
        let why_not: io::Result<Option<String>> = sending.await;
        match why_not {
            Ok(None) => Ok(()),
            Ok(Some(why)) => anyhow::bail!(why),
            Err(err) => {
                let name = self.state().named(to).to_owned();
                tracing::warn!("sending {} to {name} failed: {err}", part.name);
                anyhow::bail!("{name} stopped answering.")
            }
        }
    }

    /// Opens a stream to the device and says `opening` on it.
    pub(crate) async fn open(&self, to: &DeviceId, opening: &Opening) -> io::Result<Stream> {
        let link = self.state().link()?;
        let to = peer(to)?;
        timeout(SILENCE, async {
            let mut stream = link.open(to).await?;
            wire::write(&mut stream, opening).await?;
            Ok(stream)
        })
        .await?
    }

    /// A stream for one command that the device is to run.
    pub(crate) async fn open_run(&self, to: &DeviceId, run: Run) -> io::Result<Stream> {
        self.open(to, &Opening::Run(run)).await
    }

    pub(crate) fn screens_shown(&self) -> u32 {
        self.screens.load(Ordering::SeqCst)
    }

    /// What the owner calls the device.
    pub(crate) fn name_of(&self, id: &DeviceId) -> String {
        self.state().named(id).to_owned()
    }

    pub(crate) fn paired(&self, id: &DeviceId) -> Result<Device, RpcError> {
        let state = self.state();
        let known = state.paired.iter().find(|it| it.id == *id);
        known
            .map(|it| shown(&state, it))
            .ok_or_else(|| not_found("That device is not paired."))
    }

    /// `None` while the link is not open.
    pub(crate) fn own_id(&self) -> Option<DeviceId> {
        let link = self.state().link.clone()?;
        Some(device_id(link.id()))
    }

    pub(crate) fn own_name(&self) -> String {
        self.state().name.clone()
    }

    pub(crate) fn is_laptop(&self) -> bool {
        self.kind == DeviceKind::Laptop
    }

    pub(crate) fn is_paired(&self, id: &DeviceId) -> bool {
        self.state().paired.iter().any(|it| it.id == *id)
    }

    async fn reply(
        &self,
        stream: &mut Stream,
        from: &DeviceId,
        within: Duration,
    ) -> io::Result<Reply> {
        let name = self.state().named(from).to_owned();
        timeout(within, wire::read_reply(stream, &name)).await?
    }

    fn hello(&self) -> Hello {
        let built_ms = self.own_version();
        let state = self.state();
        Hello {
            version: LINK_VERSION,
            name: state.name.clone(),
            kind: self.kind,
            built_ms,
            addresses: state
                .link
                .as_ref()
                .map(|it| it.addresses())
                .unwrap_or_default(),
        }
    }

    /// Ends the pairing and the link, and lets what is being done for other devices finish for up
    /// to ten seconds. No task of it runs once this returns; a write to the database or to a file
    /// that one had begun may still be finishing.
    pub(crate) async fn close(core: &Arc<Core>) {
        let (link, serving, minding) = {
            let mut state = core.devices.state();
            state.closing.send_replace(true);
            state.pairing = None;
            (
                state.link.take(),
                std::mem::take(&mut state.serving),
                std::mem::take(&mut state.minding),
            )
        };
        let ending = async {
            end(minding, Duration::ZERO).await;
            if let Some(link) = link {
                Devices::unlink(core, link).await;
            }
        };
        let finishing = async {
            if !end(serving, FINISHING).await {
                tracing::warn!("ended what was being done for another device");
            }
        };
        tokio::join!(ending, finishing);
    }

    async fn unlink(core: &Arc<Core>, link: Arc<dyn Link>) {
        // Closing tells this side nothing of the others, and "last seen" is now.
        let seen = change(core, |db, state| {
            for id in std::mem::take(&mut state.online) {
                store::seen(db, &id, &[], now_ms())?;
            }
            Ok(())
        });
        if let Err(err) = seen.await {
            tracing::warn!("cannot save when the other devices were seen: {err:#}");
        }
        if timeout(CLOSING_THE_LINK, link.close()).await.is_err() {
            tracing::warn!("the link to other devices did not close in time");
        }
    }
}

/// Waits that long for the tasks and then ends them; `false` when it had to.
async fn end(mut tasks: JoinSet<()>, within: Duration) -> bool {
    let all = async { while tasks.join_next().await.is_some() {} };
    let finished = timeout(within, all).await.is_ok();
    tasks.shutdown().await;
    finished
}

fn shown(state: &State, device: &PairedDevice) -> Device {
    let online = state.online.contains(&device.id);
    Device {
        id: device.id.clone(),
        name: device.name.clone(),
        kind: device.kind,
        online,
        last_seen_ms: device.last_seen_ms.filter(|_| !online),
        built_ms: state.versions.of(&device.id),
        update: state.versions.update_of(device, online),
        files: state.files.get(&device.id).cloned(),
    }
}

fn peer(id: &DeviceId) -> io::Result<PeerId> {
    let id = id.0.parse();
    id.map_err(|err| io::Error::new(ErrorKind::InvalidInput, err))
}

fn device_id(peer: PeerId) -> DeviceId {
    DeviceId(peer.to_string())
}

/// A name as it is shown and kept; `None` when nothing is left of it.
fn clean_name(name: &str) -> Option<String> {
    let name = wire::clean(name, MAX_NAME);
    (!name.is_empty()).then_some(name)
}

fn name_or_id(name: &str, id: PeerId) -> String {
    clean_name(name).unwrap_or_else(|| id.to_string()[..8].to_owned())
}

fn name_of_this_computer() -> String {
    let name = std::env::var("COMPUTERNAME").ok();
    name.and_then(|it| clean_name(&it))
        .unwrap_or_else(|| "Windows PC".into())
}

/// A laptop is what has a battery.
pub(crate) fn kind_of_this_device() -> DeviceKind {
    const NO_BATTERY: u8 = 128;
    const UNKNOWN: u8 = 255;
    let mut power = SYSTEM_POWER_STATUS::default();
    // SAFETY: `power` is the struct the call fills in.
    let known = unsafe { GetSystemPowerStatus(&mut power) } != 0;
    if known && power.BatteryFlag != UNKNOWN && power.BatteryFlag & NO_BATTERY == 0 {
        DeviceKind::Laptop
    } else {
        DeviceKind::Desktop
    }
}

/// Runs `f` under the database lock, then tells the windows if what they show is different and
/// the link if other devices are to be reached. A failure undoes nothing of what `f` did to the
/// state, so they are told then too.
async fn change<T: Send + 'static>(
    core: &Arc<Core>,
    f: impl FnOnce(&mut Connection, &mut State) -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    let shared = core.clone();
    core.commit(move |db, out| {
        let devices = &shared.devices;
        let mut state = devices.state();
        let before = devices.listed(&state);
        let done = f(db, &mut state);
        let reloaded = state.reload(db);
        let now = devices.listed(&state);
        if now != before {
            out.broadcast::<OnDevicesChanged>(&now);
        }
        Ok(done.and_then(|value| reloaded.map(|()| value)))
    })
    .await
    .flatten()
}

/// As `change`, where nothing waits for the outcome.
async fn note(
    core: &Arc<Core>,
    f: impl FnOnce(&mut Connection, &mut State) -> anyhow::Result<()> + Send + 'static,
) {
    if let Err(err) = change(core, f).await {
        tracing::error!("cannot save a change of the paired devices: {err:#}");
    }
}

/// This device's secret key, made now with `make`; `None` when there is none.
fn device_key(data_dir: &Path, make: bool) -> anyhow::Result<Option<[u8; 32]>> {
    let path = data_dir.join(KEY_FILE);
    match fs::read(&path) {
        Ok(key) => match key.try_into() {
            Ok(key) => return Ok(Some(key)),
            Err(_) => anyhow::bail!("{} is not a key", path.display()),
        },
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    if !make {
        return Ok(None);
    }
    let mut key = [0; 32];
    getrandom::fill(&mut key).map_err(io::Error::other)?;
    // Renamed into place, so a crash leaves no half of a key.
    let unfinished = data_dir.join(format!("{KEY_FILE}.tmp"));
    let mut file = File::create(&unfinished)?;
    file.write_all(&key)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&unfinished, &path)?;
    Ok(Some(key))
}

/// The link, opened if it is not yet. Without a key it opens only for `pairing`, which makes one.
/// Fails at once when the core stops meanwhile.
async fn open_link(core: &Arc<Core>, pairing: bool) -> anyhow::Result<()> {
    let Some(links) = core.config.links.clone() else {
        anyhow::ensure!(!pairing, "this core has no link");
        return Ok(());
    };
    const STOPPING: &str = "the core is stopping";
    let _opening = tokio::select! {
        opening = core.devices.opening.lock() => opening,
        () = core.devices.closing() => anyhow::bail!(STOPPING),
    };
    let name = {
        let state = core.devices.state();
        anyhow::ensure!(!state.is_closing(), STOPPING);
        if state.link.is_some() {
            return Ok(());
        }
        state.name.clone()
    };
    let data_dir = core.config.data_dir.clone();
    let key = tokio::task::spawn_blocking(move || device_key(&data_dir, pairing)).await??;
    let Some(key) = key else { return Ok(()) };
    let (link, events) = tokio::select! {
        started = timeout(OPENING_THE_LINK, links.start(key, name)) => started??,
        () = core.devices.closing() => anyhow::bail!(STOPPING),
    };

    let (opened, listening) = (link.clone(), core.clone());
    let open = change(core, move |_, state| {
        let open = !state.is_closing();
        if open {
            state.link = Some(opened);
            state.set_paired();
            state.mind(listen(listening, events));
        }
        Ok(open)
    });
    if !open.await? {
        let _ = timeout(CLOSING_THE_LINK, link.close()).await;
        anyhow::bail!(STOPPING);
    }
    Ok(())
}

async fn listen(core: Arc<Core>, mut events: mpsc::Receiver<LinkEvent>) {
    while let Some(event) = events.recv().await {
        match event {
            LinkEvent::Incoming(Incoming::Stream { from, stream }) => {
                // Beyond that many a stream is dropped, and its sender hears that it closed.
                if let Ok(place) = core.devices.serving.clone().try_acquire_owned() {
                    let serving = core.clone();
                    core.devices.state().serve(async move {
                        serve(&serving, device_id(from), stream).await;
                        drop(place);
                    });
                }
            }
            LinkEvent::Incoming(Incoming::Pairing { from, stream }) => {
                asked_to_pair(&core, from, stream);
            }
            LinkEvent::Found { id, name } => {
                let found = FoundDevice {
                    id: device_id(id),
                    name: name_or_id(&name, id),
                };
                note(&core, move |_, state| {
                    match state.found.iter_mut().find(|it| it.id == found.id) {
                        Some(known) => *known = found,
                        None => state.found.push(found),
                    }
                    Ok(())
                })
                .await;
            }
            LinkEvent::Lost(id) => {
                let id = device_id(id);
                note(&core, move |_, state| {
                    state.found.retain(|it| it.id != id);
                    Ok(())
                })
                .await;
            }
            LinkEvent::Online(id) => {
                let id = device_id(id);
                let online = id.clone();
                note(&core, move |_, state| {
                    state.versions.start_over(&online);
                    state.online.insert(online);
                    Ok(())
                })
                .await;
                core.devices.state().serve(say_hello(core.clone(), id));
            }
            LinkEvent::Offline(id) => {
                let id = device_id(id);
                note(&core, move |db, state| {
                    state.online.remove(&id);
                    state.versions.start_over(&id);
                    store::seen(db, &id, &[], now_ms())?;
                    Ok(())
                })
                .await;
            }
            LinkEvent::Refused(id) => {
                let refused = core.clone();
                core.devices.state().serve(async move {
                    refused.phones.refused(&refused, &device_id(id)).await;
                });
            }
        }
    }
}

async fn say_hello(core: Arc<Core>, to: DeviceId) {
    let hello = Ask::Hello(core.devices.hello());
    let answer = tokio::select! {
        answer = core.devices.ask(&to, hello) => answer,
        () = core.devices.closing() => return,
    };
    match answer {
        Ok(Answer::Hello(theirs)) => {
            hear(&core, to.clone(), theirs).await;
            moving::meet(&core, &to).await;
            core.phones.compare(&core, to);
        }
        Ok(_) => tracing::warn!("a device answered a Hello with something else"),
        Err(err) => tracing::warn!("a Hello was not answered: {err}"),
    }
}

/// Keeps what a device says of itself.
async fn hear(core: &Arc<Core>, from: DeviceId, hello: Hello) {
    if hello.version != LINK_VERSION {
        tracing::warn!(
            "a device speaks version {} of the link, and this one {LINK_VERSION}",
            hello.version
        );
    }
    let bind = core.config.link_bind;
    let mut addresses = hello.addresses;
    addresses.retain(|it| bind.reaches(it));
    addresses.truncate(MAX_ADDRESSES);
    note(core, move |db, state| {
        let name = clean_name(&hello.name).unwrap_or_else(|| state.named(&from).to_owned());
        store::seen(db, &from, &addresses, now_ms())?;
        store::describe(db, &from, &name, hello.kind)?;
        if let Some(built_ms) = hello.built_ms {
            state.versions.says(db, &from, built_ms)?;
        }
        Ok(())
    })
    .await;
    core.updates.wake.notify_one();
}

/// Answers the one thing a paired device says on a stream.
async fn serve(core: &Arc<Core>, from: DeviceId, mut stream: Stream) {
    let opening = tokio::select! {
        opening = timeout(SILENCE, wire::read_opening(&mut stream)) => opening,
        () = core.devices.closing() => return,
    };
    let opening = match opening.map_err(io::Error::from).flatten() {
        Ok(opening) => opening,
        Err(err) => {
            tracing::warn!("dropped a stream of another device: {err}");
            return;
        }
    };
    // What a device sent can still arrive after it was unpaired.
    if !core.devices.is_paired(&from) {
        return;
    }
    let reply = match opening {
        None => Reply::Answer(Answer::Refused(
            "The two devices need the same version of Feresa.".into(),
        )),
        Some(Opening::Part(part)) => match take_part(core, from, part, &mut stream).await {
            Ok(()) => Reply::Received,
            Err(why) => Reply::Answer(Answer::Refused(why)),
        },
        Some(Opening::Run(run)) => {
            tokio::select! {
                () = runs::serve(core, from, run, stream) => {}
                () = core.devices.closing() => {}
            }
            return;
        }
        Some(Opening::Update(offer)) => {
            tokio::select! {
                () = updates::take(core, from, *offer, stream) => {}
                () = core.devices.closing() => {}
            }
            return;
        }
        Some(Opening::Files(batch)) => return files::take(core, from, *batch, stream).await,
        Some(Opening::Window) => return window::serve(core, stream).await,
        Some(Opening::Screen { set_up }) => return screen::serve(core, stream, set_up).await,
        Some(Opening::Ask(ask)) => Reply::Answer(work_out(core, from, ask, &mut stream).await),
    };
    // The device that asked may be gone, and then it asks again.
    let _ = timeout(SILENCE, wire::write(&mut stream, &reply)).await;
}

/// The answer to `ask`, saying on `stream` that it is being worked on until it is there. A
/// device that hangs up meanwhile does not stop the work.
async fn work_out(core: &Arc<Core>, from: DeviceId, ask: Ask, stream: &mut Stream) -> Answer {
    let ask = match ask {
        Ask::Hello(hello) => {
            hear(core, from, hello).await;
            return Answer::Hello(core.devices.hello());
        }
        Ask::Room => {
            let spare = runs::spare(core).await;
            return Answer::Room { spare };
        }
        ask => ask,
    };
    // A task of its own, so one that panics still gets an answer out.
    let (tell, answer) = oneshot::channel();
    let asked = core.clone();
    let answering = async move {
        match ask {
            Ask::Compare(asking) => files::answer(&asked, from, asking).await,
            Ask::Folders { path } => files::folders_here(path).await,
            Ask::Phones(told) => asked.phones.compared(&asked, &from, *told).await,
            ask => moving::answer(asked, from, ask).await,
        }
    };
    core.devices.state().serve(async move {
        let _ = tell.send(answering.await);
    });
    let answer = wire::while_working(stream, answer).await;
    answer.unwrap_or_else(|_| {
        tracing::error!("another device got no answer");
        Answer::Refused(moving::WENT_WRONG.into())
    })
}

/// Takes in a part of a move that is on its way here from that device. The error is a sentence
/// for the owner of the device that sends it.
async fn take_part(
    core: &Arc<Core>,
    from: DeviceId,
    part: Part,
    stream: &mut Stream,
) -> Result<(), String> {
    const UNKNOWN: &str = "The other device knows nothing of this move.";
    let staging = wire::staging(&core.config.data_dir, &part.move_id).ok_or(UNKNOWN)?;
    moving::expects(core, &from, &part).await?;
    let progress = |bytes| {
        core.moving.progress(core, &part.move_id, &part.name, bytes);
    };
    let arrived = wire::receive_part(stream, &part, &staging, progress).await?;
    // The move may have been cancelled while the part was on its way.
    moving::expects(core, &from, &part).await?;
    let kept = tokio::task::spawn_blocking(move || arrived.keep()).await;
    kept.map_err(io::Error::from).flatten().map_err(|err| {
        tracing::error!("cannot keep a part of a move: {err}");
        "What was sent could not be saved on the other device.".into()
    })
}

/// Names this device, or with `id` another one, whose own name for itself no longer counts here.
pub(crate) async fn rename(
    core: &Arc<Core>,
    id: Option<DeviceId>,
    name: &str,
) -> Result<(), RpcError> {
    let name = clean_name(name).ok_or_else(|| bad_request("A name cannot be empty."))?;
    let Some(id) = id else {
        let online = change(core, move |db, state| {
            prefs::set(db, NAME, &name)?;
            state.name = name;
            Ok(state.online.clone())
        });
        for id in online.await.map_err(internal)? {
            core.devices.state().serve(say_hello(core.clone(), id));
        }
        return Ok(());
    };
    let renamed = change(core, move |db, _| store::rename(db, &id, &name));
    match renamed.await.map_err(internal)? {
        Some(_) => Ok(()),
        None => Err(not_found("That device is not paired.")),
    }
}

pub(crate) async fn set_runs_folder(core: &Arc<Core>, folder: PathBuf) -> Result<(), RpcError> {
    let set = change(core, move |db, state| {
        let mut left = state.runs_left.clone();
        left.push(state.runs_folder.clone());
        left.retain(|it| *it != folder);
        // First, so that a core that ends between the two forgets no folder.
        prefs::set(db, RUNS_LEFT, &left)?;
        prefs::set(db, RUNS_FOLDER, &folder)?;
        state.runs_left = left;
        state.runs_folder = folder;
        Ok(())
    });
    set.await.map_err(internal)
}

pub(crate) async fn forget_runs_left(core: &Arc<Core>, folder: PathBuf) {
    let forgotten = change(core, move |db, state| {
        state.runs_left.retain(|it| *it != folder);
        prefs::set(db, RUNS_LEFT, &state.runs_left)
    });
    if let Err(err) = forgotten.await {
        tracing::warn!("a folder that is cleared will be looked at again: {err:#}");
    }
}

/// Refused while a session is on its way to or from the device.
pub(crate) async fn unpair(core: &Arc<Core>, id: DeviceId) -> Result<(), RpcError> {
    let screens = core.config.screen.clone();
    let asked = id.clone();
    let may = core.store.call(move |db| may_unpair(db, &asked)).await;
    may.map_err(internal)??;
    core.phones.say_goodbye(core, &id).await;
    let left = id.clone();
    let unpaired = change(core, move |db, state| {
        if let Err(why) = may_unpair(db, &id)? {
            return Ok(Err(why));
        }
        store::remove(db, &id)?;
        versions::forget(db, &id)?;
        files::forget(db, &id)?;
        state.files.remove(&id);
        state.online.remove(&id);
        state.versions.unpaired(&id);
        screen::forget(&screens, id);
        Ok(Ok(()))
    });
    unpaired.await.map_err(internal)??;
    core.phones.parted(core, &left).await;
    Ok(())
}

fn may_unpair(db: &Connection, id: &DeviceId) -> anyhow::Result<Result<(), RpcError>> {
    let Some(device) = store::get(db, id)? else {
        return Ok(Err(not_found("That device is not paired.")));
    };
    let under_way = moves::unfinished(db)?;
    let moving = under_way.iter().find(|it| it.device_id == *id);
    Ok(moving.map_or(Ok(()), |row| {
        let way = if row.outgoing { "to" } else { "here from" };
        let why = format!("A session is moving {way} {}.", device.name);
        Err(conflict(why))
    }))
}
