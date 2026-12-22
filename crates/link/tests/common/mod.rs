use std::sync::Arc;
use std::time::Duration;

use feresa_link::{Incoming, Link, LinkEvent, Links, PeerId, Started, Stream};
use tokio::sync::mpsc::Receiver;
use tokio::time::timeout;

pub type Events = Receiver<LinkEvent>;

pub async fn device(links: &dyn Links, key: u8, name: &str) -> Started {
    links.start([key; 32], name.into()).await.unwrap()
}

pub fn pair(a: &Arc<dyn Link>, b: &Arc<dyn Link>) {
    a.set_paired(vec![(b.id(), b.addresses())]);
    b.set_paired(vec![(a.id(), a.addresses())]);
}

/// Two paired devices, with their `Online` events already taken.
pub async fn paired(links: &dyn Links) -> [(Arc<dyn Link>, Events); 2] {
    let (pc, mut pc_events) = device(links, 1, "PC").await;
    let (laptop, mut laptop_events) = device(links, 2, "Laptop").await;
    pair(&pc, &laptop);
    assert_online(&mut pc_events, laptop.id()).await;
    assert_online(&mut laptop_events, pc.id()).await;
    [(pc, pc_events), (laptop, laptop_events)]
}

pub async fn next(events: &mut Events) -> LinkEvent {
    timeout(Duration::from_secs(10), events.recv())
        .await
        .expect("no event came")
        .expect("the link closed")
}

pub async fn assert_online(events: &mut Events, peer: PeerId) {
    let event = next(events).await;
    assert!(
        matches!(event, LinkEvent::Online(id) if id == peer),
        "{event:?}"
    );
}

pub async fn assert_offline(events: &mut Events, peer: PeerId) {
    let event = next(events).await;
    assert!(
        matches!(event, LinkEvent::Offline(id) if id == peer),
        "{event:?}"
    );
}

pub async fn incoming(events: &mut Events) -> (PeerId, Stream) {
    match next(events).await {
        LinkEvent::Incoming(Incoming::Stream { from, stream }) => (from, stream),
        other => panic!("{other:?}"),
    }
}

pub fn assert_quiet(events: &mut Events) {
    if let Ok(event) = events.try_recv() {
        panic!("{event:?}");
    }
}
