//! The real link: iroh between the devices on the home network, with no relay, no public lookup
//! and IPv4 only, since a global IPv6 address can lead out of the house.
//!
//! Every stream starts with a greeting from its opener that the other side answers, because QUIC
//! opens a stream without telling the other side. The greeting carries a number made at each
//! start, so a device that came back after a crash is told apart from its old connections.
//!
//! Anyone on the network can connect, so what a stranger can hold here has limits: how many
//! connections, for how long, and how much on each.

use std::collections::{HashMap, VecDeque};
use std::io::{self, ErrorKind};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::future::{BoxFuture, FutureExt, Shared};
use iroh::endpoint::{
    self, ApplicationClose, BindError, Connection, ConnectionError, IdleTimeout,
    QuicTransportConfig, RecvStream, SendStream, VarInt, presets,
};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, SecretKey, TransportAddr};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::runtime::Handle;
use tokio::sync::{Notify, Semaphore, mpsc};
use tokio::task::{AbortHandle, JoinHandle};
use tokio::time::{sleep, timeout};

use crate::{Incoming, Link, LinkEvent, Links, PeerId, PeerTarget, Started, Stream, refused};

mod discovery;
mod held;
mod who_is_at;

use discovery::{Nearby, announcement};
use who_is_at::who_is_at;

const LINK: &[u8] = b"feresa/link/1";
const PAIR: &[u8] = b"feresa/pair/1";

const KEEP_ALIVE: Duration = Duration::from_secs(5);
/// How long a device can be silent before it counts as gone.
const SILENCE: Duration = Duration::from_secs(15);
/// How long a device has to greet or answer a greeting when nobody else sets a limit.
const GREETING: Duration = Duration::from_secs(10);
const FIRST_RETRY: Duration = Duration::from_secs(1);
const LAST_RETRY: Duration = Duration::from_secs(30);

/// How long the other devices have to answer that this one closes. They are told at once.
const CLOSING: Duration = Duration::from_secs(3);
/// A little longer than the core before may take for that.
const PORT_WAIT: Duration = Duration::from_secs(4);
const PORT_AGAIN: Duration = Duration::from_millis(50);

/// Connections that have not greeted or shown a paired key yet.
const UNKNOWN: usize = 64;
/// Pairing streams from other devices at the same time.
const PAIRINGS: usize = 4;
/// What a connection may send before anyone here has read it, until its device is known as paired.
const LITTLE: VarInt = VarInt::from_u32(16 << 10);
/// Streams a paired device can have open at the same time.
const STREAMS: VarInt = VarInt::from_u32(100);

/// Why a connection was closed.
const CLOSED: VarInt = VarInt::from_u32(0);
/// This side has not paired the other, or is not pairing.
const REFUSED: VarInt = VarInt::from_u32(1);
/// A later start of the same device is connected.
const REPLACED: VarInt = VarInt::from_u32(2);
/// This side has surely not paired the other. An older Feresa says `REFUSED` for it, and also while
/// it starts or closes, when the two may be paired all the same.
const UNPAIRED: VarInt = VarInt::from_u32(3);

const EVENTS: usize = 256;

/// The time of the start, then a random part. The later start is the greater.
type Run = [u8; 16];

pub struct IrohLinks {
    pub bind: Bind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bind {
    /// Every IPv4 network of this device, with discovery.
    Lan,
    /// 127.0.0.1 and no discovery, for tests.
    Loopback,
}

impl Links for IrohLinks {
    fn start(&self, key: [u8; 32], name: String) -> BoxFuture<'static, io::Result<Started>> {
        start(self.bind, key, name).boxed()
    }
}

async fn start(bind: Bind, key: [u8; 32], name: String) -> io::Result<Started> {
    let run = new_run()?;
    let endpoint = open_endpoint(bind, SecretKey::from_bytes(&key)).await?;

    let (events, unread) = mpsc::unbounded_channel();
    let (forward, receiver) = mpsc::channel(EVENTS);
    tokio::spawn(forward_events(unread, forward));

    let inner = Arc::new(Inner {
        bind,
        endpoint,
        runtime: Handle::current(),
        run,
        name,
        state: Mutex::new(State {
            events: Some(events),
            ..State::default()
        }),
        look_again: Notify::new(),
        pairings: Arc::new(Semaphore::new(PAIRINGS)),
    });
    inner.spawn(inner.clone().accept());
    if bind == Bind::Lan {
        inner.spawn(inner.clone().discover());
    }
    Ok((Arc::new(IrohLink(inner)), receiver))
}

fn new_run() -> io::Result<Run> {
    let mut run = Run::default();
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let (time, random) = run.split_at_mut(8);
    time.copy_from_slice(&(since.unwrap_or_default().as_millis() as u64).to_be_bytes());
    getrandom::fill(random).map_err(io::Error::other)?;
    Ok(run)
}

async fn open_endpoint(bind: Bind, key: SecretKey) -> io::Result<Endpoint> {
    let bound = match bind {
        Bind::Loopback => endpoint(bind, &key, 0).await,
        Bind::Lan => match at_port(bind, &key, usual_port(&key)).await {
            Ok(endpoint) => Ok(endpoint),
            Err(_) => endpoint(bind, &key, 0).await,
        },
    };
    bound.map_err(io::Error::other)
}

/// The core before this one may still be closing its link, and other devices remember the port.
async fn at_port(bind: Bind, key: &SecretKey, port: u16) -> Result<Endpoint, BindError> {
    let deadline = Instant::now() + PORT_WAIT;
    loop {
        match endpoint(bind, key, port).await {
            Err(_) if Instant::now() < deadline => tokio::time::sleep(PORT_AGAIN).await,
            done => return done,
        }
    }
}

async fn endpoint(bind: Bind, key: &SecretKey, port: u16) -> Result<Endpoint, BindError> {
    let silence = IdleTimeout::try_from(SILENCE).expect("15 seconds fit");
    let transport = QuicTransportConfig::builder()
        .keep_alive_interval(KEEP_ALIVE)
        .max_idle_timeout(Some(silence))
        .max_concurrent_uni_streams(VarInt::from_u32(0))
        .max_concurrent_bidi_streams(VarInt::from_u32(1))
        .receive_window(LITTLE)
        // Nothing here reads datagrams, and the window does not count them.
        .datagram_receive_buffer_size(None)
        .build();
    Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .clear_ip_transports()
        .bind_addr((bind.ip(), port))
        .expect("an IPv4 address and no other")
        .secret_key(key.clone())
        .alpns(vec![LINK.to_vec(), PAIR.to_vec()])
        .transport_config(transport)
        .bind()
        .await
}

/// The same at every start, so the addresses other devices remember stay right. Below the ports
/// Windows hands out and sets aside for itself.
fn usual_port(key: &SecretKey) -> u16 {
    let id = key.public();
    let [a, b, ..] = *id.as_bytes();
    20_000 + u16::from_be_bytes([a, b]) % 20_000
}

async fn forward_events(
    mut unread: mpsc::UnboundedReceiver<LinkEvent>,
    events: mpsc::Sender<LinkEvent>,
) {
    while let Some(event) = unread.recv().await {
        if events.send(event).await.is_err() {
            return;
        }
    }
}

impl Bind {
    fn ip(self) -> Ipv4Addr {
        match self {
            Bind::Lan => Ipv4Addr::UNSPECIFIED,
            Bind::Loopback => Ipv4Addr::LOCALHOST,
        }
    }

    /// Whether `address` can be a device in the house. The link remembers and dials no other for a
    /// paired device: what a device says of itself is not proven before it is dialed.
    pub fn reaches(self, address: &SocketAddr) -> bool {
        match (self, address.ip()) {
            (Bind::Lan, IpAddr::V4(ip)) => ip.is_private() || ip.is_link_local(),
            (Bind::Lan, IpAddr::V6(_)) => false,
            (Bind::Loopback, ip) => ip.is_loopback(),
        }
    }
}

struct Inner {
    bind: Bind,
    endpoint: Endpoint,
    runtime: Handle,
    run: Run,
    name: String,
    state: Mutex<State>,
    look_again: Notify,
    pairings: Arc<Semaphore>,
}

#[derive(Default)]
struct State {
    /// `None` once the link is closed.
    events: Option<mpsc::UnboundedSender<LinkEvent>>,
    peers: HashMap<PeerId, Peer>,
    /// `peers` has been set.
    knows_peers: bool,
    pairing: bool,
    nearby: HashMap<PeerId, Nearby>,
    /// Counts the times discovery started.
    search: u64,
    /// Wakes `tell_late`.
    late: Arc<Notify>,
    closing: Option<Shared<BoxFuture<'static, ()>>>,
}

/// A paired device. Dropping it closes its connections.
struct Peer {
    addresses: Vec<SocketAddr>,
    /// More than one when both sides connected at the same moment. The newest is last.
    connections: Vec<Connection>,
    run: Run,
    /// Wakes the dialing: it went away, or may be somewhere else now.
    changed: Arc<Notify>,
    dialing: AbortHandle,
}

impl Peer {
    fn hang_up(&self, why: VarInt) {
        for connection in &self.connections {
            connection.close(why, b"");
        }
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.dialing.abort();
        self.hang_up(REFUSED);
    }
}

impl State {
    fn tell(&self, event: LinkEvent) {
        if let Some(events) = &self.events {
            // Fails only when nobody listens any more.
            let _ = events.send(event);
        }
    }

    fn turned_away_by(&self, id: PeerId) {
        // One that is connected has paired this device since.
        let is_away = |peer: &Peer| peer.connections.is_empty();
        if self.peers.get(&id).is_some_and(is_away) {
            self.tell(LinkEvent::Refused(id));
        }
    }

    fn addresses(&self, of: PeerId) -> Vec<SocketAddr> {
        let nearby = self.nearby.get(&of).and_then(|it| it.said.as_ref());
        let nearby = nearby.map(|it| &it.addresses);
        let known = self.peers.get(&of).map(|it| &it.addresses);
        nearby.into_iter().chain(known).flatten().copied().collect()
    }
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs until it is done or the link closes.
    fn spawn(&self, task: impl Future<Output: Send> + Send + 'static) -> JoinHandle<()> {
        let task = self.endpoint.closed().run_until(task);
        self.runtime.spawn(task.map(drop))
    }

    /// Closes in a task of its own, so it goes on when nobody waits for it.
    fn close(self: &Arc<Self>) -> Shared<BoxFuture<'static, ()>> {
        let mut state = self.state();
        if let Some(closing) = &state.closing {
            return closing.clone();
        }
        let events = state.events.take();
        for peer in state.peers.values() {
            peer.hang_up(CLOSED);
        }
        state.peers.clear();
        let endpoint = self.endpoint.clone();
        let closing = self.runtime.spawn(async move {
            // Up to a minute for a silent device whose answers were slow before, as after a sleep.
            let _ = timeout(CLOSING, endpoint.close()).await;
            drop(events);
        });
        let closing = closing.map(drop).boxed().shared();
        state.closing = Some(closing.clone());
        closing
    }

    fn set_paired(self: &Arc<Self>, peers: Vec<(PeerId, Vec<SocketAddr>)>) {
        let mut state = self.state();
        if state.events.is_none() {
            return;
        }
        state.knows_peers = true;
        let mut before = std::mem::take(&mut state.peers);
        for (id, mut addresses) in peers {
            addresses.retain(|it| self.bind.reaches(it));
            let peer = match before.remove(&id) {
                Some(mut peer) => {
                    peer.addresses = addresses;
                    peer.changed.notify_one();
                    peer
                }
                None => {
                    let changed = Arc::new(Notify::new());
                    let dialing = self.spawn(self.clone().keep_connected(id, changed.clone()));
                    Peer {
                        addresses,
                        connections: Vec::new(),
                        run: Run::default(),
                        changed,
                        dialing: dialing.abort_handle(),
                    }
                }
            };
            state.peers.insert(id, peer);
        }
        for (id, peer) in before {
            if !peer.connections.is_empty() {
                state.tell(LinkEvent::Offline(id));
            }
        }
    }

    fn set_pairing(&self, open: bool) {
        let mut state = self.state();
        if state.events.is_none() {
            return;
        }
        let announced = open.then(|| announcement(&self.name));
        self.endpoint.set_user_data_for_address_lookup(announced);
        state.set_pairing(open);
        if open {
            // Discovery may have been drowned since it started, which does not show.
            self.look_again.notify_one();
        }
    }

    fn connection(&self, to: PeerId) -> Option<Connection> {
        let state = self.state();
        let connections = &state.peers.get(&to)?.connections;
        let mut alive = connections.iter().rev();
        alive.find(|it| it.close_reason().is_none()).cloned()
    }

    async fn keep_connected(self: Arc<Self>, to: PeerId, changed: Arc<Notify>) {
        let mut wait = FIRST_RETRY;
        loop {
            if self.connection(to).is_some() {
                changed.notified().await;
                // Not at once: a device that keeps hanging up must not keep this one busy.
                sleep(FIRST_RETRY).await;
                wait = FIRST_RETRY;
                continue;
            }
            // News of the device waits its turn: a stranger can make it up, over and over.
            if self.dial(to).await.is_ok() {
                continue;
            }
            tokio::select! {
                () = sleep(wait) => wait = LAST_RETRY.min(wait * 2),
                () = changed.notified() => wait = FIRST_RETRY,
            }
        }
    }

    async fn dial(self: &Arc<Self>, to: PeerId) -> io::Result<Connection> {
        let addresses = self.state().addresses(to);
        let greeted = async {
            let connection = self.connect(to, addresses, LINK).await?;
            let greeting = self.greet(&connection).await;
            if greeting.is_err() && close_code(&connection) == Some(UNPAIRED) {
                self.state().turned_away_by(to);
            }
            let (_, _, run) = greeting?;
            io::Result::Ok((connection, run))
        };
        // Silence alone would not end it: whoever answers can keep it busy.
        let (connection, run) = timeout(SILENCE, greeted).await??;
        if !self.connected(to, &connection, run) {
            return Err(refused());
        }
        Ok(connection)
    }

    async fn connect(
        &self,
        to: PeerId,
        addresses: Vec<SocketAddr>,
        alpn: &[u8],
    ) -> io::Result<Connection> {
        let id = EndpointId::from_bytes(&to.0).map_err(out_of_reach)?;
        let to = EndpointAddr::from_parts(id, addresses.into_iter().map(TransportAddr::Ip));
        let connecting = self.endpoint.connect(to, alpn);
        connecting.await.map_err(out_of_reach)
    }

    /// Opens a stream that the other side has answered.
    async fn greet(&self, to: &Connection) -> io::Result<(SendStream, RecvStream, Run)> {
        let greeting = async {
            let (mut send, mut recv) = to.open_bi().await?;
            AsyncWriteExt::write_all(&mut send, &self.run).await?;
            let mut run = Run::default();
            AsyncReadExt::read_exact(&mut recv, &mut run).await?;
            io::Result::Ok((send, recv, run))
        };
        greeting.await.map_err(|err| match close_code(to) {
            Some(REFUSED | REPLACED | UNPAIRED) => refused(),
            _ => err,
        })
    }

    /// Takes in a connection both sides agreed on, unless `id` was unpaired meanwhile or a later
    /// start of it is connected.
    fn connected(self: &Arc<Self>, id: PeerId, connection: &Connection, run: Run) -> bool {
        let mut state = self.state();
        let Some(peer) = state.peers.get_mut(&id) else {
            connection.close(REFUSED, b"");
            return false;
        };
        let was_online = !peer.connections.is_empty();
        if was_online && run < peer.run {
            connection.close(REPLACED, b"");
            return false;
        }
        let started_again = was_online && run > peer.run;
        if started_again {
            peer.hang_up(REPLACED);
            peer.connections.clear();
        }
        connection.set_max_concurrent_bi_streams(STREAMS);
        connection.set_receive_window(VarInt::MAX);
        peer.run = run;
        peer.connections.push(connection.clone());
        if started_again {
            state.tell(LinkEvent::Offline(id));
        }
        if started_again || !was_online {
            state.tell(LinkEvent::Online(id));
        }
        self.spawn(self.clone().serve(id, connection.clone()));
        true
    }

    /// Takes the streams of a paired device until its connection ends.
    async fn serve(self: Arc<Self>, from: PeerId, connection: Connection) {
        while let Ok((send, recv)) = connection.accept_bi().await {
            let inner = self.clone();
            self.spawn(async move {
                let stream = inner.answer(send, recv).await?;
                let state = inner.state();
                if state.peers.contains_key(&from) {
                    state.tell(LinkEvent::Incoming(Incoming::Stream { from, stream }));
                }
                io::Result::Ok(())
            });
        }

        let mut state = self.state();
        let Some(peer) = state.peers.get_mut(&from) else {
            return;
        };
        let was_online = !peer.connections.is_empty();
        let ended = connection.stable_id();
        peer.connections.retain(|it| it.stable_id() != ended);
        if was_online && peer.connections.is_empty() {
            peer.changed.notify_one();
            state.tell(LinkEvent::Offline(from));
        }
    }

    /// Reads the greeting on a stream another device opened and answers it.
    async fn answer(&self, mut send: SendStream, recv: RecvStream) -> io::Result<Stream> {
        let (recv, _) = timeout(GREETING, read_greeting(recv)).await??;
        AsyncWriteExt::write_all(&mut send, &self.run).await?;
        Ok(stream(send, recv))
    }

    async fn accept(self: Arc<Self>) {
        let mut unknown = VecDeque::<AbortHandle>::new();
        while let Some(incoming) = self.endpoint.accept().await {
            unknown.retain(|it| !it.is_finished());
            // Has the sender prove its address, which costs this side nothing to wait for.
            if unknown.len() >= UNKNOWN / 2 && !incoming.remote_addr_validated() {
                let _ = incoming.retry();
                continue;
            }
            // An honest device is done in a moment, so the oldest is the one to give up.
            if unknown.len() >= UNKNOWN
                && let Some(oldest) = unknown.pop_front()
            {
                oldest.abort();
            }
            let meeting = timeout(GREETING, self.clone().meet(incoming));
            unknown.push_back(self.spawn(meeting).abort_handle());
        }
    }

    /// Finds out who connected, and lets in a stranger who came to pair.
    async fn meet(self: Arc<Self>, incoming: endpoint::Incoming) -> io::Result<()> {
        let connection = incoming.await.map_err(io::Error::other)?;
        let from = PeerId(*connection.remote_id().as_bytes());
        if connection.alpn() != PAIR {
            let (is_paired, is_sure) = {
                let state = self.state();
                let is_open = state.events.is_some();
                (
                    state.peers.contains_key(&from),
                    state.knows_peers && is_open,
                )
            };
            if is_paired {
                self.spawn(timeout(GREETING, self.clone().welcome(from, connection)));
            } else {
                connection.close(if is_sure { UNPAIRED } else { REFUSED }, b"");
            }
            return Ok(());
        }

        if !self.state().pairing {
            connection.close(REFUSED, b"");
            return Ok(());
        }
        let (mut send, recv) = connection.accept_bi().await?;
        let (recv, _) = read_greeting(recv).await?;
        let Ok(place) = self.pairings.clone().try_acquire_owned() else {
            connection.close(REFUSED, b"");
            return Ok(());
        };
        AsyncWriteExt::write_all(&mut send, &self.run).await?;
        let stream = self.pairing_stream(send, recv, Some(place));
        let state = self.state();
        if state.pairing {
            state.tell(LinkEvent::Incoming(Incoming::Pairing { from, stream }));
        } else {
            connection.close(REFUSED, b"");
        }
        Ok(())
    }

    async fn welcome(self: Arc<Self>, from: PeerId, connection: Connection) -> io::Result<()> {
        let (mut send, recv) = connection.accept_bi().await?;
        let (_recv, run) = read_greeting(recv).await?;
        if self.connected(from, &connection, run) {
            AsyncWriteExt::write_all(&mut send, &self.run).await?;
        }
        Ok(())
    }

    async fn open(self: Arc<Self>, to: PeerId) -> io::Result<Stream> {
        if !self.state().peers.contains_key(&to) {
            return Err(refused());
        }
        let connection = match self.connection(to) {
            Some(connection) => connection,
            None => match self.dial(to).await {
                Ok(connection) => connection,
                // It may have reached this one meanwhile.
                Err(err) => self.connection(to).ok_or(err)?,
            },
        };
        let (send, recv, _) = self.greet(&connection).await?;
        Ok(stream(send, recv))
    }

    async fn open_pairing(self: Arc<Self>, to: PeerTarget) -> io::Result<(PeerId, Stream)> {
        let (to, addresses) = match to {
            PeerTarget::Id(id) => (id, self.state().addresses(id)),
            PeerTarget::Address(address) => (who_is_at(address, self.bind).await?, vec![address]),
        };
        let connection = self.connect(to, addresses, PAIR).await?;
        let (send, recv, _) = self.greet(&connection).await?;
        Ok((to, self.pairing_stream(send, recv, None)))
    }
}

/// Why the other side closed the connection, once it has.
fn close_code(connection: &Connection) -> Option<VarInt> {
    match connection.close_reason()? {
        ConnectionError::ApplicationClosed(ApplicationClose { error_code, .. }) => Some(error_code),
        _ => None,
    }
}

async fn read_greeting(mut recv: RecvStream) -> io::Result<(RecvStream, Run)> {
    let mut run = Run::default();
    AsyncReadExt::read_exact(&mut recv, &mut run).await?;
    Ok((recv, run))
}

fn stream(send: SendStream, recv: RecvStream) -> Stream {
    Stream {
        send: Box::new(send),
        recv: Box::new(recv),
    }
}

fn out_of_reach(err: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(ErrorKind::HostUnreachable, err)
}

struct IrohLink(Arc<Inner>);

impl Link for IrohLink {
    fn id(&self) -> PeerId {
        PeerId(*self.0.endpoint.id().as_bytes())
    }

    fn addresses(&self) -> Vec<SocketAddr> {
        let addr = self.0.endpoint.addr();
        let reached = addr.ip_addrs().filter(|it| self.0.bind.reaches(it));
        reached.copied().collect()
    }

    fn set_paired(&self, peers: Vec<(PeerId, Vec<SocketAddr>)>) {
        self.0.set_paired(peers);
    }

    fn set_pairing(&self, open: bool) {
        self.0.set_pairing(open);
    }

    fn open(&self, to: PeerId) -> BoxFuture<'static, io::Result<Stream>> {
        self.0.clone().open(to).boxed()
    }

    fn open_pairing(&self, to: PeerTarget) -> BoxFuture<'static, io::Result<(PeerId, Stream)>> {
        self.0.clone().open_pairing(to).boxed()
    }

    fn close(&self) -> BoxFuture<'static, ()> {
        self.0.close().boxed()
    }
}

impl Drop for IrohLink {
    fn drop(&mut self) {
        drop(self.0.close());
    }
}

#[cfg(test)]
mod tests {
    use iroh::Watcher;

    use super::*;

    #[tokio::test]
    async fn no_public_service_is_configured() {
        let endpoint = open_endpoint(Bind::Loopback, SecretKey::from_bytes(&[1; 32]))
            .await
            .unwrap();
        assert_eq!(endpoint.addr().relay_urls().count(), 0);
        assert!(endpoint.home_relay_status().get().is_empty());
        assert!(endpoint.address_lookup().unwrap().is_empty());
        let sockets = endpoint.bound_sockets();
        assert!(!sockets.is_empty() && sockets.iter().all(|it| it.ip().is_loopback()));
        endpoint.close().await;
    }

    #[test]
    fn only_addresses_in_the_house_are_dialed_or_given_out() {
        let reached =
            |bind: Bind, ip: &str| bind.reaches(&(ip.parse::<IpAddr>().unwrap(), 1).into());
        for ip in ["192.168.1.8", "10.0.0.8", "172.16.0.8", "169.254.3.4"] {
            assert!(reached(Bind::Lan, ip), "{ip}");
            assert!(!reached(Bind::Loopback, ip), "{ip}");
        }
        for ip in [
            "8.8.8.8",
            "172.32.0.1",
            "100.64.0.1",
            "0.0.0.0",
            "224.0.0.251",
            "127.0.0.1",
        ] {
            assert!(!reached(Bind::Lan, ip), "{ip}");
        }
        for ip in ["2001:db8::1", "fe80::1", "::1", "::ffff:192.168.1.8"] {
            assert!(!reached(Bind::Lan, ip), "{ip}");
        }
        assert!(reached(Bind::Loopback, "127.0.0.1"));
    }

    #[tokio::test]
    async fn the_port_of_a_link_that_still_closes_is_waited_for() {
        let key = SecretKey::from_bytes(&[2; 32]);
        let (before, _events) = start(Bind::Loopback, key.to_bytes(), "before".into())
            .await
            .unwrap();
        let address = &before.addresses()[0];
        let port = address.port();
        assert!(endpoint(Bind::Loopback, &key, port).await.is_err());
        let closing = async {
            before.close().await;
            drop(before);
        };
        let (next, ()) = tokio::join!(at_port(Bind::Loopback, &key, port), closing);
        let next = next.unwrap();
        assert_eq!(next.bound_sockets()[0].port(), port);
        next.close().await;
    }

    #[test]
    fn a_later_start_is_the_greater() {
        let first = new_run().unwrap();
        feresa_testing::pause_blocking(
            Duration::from_millis(5),
            "the next start gets a later time",
        );
        assert!(new_run().unwrap() > first);
    }

    #[test]
    fn a_device_keeps_its_port_out_of_the_range_windows_hands_out() {
        for key in 0..=255 {
            let key = SecretKey::from_bytes(&[key; 32]);
            let port = usual_port(&key);
            assert!((20_000..40_000).contains(&port), "{port}");
            assert_eq!(usual_port(&key), port);
        }
    }
}
