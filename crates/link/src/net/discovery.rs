//! Finding the other devices on this network, with mDNS.

use std::future::pending;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;

use futures_util::StreamExt;
use iroh::Watcher;
use iroh::address_lookup::{AddressLookup, EndpointData, EndpointInfo, UserData};
use iroh_mdns_address_lookup::{DiscoveryEvent, MdnsAddressLookup};
use tokio::time::{Duration, Instant, sleep};

use super::{Bind, FIRST_RETRY, Inner, State};
use crate::{LinkEvent, PeerId};

/// The default asks the network every 0.7 seconds for as long as Feresa runs.
const DISCOVERY: Duration = Duration::from_secs(3);
/// How often discovery starts anew. One packet that is too long ends it for good on Windows, and
/// nothing tells.
const LOOK_AGAIN: Duration = Duration::from_secs(5 * 60);
/// How long devices found before have to show up again once it did.
const SHOW_UP: Duration = Duration::from_secs(15);

/// Devices to remember at the same time. Anyone can make up more.
const NEARBY: usize = 64;
/// How long what was told of a device stands before a change is told. Changes cost a stranger
/// nothing, and the core may be slow to take them in.
const STANDS: Duration = Duration::from_secs(1);

/// Marks a device with pairing open in what it announces.
const PAIRING: &str = "feresa:";

/// What a device on the network announces about itself.
pub(super) struct Said {
    pub(super) addresses: Vec<SocketAddr>,
    /// Its name while it has pairing open.
    pairing: Option<String>,
}

#[derive(Default)]
pub(super) struct Nearby {
    /// `None` once it is gone. It is forgotten when that may be told.
    pub(super) said: Option<Said>,
    /// The search that last found it.
    search: u64,
    /// The name the core knows it by.
    told: Option<String>,
    told_at: Option<Instant>,
}

impl State {
    pub(super) fn set_pairing(&mut self, open: bool) {
        if std::mem::replace(&mut self.pairing, open) == open {
            return;
        }
        for nearby in self.nearby.values_mut() {
            nearby.told_at = None;
        }
        self.tell_names();
    }

    /// Takes in what `id` announces now, or that it stopped.
    pub(super) fn announced(&mut self, id: PeerId, now: Option<Said>) {
        if !self.nearby.contains_key(&id) {
            if now.is_none() {
                return;
            }
            if self.nearby.len() >= NEARBY && !self.peers.contains_key(&id) {
                self.turned_away = true;
                return;
            }
        }
        let before = self.addresses(id);
        let nearby = self.nearby.entry(id).or_default();
        nearby.said = now;
        nearby.search = self.search;
        self.tell_name(id);
        if self.addresses(id) != before
            && let Some(peer) = self.peers.get(&id)
        {
            peer.changed.notify_one();
        }
    }

    /// Tells what changed about the name of `id`, now or when it may be told.
    fn tell_name(&mut self, id: PeerId) {
        let Some(nearby) = self.nearby.get_mut(&id) else {
            return;
        };
        let name = nearby.said.as_ref().and_then(|it| it.pairing.clone());
        let name = name.filter(|_| self.pairing);
        let changed = nearby.told != name;
        let gone = nearby.said.is_none();
        if (changed || gone) && nearby.told_at.is_some_and(|it| it.elapsed() < STANDS) {
            self.late.notify_one();
            return;
        }
        if changed {
            nearby.told = name.clone();
            nearby.told_at = Some(Instant::now());
        }
        if gone {
            self.nearby.remove(&id);
        }
        if changed {
            self.tell(match name {
                Some(name) => LinkEvent::Found { id, name },
                None => LinkEvent::Lost(id),
            });
        }
    }

    fn tell_names(&mut self) {
        let ids: Vec<_> = self.nearby.keys().copied().collect();
        for id in ids {
            self.tell_name(id);
        }
    }

    fn start_search(&mut self) {
        self.search += 1;
        self.turned_away = false;
    }

    /// Whether a device that was turned away would get in now. It is heard of again only in a new
    /// search.
    fn missed_one(&self) -> bool {
        self.turned_away && self.nearby.len() < NEARBY
    }

    /// Forgets the devices only an earlier search found.
    fn forget_missing(&mut self) {
        let search = self.search;
        let missing = self.nearby.iter().filter(|(_, it)| it.search != search);
        let missing: Vec<_> = missing.map(|(id, _)| *id).collect();
        for id in missing {
            self.announced(id, None);
        }
    }
}

impl Inner {
    /// Announces this device and listens to what others announce. Starts anew now and then, and
    /// whenever this device's addresses change: mDNS stays on the network it was started on.
    pub(super) async fn discover(self: Arc<Self>) {
        self.spawn(self.clone().tell_late());
        let mut addresses = self.endpoint.watch_addr();
        loop {
            addresses.get();
            self.state().start_search();
            tokio::select! {
                () = self.listen() => {}
                () = self.missed_one() => {}
                () = sleep(LOOK_AGAIN) => {}
                () = self.look_again.notified() => {}
                // One change of network is several changes of address.
                _ = addresses.updated() => sleep(FIRST_RETRY).await,
            }
        }
    }

    /// Clears up after the last search, and waits until this one missed a device.
    async fn missed_one(&self) {
        loop {
            sleep(SHOW_UP).await;
            let mut state = self.state();
            state.forget_missing();
            if state.missed_one() {
                return;
            }
        }
    }

    async fn tell_late(self: Arc<Self>) {
        let late = self.state().late.clone();
        loop {
            late.notified().await;
            sleep(STANDS).await;
            self.state().tell_names();
        }
    }

    async fn listen(&self) {
        if let Err(err) = self.search().await {
            // Without it devices still meet at their known addresses.
            tracing::warn!("cannot look for devices on this network: {err}");
        }
        pending().await
    }

    async fn search(&self) -> io::Result<()> {
        let lookup = self.endpoint.address_lookup().map_err(io::Error::other)?;
        lookup.clear();
        let mdns = MdnsAddressLookup::builder()
            .discovery_cadence(DISCOVERY)
            .build(self.endpoint.id())
            .map_err(io::Error::other)?;
        let mut events = mdns.subscribe().await;
        lookup.add(Announcer(mdns));
        if self.state().events.is_none() {
            // The link closed meanwhile, and may have cleared the lookups before this one came.
            lookup.clear();
        }
        while let Some(event) = events.next().await {
            let (id, now) = match event {
                DiscoveryEvent::Discovered { endpoint_info, .. } => {
                    (endpoint_info.endpoint_id, Some(said(&endpoint_info)))
                }
                DiscoveryEvent::Expired { endpoint_id } => (endpoint_id, None),
                _ => continue,
            };
            self.state().announced(PeerId(*id.as_bytes()), now);
        }
        Ok(())
    }
}

/// Announces only. Looking a device up through mDNS too would keep its next announcement from
/// the subscriber, and with it that the device opened pairing.
#[derive(Debug)]
struct Announcer(MdnsAddressLookup);

impl AddressLookup for Announcer {
    fn publish(&self, data: &EndpointData) {
        self.0.publish(data);
    }
}

pub(super) fn announcement(name: &str) -> UserData {
    let room = UserData::MAX_LENGTH - PAIRING.len();
    let name = &name[..name.floor_char_boundary(room)];
    let data = UserData::try_from(format!("{PAIRING}{name}"));
    data.expect("the name was cut to fit")
}

fn said(info: &EndpointInfo) -> Said {
    let data = info.data.user_data();
    let pairing = data.and_then(|it| it.as_ref().strip_prefix(PAIRING));
    let addresses = info.data.ip_addrs().filter(|it| Bind::Lan.reaches(it));
    Said {
        addresses: addresses.copied().collect(),
        pairing: pairing.map(str::to_owned),
    }
}

#[cfg(test)]
mod tests {
    use iroh::{SecretKey, TransportAddr};
    use tokio::sync::mpsc;
    use tokio::time::advance;

    use super::super::Peer;
    use super::*;

    const PC: PeerId = PeerId([1; 32]);
    const LAPTOP: PeerId = PeerId([2; 32]);

    fn state() -> (State, mpsc::UnboundedReceiver<LinkEvent>) {
        let (events, told) = mpsc::unbounded_channel();
        let state = State {
            events: Some(events),
            ..State::default()
        };
        (state, told)
    }

    /// What a device with this user data looks like to the others.
    fn seen(data: Option<&str>) -> Said {
        let id = SecretKey::from_bytes(&[2; 32]).public();
        let public = ([8, 8, 8, 8], 20_000).into();
        let mut info = EndpointData::from_iter([address(), public].map(TransportAddr::Ip));
        info.set_user_data(data.map(|it| it.parse().unwrap()));
        said(&EndpointInfo::from_parts(id, info))
    }

    fn made_up(number: u16) -> PeerId {
        let mut id = [9; 32];
        id[..2].copy_from_slice(&number.to_be_bytes());
        PeerId(id)
    }

    fn address() -> SocketAddr {
        ([192, 168, 1, 8], 20_000).into()
    }

    fn found(told: &mut mpsc::UnboundedReceiver<LinkEvent>) -> Vec<(PeerId, Option<String>)> {
        let events = std::iter::from_fn(|| told.try_recv().ok());
        let found = events.map(|event| match event {
            LinkEvent::Found { id, name } => (id, Some(name)),
            LinkEvent::Lost(id) => (id, None),
            other => panic!("{other:?}"),
        });
        found.collect()
    }

    #[test]
    fn a_name_survives_the_announcement() {
        let announced = announcement("KaiC's PC: \u{1F5A5}");
        assert_eq!(announced.as_ref(), "feresa:KaiC's PC: \u{1F5A5}");
        let said = seen(Some(announced.as_ref()));
        assert_eq!(said.pairing.as_deref(), Some("KaiC's PC: \u{1F5A5}"));
        assert_eq!(said.addresses, [address()]);

        let cut = announcement(&"\u{e9}".repeat(300));
        assert_eq!(cut.as_ref().chars().count(), 7 + 119);
    }

    #[tokio::test(start_paused = true)]
    async fn only_a_device_that_announces_pairing_is_found() {
        let (mut state, mut told) = state();
        state.set_pairing(true);
        for data in [None, Some("another app"), Some("Feresa:PC")] {
            state.announced(LAPTOP, Some(seen(data)));
        }
        assert_eq!(found(&mut told), []);
        assert_eq!(state.addresses(LAPTOP), [address()]);

        state.announced(LAPTOP, Some(seen(Some("feresa:Laptop"))));
        state.announced(LAPTOP, Some(seen(Some("feresa:Laptop"))));
        assert_eq!(found(&mut told), [(LAPTOP, Some("Laptop".into()))]);
        advance(STANDS).await;
        state.announced(LAPTOP, Some(seen(None)));
        assert_eq!(found(&mut told), [(LAPTOP, None)]);
        assert_eq!(state.addresses(LAPTOP), [address()]);
    }

    #[test]
    fn devices_are_found_only_while_pairing_is_open_here() {
        let (mut state, mut told) = state();
        state.announced(LAPTOP, Some(seen(Some("feresa:Laptop"))));
        assert_eq!(found(&mut told), []);

        state.set_pairing(true);
        state.set_pairing(true);
        assert_eq!(found(&mut told), [(LAPTOP, Some("Laptop".into()))]);
        state.set_pairing(false);
        assert_eq!(found(&mut told), [(LAPTOP, None)]);
        state.announced(LAPTOP, None);
        assert_eq!(found(&mut told), []);
        assert_eq!(state.addresses(LAPTOP), []);
    }

    #[tokio::test(start_paused = true)]
    async fn devices_that_do_not_show_up_in_a_new_search_are_lost() {
        let (mut state, mut told) = state();
        state.set_pairing(true);
        state.announced(PC, Some(seen(Some("feresa:PC"))));
        state.announced(LAPTOP, Some(seen(Some("feresa:Laptop"))));
        found(&mut told);

        advance(STANDS).await;
        state.start_search();
        state.announced(LAPTOP, Some(seen(Some("feresa:Laptop"))));
        assert_eq!(found(&mut told), []);
        state.forget_missing();
        assert_eq!(found(&mut told), [(PC, None)]);
        state.forget_missing();
        assert_eq!(state.addresses(LAPTOP), [address()]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_device_that_keeps_changing_is_told_once_a_second() {
        let (mut state, mut told) = state();
        state.set_pairing(true);
        for change in 0..100 {
            let name = format!("feresa:{change}");
            state.announced(PC, Some(seen(Some(&name))));
        }
        assert_eq!(found(&mut told), [(PC, Some("0".into()))]);
        advance(STANDS).await;
        state.tell_names();
        state.tell_names();
        assert_eq!(found(&mut told), [(PC, Some("99".into()))]);

        for _ in 0..100 {
            state.announced(PC, None);
            assert_eq!(state.addresses(PC), []);
            state.announced(PC, Some(seen(Some("feresa:99"))));
        }
        state.announced(PC, None);
        assert_eq!(found(&mut told), []);
        advance(STANDS).await;
        state.tell_names();
        assert_eq!(found(&mut told), [(PC, None)]);
        assert!(state.nearby.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn made_up_devices_that_come_and_go_are_told_a_few_at_a_time() {
        let (mut state, mut told) = state();
        state.set_pairing(true);
        for id in (0..1000).map(made_up) {
            state.announced(id, Some(seen(Some("feresa:PC"))));
            state.announced(id, None);
        }
        assert_eq!(found(&mut told).len(), NEARBY);
        advance(STANDS).await;
        state.tell_names();
        assert_eq!(found(&mut told).len(), NEARBY);
        assert!(state.nearby.is_empty());
    }

    #[test]
    fn a_device_turned_away_is_searched_for_once_there_is_room() {
        let (mut state, _told) = state();
        for id in (0..NEARBY as u16).map(made_up) {
            state.announced(id, Some(seen(None)));
        }
        state.announced(made_up(0), None);
        assert!(!state.missed_one(), "nobody was turned away");
        state.announced(made_up(0), Some(seen(None)));

        state.announced(PC, Some(seen(None)));
        assert!(!state.missed_one(), "there is no room yet");
        state.announced(made_up(0), None);
        assert!(state.missed_one());
        state.start_search();
        assert!(!state.missed_one());
    }

    #[tokio::test]
    async fn made_up_devices_leave_room_for_the_paired_ones() {
        let (mut state, _told) = state();
        state.peers.insert(
            LAPTOP,
            Peer {
                addresses: Vec::new(),
                connections: Vec::new(),
                run: Default::default(),
                changed: Arc::default(),
                dialing: tokio::spawn(async {}).abort_handle(),
            },
        );
        for id in (0..1000).map(made_up) {
            state.announced(id, Some(seen(None)));
        }
        assert_eq!(state.nearby.len(), NEARBY);
        state.announced(PC, Some(seen(None)));
        assert_eq!(state.addresses(PC), []);
        state.announced(LAPTOP, Some(seen(None)));
        assert_eq!(state.addresses(LAPTOP), [address()]);
    }
}
