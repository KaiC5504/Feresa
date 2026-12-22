//! Pairing, and what a core knows of the devices it is paired with.

#[path = "common/pair.rs"]
mod pair;
#[path = "common/played.rs"]
mod played;

use std::io;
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
use feresa_link::{Link, Links, PeerId, PeerTarget, Started, Stream, frame};
use feresa_protocol::*;
use futures_util::future::BoxFuture;
use serde_json::json;
use tokio::time::{Instant, advance, pause, resume, timeout};

use pair::{Device, pair, show_digits};
use played::{Played, TIMEOUT, hello, receiving, two, two_paired, write_file};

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
