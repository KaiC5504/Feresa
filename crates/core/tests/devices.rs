//! Pairing, and what a core knows of the devices it is paired with.

#[path = "common/pair.rs"]
mod pair;
#[path = "common/played.rs"]
mod played;

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use feresa_core::Stop;
use feresa_core::moves::wire::{Ask, Part};
use feresa_core::store::moves::{MoveRow, MoveState};
use feresa_core::store::{devices, moves};
use feresa_link::memory::Network;
use feresa_link::net::{Bind, IrohLinks};
use feresa_link::pairing::{Side, confirm, exchange};
use feresa_link::{LINK_VERSION, Link, Links, PeerId, PeerTarget, Started, Stream, frame};
use feresa_protocol::*;
use futures_util::future::BoxFuture;
use serde_json::json;
use tokio::io::{AsyncReadExt, DuplexStream, duplex, split};
use tokio::sync::mpsc;
use tokio::time::{Instant, advance, pause, resume, timeout};

use pair::{Device, pair, show_digits};
use played::{Played, TIMEOUT, announce, hello, peer, receiving, two, two_paired, write_file};

const DIFFERENT: &str = "The digits did not match, so nothing was paired.";

const PRESS_FIRST: &str = "Press Pair a device on both devices first.";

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
    pc.client.pairing_opened().await;
    let address = laptop.client.pairing_opened().await.addresses.remove(0);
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
    // The laptop starts again on another port, so it has to find the PC.
    until_known_at(&laptop, &mut pc).await;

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
    announce(&laptop, &part).await;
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
async fn a_device_remembers_where_the_other_was() {
    let (_network, pc, mut laptop) = two_paired().await;
    until_known_at(&pc, &mut laptop).await;
}

/// Returns once `core` has kept where `other` is: its Hello comes a moment after it shows as
/// online.
async fn until_known_at(core: &Device, other: &mut Device) {
    let address = other.client.devices().await.addresses.remove(0);
    let store = &core.core().store;
    timeout(TIMEOUT, async {
        loop {
            let known = store.call(|db| devices::list(db)).await.unwrap();
            if known[0].addresses == [address.parse().unwrap()] {
                break;
            }
            feresa_testing::look_again().await;
        }
    })
    .await
    .expect("the address was not kept");
}

#[tokio::test]
async fn what_a_hello_says_is_cleaned_before_it_is_kept() {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let mut said = hello(&format!("  Lap\u{2028}\u{0}top\n{}", "x".repeat(500)));
    said["addresses"] = json!(["8.8.8.8:53", "127.0.0.1:9", "[2001:db8::1]:1"]);
    let laptop = Played::paired(&network, &mut pc, said).await;
    let is_laptop = |it: &Devices| it.devices.iter().any(|it| it.kind == DeviceKind::Laptop);
    let seen = pc.client.until(is_laptop).await.devices.remove(0);
    assert!(seen.name.starts_with("Lap  top xx"), "{}", seen.name);
    assert_eq!(seen.name.chars().count(), 60);
    let id = seen.id.clone();
    let store = &pc.core().store;
    let known = store.call(move |db| devices::get(db, &id)).await.unwrap();
    assert_eq!(known.unwrap().addresses, ["127.0.0.1:9".parse().unwrap()]);

    let nameless =
        json!({"ask": {"hello": {"version": LINK_VERSION, "name": " \n", "kind": "laptop"}}});
    laptop.ask(&pc, LINK_VERSION, nameless).await;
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
async fn pairing_again_keeps_what_the_device_is() {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let laptop = Played::paired(&network, &mut pc, hello("Laptop")).await;
    let is_laptop = |it: &Devices| it.devices.iter().any(|it| it.kind == DeviceKind::Laptop);
    pc.client.until(is_laptop).await;

    pc.client.call::<DevicePairStart>(Empty {}).await.unwrap();
    let (id, mut stream) = laptop.open_pairing(&mut pc).await.unwrap();
    exchange(&mut stream, Side::Asks, laptop.link.id(), id, "Laptop")
        .await
        .unwrap();
    pc.client.until_confirm().await;
    pc.client.confirm(true).await.unwrap();
    assert!(confirm(&mut stream, true).await.unwrap());
    let again = pc.client.until(|it| it.pairing.is_none()).await;
    assert!(is_laptop(&again), "{again:?}");
    assert!(again.devices[0].online);
}

#[tokio::test]
async fn a_wrong_address_turns_away_no_device_that_picks_this_one() {
    let (network, mut pc, mut laptop) = two().await;
    let mut asleep = Device::start(network.clone(), "Asleep").await;
    let devices = asleep.client.call::<DevicePairStart>(Empty {}).await;
    let address = devices.unwrap().addresses.remove(0);
    laptop
        .client
        .call::<DevicePairStart>(Empty {})
        .await
        .unwrap();
    pc.client.call::<DevicePairStart>(Empty {}).await.unwrap();
    let all = |it: &Devices| it.pairing.as_ref().is_some_and(|it| it.found.len() == 2);
    let found = pc.client.until(all).await.pairing.unwrap().found;
    let sleeper = found.iter().find(|it| it.name == "Asleep").unwrap();
    let found = laptop.client.until(all).await.pairing.unwrap().found;
    let this = found.iter().find(|it| it.name == "PC").unwrap();

    network.stall(peer(&sleeper.id), peer(&this.id));
    let params = DevicePairAddressParams { address };
    pc.client.ask::<DevicePairAddress>(params).await;
    pc.client.devices().await;
    laptop.client.pick(this.id.clone()).await.unwrap();
    let digits = laptop.client.until_confirm().await.digits;
    assert_eq!(pc.client.until_confirm().await.digits, digits);
    for device in [&mut pc, &mut laptop] {
        device.client.confirm(true).await.unwrap();
    }
    laptop.client.until_online(true).await;
    pc.client.until_online(true).await;
}

#[tokio::test]
async fn two_that_pick_each_other_at_once_pair() {
    for _ in 0..10 {
        let (_network, mut pc, mut laptop) = two().await;
        for device in [&mut pc, &mut laptop] {
            let started = device.client.call::<DevicePairStart>(Empty {}).await;
            started.unwrap();
        }
        let to_laptop = pc.client.until_found().await.id;
        let to_pc = laptop.client.until_found().await.id;
        let picked = tokio::join!(pc.client.pick(to_laptop), laptop.client.pick(to_pc));
        picked.0.unwrap();
        picked.1.unwrap();
        let digits = pc.client.until_confirm().await.digits;
        assert_eq!(laptop.client.until_confirm().await.digits, digits);
        for device in [&mut pc, &mut laptop] {
            device.client.confirm(true).await.unwrap();
        }
        pc.client.until_online(true).await;
        laptop.client.until_online(true).await;
    }
}

/// A device with an id lower, or higher, than the core's, which has picked it: the core's
/// stream, and one the device opened itself.
async fn both_ask(pc: &mut Device, network: &Network, lower: bool) -> (Played, Stream, Stream) {
    pc.client.call::<DevicePairStart>(Empty {}).await.unwrap();
    // The core's id is random and can be near either end, so there is no small number of keys to try.
    for n in 1u64.. {
        let mut key = [0; 32];
        key[..8].copy_from_slice(&n.to_le_bytes());
        let mut other = Played::start_as(network, key).await;
        if (other.link.id() < other.id_at(pc)) != lower {
            continue;
        }
        other.link.set_pairing(true);
        let address = other.link.addresses()[0].to_string();
        let params = DevicePairAddressParams { address };
        let picked = pc.client.call::<DevicePairAddress>(params).await;
        picked.unwrap();
        let from_pc = other.picked().await;
        let (_, own) = other.open_pairing(pc).await.unwrap();
        return (other, from_pc, own);
    }
    unreachable!()
}

#[tokio::test]
async fn of_two_streams_the_lower_id_says_which_goes_on() {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;

    let (other, mut from_pc, mut own) = both_ask(&mut pc, &network, true).await;
    let (id, mine) = (other.id_at(&pc), other.link.id());
    let agreed = exchange(&mut own, Side::Asks, mine, id, "Laptop").await;
    let digits = agreed.unwrap().digits;
    assert_eq!(pc.client.until_confirm().await.digits, digits);
    let late = exchange(&mut from_pc, Side::Answers, mine, id, "Laptop");
    assert!(timeout(TIMEOUT, late).await.unwrap().is_err());
    assert_eq!(pc.client.until_confirm().await.digits, digits);
    drop(other);

    let (other, mut from_pc, mut own) = both_ask(&mut pc, &network, false).await;
    let (id, mine) = (other.id_at(&pc), other.link.id());
    let commitment = ([0u8; 32], "Laptop");
    frame::write(&mut own.send, &commitment).await.unwrap();
    pc.client.devices().await;
    let agreed = exchange(&mut from_pc, Side::Answers, mine, id, "Laptop").await;
    let digits = agreed.unwrap().digits;
    assert_eq!(pc.client.until_confirm().await.digits, digits);
}

#[tokio::test]
async fn digits_that_show_are_the_only_ones_of_a_press() {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let (other, mut from_pc, mut own) = both_ask(&mut pc, &network, true).await;
    let (id, mine) = (other.id_at(&pc), other.link.id());
    let agreed = exchange(&mut from_pc, Side::Answers, mine, id, "Laptop").await;
    let digits = agreed.unwrap().digits;
    assert_eq!(pc.client.until_confirm().await.digits, digits);
    let second = exchange(&mut own, Side::Asks, mine, id, "Laptop");
    assert!(timeout(TIMEOUT, second).await.unwrap().is_err());
    assert_eq!(pc.client.until_confirm().await.digits, digits);
}

/// A network on which a pairing stream the core opens carries next to nothing until its other
/// end, which the test gets, is read.
struct Narrow {
    network: Arc<Network>,
    ends: mpsc::UnboundedSender<DuplexStream>,
}

struct NarrowLink {
    link: Arc<dyn Link>,
    ends: mpsc::UnboundedSender<DuplexStream>,
}

impl Links for Narrow {
    fn start(&self, key: [u8; 32], name: String) -> BoxFuture<'static, io::Result<Started>> {
        let (starting, ends) = (self.network.start(key, name), self.ends.clone());
        Box::pin(async move {
            let (link, events) = starting.await?;
            let link: Arc<dyn Link> = Arc::new(NarrowLink { link, ends });
            Ok((link, events))
        })
    }
}

impl Link for NarrowLink {
    fn id(&self) -> PeerId {
        self.link.id()
    }

    fn addresses(&self) -> Vec<SocketAddr> {
        self.link.addresses()
    }

    fn set_paired(&self, peers: Vec<(PeerId, Vec<SocketAddr>)>) {
        self.link.set_paired(peers);
    }

    fn set_pairing(&self, open: bool) {
        self.link.set_pairing(open);
    }

    fn open(&self, to: PeerId) -> BoxFuture<'static, io::Result<Stream>> {
        self.link.open(to)
    }

    fn open_pairing(&self, to: PeerTarget) -> BoxFuture<'static, io::Result<(PeerId, Stream)>> {
        let (opening, ends) = (self.link.open_pairing(to), self.ends.clone());
        Box::pin(async move {
            let (with, _) = opening.await?;
            let (ours, theirs) = duplex(16);
            ends.send(theirs).unwrap();
            let (recv, send) = split(ours);
            let stream = Stream {
                send: Box::new(send),
                recv: Box::new(recv),
            };
            Ok((with, stream))
        })
    }

    fn close(&self) -> BoxFuture<'static, ()> {
        self.link.close()
    }
}

#[tokio::test]
async fn a_held_back_number_gets_no_second_digits() {
    let network = Network::new();
    let (ends, mut held) = mpsc::unbounded_channel();
    let links = Narrow {
        network: network.clone(),
        ends,
    };
    let mut pc = Device::start(Arc::new(links), "PC").await;
    let (other, _, mut own) = both_ask(&mut pc, &network, true).await;
    let mut stream = held.recv().await.unwrap();
    let _: ([u8; 32], String) = frame::read(&mut stream).await.unwrap();
    frame::write(&mut stream, &([1u8; 32], "Laptop"))
        .await
        .unwrap();
    // With the length here the number is on its way, and the rest of it does not fit.
    let len = stream.read_u32_le().await.unwrap();

    let (id, mine) = (other.id_at(&pc), other.link.id());
    let second = exchange(&mut own, Side::Asks, mine, id, "Laptop");
    assert!(timeout(TIMEOUT, second).await.unwrap().is_err());
    assert!(pc.client.devices().await.pairing.unwrap().confirm.is_none());

    let mut number = vec![0; len as usize];
    stream.read_exact(&mut number).await.unwrap();
    pc.client.until_confirm().await;
}

#[tokio::test]
async fn picking_a_device_twice_asks_it_once() {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let mut other = Played::start(&network, 7).await;
    other.link.set_pairing(true);
    pc.client.call::<DevicePairStart>(Empty {}).await.unwrap();
    let (id, mine) = (other.id_at(&pc), other.link.id());
    network.stall(id, mine);
    let address = other.link.addresses()[0].to_string();
    let params = DevicePairAddressParams { address };
    pc.client.ask::<DevicePairAddress>(params.clone()).await;
    pc.client.ask::<DevicePairAddress>(params).await;
    pc.client.devices().await;
    network.heal(id, mine);
    let mut stream = other.picked().await;
    exchange(&mut stream, Side::Answers, mine, id, "Laptop")
        .await
        .unwrap();
    pc.client.until_confirm().await;
    let again = timeout(Duration::from_millis(300), other.picked()).await;
    assert!(again.is_err(), "it was asked twice");
}

#[tokio::test]
async fn two_that_pick_each_other_at_once_pair_over_the_real_link() {
    for _ in 0..5 {
        let links = || {
            Arc::new(IrohLinks {
                bind: Bind::Loopback,
            })
        };
        let mut pc = Device::start(links(), "PC").await;
        let mut laptop = Device::start(links(), "Laptop").await;
        let mut addresses = Vec::new();
        for device in [&mut pc, &mut laptop] {
            let address = device.client.pairing_opened().await.addresses.remove(0);
            addresses.push(DevicePairAddressParams { address });
        }
        let to_laptop = addresses.pop().unwrap();
        let to_pc = addresses.pop().unwrap();
        // The later one may hear that a device is pairing with it already, which is this one.
        let _ = tokio::join!(
            pc.client.call::<DevicePairAddress>(to_laptop),
            laptop.client.call::<DevicePairAddress>(to_pc),
        );
        let digits = pc.client.until_confirm().await.digits;
        assert_eq!(laptop.client.until_confirm().await.digits, digits);
        for device in [&mut pc, &mut laptop] {
            device.client.confirm(true).await.unwrap();
        }
        pc.client.until_online(true).await;
        laptop.client.until_online(true).await;
        pc.stop(Stop::Quit).await;
        laptop.stop(Stop::Quit).await;
    }
}

/// Makes every `change` of the devices fail in the database.
async fn break_saving(core: &Device, change: &'static str) {
    let store = &core.core().store;
    let breaking = store.call(move |db| {
        db.execute_batch(&format!(
            "CREATE TRIGGER broken BEFORE {change} ON devices
             BEGIN SELECT raise(ABORT, 'the disk is full'); END"
        ))?;
        Ok(())
    });
    breaking.await.unwrap();
}

#[tokio::test]
async fn a_pairing_that_cannot_be_saved_says_so() {
    let (_network, mut pc, mut laptop) = two().await;
    break_saving(&pc, "INSERT").await;
    show_digits(&mut pc, &mut laptop).await;
    for device in [&mut pc, &mut laptop] {
        device.client.confirm(true).await.unwrap();
    }
    assert_eq!(
        pc.client.until_failed().await,
        "This device could not save the pairing. Try again."
    );
    assert!(pc.client.devices().await.devices.is_empty());
}

#[tokio::test]
async fn a_device_that_left_shows_as_off_though_that_is_not_saved() {
    let (_network, mut pc, mut laptop) = two_paired().await;
    // The Hellos are saved by then, so nothing else changes at the same time.
    feresa_testing::pause(
        Duration::from_millis(300),
        "both Hellos are saved, which nothing shows",
    )
    .await;
    break_saving(&pc, "UPDATE").await;
    laptop.stop(Stop::Quit).await;
    pc.client.until_told(|it| !it.devices[0].online).await;
}

#[tokio::test]
async fn a_link_that_opened_is_listened_to_whatever_the_database_says() {
    let (_network, mut pc, mut laptop) = two().await;
    let rename = async |core: &Device, sql: &'static str| {
        let store = &core.core().store;
        let renamed = store.call(move |db| Ok(db.execute_batch(sql)?));
        renamed.await.unwrap();
    };
    rename(&pc, "ALTER TABLE devices RENAME TO away").await;
    assert!(pc.client.call::<DevicePairStart>(Empty {}).await.is_err());
    rename(&pc, "ALTER TABLE away RENAME TO devices").await;
    pair(&mut pc, &mut laptop).await;
}

#[tokio::test]
async fn a_stop_does_not_wait_for_a_link_that_is_opening() {
    let mut pc = Device::start(Arc::new(NoLinks { hangs: true }), "PC").await;
    pc.client.ask::<DevicePairStart>(Empty {}).await;
    feresa_testing::pause(
        Duration::from_millis(200),
        "the link is being opened, which never ends",
    )
    .await;
    let since = Instant::now();
    pc.stop(Stop::Handover).await;
    // The link gets ten seconds to open.
    assert!(since.elapsed() < Duration::from_secs(8), "{since:?}");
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
    assert!(since.elapsed() < Duration::from_secs(30));
}
