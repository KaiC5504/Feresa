//! Two devices over the real link, on 127.0.0.1 only.

mod common;

use std::future::pending;
use std::io;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use feresa_link::net::{Bind, IrohLinks};
use feresa_link::{Incoming, Link, LinkEvent, PeerId, PeerTarget, Stream, frame};
use iroh::endpoint::{Connection, ConnectionError, RecvStream, SendStream, presets};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, SecretKey, TransportAddr};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::{Instant, timeout};

use common::{
    Events, assert_offline, assert_online, assert_quiet, device, incoming, next, pair, paired,
};

const LINKS: IrohLinks = IrohLinks {
    bind: Bind::Loopback,
};
const SOON: Duration = Duration::from_secs(10);

type ByHand = (Connection, SendStream, RecvStream);

async fn assert_read_fails(stream: &mut Stream) {
    let read = timeout(SOON, stream.recv.read_u8())
        .await
        .expect("the read still waits");
    assert!(read.is_err());
}

fn by_address(link: &Arc<dyn Link>) -> PeerTarget {
    PeerTarget::Address(link.addresses()[0])
}

async fn incoming_pairing(events: &mut Events) -> (PeerId, Stream) {
    match next(events).await {
        LinkEvent::Incoming(Incoming::Pairing { from, stream }) => (from, stream),
        other => panic!("{other:?}"),
    }
}

/// A device that speaks QUIC but not Feresa's greeting.
async fn mute_device(key: u8, alpn: &str) -> Endpoint {
    Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .clear_ip_transports()
        .bind_addr((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .secret_key(SecretKey::from_bytes(&[key; 32]))
        .alpns(vec![alpn.into()])
        .bind()
        .await
        .unwrap()
}

/// Connects as `from` and greets by hand, as a device that keeps none of Feresa's limits.
async fn greet_by_hand(from: &Endpoint, to: &Arc<dyn Link>, alpn: &str) -> io::Result<ByHand> {
    let greeting = async {
        let connecting = from.connect(endpoint_addr(to), alpn.as_bytes());
        let connection = connecting.await.map_err(io::Error::other)?;
        let (mut send, mut recv) = connection.open_bi().await?;
        AsyncWriteExt::write_all(&mut send, &[0; 16]).await?;
        AsyncReadExt::read_exact(&mut recv, &mut [0; 16]).await?;
        Ok((connection, send, recv))
    };
    timeout(SOON, greeting).await?
}

/// A stranger who pairs by hand and then stands still, sockets open and nothing answering, until
/// it is woken for some time.
fn stranger_who_falls_asleep(key: u8, to: &Arc<dyn Link>) -> Sender<Duration> {
    let to = to.clone();
    let (wake, woken) = channel::<Duration>();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (_stranger, by_hand) = runtime.block_on(async {
            let stranger = mute_device(key, "feresa/pair/1").await;
            let by_hand = greet_by_hand(&stranger, &to, "feresa/pair/1").await;
            (stranger, by_hand.unwrap())
        });
        while let Ok(awake) = woken.recv() {
            let _ = runtime.block_on(async { timeout(awake, by_hand.0.closed()).await });
        }
    });
    wake
}

async fn close_code(connection: &Connection) -> u64 {
    match timeout(SOON, connection.closed()).await.unwrap() {
        ConnectionError::ApplicationClosed(closed) => closed.error_code.into_inner(),
        other => panic!("{other:?}"),
    }
}

fn endpoint_addr(link: &Arc<dyn Link>) -> EndpointAddr {
    let addresses = link.addresses().into_iter().map(TransportAddr::Ip);
    EndpointAddr::from_parts(EndpointId::from_bytes(&link.id().0).unwrap(), addresses)
}

#[tokio::test]
async fn a_paired_device_gets_its_stream() {
    let [(pc, _pc_events), (laptop, mut laptop_events)] = paired(&LINKS).await;
    assert!(laptop.addresses().iter().all(|it| it.ip().is_loopback()));
    assert_eq!(laptop.addresses().len(), 1);

    let mut ours = pc.open(laptop.id()).await.unwrap();
    let (from, mut theirs) = incoming(&mut laptop_events).await;
    assert_eq!(from, pc.id());

    frame::write(&mut ours.send, &("hello", 7)).await.unwrap();
    let asked: (String, u32) = frame::read(&mut theirs.recv).await.unwrap();
    assert_eq!(asked, ("hello".into(), 7));

    frame::write(&mut theirs.send, &"hi").await.unwrap();
    drop(theirs);
    let answer: String = frame::read(&mut ours.recv).await.unwrap();
    assert_eq!(answer, "hi");
    assert_eq!(ours.recv.read(&mut [0; 8]).await.unwrap(), 0);
}

#[tokio::test]
async fn a_stranger_gets_an_error_and_no_stream() {
    let (stranger, mut stranger_events) = device(&LINKS, 1, "Stranger").await;
    let (laptop, mut laptop_events) = device(&LINKS, 2, "Laptop").await;
    assert!(stranger.open(laptop.id()).await.is_err());
    stranger.set_paired(vec![(laptop.id(), laptop.addresses())]);
    assert!(stranger.open(laptop.id()).await.is_err());

    laptop.set_pairing(true);
    assert!(stranger.open(laptop.id()).await.is_err());
    assert_quiet(&mut laptop_events);
    assert_quiet(&mut stranger_events);

    laptop.set_paired(vec![(stranger.id(), Vec::new())]);
    assert_online(&mut stranger_events, laptop.id()).await;
    assert_online(&mut laptop_events, stranger.id()).await;
}

#[tokio::test]
async fn an_unpaired_key_is_turned_away_before_it_can_open_a_stream() {
    let (laptop, mut laptop_events) = device(&LINKS, 2, "Laptop").await;
    laptop.set_pairing(true);
    let stranger = mute_device(1, "feresa/link/1").await;
    let connection = stranger
        .connect(endpoint_addr(&laptop), b"feresa/link/1")
        .await
        .unwrap();
    let closed = timeout(SOON, connection.closed()).await.unwrap();
    assert!(
        matches!(closed, ConnectionError::ApplicationClosed(_)),
        "{closed:?}"
    );
    assert_quiet(&mut laptop_events);
}

#[tokio::test]
async fn a_stranger_can_pair_only_while_pairing_is_open() {
    let (pc, _pc_events) = device(&LINKS, 1, "PC").await;
    let (laptop, mut laptop_events) = device(&LINKS, 2, "Laptop").await;
    // With no discovery here, an id alone is reachable once its addresses are known.
    pc.set_paired(vec![(laptop.id(), laptop.addresses())]);
    let targets = [PeerTarget::Id(laptop.id()), by_address(&laptop)];

    for target in targets {
        assert!(pc.open_pairing(target).await.is_err());
    }
    assert_quiet(&mut laptop_events);

    laptop.set_pairing(true);
    let mut streams = Vec::new();
    for target in targets {
        let (id, ours) = pc.open_pairing(target).await.unwrap();
        assert_eq!(id, laptop.id());
        let (from, theirs) = incoming_pairing(&mut laptop_events).await;
        assert_eq!(from, pc.id());
        streams.push((ours, theirs));
    }

    laptop.set_pairing(false);
    assert!(pc.open_pairing(by_address(&laptop)).await.is_err());
    for (ours, theirs) in &mut streams {
        ours.send.write_u8(9).await.unwrap();
        assert_eq!(theirs.recv.read_u8().await.unwrap(), 9);
    }
    assert_quiet(&mut laptop_events);
}

#[tokio::test]
async fn an_address_nobody_answers_at_is_an_error() {
    let (pc, _pc_events) = device(&LINKS, 1, "PC").await;
    let nobody = tokio::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let to = PeerTarget::Address(nobody.local_addr().unwrap());
    let opened = timeout(Duration::from_secs(40), pc.open_pairing(to)).await;
    assert!(opened.expect("it never gave up").is_err());
    assert!(pc.open_pairing(by_address(&pc)).await.is_err());
}

#[tokio::test]
async fn unpairing_closes_open_streams() {
    let [(pc, mut pc_events), (laptop, mut laptop_events)] = paired(&LINKS).await;
    let mut ours = pc.open(laptop.id()).await.unwrap();
    let (_, mut theirs) = incoming(&mut laptop_events).await;

    let waiting = tokio::spawn(async move {
        assert_read_fails(&mut ours).await;
        ours
    });
    laptop.set_paired(Vec::new());

    let mut ours = waiting.await.unwrap();
    assert!(ours.send.write_u8(1).await.is_err());
    assert_read_fails(&mut theirs).await;
    assert_offline(&mut pc_events, laptop.id()).await;
    assert!(pc.open(laptop.id()).await.is_err());
    assert!(laptop.open(pc.id()).await.is_err());
    assert_offline(&mut laptop_events, pc.id()).await;
    assert_quiet(&mut laptop_events);
}

#[tokio::test]
async fn a_device_that_was_unpaired_while_it_was_away_hears_so_once_it_is_back() {
    let [(pc, mut pc_events), (laptop, _)] = paired(&LINKS).await;
    laptop.close().await;
    assert_offline(&mut pc_events, laptop.id()).await;
    pc.set_paired(Vec::new());

    let (laptop, mut laptop_events) = device(&LINKS, 2, "Laptop").await;
    laptop.set_paired(vec![(pc.id(), pc.addresses())]);
    let event = next(&mut laptop_events).await;
    assert!(
        matches!(event, LinkEvent::Refused(id) if id == pc.id()),
        "{event:?}"
    );
    assert_quiet(&mut pc_events);
}

#[tokio::test]
async fn a_device_that_does_not_know_yet_whom_it_has_paired_refuses_nobody() {
    let (pc, mut pc_events) = device(&LINKS, 1, "PC").await;
    let (laptop, mut laptop_events) = device(&LINKS, 2, "Laptop").await;
    laptop.set_paired(vec![(pc.id(), pc.addresses())]);
    assert!(laptop.open(pc.id()).await.is_err());
    pc.set_paired(vec![(laptop.id(), laptop.addresses())]);
    assert_online(&mut laptop_events, pc.id()).await;
    assert_online(&mut pc_events, laptop.id()).await;
}

#[tokio::test]
async fn a_closed_link_goes_offline_and_comes_back_with_the_same_id() {
    let [(pc, mut pc_events), (laptop, mut laptop_events)] = paired(&LINKS).await;
    let id = laptop.id();
    let mut ours = pc.open(id).await.unwrap();

    laptop.close().await;
    assert_read_fails(&mut ours).await;
    assert_offline(&mut pc_events, id).await;
    assert!(laptop.open(pc.id()).await.is_err());
    incoming(&mut laptop_events).await;
    assert!(laptop_events.recv().await.is_none());

    let (again, _again_events) = device(&LINKS, 2, "Laptop").await;
    assert_eq!(again.id(), id);
    again.set_paired(vec![(pc.id(), pc.addresses())]);
    assert_online(&mut pc_events, id).await;

    drop(again);
    assert_offline(&mut pc_events, id).await;
}

#[tokio::test]
async fn a_device_that_starts_again_is_seen_to_go_and_come_back() {
    let [(pc, mut pc_events), (old, mut old_events)] = paired(&LINKS).await;
    let mut ours = pc.open(old.id()).await.unwrap();
    incoming(&mut old_events).await;

    let (new, mut new_events) = device(&LINKS, 2, "Laptop").await;
    new.set_paired(vec![(pc.id(), pc.addresses())]);
    assert_offline(&mut pc_events, new.id()).await;
    assert_online(&mut pc_events, new.id()).await;
    assert_read_fails(&mut ours).await;
    pc.open(new.id()).await.unwrap();
    assert_online(&mut new_events, pc.id()).await;
    incoming(&mut new_events).await;
}

#[tokio::test]
async fn a_pairing_stream_outlives_set_paired_and_ends_on_close() {
    let [(pc, _pc_events), (laptop, mut laptop_events)] = paired(&LINKS).await;
    laptop.set_pairing(true);
    let (_, mut ours) = pc.open_pairing(by_address(&laptop)).await.unwrap();
    let (_, mut theirs) = incoming_pairing(&mut laptop_events).await;

    laptop.set_paired(Vec::new());
    pair(&pc, &laptop);
    ours.send.write_u8(9).await.unwrap();
    assert_eq!(theirs.recv.read_u8().await.unwrap(), 9);

    pc.close().await;
    assert_read_fails(&mut ours).await;
    assert_read_fails(&mut theirs).await;
}

#[tokio::test]
async fn what_was_written_before_a_pairing_stream_was_dropped_arrives() {
    let (pc, _pc_events) = device(&LINKS, 1, "PC").await;
    let (laptop, mut laptop_events) = device(&LINKS, 2, "Laptop").await;
    laptop.set_pairing(true);
    let (_, mut ours) = pc.open_pairing(by_address(&laptop)).await.unwrap();
    let (_, mut theirs) = incoming_pairing(&mut laptop_events).await;

    ours.send.write_all(&[7; 8_000]).await.unwrap();
    drop(ours);
    feresa_testing::pause(
        Duration::from_millis(300),
        "the stream was dropped long before it is read",
    )
    .await;
    let mut read = Vec::new();
    theirs.recv.read_to_end(&mut read).await.unwrap();
    assert_eq!(read, [7; 8_000]);
}

#[tokio::test]
async fn a_device_that_never_greets_holds_up_nobody() {
    let (pc, mut pc_events) = device(&LINKS, 1, "PC").await;
    let (laptop, mut laptop_events) = device(&LINKS, 2, "Laptop").await;
    let mute = mute_device(3, "feresa/link/1").await;
    let mute_id = PeerId(*mute.id().as_bytes());
    let accepting = mute.clone();
    tokio::spawn(async move {
        let connection = accepting.accept().await.unwrap().await.unwrap();
        pending::<()>().await;
        drop(connection);
    });
    laptop.set_pairing(true);
    let _silent = mute
        .connect(endpoint_addr(&laptop), b"feresa/pair/1")
        .await
        .unwrap();

    pc.set_paired(vec![
        (mute_id, mute.bound_sockets()),
        (laptop.id(), laptop.addresses()),
    ]);
    let waiting = tokio::spawn(pc.open(mute_id));
    laptop.set_paired(vec![(pc.id(), pc.addresses())]);
    assert_online(&mut pc_events, laptop.id()).await;
    assert_online(&mut laptop_events, pc.id()).await;
    pc.open(laptop.id()).await.unwrap();
    incoming(&mut laptop_events).await;
    pc.open_pairing(by_address(&laptop)).await.unwrap();
    incoming_pairing(&mut laptop_events).await;
    assert!(!waiting.is_finished());
    assert_quiet(&mut laptop_events);
}

#[tokio::test]
async fn a_device_that_never_greets_is_hung_up_on() {
    let (laptop, mut laptop_events) = device(&LINKS, 2, "Laptop").await;
    laptop.set_pairing(true);
    let mute = mute_device(3, "feresa/pair/1").await;
    let silent = mute
        .connect(endpoint_addr(&laptop), b"feresa/pair/1")
        .await
        .unwrap();
    // It keeps the connection busy, which would put off a limit on silence.
    let _hello = silent.open_bi().await.unwrap();
    let closed = timeout(Duration::from_secs(14), silent.closed()).await;
    closed.expect("it is still held");
    assert_quiet(&mut laptop_events);
}

#[tokio::test]
async fn a_crowd_of_strangers_does_not_shut_out_a_paired_device() {
    let (pc, mut pc_events) = device(&LINKS, 1, "PC").await;
    let (laptop, mut laptop_events) = device(&LINKS, 2, "Laptop").await;
    laptop.set_pairing(true);
    let mut crowd = Vec::new();
    for key in 10..15 {
        let mute = mute_device(key, "feresa/pair/1").await;
        for _ in 0..20 {
            let to = endpoint_addr(&laptop);
            // On a busy machine one or two do not get through.
            if let Ok(silent) = mute.connect(to, b"feresa/pair/1").await {
                crowd.push((mute.clone(), silent));
            }
        }
    }
    assert!(crowd.len() > 90, "only {} strangers", crowd.len());

    // Only the PC dials, so it has to get through the crowd.
    laptop.set_paired(vec![(pc.id(), Vec::new())]);
    pc.set_paired(vec![(laptop.id(), laptop.addresses())]);
    assert_online(&mut pc_events, laptop.id()).await;
    assert_online(&mut laptop_events, pc.id()).await;
    let held = |it: &&(Endpoint, Connection)| it.1.close_reason().is_none();
    assert!(crowd.iter().filter(held).count() <= 64);
}

#[tokio::test]
async fn a_stranger_gets_one_stream_and_little_room() {
    let (laptop, mut laptop_events) = device(&LINKS, 2, "Laptop").await;
    laptop.set_pairing(true);
    let stranger = mute_device(3, "feresa/pair/1").await;
    let (connection, mut send, _recv) = greet_by_hand(&stranger, &laptop, "feresa/pair/1")
        .await
        .unwrap();
    let _unread = incoming_pairing(&mut laptop_events).await;

    let moment = Duration::from_millis(500);
    assert!(timeout(moment, connection.open_bi()).await.is_err());
    assert!(timeout(moment, connection.open_uni()).await.is_err());
    let _ = timeout(moment, AsyncWriteExt::write_all(&mut send, &[7; 1 << 20])).await;
    let sent = connection.stats().udp_tx.bytes;
    assert!(sent < 100_000, "{sent} bytes were let in");
}

#[tokio::test]
async fn only_a_few_devices_can_pair_at_once() {
    let (laptop, mut laptop_events) = device(&LINKS, 2, "Laptop").await;
    laptop.set_pairing(true);
    let stranger = mute_device(3, "feresa/pair/1").await;
    let mut pairing = Vec::new();
    while let Ok(by_hand) = greet_by_hand(&stranger, &laptop, "feresa/pair/1").await {
        pairing.push((by_hand, incoming_pairing(&mut laptop_events).await));
        assert!(pairing.len() <= 4);
    }
    assert_eq!(pairing.len(), 4);

    // An event nobody took in keeps its place although the stranger is gone.
    let (by_hand, (_, stream)) = pairing.pop().unwrap();
    by_hand.0.close(0u32.into(), b"");
    feresa_testing::pause(
        Duration::from_millis(200),
        "the close arrives; its place is kept either way",
    )
    .await;
    assert!(
        greet_by_hand(&stranger, &laptop, "feresa/pair/1")
            .await
            .is_err()
    );
    drop(stream);
    let deadline = Instant::now() + Duration::from_secs(60);
    while let Err(refused) = greet_by_hand(&stranger, &laptop, "feresa/pair/1").await {
        assert!(
            Instant::now() < deadline,
            "its place stays taken: {refused:?}"
        );
        feresa_testing::look_again().await;
    }
}

/// Real time: it waits out the 10 seconds a dropped stream has to arrive, which must end before
/// the 15 seconds after which a silent connection is gone anyway.
#[tokio::test]
async fn a_dropped_pairing_stream_keeps_its_place_as_long_as_its_connection() {
    let (laptop, mut laptop_events) = device(&LINKS, 2, "Laptop").await;
    laptop.set_pairing(true);
    let wakes = stranger_who_falls_asleep(4, &laptop);
    let (_, to_one_who_wakes) = incoming_pairing(&mut laptop_events).await;
    let _sleeps = stranger_who_falls_asleep(5, &laptop);
    let (_, to_one_who_sleeps) = incoming_pairing(&mut laptop_events).await;

    let stranger = mute_device(3, "feresa/pair/1").await;
    let pair = || greet_by_hand(&stranger, &laptop, "feresa/pair/1");
    let _others = (pair().await.unwrap(), pair().await.unwrap());
    let _their_ends = (
        incoming_pairing(&mut laptop_events).await,
        incoming_pairing(&mut laptop_events).await,
    );

    let dropped = Instant::now();
    drop((to_one_who_wakes, to_one_who_sleeps));
    feresa_testing::pause(
        Duration::from_secs(1),
        "the closes arrive; the links stay either way",
    )
    .await;
    assert!(pair().await.is_err(), "the connections are still there");

    wakes.send(Duration::from_secs(60)).unwrap();
    let mut third = pair().await;
    while third.is_err() && dropped.elapsed() < Duration::from_secs(7) {
        feresa_testing::look_again().await;
        third = pair().await;
    }
    let _third = third.expect("everything arrived at the one who woke");
    let _third_end = incoming_pairing(&mut laptop_events).await;
    assert!(pair().await.is_err(), "the other one still sleeps");

    feresa_testing::pause(
        Duration::from_secs(12).saturating_sub(dropped.elapsed()),
        "the limit of the one who sleeps runs out",
    )
    .await;
    pair().await.expect("its time is over");
}

#[tokio::test]
async fn a_paired_device_has_room_for_many_streams() {
    let [(pc, _pc_events), (laptop, mut laptop_events)] = paired(&LINKS).await;
    let mut streams = Vec::new();
    for _ in 0..40 {
        let mut ours = pc.open(laptop.id()).await.unwrap();
        let (_, theirs) = incoming(&mut laptop_events).await;
        let sending = ours.send.write_all(&[7; 200_000]);
        timeout(SOON, sending).await.unwrap().unwrap();
        streams.push((ours, theirs));
    }
    let (ours, mut theirs) = streams.pop().unwrap();
    drop(ours);
    let mut read = Vec::new();
    let reading = theirs.recv.read_to_end(&mut read);
    timeout(SOON, reading).await.unwrap().unwrap();
    assert_eq!(read.len(), 200_000);
}

#[tokio::test]
async fn a_closed_link_says_so_and_an_unpaired_device_is_refused() {
    let desk = mute_device(3, "feresa/link/1").await;
    let desk_id = PeerId(*desk.id().as_bytes());
    let (laptop, mut laptop_events) = device(&LINKS, 2, "Laptop").await;
    for (unpairs, code) in [(true, 1), (false, 0)] {
        laptop.set_paired(vec![(desk_id, Vec::new())]);
        let (connection, ..) = greet_by_hand(&desk, &laptop, "feresa/link/1")
            .await
            .unwrap();
        assert_online(&mut laptop_events, desk_id).await;
        if unpairs {
            laptop.set_paired(Vec::new());
            assert_offline(&mut laptop_events, desk_id).await;
        } else {
            laptop.close().await;
        }
        assert_eq!(close_code(&connection).await, code);
    }
}

#[tokio::test]
async fn closing_does_not_wait_long_for_a_device_that_was_slow_and_is_silent() {
    let (laptop, mut laptop_events) = device(&LINKS, 2, "Laptop").await;
    laptop.set_pairing(true);
    let slow = stranger_who_falls_asleep(4, &laptop);
    let (_, mut stream) = incoming_pairing(&mut laptop_events).await;
    stream.send.write_all(&[7; 1000]).await.unwrap();
    feresa_testing::pause(
        Duration::from_secs(4),
        "the stranger falls asleep in the middle of the stream",
    )
    .await;
    slow.send(Duration::from_millis(500)).unwrap();
    feresa_testing::pause(
        Duration::from_secs(1),
        "the stranger wakes and sleeps again",
    )
    .await;
    let closing = timeout(Duration::from_secs(5), laptop.close()).await;
    closing.expect("it is still closing");
}

#[tokio::test]
async fn two_links_with_one_key_settle_on_the_newer() {
    let [(pc, mut pc_events), (_older, _older_events)] = paired(&LINKS).await;
    let (newer, mut newer_events) = device(&LINKS, 2, "Laptop").await;
    newer.set_paired(vec![(pc.id(), pc.addresses())]);
    assert_offline(&mut pc_events, newer.id()).await;
    assert_online(&mut pc_events, newer.id()).await;
    assert_online(&mut newer_events, pc.id()).await;

    feresa_testing::pause(Duration::from_secs(4), "nothing may be told in this time").await;
    assert_quiet(&mut pc_events);
    assert_quiet(&mut newer_events);
    timeout(SOON, pc.open(newer.id())).await.unwrap().unwrap();
    incoming(&mut newer_events).await;
}

#[tokio::test]
async fn news_of_a_device_does_not_put_off_reaching_it() {
    let (pc, mut pc_events) = device(&LINKS, 1, "PC").await;
    let (laptop, _laptop_events) = device(&LINKS, 2, "Laptop").await;
    laptop.set_paired(vec![(pc.id(), Vec::new())]);
    let news = async {
        loop {
            pc.set_paired(vec![(laptop.id(), laptop.addresses())]);
            feresa_testing::pause(Duration::from_millis(1), "news that never stops").await;
        }
    };
    tokio::select! {
        () = assert_online(&mut pc_events, laptop.id()) => {}
        () = news => {}
    }
}

#[tokio::test]
async fn ten_megabytes_arrive_whole() {
    let [(pc, _pc_events), (laptop, mut laptop_events)] = paired(&LINKS).await;
    let mut ours = pc.open(laptop.id()).await.unwrap();
    let (_, mut theirs) = incoming(&mut laptop_events).await;

    let sent: Vec<u8> = (0..10u32 << 20)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    let expected = Sha256::digest(&sent);
    let sending = tokio::spawn(async move {
        ours.send.write_all(&sent).await.unwrap();
    });
    let mut arrived = Vec::new();
    theirs.recv.read_to_end(&mut arrived).await.unwrap();
    sending.await.unwrap();
    assert_eq!(arrived.len(), 10 << 20);
    assert_eq!(Sha256::digest(&arrived), expected);
}

/// Real time: it waits out the 15 seconds after which a silent device counts as gone.
#[tokio::test]
async fn a_device_that_falls_asleep_goes_offline_and_comes_back() {
    let (pc, mut pc_events) = device(&LINKS, 1, "PC").await;
    let (awake, mut awake_events) = device(&LINKS, 3, "Desk").await;
    let (id, addresses) = (pc.id(), pc.addresses());

    // Asleep is its thread standing still: its sockets stay open and nothing answers.
    let (tell, mut told) = tokio::sync::mpsc::unbounded_channel();
    let (wake, woken) = channel::<()>();
    let laptop = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (link, mut events, _stream) = runtime.block_on(async {
            let (link, mut events) = device(&LINKS, 2, "Laptop").await;
            link.set_paired(vec![(id, addresses)]);
            tell.send((link.id(), link.addresses())).unwrap();
            assert_online(&mut events, id).await;
            // The byte shows that the answer to the opened stream got out before the sleep.
            let (_, mut stream) = incoming(&mut events).await;
            stream.recv.read_u8().await.unwrap();
            (link, events, stream)
        });
        woken.recv().unwrap();
        runtime.block_on(async {
            while !matches!(
                timeout(Duration::from_secs(60), events.recv()).await,
                Ok(Some(LinkEvent::Incoming(_)))
            ) {}
            link.close().await;
        });
    });

    let (laptop_id, laptop_addresses) = told.recv().await.unwrap();
    pc.set_paired(vec![
        (awake.id(), awake.addresses()),
        (laptop_id, laptop_addresses),
    ]);
    awake.set_paired(vec![(pc.id(), pc.addresses())]);
    for _ in 0..2 {
        assert!(matches!(next(&mut pc_events).await, LinkEvent::Online(_)));
    }
    assert_online(&mut awake_events, pc.id()).await;
    let mut ours = pc.open(laptop_id).await.unwrap();
    ours.send.write_all(&[7]).await.unwrap();

    let read = timeout(Duration::from_secs(25), ours.recv.read_u8()).await;
    assert!(read.expect("the read still waits").is_err());
    assert_offline(&mut pc_events, laptop_id).await;
    assert_quiet(&mut pc_events);
    assert_quiet(&mut awake_events);

    wake.send(()).unwrap();
    let back = timeout(Duration::from_secs(60), pc_events.recv()).await;
    assert!(matches!(back, Ok(Some(LinkEvent::Online(it))) if it == laptop_id));
    pc.open(laptop_id).await.unwrap();
    laptop.join().unwrap();
}
