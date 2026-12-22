//! Finding the other devices on this network, with mDNS.

use std::collections::BTreeMap;
use std::fmt;
use std::future::pending;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use iroh::address_lookup::{AddressLookup, EndpointData, UserData};
use iroh::{EndpointId, Watcher};
use swarm_discovery::{Discoverer, DropGuard, IpClass};
use tokio::sync::mpsc;
use tokio::time::{Duration, Instant, sleep};

use super::{Bind, FIRST_RETRY, Inner, State};
use crate::{LinkEvent, PeerId};

/// What Feresa is called on the network.
const SERVICE: &str = "feresa";
/// Devices ask the network this often for as long as Feresa runs.
const DISCOVERY: Duration = Duration::from_secs(3);
/// How often discovery starts anew: nothing tells when it no longer hears anyone.
const LOOK_AGAIN: Duration = Duration::from_secs(5 * 60);
/// How long devices found before have to show up again once it did.
const SHOW_UP: Duration = Duration::from_secs(15);

/// Devices to remember at the same time. Anyone can make up more.
const NEARBY: usize = 64;
/// How long what was told of a device stands before a change is told. Changes cost a stranger
/// nothing, and the core may be slow to take them in.
const STANDS: Duration = Duration::from_secs(1);

/// Where an announcement carries the user data.
const USER_DATA: &str = "user-data";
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
    /// whenever this device's addresses change: mDNS stays on the networks it was started on.
    pub(super) async fn discover(self: Arc<Self>) {
        self.spawn(self.clone().tell_late());
        let mut addresses = self.endpoint.watch_addr();
        loop {
            addresses.get();
            self.state().start_search();
            tokio::select! {
                () = self.listen() => {}
                () = self.clear_up() => {}
                () = sleep(LOOK_AGAIN) => {}
                () = self.look_again.notified() => {}
                // One change of network is several changes of address.
                _ = addresses.updated() => sleep(FIRST_RETRY).await,
            }
        }
    }

    /// Forgets what the last search found and this one did not.
    async fn clear_up(&self) {
        sleep(SHOW_UP).await;
        self.state().forget_missing();
        pending().await
    }

    async fn tell_late(self: Arc<Self>) {
        let late = self.state().late.clone();
        loop {
            late.notified().await;
            sleep(STANDS).await;
            self.state().tell_names();
        }
    }

    /// Returns when the search should start anew.
    async fn listen(&self) {
        if let Err(err) = self.search().await {
            // Without it devices still meet at their known addresses.
            tracing::warn!("cannot look for devices on this network: {err}");
            pending().await
        }
        // One packet that is too long ends a search on Windows.
        sleep(DISCOVERY).await;
    }

    async fn search(&self) -> io::Result<()> {
        let lookup = self.endpoint.address_lookup().map_err(io::Error::other)?;
        lookup.clear();
        let (hear, mut heard) = mpsc::unbounded_channel();
        let own = self.endpoint.id();
        let mdns = Discoverer::new_interactive(SERVICE.into(), own.to_z32())
            .with_cadence(DISCOVERY)
            .with_ip_class(IpClass::V4Only)
            .with_multicast_interfaces_v4(networks(self.endpoint.addr().ip_addrs()))
            .with_callback(move |id, peer| {
                let Ok(id) = EndpointId::from_z32(id) else {
                    return;
                };
                if id == own {
                    return;
                }
                let now = (!peer.is_expiry()).then(|| {
                    let addresses = peer.addrs().iter().map(|&it| it.into());
                    said(addresses, peer.txt_attribute(USER_DATA).flatten())
                });
                // Fails only when this search is over.
                let _ = hear.send((PeerId(*id.as_bytes()), now));
            })
            .spawn(&self.runtime)
            .map_err(io::Error::other)?;
        lookup.add(Announcer(mdns));
        if self.state().events.is_none() {
            // The link closed meanwhile, and may have cleared the lookups before this one came.
            lookup.clear();
        }
        while let Some((id, now)) = heard.recv().await {
            self.state().announced(id, now);
        }
        Ok(())
    }
}

/// Announces what the endpoint publishes, until it is dropped.
struct Announcer(DropGuard);

impl AddressLookup for Announcer {
    fn publish(&self, data: &EndpointData) {
        self.0.remove_all();
        let mut ports = BTreeMap::<u16, Vec<IpAddr>>::new();
        for address in data.ip_addrs().filter(|it| Bind::Lan.reaches(it)) {
            ports.entry(address.port()).or_default().push(address.ip());
        }
        for (port, ips) in ports {
            self.0.add(port, ips);
        }
        if let Some(data) = data.user_data() {
            let set = self
                .0
                .set_txt_attribute(USER_DATA.into(), Some(data.to_string()));
            set.expect("user data fits in an attribute");
        }
    }
}

impl fmt::Debug for Announcer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Announcer")
    }
}

/// This device's own address on every network it is on. Windows alone would pick one of them, and
/// with a VPN or a mobile hotspot that is not the Wi-Fi.
fn networks<'a>(addresses: impl Iterator<Item = &'a SocketAddr>) -> Vec<Ipv4Addr> {
    let reached = addresses.filter(|it| Bind::Lan.reaches(it));
    let mut networks: Vec<_> = reached
        .filter_map(|it| match it.ip() {
            IpAddr::V4(ip) => Some(ip),
            IpAddr::V6(_) => None,
        })
        .collect();
    networks.sort_unstable();
    networks.dedup();
    networks
}

pub(super) fn announcement(name: &str) -> UserData {
    let room = UserData::MAX_LENGTH - PAIRING.len();
    let name = &name[..name.floor_char_boundary(room)];
    let data = UserData::try_from(format!("{PAIRING}{name}"));
    data.expect("the name was cut to fit")
}

fn said(addresses: impl Iterator<Item = SocketAddr>, user_data: Option<&str>) -> Said {
    let pairing = user_data.and_then(|it| it.strip_prefix(PAIRING));
    Said {
        addresses: addresses.filter(|it| Bind::Lan.reaches(it)).collect(),
        pairing: pairing.map(str::to_owned),
    }
}

#[cfg(test)]
mod tests {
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
        let public = ([8, 8, 8, 8], 20_000).into();
        said([address(), public].into_iter(), data)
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
    fn every_network_in_the_house_is_searched_once() {
        let addresses = [
            ([100, 86, 9, 76], 20_000),
            ([192, 168, 137, 1], 20_000),
            ([192, 168, 0, 58], 20_000),
            ([192, 168, 0, 58], 30_000),
            ([8, 8, 8, 8], 20_000),
        ]
        .map(SocketAddr::from);
        let searched = networks(addresses.iter());
        assert_eq!(
            searched,
            [[192, 168, 0, 58], [192, 168, 137, 1]].map(Ipv4Addr::from)
        );
    }

    #[test]
    fn a_device_turned_away_gets_in_once_there_is_room() {
        let (mut state, _told) = state();
        for id in (0..NEARBY as u16).map(made_up) {
            state.announced(id, Some(seen(None)));
        }
        state.announced(PC, Some(seen(None)));
        assert_eq!(state.addresses(PC), []);
        state.announced(made_up(0), None);
        state.announced(PC, Some(seen(None)));
        assert_eq!(state.addresses(PC), [address()]);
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
