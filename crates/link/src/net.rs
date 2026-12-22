//! The real link: iroh between the devices on the home network, with no relay, no public lookup
//! and IPv4 only, since a global IPv6 address can lead out of the house.
//!
//! Every stream starts with a greeting from its opener that the other side answers, because QUIC
//! opens a stream without telling the other side. The greeting carries a number made at each
//! start, so a device that came back after a crash is told apart from its old connections.

use std::collections::HashMap;
use std::future::pending;
use std::io::{self, ErrorKind};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use futures_util::StreamExt;
use futures_util::future::{BoxFuture, FutureExt};
use iroh::address_lookup::{AddressLookup, EndpointData, EndpointInfo, UserData};
use iroh::endpoint::{
    self, ApplicationClose, BindError, Connection, ConnectionError, IdleTimeout,
    QuicTransportConfig, RecvStream, SendStream, VarInt, presets,
};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, SecretKey, TransportAddr, Watcher};
use iroh_mdns_address_lookup::{DiscoveryEvent, MdnsAddressLookup};
use noq::crypto::rustls::QuicClientConfig;
use rustls::client::ResolvesClientCert;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime, alg_id};
use rustls::sign::CertifiedKey;
use rustls::{DigitallySignedStruct, SignatureScheme};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::runtime::Handle;
use tokio::sync::{Notify, mpsc};
use tokio::task::{AbortHandle, JoinHandle};
use tokio::time::{sleep, timeout};

use crate::{Incoming, Link, LinkEvent, Links, PeerId, PeerTarget, Started, Stream, refused};

const LINK: &[u8] = b"feresa/link/1";
const PAIR: &[u8] = b"feresa/pair/1";

const KEEP_ALIVE: Duration = Duration::from_secs(5);
/// How long a device can be silent before it counts as gone.
const SILENCE: Duration = Duration::from_secs(15);
/// How long a device has to greet or answer a greeting when nobody else sets a limit.
const GREETING: Duration = Duration::from_secs(10);
const FIRST_RETRY: Duration = Duration::from_secs(1);
const LAST_RETRY: Duration = Duration::from_secs(30);
/// The default asks the network every 0.7 seconds for as long as Feresa runs.
const DISCOVERY: Duration = Duration::from_secs(3);

/// What a connection is closed with when this side has not paired the other or is not pairing.
const REFUSED: VarInt = VarInt::from_u32(1);

/// Marks a device with pairing open in what it announces.
const PAIRING: &str = "feresa:";

const EVENTS: usize = 256;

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
    let mut run = Run::default();
    getrandom::fill(&mut run).map_err(io::Error::other)?;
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
            peers: HashMap::new(),
            pairing: false,
            nearby: HashMap::new(),
        }),
    });
    inner.spawn(inner.clone().accept());
    if bind == Bind::Lan {
        inner.spawn(inner.clone().discover());
    }
    Ok((Arc::new(IrohLink(inner)), receiver))
}

async fn open_endpoint(bind: Bind, key: SecretKey) -> io::Result<Endpoint> {
    let bound = match bind {
        Bind::Loopback => endpoint(bind, &key, 0).await,
        Bind::Lan => match endpoint(bind, &key, usual_port(&key)).await {
            Ok(endpoint) => Ok(endpoint),
            Err(_) => endpoint(bind, &key, 0).await,
        },
    };
    bound.map_err(io::Error::other)
}

async fn endpoint(bind: Bind, key: &SecretKey, port: u16) -> Result<Endpoint, BindError> {
    let silence = IdleTimeout::try_from(SILENCE).expect("15 seconds fit");
    let transport = QuicTransportConfig::builder()
        .keep_alive_interval(KEEP_ALIVE)
        .max_idle_timeout(Some(silence))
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

    /// Whether another device can dial `address`. With no network at all, iroh offers 127.0.0.1.
    fn reaches(self, address: &SocketAddr) -> bool {
        let ip = address.ip();
        !ip.is_unspecified() && (self == Bind::Loopback || !ip.is_loopback())
    }
}

struct Inner {
    bind: Bind,
    endpoint: Endpoint,
    runtime: Handle,
    run: Run,
    name: String,
    state: Mutex<State>,
}

struct State {
    /// `None` once the link is closed.
    events: Option<mpsc::UnboundedSender<LinkEvent>>,
    peers: HashMap<PeerId, Peer>,
    pairing: bool,
    nearby: HashMap<PeerId, Nearby>,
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

impl Drop for Peer {
    fn drop(&mut self) {
        self.dialing.abort();
        for connection in &self.connections {
            connection.close(REFUSED, b"");
        }
    }
}

/// What a device on the network announces about itself.
struct Nearby {
    addresses: Vec<SocketAddr>,
    /// Its name while it has pairing open.
    pairing: Option<String>,
}

impl State {
    fn tell(&self, event: LinkEvent) {
        if let Some(events) = &self.events {
            // Fails only when nobody listens any more.
            let _ = events.send(event);
        }
    }

    fn addresses(&self, of: PeerId) -> Vec<SocketAddr> {
        let nearby = self.nearby.get(&of).map(|it| &it.addresses);
        let known = self.peers.get(&of).map(|it| &it.addresses);
        nearby.into_iter().chain(known).flatten().copied().collect()
    }

    fn set_pairing(&mut self, open: bool) {
        if std::mem::replace(&mut self.pairing, open) == open {
            return;
        }
        for (&id, nearby) in &self.nearby {
            if let Some(name) = nearby.pairing.clone() {
                self.tell(match open {
                    true => LinkEvent::Found { id, name },
                    false => LinkEvent::Lost(id),
                });
            }
        }
    }

    /// Takes in what `id` announces now, or that it stopped.
    fn announced(&mut self, id: PeerId, now: Option<Nearby>) {
        let name = now.as_ref().and_then(|it| it.pairing.clone());
        let before = match now {
            Some(now) => self.nearby.insert(id, now),
            None => self.nearby.remove(&id),
        };
        let before = before.and_then(|it| it.pairing);
        if self.pairing && before != name {
            self.tell(match name {
                Some(name) => LinkEvent::Found { id, name },
                None => LinkEvent::Lost(id),
            });
        }
        if let Some(peer) = self.peers.get(&id) {
            peer.changed.notify_one();
        }
    }

    fn forget_nearby(&mut self) {
        let ids: Vec<_> = self.nearby.keys().copied().collect();
        for id in ids {
            self.announced(id, None);
        }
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

    async fn close(&self) {
        let events = {
            let mut state = self.state();
            state.peers.clear();
            state.events.take()
        };
        self.endpoint.close().await;
        drop(events);
    }

    fn set_paired(self: &Arc<Self>, peers: Vec<(PeerId, Vec<SocketAddr>)>) {
        let mut state = self.state();
        if state.events.is_none() {
            return;
        }
        let mut before = std::mem::take(&mut state.peers);
        for (id, addresses) in peers {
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
            tokio::select! {
                dialed = self.dial(to) => if dialed.is_ok() {
                    continue;
                },
                () = changed.notified() => {
                    wait = FIRST_RETRY;
                    continue;
                }
            }
            tokio::select! {
                () = sleep(wait) => wait = LAST_RETRY.min(wait * 2),
                () = changed.notified() => wait = FIRST_RETRY,
            }
        }
    }

    async fn dial(self: &Arc<Self>, to: PeerId) -> io::Result<Connection> {
        let addresses = self.state().addresses(to);
        let connection = self.connect(to, addresses, LINK).await?;
        let (_, _, run) = timeout(GREETING, self.greet(&connection)).await??;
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
        greeting.await.map_err(|err| match to.close_reason() {
            Some(ConnectionError::ApplicationClosed(ApplicationClose {
                error_code: REFUSED,
                ..
            })) => refused(),
            _ => err,
        })
    }

    /// Takes in a connection both sides agreed on, unless `id` was unpaired meanwhile.
    fn connected(self: &Arc<Self>, id: PeerId, connection: &Connection, run: Run) -> bool {
        let mut state = self.state();
        let Some(peer) = state.peers.get_mut(&id) else {
            connection.close(REFUSED, b"");
            return false;
        };
        let was_online = !peer.connections.is_empty();
        let started_again = was_online && peer.run != run;
        if started_again {
            for old in peer.connections.drain(..) {
                old.close(REFUSED, b"");
            }
        }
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
        while let Some(incoming) = self.endpoint.accept().await {
            self.spawn(self.clone().meet(incoming));
        }
    }

    async fn meet(self: Arc<Self>, incoming: endpoint::Incoming) -> io::Result<()> {
        let connection = incoming.await.map_err(io::Error::other)?;
        let from = PeerId(*connection.remote_id().as_bytes());
        let pairing = connection.alpn() == PAIR;
        let welcome = || {
            let state = self.state();
            match pairing {
                true => state.pairing,
                false => state.peers.contains_key(&from),
            }
        };
        if !welcome() {
            connection.close(REFUSED, b"");
            return Ok(());
        }

        let (mut send, recv) = timeout(GREETING, connection.accept_bi()).await??;
        let (recv, run) = timeout(GREETING, read_greeting(recv)).await??;
        if !pairing {
            if self.connected(from, &connection, run) {
                AsyncWriteExt::write_all(&mut send, &self.run).await?;
            }
            return Ok(());
        }
        if !welcome() {
            connection.close(REFUSED, b"");
            return Ok(());
        }
        AsyncWriteExt::write_all(&mut send, &self.run).await?;
        self.see_off(&send);
        let stream = stream(send, recv);
        let incoming = Incoming::Pairing { from, stream };
        self.state().tell(LinkEvent::Incoming(incoming));
        Ok(())
    }

    /// Keeps a pairing connection, which has no owner but its stream, until all that was written
    /// on it has arrived. It would close with the stream and lose the rest.
    fn see_off(&self, send: &SendStream) {
        self.spawn(send.stopped());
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
        self.see_off(&send);
        Ok((to, stream(send, recv)))
    }

    /// Announces this device and listens to what others announce, anew whenever this device's
    /// addresses change: mDNS stays on the network it was started on.
    async fn discover(self: Arc<Self>) {
        let mut addresses = self.endpoint.watch_addr();
        loop {
            addresses.get();
            let listening = async {
                // Without it devices still meet at their known addresses.
                if let Err(err) = self.listen().await {
                    tracing::warn!("cannot look for devices on this network: {err}");
                }
                pending().await
            };
            tokio::select! {
                () = listening => {}
                _ = addresses.updated() => {}
            }
            self.state().forget_nearby();
            // One change of network is several changes of address.
            sleep(FIRST_RETRY).await;
        }
    }

    async fn listen(&self) -> io::Result<()> {
        let lookup = self.endpoint.address_lookup().map_err(io::Error::other)?;
        lookup.clear();
        let mdns = MdnsAddressLookup::builder()
            .discovery_cadence(DISCOVERY)
            .build(self.endpoint.id())
            .map_err(io::Error::other)?;
        let mut events = mdns.subscribe().await;
        lookup.add(Announcer(mdns));
        while let Some(event) = events.next().await {
            let (id, now) = match event {
                DiscoveryEvent::Discovered { endpoint_info, .. } => {
                    (endpoint_info.endpoint_id, Some(nearby(&endpoint_info)))
                }
                DiscoveryEvent::Expired { endpoint_id } => (endpoint_id, None),
                _ => continue,
            };
            self.state().announced(PeerId(*id.as_bytes()), now);
        }
        Ok(())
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
        let inner = self.0.clone();
        async move { inner.close().await }.boxed()
    }
}

impl Drop for IrohLink {
    fn drop(&mut self) {
        // The other devices hear of it only if somebody is left to tell them.
        self.0.runtime.spawn(self.close());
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

fn announcement(name: &str) -> UserData {
    let room = UserData::MAX_LENGTH - PAIRING.len();
    let name = &name[..name.floor_char_boundary(room)];
    let data = UserData::try_from(format!("{PAIRING}{name}"));
    data.expect("the name was cut to fit")
}

fn nearby(info: &EndpointInfo) -> Nearby {
    let data = info.data.user_data();
    let pairing = data.and_then(|it| it.as_ref().strip_prefix(PAIRING));
    Nearby {
        addresses: info.data.ip_addrs().copied().collect(),
        pairing: pairing.map(str::to_owned),
    }
}

/// Asks the device at `address` for its key, which iroh wants to know before it connects. The
/// answer proves nothing: the connection made with it does.
async fn who_is_at(address: SocketAddr, bind: Bind) -> io::Result<PeerId> {
    let asker = Arc::new(KeyAsker::default());
    let mut tls = rustls::ClientConfig::builder_with_provider(iroh::tls::default_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(io::Error::other)?
        .dangerous()
        .with_custom_certificate_verifier(asker.clone())
        .with_client_cert_resolver(asker.clone());
    tls.alpn_protocols = vec![PAIR.to_vec()];
    tls.enable_sni = false;
    let tls = QuicClientConfig::try_from(tls).map_err(io::Error::other)?;

    let from = noq::Endpoint::client((IpAddr::V4(bind.ip()), 0).into())?;
    let config = noq::ClientConfig::new(Arc::new(tls));
    let asking = from
        .connect_with(config, address, "feresa.invalid")
        .map_err(out_of_reach)?;
    let hung_up = timeout(GREETING, asking).await;
    match asker.key.get() {
        Some(id) => Ok(*id),
        None => Err(match hung_up {
            Ok(Err(err)) => out_of_reach(err),
            _ => out_of_reach("nobody answered"),
        }),
    }
}

/// Keeps the key a device shows and hangs up.
#[derive(Debug, Default)]
struct KeyAsker {
    key: OnceLock<PeerId>,
}

/// iroh talks only to a client that says it could show a key too. This one hangs up before that.
impl ResolvesClientCert for KeyAsker {
    fn resolve(&self, _: &[&[u8]], _: &[SignatureScheme]) -> Option<Arc<CertifiedKey>> {
        None
    }

    fn only_raw_public_keys(&self) -> bool {
        true
    }

    fn has_certs(&self) -> bool {
        false
    }
}

impl ServerCertVerifier for KeyAsker {
    fn verify_server_cert(
        &self,
        shown: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if let Some(&key) = shown.last_chunk()
            && *rustls::sign::public_key_to_spki(&alg_id::ED25519, key) == **shown
        {
            let _ = self.key.set(PeerId(key));
        }
        Err(rustls::Error::General("only asking for the key".into()))
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::HandshakeNotComplete)
    }

    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::HandshakeNotComplete)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }

    fn requires_raw_public_keys(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PC: PeerId = PeerId([1; 32]);
    const LAPTOP: PeerId = PeerId([2; 32]);

    fn state() -> (State, mpsc::UnboundedReceiver<LinkEvent>) {
        let (events, told) = mpsc::unbounded_channel();
        let state = State {
            events: Some(events),
            peers: HashMap::new(),
            pairing: false,
            nearby: HashMap::new(),
        };
        (state, told)
    }

    /// What a device with this user data looks like to the others.
    fn seen(data: Option<&str>) -> Nearby {
        let id = SecretKey::from_bytes(&[2; 32]).public();
        let mut info = EndpointData::from_iter([TransportAddr::Ip(address())]);
        info.set_user_data(data.map(|it| it.parse().unwrap()));
        nearby(&EndpointInfo::from_parts(id, info))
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
    fn a_name_survives_the_announcement() {
        let announced = announcement("KaiC's PC: \u{1F5A5}");
        assert_eq!(announced.as_ref(), "feresa:KaiC's PC: \u{1F5A5}");
        let nearby = seen(Some(announced.as_ref()));
        assert_eq!(nearby.pairing.as_deref(), Some("KaiC's PC: \u{1F5A5}"));
        assert_eq!(nearby.addresses, [address()]);

        let cut = announcement(&"\u{e9}".repeat(300));
        assert_eq!(cut.as_ref().chars().count(), 7 + 119);
    }

    #[test]
    fn only_a_device_that_announces_pairing_is_found() {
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

    #[test]
    fn a_change_of_network_loses_the_devices_found_on_the_old_one() {
        let (mut state, mut told) = state();
        state.set_pairing(true);
        state.announced(PC, Some(seen(Some("feresa:PC"))));
        state.announced(LAPTOP, Some(seen(None)));
        found(&mut told);
        state.forget_nearby();
        assert_eq!(found(&mut told), [(PC, None)]);
        assert!(state.nearby.is_empty());
    }

    #[test]
    fn addresses_nobody_else_can_dial_are_left_out() {
        let reached = |bind: Bind, ip: [u8; 4]| bind.reaches(&(ip, 20_000).into());
        assert!(reached(Bind::Lan, [192, 168, 1, 8]));
        assert!(!reached(Bind::Lan, [0, 0, 0, 0]));
        assert!(!reached(Bind::Lan, [127, 0, 0, 1]));
        assert!(reached(Bind::Loopback, [127, 0, 0, 1]));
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
