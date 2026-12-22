//! Two devices over the real link, on 127.0.0.1 only.

mod common;

use std::future::pending;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::Duration;

use feresa_link::net::{Bind, IrohLinks};
use feresa_link::{Incoming, Link, LinkEvent, PeerId, PeerTarget, Stream, frame};
use iroh::endpoint::{ConnectionError, presets};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, SecretKey, TransportAddr};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::{sleep, timeout};

use common::{
    Events, assert_offline, assert_online, assert_quiet, device, incoming, next, pair, paired,
};

const LINKS: IrohLinks = IrohLinks {
    bind: Bind::Loopback,
};
const SOON: Duration = Duration::from_secs(10);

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

    ours.send.write_all(&[7; 200_000]).await.unwrap();
    drop(ours);
    sleep(Duration::from_millis(300)).await;
    let mut read = Vec::new();
    theirs.recv.read_to_end(&mut read).await.unwrap();
    assert_eq!(read, [7; 200_000]);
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
        let (link, mut events) = runtime.block_on(async {
            let (link, mut events) = device(&LINKS, 2, "Laptop").await;
            link.set_paired(vec![(id, addresses)]);
            tell.send((link.id(), link.addresses())).unwrap();
            assert_online(&mut events, id).await;
            incoming(&mut events).await;
            (link, events)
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
