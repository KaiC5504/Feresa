use std::io::ErrorKind;
use std::sync::Arc;
use std::time::Duration;

use feresa_link::memory::Network;
use feresa_link::{Incoming, Link, LinkEvent, Links, PeerId, PeerTarget, Started, Stream, frame};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc::Receiver;
use tokio::time::timeout;

type Events = Receiver<LinkEvent>;

async fn device(network: &Network, key: u8, name: &str) -> Started {
    network.start([key; 32], name.into()).await.unwrap()
}

fn pair(a: &Arc<dyn Link>, b: &Arc<dyn Link>) {
    a.set_paired(vec![(b.id(), b.addresses())]);
    b.set_paired(vec![(a.id(), a.addresses())]);
}

/// Two paired devices, with their `Online` events already taken.
async fn paired(network: &Network) -> [(Arc<dyn Link>, Events); 2] {
    let (pc, mut pc_events) = device(network, 1, "PC").await;
    let (laptop, mut laptop_events) = device(network, 2, "Laptop").await;
    pair(&pc, &laptop);
    assert_online(&mut pc_events, laptop.id()).await;
    assert_online(&mut laptop_events, pc.id()).await;
    [(pc, pc_events), (laptop, laptop_events)]
}

async fn next(events: &mut Events) -> LinkEvent {
    timeout(Duration::from_secs(1), events.recv())
        .await
        .expect("no event came")
        .expect("the link closed")
}

async fn assert_online(events: &mut Events, peer: PeerId) {
    let event = next(events).await;
    assert!(
        matches!(event, LinkEvent::Online(id) if id == peer),
        "{event:?}"
    );
}

async fn assert_offline(events: &mut Events, peer: PeerId) {
    let event = next(events).await;
    assert!(
        matches!(event, LinkEvent::Offline(id) if id == peer),
        "{event:?}"
    );
}

async fn incoming(events: &mut Events) -> (PeerId, Stream) {
    match next(events).await {
        LinkEvent::Incoming(Incoming::Stream { from, stream }) => (from, stream),
        other => panic!("{other:?}"),
    }
}

fn assert_quiet(events: &mut Events) {
    if let Ok(event) = events.try_recv() {
        panic!("{event:?}");
    }
}

async fn assert_read_fails(stream: &mut Stream) {
    let read = timeout(Duration::from_secs(1), stream.recv.read_u8())
        .await
        .expect("the read still waits");
    assert_eq!(read.unwrap_err().kind(), ErrorKind::ConnectionReset);
}

#[tokio::test]
async fn a_paired_device_gets_its_stream() {
    let network = Network::new();
    let [(pc, _pc_events), (laptop, mut laptop_events)] = paired(&network).await;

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
    let network = Network::new();
    let (stranger, mut stranger_events) = device(&network, 1, "Stranger").await;
    let (laptop, mut laptop_events) = device(&network, 2, "Laptop").await;
    stranger.set_paired(vec![(laptop.id(), laptop.addresses())]);

    let refused = stranger.open(laptop.id()).await.unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::ConnectionRefused);

    laptop.set_pairing(true);
    assert!(stranger.open(laptop.id()).await.is_err());
    assert_quiet(&mut laptop_events);
    assert_quiet(&mut stranger_events);
}

#[tokio::test]
async fn a_stranger_can_pair_only_while_pairing_is_open() {
    let network = Network::new();
    let (pc, _pc_events) = device(&network, 1, "PC").await;
    let (laptop, mut laptop_events) = device(&network, 2, "Laptop").await;
    let by_id = PeerTarget::Id(laptop.id());
    let by_address = PeerTarget::Address(laptop.addresses()[0]);

    for target in [by_id, by_address] {
        let refused = pc.open_pairing(target).await.unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::ConnectionRefused);
    }
    assert_quiet(&mut laptop_events);

    laptop.set_pairing(true);
    let mut streams = Vec::new();
    for target in [by_id, by_address] {
        let (id, ours) = pc.open_pairing(target).await.unwrap();
        assert_eq!(id, laptop.id());
        match next(&mut laptop_events).await {
            LinkEvent::Incoming(Incoming::Pairing { from, stream }) => {
                assert_eq!(from, pc.id());
                streams.push((ours, stream));
            }
            other => panic!("{other:?}"),
        }
    }

    laptop.set_pairing(false);
    assert!(pc.open_pairing(by_id).await.is_err());
    let (ours, theirs) = &mut streams[0];
    ours.send.write_u8(9).await.unwrap();
    assert_eq!(theirs.recv.read_u8().await.unwrap(), 9);
}

#[tokio::test]
async fn devices_with_pairing_open_find_each_other() {
    let network = Network::new();
    let (pc, mut pc_events) = device(&network, 1, "PC").await;
    let (laptop, mut laptop_events) = device(&network, 2, "Laptop").await;

    pc.set_pairing(true);
    assert_quiet(&mut pc_events);
    assert_quiet(&mut laptop_events);

    laptop.set_pairing(true);
    for (events, other, other_name) in [
        (&mut pc_events, &laptop, "Laptop"),
        (&mut laptop_events, &pc, "PC"),
    ] {
        match next(events).await {
            LinkEvent::Found { id, name } => {
                assert_eq!((id, name.as_str()), (other.id(), other_name));
            }
            event => panic!("{event:?}"),
        }
    }

    laptop.set_pairing(false);
    let event = next(&mut pc_events).await;
    assert!(
        matches!(event, LinkEvent::Lost(id) if id == laptop.id()),
        "{event:?}"
    );
}

#[tokio::test]
async fn unpairing_closes_open_streams() {
    let network = Network::new();
    let [(pc, mut pc_events), (laptop, mut laptop_events)] = paired(&network).await;
    let mut ours = pc.open(laptop.id()).await.unwrap();
    let (_, mut theirs) = incoming(&mut laptop_events).await;

    let waiting = tokio::spawn(async move {
        assert_read_fails(&mut ours).await;
        ours
    });
    tokio::task::yield_now().await;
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

#[tokio::test(start_paused = true)]
async fn a_cut_network_fails_reads_within_a_second() {
    let network = Network::new();
    let [(pc, mut pc_events), (laptop, mut laptop_events)] = paired(&network).await;
    let mut ours = pc.open(laptop.id()).await.unwrap();
    let (_, mut theirs) = incoming(&mut laptop_events).await;

    let waiting = timeout(Duration::from_secs(60), ours.recv.read_u8()).await;
    assert!(waiting.is_err(), "nothing was sent yet");

    network.cut(laptop.id(), pc.id());
    assert_read_fails(&mut ours).await;
    assert_read_fails(&mut theirs).await;
    assert_offline(&mut pc_events, laptop.id()).await;
    assert_offline(&mut laptop_events, pc.id()).await;
    let away = pc.open(laptop.id()).await.unwrap_err();
    assert_eq!(away.kind(), ErrorKind::HostUnreachable);

    network.heal(pc.id(), laptop.id());
    assert_online(&mut pc_events, laptop.id()).await;
    assert_online(&mut laptop_events, pc.id()).await;
    pc.open(laptop.id()).await.unwrap();
    assert_read_fails(&mut ours).await;
}

#[tokio::test]
async fn a_closed_link_goes_offline_and_comes_back_with_the_same_id() {
    let network = Network::new();
    let [(pc, mut pc_events), (laptop, mut laptop_events)] = paired(&network).await;
    let id = laptop.id();
    let mut ours = pc.open(id).await.unwrap();

    laptop.close().await;
    assert_read_fails(&mut ours).await;
    assert_offline(&mut pc_events, id).await;
    assert!(laptop.open(pc.id()).await.is_err());
    incoming(&mut laptop_events).await;
    assert!(laptop_events.recv().await.is_none());

    let (again, _again_events) = device(&network, 2, "Laptop").await;
    assert_eq!(again.id(), id);
    drop(laptop);
    again.set_paired(vec![(pc.id(), Vec::new())]);
    assert_online(&mut pc_events, id).await;

    drop(again);
    assert_offline(&mut pc_events, id).await;
}

#[tokio::test]
async fn a_dropped_reply_is_lost_after_the_request_arrived() {
    let network = Network::new();
    let [(pc, _pc_events), (laptop, mut laptop_events)] = paired(&network).await;
    network.drop_replies(laptop.id(), 1);

    for lost in [true, false] {
        let mut ours = pc.open(laptop.id()).await.unwrap();
        let (_, mut theirs) = incoming(&mut laptop_events).await;
        frame::write(&mut ours.send, &"go").await.unwrap();
        assert_eq!(frame::read::<String>(&mut theirs.recv).await.unwrap(), "go");
        frame::write(&mut theirs.send, &"live").await.unwrap();
        frame::write(&mut theirs.send, &"more").await.unwrap();
        if lost {
            assert_read_fails(&mut ours).await;
        } else {
            let answer: String = frame::read(&mut ours.recv).await.unwrap();
            assert_eq!(answer, "live");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_frame_over_32_mb_is_refused_before_it_is_read() {
    let (mut near, mut far) = tokio::io::duplex(64);
    near.write_u32_le(frame::MAX_FRAME as u32 + 1)
        .await
        .unwrap();
    let read = timeout(Duration::from_secs(1), frame::read::<String>(&mut far))
        .await
        .expect("it waited for the body");
    assert_eq!(read.unwrap_err().kind(), ErrorKind::InvalidData);

    let mut at_the_limit: &[u8] = &(frame::MAX_FRAME as u32).to_le_bytes();
    let read = frame::read::<String>(&mut at_the_limit).await;
    assert_eq!(read.unwrap_err().kind(), ErrorKind::UnexpectedEof);

    let mut written = Vec::new();
    let too_big = "a".repeat(frame::MAX_FRAME);
    let write = frame::write(&mut written, &too_big).await;
    assert_eq!(write.unwrap_err().kind(), ErrorKind::InvalidInput);
    assert!(written.is_empty());
}

#[test]
fn a_peer_id_reads_back_from_its_hex() {
    let id = PeerId(std::array::from_fn(|i| i as u8 * 8));
    let text = id.to_string();
    assert!(text.starts_with("000810") && text.len() == 64, "{text}");
    assert_eq!(text.parse(), Ok(id));
    assert_eq!(text.to_uppercase().parse(), Ok(id));
    for bad in ["", &text[2..], &text.replace("00", "+0"), &"é".repeat(32)] {
        assert!(bad.parse::<PeerId>().is_err(), "{bad}");
    }
}
