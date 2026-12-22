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
async fn starting_again_without_closing_ends_the_old_link() {
    let network = Network::new();
    let [(pc, mut pc_events), (old, mut old_events)] = paired(&network).await;
    let mut ours = pc.open(old.id()).await.unwrap();
    incoming(&mut old_events).await;

    let (new, _new_events) = device(&network, 2, "Laptop").await;
    assert_eq!(new.id(), old.id());
    assert_read_fails(&mut ours).await;
    assert_offline(&mut pc_events, old.id()).await;
    assert!(old_events.recv().await.is_none());
    assert!(old.open(pc.id()).await.is_err());

    new.set_paired(vec![(pc.id(), Vec::new())]);
    assert_online(&mut pc_events, new.id()).await;
    old.set_paired(Vec::new());
    drop(old);
    assert_quiet(&mut pc_events);
    pc.open(new.id()).await.unwrap();
}

#[tokio::test]
async fn a_pairing_stream_outlives_set_paired_and_ends_on_a_cut_or_close() {
    let network = Network::new();
    let [(pc, _pc_events), (laptop, mut laptop_events)] = paired(&network).await;
    laptop.set_pairing(true);

    for ends in ["cut", "close"] {
        let to = PeerTarget::Id(laptop.id());
        let (_, mut ours) = pc.open_pairing(to).await.unwrap();
        let mut theirs = loop {
            if let LinkEvent::Incoming(Incoming::Pairing { stream, .. }) =
                next(&mut laptop_events).await
            {
                break stream;
            }
        };

        laptop.set_paired(Vec::new());
        pair(&pc, &laptop);
        ours.send.write_u8(9).await.unwrap();
        assert_eq!(theirs.recv.read_u8().await.unwrap(), 9);

        if ends == "cut" {
            network.cut(pc.id(), laptop.id());
            network.heal(pc.id(), laptop.id());
        } else {
            pc.close().await;
        }
        assert_read_fails(&mut ours).await;
        assert_read_fails(&mut theirs).await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_stalled_network_hangs_without_an_error_until_healed() {
    let network = Network::new();
    let [(pc, mut pc_events), (laptop, mut laptop_events)] = paired(&network).await;
    let mut ours = pc.open(laptop.id()).await.unwrap();
    let (_, mut theirs) = incoming(&mut laptop_events).await;
    let mut dropped_there = pc.open(laptop.id()).await.unwrap();
    let (_, unread) = incoming(&mut laptop_events).await;
    ours.send.write_u8(1).await.unwrap();

    network.stall(laptop.id(), pc.id());
    ours.send.write_u8(2).await.unwrap();
    theirs.send.write_u8(3).await.unwrap();
    drop(unread);
    let opening = tokio::spawn(pc.open(laptop.id()));
    let minute = Duration::from_secs(60);
    assert!(timeout(minute, theirs.recv.read_u8()).await.is_err());
    assert!(timeout(minute, ours.recv.read_u8()).await.is_err());
    assert!(
        timeout(minute, dropped_there.send.write_u8(4))
            .await
            .is_err()
    );
    assert!(!opening.is_finished());
    assert_quiet(&mut pc_events);
    assert_quiet(&mut laptop_events);

    network.heal(pc.id(), laptop.id());
    assert_eq!(theirs.recv.read_u16().await.unwrap(), 0x0102);
    assert_eq!(ours.recv.read_u8().await.unwrap(), 3);
    assert!(dropped_there.send.write_u8(4).await.is_err());
    opening.await.unwrap().unwrap();
    incoming(&mut laptop_events).await;
    assert_quiet(&mut pc_events);
}

#[tokio::test(start_paused = true)]
async fn a_healed_stall_wakes_a_waiting_read_and_a_cut_breaks_it() {
    let network = Network::new();
    let [(pc, mut pc_events), (laptop, mut laptop_events)] = paired(&network).await;
    let mut ours = pc.open(laptop.id()).await.unwrap();
    let (_, mut theirs) = incoming(&mut laptop_events).await;

    network.stall(pc.id(), laptop.id());
    theirs.send.write_u8(1).await.unwrap();
    let reading = tokio::spawn(async move { (ours.recv.read_u8().await.unwrap(), ours) });
    tokio::task::yield_now().await;
    network.heal(pc.id(), laptop.id());
    let (read, mut ours) = timeout(Duration::from_secs(1), reading)
        .await
        .expect("the read still waits")
        .unwrap();
    assert_eq!(read, 1);

    network.stall(pc.id(), laptop.id());
    let opening = tokio::spawn(pc.open(laptop.id()));
    let reading = tokio::spawn(async move { assert_read_fails(&mut ours).await });
    tokio::task::yield_now().await;
    network.cut(pc.id(), laptop.id());
    reading.await.unwrap();
    assert_read_fails(&mut theirs).await;
    assert!(opening.await.unwrap().is_err());
    assert_offline(&mut pc_events, laptop.id()).await;
}

#[tokio::test(start_paused = true)]
async fn devices_that_pair_over_a_stalled_network_come_online_when_it_heals() {
    let network = Network::new();
    let (pc, mut pc_events) = device(&network, 1, "PC").await;
    let (laptop, _laptop_events) = device(&network, 2, "Laptop").await;
    network.stall(pc.id(), laptop.id());
    pair(&pc, &laptop);
    assert_quiet(&mut pc_events);
    network.heal(pc.id(), laptop.id());
    assert_online(&mut pc_events, laptop.id()).await;
}

/// Asks once over a new stream. The answer, or `None` when it was lost.
async fn ask(pc: &Arc<dyn Link>, laptop: &Arc<dyn Link>, events: &mut Events) -> Option<String> {
    let mut ours = pc.open(laptop.id()).await.unwrap();
    let (_, mut theirs) = incoming(events).await;
    frame::write(&mut ours.send, &"go").await.unwrap();
    let asked: String = frame::read(&mut theirs.recv).await.unwrap();
    assert_eq!(asked, "go");
    frame::write(&mut theirs.send, &"live").await.unwrap();
    frame::write(&mut theirs.send, &"more").await.unwrap();
    match frame::read(&mut ours.recv).await {
        Ok(answer) => Some(answer),
        Err(err) => {
            assert_eq!(err.kind(), ErrorKind::ConnectionReset);
            None
        }
    }
}

#[tokio::test]
async fn chosen_replies_are_lost_after_their_requests_arrived() {
    let network = Network::new();
    let [(pc, _pc_events), (laptop, mut laptop_events)] = paired(&network).await;
    network.drop_replies(laptop.id(), 2, 2);

    for arrives in [true, true, false, false, true] {
        let answer = ask(&pc, &laptop, &mut laptop_events).await;
        assert_eq!(answer.as_deref(), arrives.then_some("live"));
    }
}

#[tokio::test(start_paused = true)]
async fn a_reply_lost_on_a_stalled_network_shows_only_when_it_heals() {
    let network = Network::new();
    let [(pc, _pc_events), (laptop, mut laptop_events)] = paired(&network).await;
    let mut ours = pc.open(laptop.id()).await.unwrap();
    let (_, mut theirs) = incoming(&mut laptop_events).await;
    network.drop_replies(laptop.id(), 0, 1);
    network.stall(pc.id(), laptop.id());
    theirs.send.write_u8(1).await.unwrap();

    let waiting = timeout(Duration::from_secs(60), ours.recv.read_u8()).await;
    assert!(waiting.is_err(), "it learned of the loss too early");
    network.heal(pc.id(), laptop.id());
    assert_read_fails(&mut ours).await;
}

#[tokio::test]
async fn unread_events_do_not_hide_the_first_failure() {
    let network = Network::new();
    let [(pc, _pc_events), (laptop, _laptop_events)] = paired(&network).await;
    let failed = std::thread::spawn(move || {
        pc.set_pairing(true);
        // Each round is a `Lost` and a `Found`; one more event is over the limit.
        for _ in 0..512 {
            laptop.set_pairing(true);
            laptop.set_pairing(false);
        }
        panic!("the first failure");
    })
    .join();
    let message = failed.unwrap_err();
    assert_eq!(message.downcast_ref(), Some(&"the first failure"));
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
