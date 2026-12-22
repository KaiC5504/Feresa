//! A network inside one process, for tests, that can be cut and can lose replies. It uses no
//! timers, so paused tokio time works over it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};

use futures_util::future::{self, BoxFuture, FutureExt};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite, DuplexStream, ReadBuf, duplex};
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, watch};

use crate::{Incoming, Link, LinkEvent, Links, PeerId, PeerTarget, Started, Stream};

/// What one direction of a stream holds before its writer has to wait.
const BUFFER: usize = 64 << 10;
const EVENTS: usize = 1024;

/// A handle: clones are the same network.
#[derive(Clone)]
pub struct Network(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    devices: BTreeMap<PeerId, Device>,
    cut: BTreeSet<Pair>,
    online: BTreeSet<Pair>,
    found: BTreeSet<Pair>,
    connections: Vec<Connection>,
    replies_to_drop: HashMap<PeerId, usize>,
    last_start: u16,
    last_connection: u64,
}

struct Device {
    start: u16,
    name: String,
    address: SocketAddr,
    paired: Vec<PeerId>,
    pairing: bool,
    events: mpsc::Sender<LinkEvent>,
}

/// One open stream. Dropping `alive` breaks both of its ends.
struct Connection {
    id: u64,
    between: Pair,
    pairing: bool,
    alive: watch::Sender<()>,
}

/// Two devices, whichever way round they were given.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Pair(PeerId, PeerId);

impl Pair {
    fn new(a: PeerId, b: PeerId) -> Self {
        Pair(a.min(b), a.max(b))
    }
}

impl Network {
    pub fn new() -> Arc<Self> {
        Arc::new(Network(Arc::default()))
    }

    /// Breaks every stream between the two and keeps them apart until `heal`, whether or not
    /// they are started.
    pub fn cut(&self, a: PeerId, b: PeerId) {
        let mut state = self.state();
        state.cut.insert(Pair::new(a, b));
        state.settle();
    }

    pub fn heal(&self, a: PeerId, b: PeerId) {
        let mut state = self.state();
        state.cut.remove(&Pair::new(a, b));
        state.settle();
    }

    /// Loses the next `n` replies of `from`: what it writes on a stream another device opened.
    /// The stream breaks for the asker once the reply is written, and `from` is not told.
    pub fn drop_replies(&self, from: PeerId, n: usize) {
        self.state().replies_to_drop.insert(from, n);
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // A device's panic must not turn into a second one while its link is dropped.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn connect(
        &self,
        from: PeerId,
        start: u16,
        to: PeerTarget,
        pairing: bool,
    ) -> io::Result<(PeerId, Stream)> {
        let mut state = self.state();
        if !state.is_running(from, start) {
            return Err(io::Error::new(
                ErrorKind::NotConnected,
                "this link is closed",
            ));
        }
        let to = state.reach(from, to)?;
        let between = Pair::new(from, to);
        let accepted = if pairing {
            state.devices[&to].pairing
        } else {
            state.online.contains(&between)
        };
        if !accepted {
            return Err(refused());
        }

        state.last_connection += 1;
        let id = state.last_connection;
        let alive = watch::Sender::new(());
        let (our_send, their_recv) = duplex(BUFFER);
        let (their_send, our_recv) = duplex(BUFFER);
        let stream = |send, recv, reply| Stream {
            send: Box::new(SendEnd {
                pipe: send,
                broken: Broken::new(&alive),
                reply,
            }),
            recv: Box::new(RecvEnd {
                pipe: recv,
                broken: Broken::new(&alive),
            }),
        };
        let ours = stream(our_send, our_recv, Reply::Goes);
        let unsent = Reply::Unsent {
            network: self.clone(),
            from: to,
            connection: id,
        };
        let theirs = stream(their_send, their_recv, unsent);

        let incoming = if pairing {
            Incoming::Pairing {
                from,
                stream: theirs,
            }
        } else {
            Incoming::Stream {
                from,
                stream: theirs,
            }
        };
        if !state.devices[&to].tell(LinkEvent::Incoming(incoming)) {
            return Err(refused());
        }
        state.connections.retain(|open| !open.alive.is_closed());
        state.connections.push(Connection {
            id,
            between,
            pairing,
            alive,
        });
        Ok((to, ours))
    }

    /// Whether the reply `from` is about to write is one to lose, breaking its stream if so.
    fn loses_reply(&self, from: PeerId, connection: u64) -> bool {
        let mut state = self.state();
        match state.replies_to_drop.get_mut(&from) {
            Some(left) if *left > 0 => *left -= 1,
            _ => return false,
        }
        state.connections.retain(|open| open.id != connection);
        true
    }
}

impl Links for Network {
    fn start(&self, key: [u8; 32], name: String) -> BoxFuture<'static, io::Result<Started>> {
        let network = self.clone();
        async move {
            let id = PeerId(Sha256::digest(key).into());
            let (events, receiver) = mpsc::channel(EVENTS);
            let mut state = network.state();
            // A device that starts again without closing has crashed: its old link ends here.
            state.devices.remove(&id);
            state.settle();
            state.last_start += 1;
            let start = state.last_start;
            let address = SocketAddr::from((Ipv4Addr::LOCALHOST, start));
            state.devices.insert(
                id,
                Device {
                    start,
                    name,
                    address,
                    paired: Vec::new(),
                    pairing: false,
                    events,
                },
            );
            drop(state);
            let link = MemoryLink {
                network,
                id,
                start,
                address,
            };
            Ok((Arc::new(link) as Arc<dyn Link>, receiver))
        }
        .boxed()
    }
}

impl State {
    fn is_running(&self, id: PeerId, start: u16) -> bool {
        self.devices.get(&id).is_some_and(|it| it.start == start)
    }

    fn reach(&self, from: PeerId, to: PeerTarget) -> io::Result<PeerId> {
        let to = match to {
            PeerTarget::Id(id) => self.devices.contains_key(&id).then_some(id),
            PeerTarget::Address(address) => self
                .devices
                .iter()
                .find(|(_, device)| device.address == address)
                .map(|(id, _)| *id),
        };
        to.filter(|to| *to != from && !self.cut.contains(&Pair::new(from, *to)))
            .ok_or_else(|| io::Error::new(ErrorKind::HostUnreachable, "the device is out of reach"))
    }

    fn tell_both(&self, pair: &Pair, event: impl Fn(PeerId) -> LinkEvent) {
        for (to, other) in [(pair.0, pair.1), (pair.1, pair.0)] {
            if let Some(device) = self.devices.get(&to) {
                device.tell(event(other));
            }
        }
    }

    /// Works out again who is online and found after a change, tells the devices what is
    /// different, and breaks the streams that may no longer be.
    fn settle(&mut self) {
        let mut online = BTreeSet::new();
        let mut found = BTreeSet::new();
        for (a, device_a) in &self.devices {
            for (b, device_b) in self.devices.range(a..).skip(1) {
                let pair = Pair(*a, *b);
                if self.cut.contains(&pair) {
                    continue;
                }
                if device_a.paired.contains(b) && device_b.paired.contains(a) {
                    online.insert(pair);
                }
                if device_a.pairing && device_b.pairing {
                    found.insert(pair);
                }
            }
        }

        for pair in self.online.difference(&online) {
            self.tell_both(pair, LinkEvent::Offline);
        }
        for pair in self.found.difference(&found) {
            self.tell_both(pair, LinkEvent::Lost);
        }
        for pair in online.difference(&self.online) {
            self.tell_both(pair, LinkEvent::Online);
        }
        for pair in found.difference(&self.found) {
            self.tell_both(pair, |id| LinkEvent::Found {
                id,
                name: self.devices[&id].name.clone(),
            });
        }

        self.connections.retain(|open| {
            let Pair(a, b) = open.between;
            if open.pairing {
                let both_run = self.devices.contains_key(&a) && self.devices.contains_key(&b);
                both_run && !self.cut.contains(&open.between)
            } else {
                online.contains(&open.between)
            }
        });
        self.online = online;
        self.found = found;
    }
}

impl Device {
    /// False when nobody listens to the events any more.
    fn tell(&self, event: LinkEvent) -> bool {
        match self.events.try_send(event) {
            Ok(()) => true,
            Err(TrySendError::Closed(_)) => false,
            Err(TrySendError::Full(_)) => {
                panic!("{} left {EVENTS} link events unread", self.name)
            }
        }
    }
}

struct MemoryLink {
    network: Network,
    id: PeerId,
    /// Tells this link from a later one of the same device.
    start: u16,
    address: SocketAddr,
}

impl MemoryLink {
    fn change(&self, change: impl FnOnce(&mut Device)) {
        let mut state = self.network.state();
        if state.is_running(self.id, self.start) {
            change(state.devices.get_mut(&self.id).unwrap());
            state.settle();
        }
    }

    fn stop(&self) {
        let mut state = self.network.state();
        if state.is_running(self.id, self.start) {
            state.devices.remove(&self.id);
            state.settle();
        }
    }
}

impl Link for MemoryLink {
    fn id(&self) -> PeerId {
        self.id
    }

    fn addresses(&self) -> Vec<SocketAddr> {
        vec![self.address]
    }

    fn set_paired(&self, peers: Vec<(PeerId, Vec<SocketAddr>)>) {
        self.change(|device| device.paired = peers.into_iter().map(|(id, _)| id).collect());
    }

    fn set_pairing(&self, open: bool) {
        self.change(|device| device.pairing = open);
    }

    fn open(&self, to: PeerId) -> BoxFuture<'static, io::Result<Stream>> {
        let (network, from, start) = (self.network.clone(), self.id, self.start);
        async move {
            let (_, stream) = network.connect(from, start, PeerTarget::Id(to), false)?;
            Ok(stream)
        }
        .boxed()
    }

    fn open_pairing(&self, to: PeerTarget) -> BoxFuture<'static, io::Result<(PeerId, Stream)>> {
        let (network, from, start) = (self.network.clone(), self.id, self.start);
        async move { network.connect(from, start, to, true) }.boxed()
    }

    fn close(&self) -> BoxFuture<'static, ()> {
        self.stop();
        future::ready(()).boxed()
    }
}

impl Drop for MemoryLink {
    fn drop(&mut self) {
        self.stop();
    }
}

fn refused() -> io::Error {
    io::Error::new(
        ErrorKind::ConnectionRefused,
        "the device refused the connection",
    )
}

/// Resolves once the connection's `alive` is dropped; empty after that.
struct Broken(Option<BoxFuture<'static, ()>>);

impl Broken {
    fn new(alive: &watch::Sender<()>) -> Self {
        let mut alive = alive.subscribe();
        Broken(Some(
            async move {
                let _ = alive.changed().await;
            }
            .boxed(),
        ))
    }

    /// Fails once broken, and until then wakes the task when that happens.
    fn check(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        if let Some(broken) = &mut self.0
            && broken.poll_unpin(cx).is_pending()
        {
            return Ok(());
        }
        self.0 = None;
        Err(io::Error::new(
            ErrorKind::ConnectionReset,
            "the connection to the device was lost",
        ))
    }
}

struct RecvEnd {
    pipe: DuplexStream,
    broken: Broken,
}

impl AsyncRead for RecvEnd {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.broken.check(cx)?;
        Pin::new(&mut self.pipe).poll_read(cx, buf)
    }
}

struct SendEnd {
    pipe: DuplexStream,
    broken: Broken,
    reply: Reply,
}

enum Reply {
    Unsent {
        network: Network,
        from: PeerId,
        connection: u64,
    },
    Goes,
    Lost,
}

impl AsyncWrite for SendEnd {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if let Reply::Lost = self.reply {
            return Poll::Ready(Ok(buf.len()));
        }
        self.broken.check(cx)?;
        if let Reply::Unsent {
            network,
            from,
            connection,
        } = &self.reply
        {
            if network.loses_reply(*from, *connection) {
                self.reply = Reply::Lost;
                return Poll::Ready(Ok(buf.len()));
            }
            self.reply = Reply::Goes;
        }
        Pin::new(&mut self.pipe).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if let Reply::Lost = self.reply {
            return Poll::Ready(Ok(()));
        }
        self.broken.check(cx)?;
        Pin::new(&mut self.pipe).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if let Reply::Lost = self.reply {
            return Poll::Ready(Ok(()));
        }
        self.broken.check(cx)?;
        Pin::new(&mut self.pipe).poll_shutdown(cx)
    }
}
