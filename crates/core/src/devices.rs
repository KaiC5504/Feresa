//! The owner's other devices: pairing with them, which are online, and carrying what this one
//! and they say to each other.
//!
//! What is known of them changes only under the database lock, where the windows are told too, so
//! they hear of changes in the order they happened.

use std::collections::HashSet;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::net::SocketAddr;
use std::path::Path;
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use feresa_link::pairing::{Side, confirm, exchange};
use feresa_link::{Incoming, LINK_VERSION, Link, LinkEvent, PeerId, PeerTarget, Stream, frame};
use feresa_protocol::{
    Device, DeviceId, DeviceKind, Devices as DeviceList, FoundDevice, MoveId, OnDevicesChanged,
    PairConfirm, Pairing as PairingShown, RpcError,
};
use rusqlite::Connection;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, BufReader};
use tokio::sync::{Semaphore, mpsc, oneshot, watch};
use tokio::time::{MissedTickBehavior, interval, sleep, timeout};
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

use crate::moves::wire::{self, Answer, Ask, Hello, NotSent, Opening, Part, Reply};
use crate::router::{bad_request, conflict, internal, not_found, unavailable};
use crate::store::devices::{self as store, PairedDevice};
use crate::store::moves::{self, MoveState};
use crate::store::{now_ms, prefs};
use crate::{Core, moves as moving};

const KEY_FILE: &str = "device.key";
const NAME: &str = "device.name";
/// The most characters of a device's name.
const MAX_NAME: usize = 60;
/// The most addresses kept for a device.
const MAX_ADDRESSES: usize = 8;

const PAIRING: Duration = Duration::from_secs(2 * 60);
/// How long another device has for its part of the exchange that gives the digits.
const EXCHANGE: Duration = Duration::from_secs(10);
/// How long a device may say nothing before it counts as out of reach.
const SILENCE: Duration = Duration::from_secs(10);
/// The longest wait for an answer from a device that keeps saying it is working on it.
const LONGEST_ANSWER: Duration = Duration::from_secs(15 * 60);
const OPENING_THE_LINK: Duration = Duration::from_secs(10);
/// A little over what the link itself allows.
const CLOSING_THE_LINK: Duration = Duration::from_millis(3500);
/// The most streams of other devices served at the same time.
const SERVED: usize = 32;

const PRESS_FIRST: &str = "Press Pair a device on both devices first.";
const DIFFERENT: &str = "The digits did not match, so nothing was paired.";
const TIME_OVER: &str =
    "The two minutes ended before both devices said yes, so nothing was paired.";

pub struct Devices {
    kind: DeviceKind,
    state: Mutex<State>,
    /// Held while the link is being opened, so there is never a second one.
    opening: tokio::sync::Mutex<()>,
    serving: Arc<Semaphore>,
}

#[derive(Default)]
struct State {
    name: String,
    link: Option<Arc<dyn Link>>,
    /// The core is stopping, so no link opens any more.
    closed: bool,
    /// As the database has them.
    paired: Vec<PairedDevice>,
    online: HashSet<DeviceId>,
    found: Vec<FoundDevice>,
    pairing: Option<Pairing>,
    presses: u64,
}

/// One press of Pair a device, good for one try.
struct Pairing {
    press: u64,
    until_ms: i64,
    /// Dropping it ends whatever still runs for this press; gone once the try has failed.
    open: Option<watch::Sender<()>>,
    tried: bool,
    confirm: Option<PairConfirm>,
    /// Takes whether the owner sees the same digits.
    answer: Option<oneshot::Sender<bool>>,
    failed: Option<String>,
}

/// The try of a press: the stream to the other device, and which side of the exchange is ours.
struct Try {
    press: u64,
    /// Closes when the press ends.
    open: watch::Receiver<()>,
    side: Side,
    with: PeerId,
    /// The address it was reached at, where the owner typed one.
    at: Option<SocketAddr>,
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
    fn link(&self) -> io::Result<Arc<dyn Link>> {
        let none = || io::Error::new(ErrorKind::NotConnected, "the link is not open");
        self.link.clone().ok_or_else(none)
    }

    fn named(&self, id: &DeviceId) -> &str {
        let known = self.paired.iter().find(|it| it.id == *id);
        known.map_or("The other device", |it| &it.name)
    }

    /// The pairing, while it still takes a try or is in one.
    fn open_pairing(&mut self) -> Option<&mut Pairing> {
        self.pairing.as_mut().filter(|it| it.open.is_some())
    }

    /// As `open_pairing`, for work begun at `press`.
    fn pressed(&mut self, press: u64) -> Option<&mut Pairing> {
        self.open_pairing().filter(|it| it.press == press)
    }

    /// Takes the one try of the open pairing: its press, and what ends with it.
    fn take_try(&mut self) -> Option<(u64, watch::Receiver<()>)> {
        let pairing = self.open_pairing().filter(|it| !it.tried)?;
        pairing.tried = true;
        let open = pairing.open.as_ref()?;
        Some((pairing.press, open.subscribe()))
    }

    fn close_pairing(&mut self) {
        self.pairing = None;
        self.set_pairing(false);
    }

    fn fail_pairing(&mut self, why: String) {
        if let Some(pairing) = &mut self.pairing {
            pairing.open = None;
            pairing.confirm = None;
            pairing.answer = None;
            pairing.failed = Some(why);
        }
        self.set_pairing(false);
    }

    fn set_pairing(&self, open: bool) {
        if let Some(link) = &self.link {
            link.set_pairing(open);
        }
    }

    fn set_paired(&self) {
        let peers = self.paired.iter().filter_map(|device| {
            let id = peer(&device.id).ok()?;
            Some((id, device.addresses.clone()))
        });
        if let Some(link) = &self.link {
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
        if moved {
            self.set_paired();
        }
        Ok(())
    }
}

impl Devices {
    /// A list that cannot be read is logged: the core runs without other devices.
    pub(crate) fn load(db: &Connection) -> Devices {
        let known = || anyhow::Ok((prefs::get(db, NAME)?, store::list(db)?));
        let (name, paired) = known().unwrap_or_else(|err| {
            tracing::error!("cannot read the paired devices: {err:#}");
            (None, Vec::new())
        });
        Devices {
            kind: kind_of_this_device(),
            state: Mutex::new(State {
                name: name.unwrap_or_else(name_of_this_computer),
                paired,
                ..State::default()
            }),
            opening: tokio::sync::Mutex::default(),
            serving: Arc::new(Semaphore::new(SERVED)),
        }
    }

    /// Opens the link, in the background, if this device has ever paired.
    pub(crate) fn start(core: &Arc<Core>) {
        let core = core.clone();
        tokio::spawn(async move {
            if let Err(err) = open_link(&core, false).await {
                tracing::error!("the link to other devices did not open: {err:#}");
            }
        });
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn list(&self) -> DeviceList {
        self.listed(&self.state())
    }

    fn listed(&self, state: &State) -> DeviceList {
        let addresses = state.link.as_ref().map(|it| it.addresses());
        DeviceList {
            name: state.name.clone(),
            kind: self.kind,
            linked: state.link.is_some(),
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
                    Reply::Received => return Err(ErrorKind::InvalidData.into()),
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
            let sent = match wire::send_part(&mut stream, &part, file, progress).await {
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
    async fn open(&self, to: &DeviceId, opening: &Opening) -> io::Result<Stream> {
        let link = self.state().link()?;
        let to = peer(to)?;
        timeout(SILENCE, async {
            let mut stream = link.open(to).await?;
            wire::write(&mut stream, opening).await?;
            Ok(stream)
        })
        .await?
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
        let state = self.state();
        Hello {
            version: LINK_VERSION,
            name: state.name.clone(),
            kind: self.kind,
            addresses: state
                .link
                .as_ref()
                .map(|it| it.addresses())
                .unwrap_or_default(),
        }
    }

    /// Ends the pairing and the link. A device that does not answer holds this up for a few
    /// seconds at most.
    pub(crate) async fn close(core: &Arc<Core>) {
        let link = {
            let mut state = core.devices.state();
            state.closed = true;
            state.pairing = None;
            state.link.take()
        };
        let Some(link) = link else { return };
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

fn shown(state: &State, device: &PairedDevice) -> Device {
    let online = state.online.contains(&device.id);
    Device {
        id: device.id.clone(),
        name: device.name.clone(),
        kind: device.kind,
        online,
        last_seen_ms: device.last_seen_ms.filter(|_| !online),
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
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    let name: String = name.trim().chars().take(MAX_NAME).collect();
    let name = name.trim_end();
    (!name.is_empty()).then(|| name.to_owned())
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
fn kind_of_this_device() -> DeviceKind {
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
/// the link if other devices are to be reached.
async fn change<T: Send + 'static>(
    core: &Arc<Core>,
    f: impl FnOnce(&mut Connection, &mut State) -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    let shared = core.clone();
    core.commit(move |db, out| {
        let devices = &shared.devices;
        let mut state = devices.state();
        let before = devices.listed(&state);
        let value = f(db, &mut state)?;
        state.reload(db)?;
        let now = devices.listed(&state);
        if now != before {
            out.broadcast::<OnDevicesChanged>(&now);
        }
        Ok(value)
    })
    .await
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
async fn open_link(core: &Arc<Core>, pairing: bool) -> anyhow::Result<()> {
    let Some(links) = core.config.links.clone() else {
        anyhow::ensure!(!pairing, "this core has no link");
        return Ok(());
    };
    let _opening = core.devices.opening.lock().await;
    let name = {
        let state = core.devices.state();
        anyhow::ensure!(!state.closed, "the core is stopping");
        if state.link.is_some() {
            return Ok(());
        }
        state.name.clone()
    };
    let data_dir = core.config.data_dir.clone();
    let key = tokio::task::spawn_blocking(move || device_key(&data_dir, pairing)).await??;
    let Some(key) = key else { return Ok(()) };
    let (link, events) = timeout(OPENING_THE_LINK, links.start(key, name)).await??;

    let opened = link.clone();
    let open = change(core, move |_, state| {
        if !state.closed {
            state.link = Some(opened);
            state.set_paired();
        }
        Ok(!state.closed)
    });
    if !open.await? {
        link.close().await;
        anyhow::bail!("the core is stopping");
    }
    tokio::spawn(listen(core.clone(), events));
    Ok(())
}

async fn listen(core: Arc<Core>, mut events: mpsc::Receiver<LinkEvent>) {
    while let Some(event) = events.recv().await {
        match event {
            LinkEvent::Incoming(Incoming::Stream { from, stream }) => {
                // Beyond that many a stream is dropped, and its sender hears that it closed.
                if let Ok(place) = core.devices.serving.clone().try_acquire_owned() {
                    let core = core.clone();
                    tokio::spawn(async move {
                        serve(&core, device_id(from), stream).await;
                        drop(place);
                    });
                }
            }
            LinkEvent::Incoming(Incoming::Pairing { from, stream }) => {
                let taken = core.devices.state().take_try();
                if let Some((press, open)) = taken {
                    let this = Try {
                        press,
                        open,
                        side: Side::Answers,
                        with: from,
                        at: None,
                    };
                    tokio::spawn(try_to_pair(core.clone(), this, stream));
                }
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
                    state.online.insert(online);
                    Ok(())
                })
                .await;
                tokio::spawn(say_hello(core.clone(), id));
            }
            LinkEvent::Offline(id) => {
                let id = device_id(id);
                note(&core, move |db, state| {
                    state.online.remove(&id);
                    store::seen(db, &id, &[], now_ms())?;
                    Ok(())
                })
                .await;
            }
        }
    }
}

async fn say_hello(core: Arc<Core>, to: DeviceId) {
    let hello = Ask::Hello(core.devices.hello());
    match core.devices.ask(&to, hello).await {
        Ok(Answer::Hello(theirs)) => hear(&core, to, theirs).await,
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
        store::describe(db, &from, &name, hello.kind)
    })
    .await;
}

/// Answers the one thing a paired device says on a stream.
async fn serve(core: &Arc<Core>, from: DeviceId, mut stream: Stream) {
    let opening = timeout(SILENCE, wire::read_opening(&mut stream)).await;
    let opening = match opening.map_err(io::Error::from).flatten() {
        Ok(opening) => opening,
        Err(err) => {
            tracing::warn!("dropped a stream of another device: {err}");
            return;
        }
    };
    let reply = match opening {
        None => Reply::Answer(Answer::Refused(
            "The two devices need the same version of Feresa.".into(),
        )),
        Some(Opening::Part(part)) => match take_part(core, from, part, &mut stream).await {
            Ok(()) => Reply::Received,
            Err(why) => Reply::Answer(Answer::Refused(why)),
        },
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
        ask => ask,
    };
    let mut answer = pin!(tokio::spawn(moving::answer(core.clone(), from, ask)));
    let mut working = interval(wire::STILL_WORKING);
    working.set_missed_tick_behavior(MissedTickBehavior::Delay);
    working.reset();
    loop {
        tokio::select! {
            answer = &mut answer => return answer.unwrap_or_else(|err| {
                tracing::error!("answering another device failed: {err}");
                Answer::Refused("Something went wrong inside Feresa on the other device.".into())
            }),
            _ = working.tick() => {
                let _ = timeout(SILENCE, wire::write(stream, &Reply::Working)).await;
            }
        }
    }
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
    if !is_receiving(core, &from, &part.move_id).await {
        return Err(UNKNOWN.into());
    }
    let arrived = wire::receive_part(stream, &part, &staging).await?;
    // The move may have been cancelled while the part was on its way.
    if !is_receiving(core, &from, &part.move_id).await {
        return Err(UNKNOWN.into());
    }
    let kept = tokio::task::spawn_blocking(move || arrived.keep()).await;
    kept.map_err(io::Error::from).flatten().map_err(|err| {
        tracing::error!("cannot keep a part of a move: {err}");
        "What was sent could not be saved on the other device.".into()
    })
}

async fn is_receiving(core: &Core, from: &DeviceId, move_id: &MoveId) -> bool {
    let move_id = move_id.clone();
    let row = core.store.call(move |db| moves::get(db, &move_id)).await;
    match row {
        Ok(row) => row.is_some_and(|it| {
            !it.outgoing && it.device_id == *from && it.state == MoveState::Receiving
        }),
        Err(err) => {
            tracing::error!("cannot look up a move: {err:#}");
            false
        }
    }
}

/// Looks for other devices for two minutes, opening the link if this is the first time.
pub(crate) async fn start_pairing(core: &Arc<Core>) -> Result<DeviceList, RpcError> {
    let no_link = |err: anyhow::Error| {
        tracing::error!("the link to other devices did not open: {err:#}");
        unavailable("Feresa could not open its link on your network. Try again in a moment.")
    };
    open_link(core, true).await.map_err(no_link)?;
    let (open, mut closed) = watch::channel(());
    let press = change(core, move |_, state| {
        state.presses += 1;
        state.pairing = Some(Pairing {
            press: state.presses,
            until_ms: now_ms() + PAIRING.as_millis() as i64,
            open: Some(open),
            tried: false,
            confirm: None,
            answer: None,
            failed: None,
        });
        state.set_pairing(true);
        Ok(state.presses)
    })
    .await
    .map_err(internal)?;

    let timed = core.clone();
    tokio::spawn(async move {
        tokio::select! {
            () = sleep(PAIRING) => {}
            _ = closed.changed() => return,
        }
        note(&timed, move |_, state| {
            match state.pressed(press).map(|it| it.tried) {
                Some(true) => state.fail_pairing(TIME_OVER.into()),
                Some(false) => state.close_pairing(),
                None => {}
            }
            Ok(())
        })
        .await;
    });
    Ok(core.devices.list())
}

pub(crate) async fn stop_pairing(core: &Arc<Core>) -> Result<DeviceList, RpcError> {
    change(core, |_, state| {
        state.close_pairing();
        Ok(())
    })
    .await
    .map_err(internal)?;
    Ok(core.devices.list())
}

pub(crate) async fn pick(core: &Arc<Core>, id: DeviceId) -> Result<(), RpcError> {
    let name = {
        let mut state = core.devices.state();
        state.open_pairing().ok_or_else(|| conflict(PRESS_FIRST))?;
        let found = state.found.iter().find(|it| it.id == id);
        let found = found.ok_or_else(|| not_found("That device is no longer pairing."))?;
        found.name.clone()
    };
    let id = peer(&id).map_err(|err| internal(err.into()))?;
    ask_to_pair(core, PeerTarget::Id(id), name).await
}

pub(crate) async fn pick_address(core: &Arc<Core>, address: &str) -> Result<(), RpcError> {
    if core.devices.state().open_pairing().is_none() {
        return Err(conflict(PRESS_FIRST));
    }
    let bind = core.config.link_bind;
    let address = address.trim().parse().ok();
    let address = address.filter(|it| bind.reaches(it)).ok_or_else(|| {
        bad_request(
            "Type the address shown on the other device. Both need to be on the same Wi-Fi.",
        )
    })?;
    ask_to_pair(core, PeerTarget::Address(address), address.to_string()).await
}

/// Returns once the device `target` has taken the try, or cannot be reached, which costs none.
async fn ask_to_pair(core: &Arc<Core>, target: PeerTarget, name: String) -> Result<(), RpcError> {
    let (link, taken) = {
        let mut state = core.devices.state();
        (state.link(), state.take_try())
    };
    let link = link.map_err(|_| conflict(PRESS_FIRST))?;
    let (press, mut open) =
        taken.ok_or_else(|| conflict("Another device is pairing with this one already."))?;
    let opened = tokio::select! {
        opened = timeout(EXCHANGE, link.open_pairing(target)) => opened,
        _ = open.changed() => return Err(conflict(PRESS_FIRST)),
    };
    let (with, stream) = match opened.map_err(io::Error::from).flatten() {
        Ok(opened) => opened,
        Err(err) => {
            tracing::warn!("a device to pair with was not reached: {err}");
            if let Some(pairing) = core.devices.state().pressed(press) {
                pairing.tried = false;
            }
            return Err(unavailable(format!(
                "{name} did not answer. Check that Pair a device is open on it too."
            )));
        }
    };
    let this = Try {
        press,
        open,
        side: Side::Asks,
        with,
        at: match target {
            PeerTarget::Address(address) => Some(address),
            PeerTarget::Id(_) => None,
        },
    };
    tokio::spawn(try_to_pair(core.clone(), this, stream));
    Ok(())
}

/// Takes the owner's word on the digits.
pub(crate) async fn confirm_digits(core: &Arc<Core>, same: bool) -> Result<(), RpcError> {
    change(core, move |_, state| {
        let Some(pairing) = state.open_pairing() else {
            return Ok(Err(conflict(PRESS_FIRST)));
        };
        let Some(shown) = &mut pairing.confirm else {
            return Ok(Err(conflict("Pick a device first.")));
        };
        let Some(answer) = pairing.answer.take() else {
            return Ok(Err(conflict("You have answered on this device already.")));
        };
        shown.confirmed_here = same;
        // Fails only for a try that ends at this moment, which then says why itself.
        let _ = answer.send(same);
        Ok(Ok(()))
    })
    .await
    .map_err(internal)?
}

/// Sees one try through, unless its press ends first, and pairs the device or shows why not.
async fn try_to_pair(core: Arc<Core>, mut this: Try, stream: Stream) {
    let Try {
        press, with, at, ..
    } = this;
    let outcome = tokio::select! {
        outcome = agree(&core, press, this.side, with, stream) => outcome,
        _ = this.open.changed() => return,
    };
    note(&core, move |db, state| {
        if state.pressed(press).is_none() {
            return Ok(());
        }
        let name = match outcome {
            Ok(name) => name,
            Err(why) => {
                state.fail_pairing(why);
                return Ok(());
            }
        };
        let id = device_id(with);
        let before = store::get(db, &id)?;
        let device = PairedDevice {
            id,
            name,
            addresses: at.map_or_else(
                || before.map(|it| it.addresses).unwrap_or_default(),
                |at| vec![at],
            ),
            last_seen_ms: Some(now_ms()),
            paired_ms: now_ms(),
            kind: DeviceKind::default(),
        };
        store::upsert(db, &device)?;
        state.close_pairing();
        Ok(())
    })
    .await;
}

/// The other device's name once both owners said the digits are the same, or why not.
async fn agree(
    core: &Arc<Core>,
    press: u64,
    side: Side,
    with: PeerId,
    mut stream: Stream,
) -> Result<String, String> {
    let left = |name: &str| format!("{name} stopped pairing, so nothing was paired.");
    let (link, name) = {
        let state = core.devices.state();
        (state.link(), state.name.clone())
    };
    let mine = link.map_err(|_| left("This device"))?.id();
    let agreed = timeout(EXCHANGE, exchange(&mut stream, side, mine, with, &name)).await;
    let agreed = agreed.map_err(io::Error::from).flatten().map_err(|err| {
        tracing::warn!("pairing broke off: {err}");
        left("The other device")
    })?;

    let name = name_or_id(&agreed.name, with);
    let (answer, answered) = oneshot::channel();
    let shown = PairConfirm {
        device: FoundDevice {
            id: device_id(with),
            name: name.clone(),
        },
        digits: agreed.digits,
        confirmed_here: false,
    };
    note(core, move |_, state| {
        if let Some(pairing) = state.pressed(press) {
            pairing.confirm = Some(shown);
            pairing.answer = Some(answer);
        }
        Ok(())
    })
    .await;

    let Stream { send, recv } = stream;
    let mut recv = BufReader::new(recv);
    let same = tokio::select! {
        same = answered => same.map_err(|_| left("This device"))?,
        said_no = turned_down(&mut recv) => {
            return Err(if said_no { DIFFERENT.into() } else { left(&name) });
        }
    };
    let mut stream = Stream {
        send,
        recv: Box::new(recv),
    };
    match confirm(&mut stream, same).await {
        Ok(true) => Ok(name),
        Ok(false) => Err(DIFFERENT.into()),
        Err(_) => Err(left(&name)),
    }
}

/// Returns once the other device says the digits differ, `true`, or hangs up, `false`. Reads
/// ahead without taking anything, so a yes is still there for `confirm`.
async fn turned_down(recv: &mut (impl AsyncBufRead + Unpin)) -> bool {
    match recv.fill_buf().await {
        Ok(said) if !said.is_empty() => match frame::read(&mut &*said).await {
            Ok(false) => true,
            _ => std::future::pending().await,
        },
        _ => false,
    }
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
            tokio::spawn(say_hello(core.clone(), id));
        }
        return Ok(());
    };
    let renamed = change(core, move |db, _| store::rename(db, &id, &name));
    match renamed.await.map_err(internal)? {
        Some(_) => Ok(()),
        None => Err(not_found("That device is not paired.")),
    }
}

/// Refused while a session is on its way to or from the device.
pub(crate) async fn unpair(core: &Arc<Core>, id: DeviceId) -> Result<(), RpcError> {
    change(core, move |db, state| {
        let Some(device) = store::get(db, &id)? else {
            return Ok(Err(not_found("That device is not paired.")));
        };
        let under_way = moves::unfinished(db)?;
        if let Some(row) = under_way.iter().find(|it| it.device_id == id) {
            let way = if row.outgoing { "to" } else { "here from" };
            let why = format!("A session is moving {way} {}.", device.name);
            return Ok(Err(conflict(why)));
        }
        store::remove(db, &id)?;
        state.online.remove(&id);
        Ok(Ok(()))
    })
    .await
    .map_err(internal)?
}
