//! Pairing and what two devices say to each other: real cores on a network inside the test, and
//! devices played by hand where the other one does not behave.

#[path = "common/pair.rs"]
mod pair;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feresa_core::Stop;
use feresa_core::moves::wire::{self, Answer, Ask, Part, Prepare};
use feresa_core::store::moves::{MoveRow, MoveState};
use feresa_core::store::{devices, moves};
use feresa_link::memory::Network;
use feresa_link::net::{Bind, IrohLinks};
use feresa_link::pairing::{Side, confirm, exchange};
use feresa_link::{Incoming, Link, LinkEvent, Links, PeerId, PeerTarget, Started, Stream, frame};
use feresa_protocol::*;
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::time::{Instant, advance, pause, resume, timeout};

use pair::{Device, pair, show_digits};

const TIMEOUT: Duration = Duration::from_secs(10);
const DIFFERENT: &str = "The digits did not match, so nothing was paired.";
const PRESS_FIRST: &str = "Press Pair a device on both devices first.";

async fn two() -> (Arc<Network>, Device, Device) {
    let network = Network::new();
    let pc = Device::start(network.clone(), "PC").await;
    let laptop = Device::start(network.clone(), "Laptop").await;
    (network, pc, laptop)
}

async fn two_paired() -> (Arc<Network>, Device, Device) {
    let (network, mut pc, mut laptop) = two().await;
    pair(&mut pc, &mut laptop).await;
    (network, pc, laptop)
}

fn peer(id: &DeviceId) -> PeerId {
    id.0.parse().unwrap()
}

/// Counts the links it starts, and passes each on.
struct Counted {
    inner: Arc<Network>,
    starts: AtomicUsize,
}

impl Links for Counted {
    fn start(&self, key: [u8; 32], name: String) -> BoxFuture<'static, io::Result<Started>> {
        self.starts.fetch_add(1, Ordering::SeqCst);
        self.inner.start(key, name)
    }
}

/// A device the test plays by hand.
struct Played {
    link: Arc<dyn Link>,
    events: mpsc::Receiver<LinkEvent>,
}

impl Played {
    async fn start(network: &Network, key: u8) -> Played {
        let (link, events) = network.start([key; 32], "Laptop".into()).await.unwrap();
        Played { link, events }
    }

    /// Opens a pairing stream to the one device that is pairing.
    async fn open_pairing(&self, to: &mut Device) -> io::Result<(PeerId, Stream)> {
        let address = to.client.devices().await.addresses[0].parse().unwrap();
        let target = PeerTarget::Address(address);
        self.link.open_pairing(target).await
    }

    /// Pairs with the core and answers its first Hello with `hello`.
    async fn paired(network: &Network, core: &mut Device, hello: Value) -> Played {
        let mut played = Played::start(network, 7).await;
        core.client.call::<DevicePairStart>(Empty {}).await.unwrap();
        let (id, mut stream) = played.open_pairing(core).await.unwrap();
        exchange(&mut stream, Side::Asks, played.link.id(), id, "Laptop")
            .await
            .unwrap();
        core.client.until_confirm().await;
        core.client.confirm(true).await.unwrap();
        assert!(confirm(&mut stream, true).await.unwrap());
        core.client.until(|it| it.devices.len() == 1).await;

        played.link.set_paired(vec![(id, played.link.addresses())]);
        let (asked, mut stream) = played.asked().await;
        assert_eq!(asked["said"]["ask"]["hello"]["name"], "PC", "{asked}");
        reply(&mut stream, 1, json!({"answer": {"hello": hello}})).await;
        core.client.until_online(true).await;
        played
    }

    async fn incoming(&mut self) -> Stream {
        loop {
            let event = timeout(TIMEOUT, self.events.recv()).await;
            if let LinkEvent::Incoming(Incoming::Stream { stream, .. }) =
                event.expect("nothing came").expect("the link closed")
            {
                return stream;
            }
        }
    }

    /// The next thing the core asks, and the stream to answer on.
    async fn asked(&mut self) -> (Value, Stream) {
        let mut stream = self.incoming().await;
        let asked = frame::read(&mut stream.recv).await.unwrap();
        (asked, stream)
    }

    /// Says `said` to the core on a stream of its own.
    async fn say(&self, core: &Device, version: u32, said: Value) -> Stream {
        let id = self.id_at(core);
        let mut stream = self.link.open(id).await.unwrap();
        let said = json!({"version": version, "said": said});
        frame::write(&mut stream.send, &said).await.unwrap();
        stream
    }

    /// The core's own id, which its key file gives on this network.
    fn id_at(&self, core: &Device) -> PeerId {
        use sha2::{Digest, Sha256};
        let key = std::fs::read(core.data_dir().join("device.key")).unwrap();
        PeerId(Sha256::digest(key).into())
    }

    /// As `say`, and the answer.
    async fn ask(&self, core: &Device, version: u32, said: Value) -> Value {
        let mut stream = self.say(core, version, said).await;
        let answer = timeout(TIMEOUT, frame::read(&mut stream.recv)).await;
        answer.expect("no answer came").unwrap()
    }
}

async fn reply(stream: &mut Stream, version: u32, said: Value) {
    let said = json!({"version": version, "said": said});
    frame::write(&mut stream.send, &said).await.unwrap();
}

fn hello(name: &str) -> Value {
    json!({"version": 1, "name": name, "kind": "laptop", "addresses": ["127.0.0.1:9"]})
}

/// A move on its way to `core` from `from`, with its staging folder.
async fn receiving(core: &Device, from: &DeviceId, id: &str) -> (MoveId, PathBuf) {
    let row = MoveRow {
        id: MoveId(id.into()),
        session_id: SessionId("s".into()),
        outgoing: false,
        device_id: from.clone(),
        state: MoveState::Receiving,
        plan: json!({}),
    };
    let saved = row.clone();
    let store = &core.core().store;
    store.call(move |db| moves::save(db, &saved)).await.unwrap();
    let staging = wire::staging(&core.data_dir(), &row.id).unwrap();
    std::fs::create_dir_all(&staging).unwrap();
    (row.id, staging)
}

fn files_in(folder: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).unwrap();
    entries
        .map(|it| it.unwrap().file_name().into_string().unwrap())
        .collect()
}

fn write_file(bytes: usize) -> (tempfile::TempDir, PathBuf, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("work.bundle");
    let content: Vec<u8> = (0..bytes).map(|at| (at % 251) as u8).collect();
    std::fs::write(&path, &content).unwrap();
    (dir, path, content)
}

#[tokio::test]
async fn nothing_listens_before_the_first_pairing() {
    let links = Arc::new(Counted {
        inner: Network::new(),
        starts: AtomicUsize::new(0),
    });
    let started = || links.starts.load(Ordering::SeqCst);
    let mut pc = Device::start(links.clone(), "PC").await;
    let devices = pc.client.devices().await;
    assert_eq!(devices.name, "PC");
    assert!(!devices.linked && devices.addresses.is_empty() && devices.pairing.is_none());
    pc.stop(Stop::Quit).await;
    pc.start_again().await;
    assert!(!pc.client.devices().await.linked);
    assert_eq!(started(), 0);
    assert!(!pc.data_dir().join("device.key").exists());

    let devices = pc.client.call::<DevicePairStart>(Empty {}).await.unwrap();
    assert!(devices.linked && !devices.addresses.is_empty() && devices.pairing.is_some());
    let key = std::fs::read(pc.data_dir().join("device.key")).unwrap();
    assert_eq!(key.len(), 32);
    pc.client.call::<DevicePairStop>(Empty {}).await.unwrap();
    pc.client.call::<DevicePairStart>(Empty {}).await.unwrap();
    assert_eq!(started(), 1, "one link does for every pairing");

    pc.stop(Stop::Quit).await;
    pc.start_again().await;
    pc.client.until(|it| it.linked).await;
    assert_eq!(started(), 2);
    let again = std::fs::read(pc.data_dir().join("device.key")).unwrap();
    assert_eq!(again, key);
}

#[tokio::test]
async fn two_cores_pair_when_both_say_the_digits_match() {
    let (_network, mut pc, mut laptop) = two().await;
    let [on_pc, on_laptop] = show_digits(&mut pc, &mut laptop).await;
    assert_eq!(on_pc.digits, on_laptop.digits);
    assert_eq!(on_pc.device.name, "Laptop");
    assert_eq!(on_laptop.device.name, "PC");
    assert!(!on_pc.confirmed_here);

    pc.client.confirm(true).await.unwrap();
    assert!(pc.client.until_confirm().await.confirmed_here);
    assert!(pc.client.devices().await.devices.is_empty());
    assert!(!laptop.client.until_confirm().await.confirmed_here);
    let twice = pc.client.confirm(true).await.unwrap_err();
    assert_eq!(twice.code, ErrorCode::Conflict);

    laptop.client.confirm(true).await.unwrap();
    let seen = pc.client.until_online(true).await;
    assert_eq!((seen.name.as_str(), &seen.id), ("Laptop", &on_pc.device.id));
    assert_eq!(laptop.client.until_online(true).await.name, "PC");
    for device in [&mut pc, &mut laptop] {
        assert_eq!(device.client.devices().await.pairing, None);
        let core = device.core();
        let kept = core.store.call(|db| devices::list(db)).await.unwrap();
        assert_eq!(kept.len(), 1);
    }
}

#[tokio::test]
async fn two_cores_pair_over_the_real_link() {
    let links = || {
        Arc::new(IrohLinks {
            bind: Bind::Loopback,
        })
    };
    let mut pc = Device::start(links(), "PC").await;
    let mut laptop = Device::start(links(), "Laptop").await;
    pc.client.call::<DevicePairStart>(Empty {}).await.unwrap();
    let address = laptop
        .client
        .call::<DevicePairStart>(Empty {})
        .await
        .unwrap()
        .addresses
        .remove(0);
    pc.client
        .call::<DevicePairAddress>(DevicePairAddressParams { address })
        .await
        .unwrap();
    let digits = pc.client.until_confirm().await.digits;
    assert_eq!(laptop.client.until_confirm().await.digits, digits);
    pc.client.confirm(true).await.unwrap();
    laptop.client.confirm(true).await.unwrap();
    pc.client.until_online(true).await;
    laptop.client.until_online(true).await;

    laptop.stop(Stop::Quit).await;
    let off = pc.client.until_online(false).await;
    assert!(off.last_seen_ms.is_some());
    laptop.start_again().await;
    pc.client.until_online(true).await;
    laptop.client.until_online(true).await;

    let id = pc.paired_with().await.id;
    let at_laptop = laptop.paired_with().await.id;
    let (move_id, staging) = receiving(&laptop, &at_laptop, "m1").await;
    let (_dir, path, content) = write_file(3 << 20);
    let part = Part::of(move_id, "work", &path).unwrap();
    let sending = pc.core().devices.send_part(&id, part, &path, |_| ());
    sending.await.unwrap();
    assert!(std::fs::read(staging.join("work")).unwrap() == content);
    pc.stop(Stop::Quit).await;
    laptop.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_no_on_either_side_pairs_nothing() {
    for (pc_says, laptop_says) in [(false, None), (true, Some(false))] {
        let (_network, mut pc, mut laptop) = two().await;
        show_digits(&mut pc, &mut laptop).await;
        pc.client.confirm(pc_says).await.unwrap();
        if let Some(says) = laptop_says {
            laptop.client.confirm(says).await.unwrap();
        }
        // The laptop hears of the PC's no while its own question is still open.
        for device in [&mut pc, &mut laptop] {
            assert_eq!(device.client.until_failed().await, DIFFERENT);
            assert!(device.client.devices().await.devices.is_empty());
            let late = device.client.confirm(true).await.unwrap_err();
            assert_eq!(late.code, ErrorCode::Conflict);
            assert_eq!(late.message, PRESS_FIRST);
        }
        pair(&mut pc, &mut laptop).await;
    }
}

#[tokio::test]
async fn pairing_closes_after_two_minutes() {
    let (network, mut pc, _laptop) = two().await;
    pc.client.call::<DevicePairStart>(Empty {}).await.unwrap();
    let stranger = Played::start(&network, 7).await;
    pause();
    advance(Duration::from_secs(119)).await;
    resume();
    assert!(pc.client.devices().await.pairing.is_some());
    pause();
    advance(Duration::from_secs(2)).await;
    resume();
    pc.client.until(|it| it.pairing.is_none()).await;
    assert!(stranger.open_pairing(&mut pc).await.is_err());
}

#[tokio::test]
async fn the_two_minutes_end_a_try_that_nobody_answered() {
    let (network, mut pc, _laptop) = two().await;
    let mut stranger = Played::start(&network, 7).await;
    pc.client.call::<DevicePairStart>(Empty {}).await.unwrap();
    let (id, mut stream) = stranger.open_pairing(&mut pc).await.unwrap();
    let mine = stranger.link.id();
    exchange(&mut stream, Side::Asks, mine, id, "Laptop")
        .await
        .unwrap();
    pc.client.until_confirm().await;
    pause();
    advance(Duration::from_secs(121)).await;
    resume();
    let why = pc.client.until_failed().await;
    assert!(why.starts_with("The two minutes ended"), "{why}");
    assert!(confirm(&mut stream, true).await.is_err());
    assert!(stranger.open_pairing(&mut pc).await.is_err());
    stranger.events.close();
}

#[tokio::test]
async fn a_restart_keeps_the_pair_and_comes_online() {
    let (_network, mut pc, mut laptop) = two_paired().await;
    laptop.stop(Stop::Handover).await;
    let off = pc.client.until_online(false).await;
    assert!(off.last_seen_ms.is_some());
    assert_eq!(off.name, "Laptop");
    laptop.start_again().await;
    assert_eq!(laptop.client.until_online(true).await.name, "PC");
    pc.client.until_online(true).await;
}

#[tokio::test]
async fn unpair_cuts_it_off_and_is_refused_during_a_move() {
    let (_network, mut pc, mut laptop) = two_paired().await;
    let id = pc.paired_with().await.id;
    let row = |state| MoveRow {
        id: MoveId("m".into()),
        session_id: SessionId("s".into()),
        outgoing: true,
        device_id: id.clone(),
        state,
        plan: json!({}),
    };
    let unpair = DeviceUnpairParams {
        device_id: id.clone(),
    };
    for (state, refused) in [(MoveState::Sending, true), (MoveState::Cancelled, false)] {
        let row = row(state);
        let store = &pc.core().store;
        store.call(move |db| moves::save(db, &row)).await.unwrap();
        let answer = pc.client.call::<DeviceUnpair>(unpair.clone()).await;
        if refused {
            let err = answer.unwrap_err();
            assert_eq!(err.code, ErrorCode::Conflict);
            assert_eq!(err.message, "A session is moving to Laptop.");
            assert!(pc.paired_with().await.online);
        } else {
            answer.unwrap();
        }
    }
    assert!(pc.client.devices().await.devices.is_empty());
    laptop.client.until_online(false).await;
    let ask = Ask::Epochs(Vec::new());
    assert!(pc.core().devices.ask(&id, ask).await.is_err());
    let back = laptop.paired_with().await.id;
    let ask = Ask::Epochs(Vec::new());
    assert!(laptop.core().devices.ask(&back, ask).await.is_err());
    let again = pc.client.call::<DeviceUnpair>(unpair).await.unwrap_err();
    assert_eq!(again.code, ErrorCode::NotFound);
}

#[tokio::test]
async fn an_older_link_version_is_named() {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let mut laptop = Played::paired(&network, &mut pc, hello("Laptop")).await;
    let id = pc.paired_with().await.id;

    for (theirs, sentence) in [
        (0, "Update Feresa on Laptop first."),
        (2, "Update Feresa on this device first."),
    ] {
        let core = pc.core().clone();
        let to = id.clone();
        let asking =
            tokio::spawn(async move { core.devices.ask(&to, Ask::Epochs(Vec::new())).await });
        let (_, mut stream) = laptop.asked().await;
        reply(&mut stream, theirs, json!({"what": "is this"})).await;
        let answer = asking.await.unwrap().unwrap();
        assert!(
            matches!(&answer, Answer::Refused(why) if why == sentence),
            "{answer:?}"
        );

        let (_dir, path, _) = write_file(10);
        let part = Part::of(MoveId("m".into()), "work", &path).unwrap();
        let core = pc.core().clone();
        let to = id.clone();
        let sending =
            tokio::spawn(async move { core.devices.send_part(&to, part, &path, |_| ()).await });
        let (_, mut stream) = laptop.asked().await;
        reply(&mut stream, theirs, json!({"what": "is this"})).await;
        assert_eq!(sending.await.unwrap().unwrap_err().to_string(), sentence);
    }

    // The other way round, only a Hello is answered.
    let answer = laptop.ask(&pc, 2, json!({"ask": {"epochs": []}})).await;
    assert_eq!(answer["version"], 1);
    assert!(answer["said"]["answer"]["refused"].is_string(), "{answer}");
    let greeting = json!({"ask": {"hello": {"version": 2, "name": "Laptop", "kind": "watch"}}});
    let answer = laptop.ask(&pc, 2, greeting).await;
    let answer = &answer["said"]["answer"]["hello"];
    assert_eq!(answer["version"], 1);
    assert_eq!(answer["name"], "PC");
}

#[tokio::test]
async fn a_part_arrives_whole() {
    let (_network, mut pc, mut laptop) = two_paired().await;
    let to = pc.paired_with().await.id;
    let from = laptop.paired_with().await.id;
    let (move_id, staging) = receiving(&laptop, &from, "m1").await;

    for bytes in [0, 10, 700_001] {
        let (_dir, path, content) = write_file(bytes);
        let part = Part::of(move_id.clone(), "work", &path).unwrap();
        assert_eq!(part.bytes, bytes as u64);
        let sent = Arc::new(Mutex::new(Vec::new()));
        let told = sent.clone();
        let progress = move |sent| told.lock().unwrap().push(sent);
        let sending = pc.core().devices.send_part(&to, part, &path, progress);
        sending.await.unwrap();
        assert!(std::fs::read(staging.join("work")).unwrap() == content);
        assert_eq!(files_in(&staging), ["work"]);
        let sent = sent.lock().unwrap();
        assert!(sent.is_sorted());
        assert_eq!(sent.last().copied().unwrap_or(0), bytes as u64);
    }
}

#[tokio::test]
async fn a_part_named_with_dots_and_slashes_is_refused() {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let laptop = Played::paired(&network, &mut pc, hello("Laptop")).await;
    let from = pc.paired_with().await.id;
    let (_, staging) = receiving(&pc, &from, "m1").await;
    let outside = staging.parent().unwrap().to_path_buf();

    let sha256 = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    let part = |move_id: &str, name: &str| json!({"part": {"move_id": move_id, "name": name, "bytes": 0, "sha256": sha256}});
    let long = "a".repeat(101);
    for name in [
        "../up", "..\\up", "a/b", "a\\b", "..", ".", "...", "", "C:up", "a b", "up.", "NUL",
        "con.txt", "Lpt1", "naïve", &long,
    ] {
        let answer = laptop.ask(&pc, 1, part("m1", name)).await;
        let refused = &answer["said"]["answer"]["refused"];
        assert!(refused.is_string(), "{name}: {answer}");
    }
    assert!(files_in(&staging).is_empty());
    assert_eq!(files_in(&outside), ["m1"]);

    let answer = laptop.ask(&pc, 1, part("m1", "work-1.a_B")).await;
    assert_eq!(answer["said"], "received");
    assert_eq!(files_in(&staging), ["work-1.a_B"]);
}

#[test]
fn a_move_named_like_a_path_has_no_staging_folder() {
    let data = Path::new(r"C:\data");
    let id = |id: &str| MoveId(id.into());
    assert_eq!(
        wire::staging(data, &id("0193-ab")),
        Some(data.join("incoming").join("0193-ab"))
    );
    for climbing in ["..", "../x", r"C:\x", "", "nul"] {
        assert_eq!(wire::staging(data, &id(climbing)), None, "{climbing}");
    }
}

#[tokio::test]
async fn a_part_with_a_wrong_hash_is_refused() {
    let (_network, mut pc, mut laptop) = two_paired().await;
    let to = pc.paired_with().await.id;
    let from = laptop.paired_with().await.id;
    let (move_id, staging) = receiving(&laptop, &from, "m1").await;
    let (_dir, path, _) = write_file(300_000);
    let mut part = Part::of(move_id, "work", &path).unwrap();
    part.sha256 = "0".repeat(64);
    let devices = &pc.core().devices;
    let sending = devices.send_part(&to, part.clone(), &path, |_| ());
    let refused = sending.await.unwrap_err().to_string();
    assert_eq!(refused, "What was sent arrived damaged.");
    assert!(files_in(&staging).is_empty());

    // The file is shorter by now than the part says.
    part.bytes += 1;
    let sending = devices.send_part(&to, part, &path, |_| ());
    let unread = sending.await.unwrap_err().to_string();
    assert_eq!(unread, "A file of the move could not be read.");
    until(|| files_in(&staging).is_empty()).await;
}

#[tokio::test]
async fn a_part_of_no_move_from_that_device_is_refused() {
    let (_network, mut pc, mut laptop) = two_paired().await;
    let to = pc.paired_with().await.id;
    let from = laptop.paired_with().await.id;
    let stranger = DeviceId("ab".repeat(32));
    let (others, others_staging) = receiving(&laptop, &stranger, "others").await;
    let (ended, ended_staging) = receiving(&laptop, &from, "ended").await;
    let row = {
        let id = ended.clone();
        let store = &laptop.core().store;
        store.call(move |db| moves::get(db, &id)).await.unwrap()
    };
    let undone = MoveRow {
        state: MoveState::Undone,
        ..row.unwrap()
    };
    let store = &laptop.core().store;
    store
        .call(move |db| moves::save(db, &undone))
        .await
        .unwrap();

    let (_dir, path, _) = write_file(2 << 20);
    for id in [MoveId("unknown".into()), others, ended] {
        let part = Part::of(id, "work", &path).unwrap();
        let sending = pc.core().devices.send_part(&to, part, &path, |_| ());
        let refused = sending.await.unwrap_err().to_string();
        assert_eq!(refused, "The other device knows nothing of this move.");
    }
    assert!(files_in(&others_staging).is_empty());
    assert!(files_in(&ended_staging).is_empty());
    assert!(!laptop.data_dir().join("incoming").join("unknown").exists());
}

#[tokio::test]
async fn a_part_cut_short_leaves_nothing_behind() {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let laptop = Played::paired(&network, &mut pc, hello("Laptop")).await;
    let from = pc.paired_with().await.id;
    let (_, staging) = receiving(&pc, &from, "m1").await;
    let part = json!({"part": {
        "move_id": "m1", "name": "work", "bytes": 100, "sha256": "0".repeat(64)
    }});
    let mut stream = laptop.say(&pc, 1, part.clone()).await;
    stream.send.write_all(&[1; 40]).await.unwrap();
    drop(stream.send);
    let answer: Value = frame::read(&mut stream.recv).await.unwrap();
    assert!(answer["said"]["answer"]["refused"].is_string(), "{answer}");
    assert!(files_in(&staging).is_empty());

    let mut stream = laptop.say(&pc, 1, part).await;
    stream.send.write_all(&[1; 40]).await.unwrap();
    until(|| !files_in(&staging).is_empty()).await;
    network.cut(peer(&from), laptop.id_at(&pc));
    until(|| files_in(&staging).is_empty()).await;

    network.heal(peer(&from), laptop.id_at(&pc));
    pc.client.until_online(true).await;
    let huge = json!({"part": {
        "move_id": "m1", "name": "work", "bytes": 1u64 << 60, "sha256": "0".repeat(64)
    }});
    let answer = laptop.ask(&pc, 1, huge).await;
    assert!(answer["said"]["answer"]["refused"].is_string(), "{answer}");
    assert!(files_in(&staging).is_empty());
}

async fn until(wanted: impl Fn() -> bool) {
    let waiting = async {
        while !wanted() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(TIMEOUT, waiting).await.expect("it never came");
}

#[tokio::test]
async fn a_device_remembers_where_the_other_was() {
    let (_network, mut pc, mut laptop) = two_paired().await;
    let address = laptop.client.devices().await.addresses.remove(0);
    let id = pc.paired_with().await.id;
    let known = async |pc: &Device| {
        let id = id.clone();
        let store = &pc.core().store;
        store.call(move |db| devices::get(db, &id)).await.unwrap()
    };
    // The Hello comes a moment after the laptop shows as online.
    timeout(TIMEOUT, async {
        while known(&pc).await.unwrap().addresses != [address.parse().unwrap()] {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the address was not kept");
}

#[tokio::test]
async fn what_a_hello_says_is_cleaned_before_it_is_kept() {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let mut said = hello(&format!("  Lap\u{0}top\n{}", "x".repeat(500)));
    said["addresses"] = json!(["8.8.8.8:53", "127.0.0.1:9", "[2001:db8::1]:1"]);
    let laptop = Played::paired(&network, &mut pc, said).await;
    let is_laptop = |it: &Devices| it.devices.iter().any(|it| it.kind == DeviceKind::Laptop);
    let seen = pc.client.until(is_laptop).await.devices.remove(0);
    assert!(seen.name.starts_with("Laptopx"), "{}", seen.name);
    assert_eq!(seen.name.chars().count(), 60);
    let id = seen.id.clone();
    let store = &pc.core().store;
    let known = store.call(move |db| devices::get(db, &id)).await.unwrap();
    assert_eq!(known.unwrap().addresses, ["127.0.0.1:9".parse().unwrap()]);

    let nameless = json!({"ask": {"hello": {"version": 1, "name": " \n", "kind": "laptop"}}});
    laptop.ask(&pc, 1, nameless).await;
    assert_eq!(pc.paired_with().await.name, seen.name);
}

#[tokio::test]
async fn an_abandoned_exchange_uses_up_the_try() {
    let (network, mut pc, _laptop) = two().await;
    let stranger = Played::start(&network, 7).await;

    // Hanging up in the middle of the exchange, and once the digits show.
    for finishes in [false, true] {
        pc.client.call::<DevicePairStart>(Empty {}).await.unwrap();
        let (id, mut stream) = stranger.open_pairing(&mut pc).await.unwrap();
        if finishes {
            let mine = stranger.link.id();
            exchange(&mut stream, Side::Asks, mine, id, "Laptop")
                .await
                .unwrap();
            pc.client.until_confirm().await;
        } else {
            let commitment = ([0u8; 32], "Laptop");
            frame::write(&mut stream.send, &commitment).await.unwrap();
        }
        drop(stream);
        let who = if finishes {
            "Laptop"
        } else {
            "The other device"
        };
        assert_eq!(
            pc.client.until_failed().await,
            format!("{who} stopped pairing, so nothing was paired.")
        );
        assert!(pc.client.devices().await.pairing.unwrap().confirm.is_none());
        assert!(stranger.open_pairing(&mut pc).await.is_err());
    }

    // A silent one is given ten seconds.
    pc.client.call::<DevicePairStart>(Empty {}).await.unwrap();
    let (_, _stream) = stranger.open_pairing(&mut pc).await.unwrap();
    pc.client.devices().await;
    pause();
    advance(Duration::from_secs(11)).await;
    resume();
    pc.client.until_failed().await;
    assert!(stranger.open_pairing(&mut pc).await.is_err());
}

#[tokio::test]
async fn a_second_pairing_stream_is_dropped() {
    let (network, mut pc, _laptop) = two().await;
    let first = Played::start(&network, 7).await;
    let second = Played::start(&network, 8).await;
    pc.client.call::<DevicePairStart>(Empty {}).await.unwrap();
    let (id, mut stream) = first.open_pairing(&mut pc).await.unwrap();
    let mine = first.link.id();
    let agreed = exchange(&mut stream, Side::Asks, mine, id, "Laptop")
        .await
        .unwrap();
    pc.client.until_confirm().await;

    for from in [&first, &second] {
        let (id, mut stream) = from.open_pairing(&mut pc).await.unwrap();
        let mine = from.link.id();
        let trying = exchange(&mut stream, Side::Asks, mine, id, "Laptop");
        assert!(timeout(TIMEOUT, trying).await.unwrap().is_err());
    }
    assert_eq!(pc.client.until_confirm().await.digits, agreed.digits);
    pc.client.confirm(true).await.unwrap();
    assert!(confirm(&mut stream, true).await.unwrap());
    pc.client.until(|it| it.devices.len() == 1).await;
}

#[tokio::test]
async fn stopping_the_pairing_ends_it_on_both() {
    let (_network, mut pc, mut laptop) = two().await;
    show_digits(&mut pc, &mut laptop).await;
    let devices = pc.client.call::<DevicePairStop>(Empty {}).await.unwrap();
    assert_eq!(devices.pairing, None);
    assert_eq!(
        laptop.client.until_failed().await,
        "PC stopped pairing, so nothing was paired."
    );
    let late = pc.client.confirm(true).await.unwrap_err();
    assert_eq!(late.message, PRESS_FIRST);
}

#[tokio::test]
async fn only_an_address_the_link_would_dial_again_is_taken() {
    let (_network, mut pc, _laptop) = two().await;
    let params = |address: &str| DevicePairAddressParams {
        address: address.into(),
    };
    let ours = "127.0.0.1:60000";
    let closed = pc.client.call::<DevicePairAddress>(params(ours)).await;
    assert_eq!(closed.unwrap_err().message, PRESS_FIRST);

    pc.client.call::<DevicePairStart>(Empty {}).await.unwrap();
    for address in ["8.8.8.8:1", "192.168.1.8:1", "[::2]:1", "laptop", ""] {
        let refused = pc.client.call::<DevicePairAddress>(params(address)).await;
        let refused = refused.unwrap_err();
        assert_eq!(refused.code, ErrorCode::BadRequest);
        assert_eq!(
            refused.message,
            "Type the address shown on the other device. Both need to be on the same Wi-Fi."
        );
    }
    // Nobody answers there, which is no try: nothing was exchanged.
    let missed = pc.client.call::<DevicePairAddress>(params(ours)).await;
    assert_eq!(missed.unwrap_err().code, ErrorCode::Unavailable);
    let pairing = pc.client.devices().await.pairing.unwrap();
    assert_eq!(pairing.failed, None);
    let gone = DevicePairPickParams {
        device_id: DeviceId("ab".repeat(32)),
    };
    let gone = pc.client.call::<DevicePairPick>(gone).await.unwrap_err();
    assert_eq!(gone.message, "That device is no longer pairing.");
}

#[tokio::test]
async fn names_are_the_owners_to_give() {
    let (_network, mut pc, mut laptop) = two_paired().await;
    let id = pc.paired_with().await.id;
    laptop.client.rename(None, " Travel ").await.unwrap();
    let is = |name: &'static str| move |it: &Devices| it.devices[0].name == name;
    pc.client.until(is("Travel")).await;

    pc.client.rename(Some(&id), "Old laptop").await.unwrap();
    laptop.client.rename(None, "Laptop").await.unwrap();
    assert_eq!(laptop.client.devices().await.name, "Laptop");
    let found = |name: &str| pc.core().devices.by_name(name).map(|it| it.id);
    for name in ["old LAPTOP", "the old laptop", " The Old laptop "] {
        assert_eq!(found(name), Some(id.clone()), "{name}");
    }
    for name in ["laptop", "the", "", "PC"] {
        assert_eq!(found(name), None, "{name}");
    }

    let nobody = DeviceId("ab".repeat(32));
    let err = pc.client.rename(Some(&nobody), "X").await.unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);
    let err = pc.client.rename(None, " \n").await.unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest);

    pc.stop(Stop::Quit).await;
    pc.start_again().await;
    let devices = pc.client.until(|it| it.devices[0].online).await;
    assert_eq!(devices.name, "PC");
    assert_eq!(devices.devices[0].name, "Old laptop");
}

#[tokio::test]
async fn two_devices_of_one_name_are_never_picked_between() {
    let (_network, mut pc, _laptop) = two_paired().await;
    let other = devices::PairedDevice {
        id: DeviceId("ab".repeat(32)),
        name: "laptop".into(),
        addresses: Vec::new(),
        last_seen_ms: None,
        paired_ms: 1,
        kind: DeviceKind::Laptop,
    };
    let store = &pc.core().store;
    store
        .call(move |db| devices::upsert(db, &other))
        .await
        .unwrap();
    pc.stop(Stop::Quit).await;
    pc.start_again().await;
    assert_eq!(pc.client.devices().await.devices.len(), 2);
    assert_eq!(pc.core().devices.by_name("Laptop"), None);
}

#[tokio::test]
async fn a_move_is_refused_in_plain_words() {
    let (_network, mut pc, _laptop) = two_paired().await;
    let to = pc.paired_with().await.id;
    let move_id = || MoveId("m".into());
    let prepare = Prepare {
        move_id: move_id(),
        session_id: SessionId("s".into()),
        title: "Fix the login".into(),
        project: "app".into(),
    };
    for ask in [
        Ask::Prepare(prepare),
        Ask::Install { move_id: move_id() },
        Ask::Go { move_id: move_id() },
        Ask::Cancel { move_id: move_id() },
        Ask::WhatOf { move_id: move_id() },
        Ask::Epochs(vec![(SessionId("s".into()), 3)]),
    ] {
        let answer = pc.core().devices.ask(&to, ask).await.unwrap();
        assert!(
            matches!(&answer, Answer::Refused(why) if why.ends_with('.')),
            "{answer:?}"
        );
    }
}

#[tokio::test]
async fn garbage_from_a_paired_device_changes_nothing() {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let laptop = Played::paired(&network, &mut pc, hello("Laptop")).await;
    for said in [json!(null), json!({"ask": "what"}), json!({"part": {}})] {
        let mut stream = laptop.say(&pc, 1, said).await;
        let mut rest = Vec::new();
        timeout(TIMEOUT, stream.recv.read_to_end(&mut rest))
            .await
            .expect("the stream stayed open")
            .unwrap();
        assert!(rest.is_empty());
    }
    let id = laptop.id_at(&pc);
    let mut stream = laptop.link.open(id).await.unwrap();
    stream.send.write_u32_le(u32::MAX).await.unwrap();
    assert!(stream.recv.read_u8().await.is_err());

    // One that says nothing at all is dropped after ten seconds.
    let mut stream = laptop.link.open(id).await.unwrap();
    pause();
    let since = Instant::now();
    assert!(stream.recv.read_u8().await.is_err());
    assert!(since.elapsed() <= Duration::from_secs(11));
    resume();

    let answer = laptop.ask(&pc, 1, json!({"ask": {"epochs": []}})).await;
    assert!(answer["said"]["answer"]["refused"].is_string(), "{answer}");
}

#[tokio::test]
async fn a_sleeping_device_is_given_up() {
    let (network, mut pc, mut laptop) = two_paired().await;
    let to = pc.paired_with().await.id;
    let from = laptop.paired_with().await.id;
    let (move_id, _) = receiving(&laptop, &from, "m1").await;
    let (_dir, path, _) = write_file(5 << 20);
    let part = Part::of(move_id, "work", &path).unwrap();
    let devices = &pc.core().devices;

    network.stall(peer(&to), peer(&from));
    pause();
    let since = Instant::now();
    assert!(devices.ask(&to, Ask::Epochs(Vec::new())).await.is_err());
    assert_eq!(since.elapsed().as_secs(), 10);
    resume();
    network.heal(peer(&to), peer(&from));

    // It falls asleep in the middle of a part.
    let stalling = network.clone();
    let (a, b) = (peer(&to), peer(&from));
    let progress = move |sent| {
        if sent > 1 << 20 {
            stalling.stall(a, b);
        }
    };
    pause();
    let since = Instant::now();
    let failed = devices.send_part(&to, part, &path, progress).await;
    assert_eq!(failed.unwrap_err().to_string(), "Laptop stopped answering.");
    assert!((30..32).contains(&since.elapsed().as_secs()));
}

#[tokio::test]
async fn a_device_that_says_it_is_working_is_waited_for() {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let mut laptop = Played::paired(&network, &mut pc, hello("Laptop")).await;
    let id = pc.paired_with().await.id;
    let core = pc.core().clone();
    pause();
    let ask = Ask::Install {
        move_id: MoveId("m".into()),
    };
    let asking = tokio::spawn(async move { core.devices.ask(&id, ask).await });
    let (_, mut stream) = laptop.asked().await;
    for _ in 0..8 {
        tokio::time::sleep(Duration::from_secs(8)).await;
        reply(&mut stream, 1, json!("working")).await;
    }
    let installed = json!({"answer": {"installed": {"left_out": ["a.p8"]}}});
    reply(&mut stream, 1, installed).await;
    let answer = asking.await.unwrap().unwrap();
    assert!(
        matches!(&answer, Answer::Installed { left_out } if left_out == &["a.p8"]),
        "{answer:?}"
    );

    let (_dir, path, _) = write_file(100);
    let part = Part::of(MoveId("m".into()), "work", &path).unwrap();
    let id = pc.core().devices.by_name("laptop").unwrap().id;
    let core = pc.core().clone();
    let sending =
        tokio::spawn(async move { core.devices.send_part(&id, part, &path, |_| ()).await });
    let (_, mut stream) = laptop.asked().await;
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_secs(25)).await;
        reply(&mut stream, 1, json!("working")).await;
    }
    reply(&mut stream, 1, json!("received")).await;
    sending.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_slow_part_is_said_to_be_coming() {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let laptop = Played::paired(&network, &mut pc, hello("Laptop")).await;
    let from = pc.paired_with().await.id;
    receiving(&pc, &from, "m1").await;
    let (_dir, path, content) = write_file(1 << 20);
    let part = Part::of(MoveId("m1".into()), "work", &path).unwrap();
    pause();
    let mut stream = laptop.say(&pc, 1, json!({"part": part})).await;
    for chunk in content.chunks(100 << 10) {
        tokio::time::sleep(Duration::from_secs(20)).await;
        stream.send.write_all(chunk).await.unwrap();
    }
    let mut said = Vec::new();
    while said.last() != Some(&json!("received")) {
        let reply: Value = frame::read(&mut stream.recv).await.unwrap();
        said.push(reply["said"].clone());
    }
    assert_eq!(said[..said.len() - 1], vec![json!("working"); 4]);
}

/// A link that never comes up, at once or after a wait without end.
struct NoLinks {
    hangs: bool,
}

impl Links for NoLinks {
    fn start(&self, _: [u8; 32], _: String) -> BoxFuture<'static, io::Result<Started>> {
        let hangs = self.hangs;
        Box::pin(async move {
            if hangs {
                std::future::pending::<()>().await;
            }
            Err(io::Error::other("no network"))
        })
    }
}

#[tokio::test]
async fn a_link_that_does_not_start_keeps_no_core_from_starting() {
    for hangs in [false, true] {
        let mut pc = Device::start(Arc::new(NoLinks { hangs }), "PC").await;
        std::fs::write(pc.data_dir().join("device.key"), [7; 32]).unwrap();
        pc.stop(Stop::Quit).await;
        pc.start_again().await;
        assert!(!pc.client.devices().await.linked);
        if !hangs {
            let refused = pc.client.call::<DevicePairStart>(Empty {}).await;
            assert_eq!(refused.unwrap_err().code, ErrorCode::Unavailable);
        }
        timeout(Duration::from_secs(5), pc.stop(Stop::Handover))
            .await
            .expect("the link held the core back");
    }
}

/// A link whose closing never ends.
struct Stuck(Arc<dyn Link>);

impl Link for Stuck {
    fn id(&self) -> PeerId {
        self.0.id()
    }

    fn addresses(&self) -> Vec<std::net::SocketAddr> {
        self.0.addresses()
    }

    fn set_paired(&self, peers: Vec<(PeerId, Vec<std::net::SocketAddr>)>) {
        self.0.set_paired(peers);
    }

    fn set_pairing(&self, open: bool) {
        self.0.set_pairing(open);
    }

    fn open(&self, to: PeerId) -> BoxFuture<'static, io::Result<Stream>> {
        self.0.open(to)
    }

    fn open_pairing(&self, to: PeerTarget) -> BoxFuture<'static, io::Result<(PeerId, Stream)>> {
        self.0.open_pairing(to)
    }

    fn close(&self) -> BoxFuture<'static, ()> {
        Box::pin(std::future::pending())
    }
}

struct StuckLinks(Arc<Network>);

impl Links for StuckLinks {
    fn start(&self, key: [u8; 32], name: String) -> BoxFuture<'static, io::Result<Started>> {
        let starting = self.0.start(key, name);
        Box::pin(async move {
            let (link, events) = starting.await?;
            Ok((Arc::new(Stuck(link)) as Arc<dyn Link>, events))
        })
    }
}

#[tokio::test]
async fn a_link_that_will_not_close_does_not_hold_up_a_stop() {
    let mut pc = Device::start(Arc::new(StuckLinks(Network::new())), "PC").await;
    pc.client.call::<DevicePairStart>(Empty {}).await.unwrap();
    let since = Instant::now();
    pc.stop(Stop::Handover).await;
    assert!(since.elapsed() < Duration::from_secs(6));
}
