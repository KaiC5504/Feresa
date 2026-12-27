//! A network inside one process, for tests, that can be cut, stall and lose replies. It uses
//! no timers, so paused tokio time works over it.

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

use crate::{Incoming, Link, LinkEvent, Links, PeerId, PeerTarget, Started, Stream, refused};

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
    stalled: BTreeSet<Pair>,
    online: BTreeSet<Pair>,
    found: BTreeSet<Pair>,
    /// The first has the second paired, which does not have the first.
    refused: BTreeSet<(PeerId, PeerId)>,
    connections: Vec<Connection>,
    replies_to_drop: HashMap<PeerId, Losses>,
    /// How many more streams a device opens before it is cut from the one it opens then.
    opens_left: HashMap<PeerId, usize>,
    /// Told of every change, for the opens that wait out a stall.
    settled: watch::Sender<()>,
    last_start: u16,
    last_connection: u64,
}

struct Device {
    start: u16,
    name: String,
    address: SocketAddr,
    paired: Vec<PeerId>,
    /// `paired` has been set.
    knows_peers: bool,
    pairing: bool,
    events: mpsc::Sender<LinkEvent>,
}

struct Losses {
    after: usize,
    left: usize,
}

/// One open stream. Dropping `stalled` breaks both of its ends.
struct Connection {
    id: u64,
    between: Pair,
    pairing: bool,
    lost_reply: bool,
    stalled: watch::Sender<bool>,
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

    /// Holds back everything between the two until `heal`, as when one goes to sleep: reads and
    /// opens wait, and nothing fails or is announced. `cut`, unpairing and closing still show at
    /// once.
    pub fn stall(&self, a: PeerId, b: PeerId) {
        let mut state = self.state();
        state.stalled.insert(Pair::new(a, b));
        state.settle();
    }

    /// Ends a cut or a stall. What was written during a stall arrives.
    pub fn heal(&self, a: PeerId, b: PeerId) {
        let mut state = self.state();
        state.cut.remove(&Pair::new(a, b));
        state.stalled.remove(&Pair::new(a, b));
        state.settle();
    }

    /// Lets the next `after` replies of `from` through and loses the `n` that follow. A reply is
    /// all it writes on one stream another device opened, counted at the first write. The stream
    /// then breaks for the asker, and `from` is not told.
    pub fn drop_replies(&self, from: PeerId, after: usize, n: usize) {
        let losses = Losses { after, left: n };
        self.state().replies_to_drop.insert(from, losses);
    }

    /// Lets `from` open `after` more streams, and cuts it from the device it opens the next to.
    pub fn cut_at_open(&self, from: PeerId, after: usize) {
        self.state().opens_left.insert(from, after);
    }

    /// How many streams were ever opened.
    pub fn opened(&self) -> u64 {
        self.state().last_connection
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // A device's panic must not turn into a second one while its link is dropped.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn connect(
        self,
        from: PeerId,
        start: u16,
        to: PeerTarget,
        pairing: bool,
    ) -> io::Result<(PeerId, Stream)> {
        let mut settled = self.state().settled.subscribe();
        loop {
            if let Some(connected) = self.try_connect(from, start, to, pairing)? {
                return Ok(connected);
            }
            // The sender is in the state `self` keeps alive, so this cannot fail.
            let _ = settled.changed().await;
        }
    }

    /// `None` while the network between the two is stalled.
    fn try_connect(
        &self,
        from: PeerId,
        start: u16,
        to: PeerTarget,
        pairing: bool,
    ) -> io::Result<Option<(PeerId, Stream)>> {
        let mut state = self.state();
        if !state.is_running(from, start) {
            return Err(io::Error::new(
                ErrorKind::NotConnected,
                "this link is closed",
            ));
        }
        let to = state.reach(from, to)?;
        let between = Pair::new(from, to);
        if !pairing && !state.devices[&from].paired.contains(&to) {
            return Err(refused());
        }
        if state.stalled.contains(&between) {
            return Ok(None);
        }
        let there = &state.devices[&to];
        let accepted = if pairing {
            there.pairing
        } else {
            there.paired.contains(&from)
        };
        if !accepted {
            return Err(refused());
        }

        match state.opens_left.get_mut(&from) {
            Some(0) => {
                state.opens_left.remove(&from);
                state.cut.insert(between);
                state.settle();
                return Err(io::Error::new(ErrorKind::HostUnreachable, "cut"));
            }
            Some(left) => *left -= 1,
            None => {}
        }

        state.last_connection += 1;
        let id = state.last_connection;
        let stalled = watch::Sender::new(false);
        let (our_send, their_recv) = duplex(BUFFER);
        let (their_send, our_recv) = duplex(BUFFER);
        let stream = |send, recv, reply| Stream {
            send: Box::new(SendEnd {
                pipe: send,
                line: Line::new(&stalled),
                reply,
            }),
            recv: Box::new(RecvEnd {
                pipe: recv,
                line: Line::new(&stalled),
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
        state.connections.retain(|open| !open.stalled.is_closed());
        state.connections.push(Connection {
            id,
            between,
            pairing,
            lost_reply: false,
            stalled,
        });
        Ok(Some((to, ours)))
    }

    /// Whether the reply `from` is about to write is one to lose, breaking its stream if so.
    fn loses_reply(&self, from: PeerId, connection: u64) -> bool {
        let mut state = self.state();
        match state.replies_to_drop.get_mut(&from) {
            Some(Losses { after: 0, left }) if *left > 0 => *left -= 1,
            Some(Losses { after, .. }) => {
                *after = after.saturating_sub(1);
                return false;
            }
            None => return false,
        }
        if let Some(open) = state.connections.iter_mut().find(|it| it.id == connection) {
            open.lost_reply = true;
        }
        state.settle();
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
                    knows_peers: false,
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
        let mut refused = BTreeSet::new();
        for (a, device_a) in &self.devices {
            for (b, device_b) in self.devices.range(a..).skip(1) {
                let pair = Pair(*a, *b);
                if self.cut.contains(&pair) {
                    continue;
                }
                // Neither side can learn anything new of the other over a stalled network.
                let stalled = self.stalled.contains(&pair);
                if device_a.paired.contains(b)
                    && device_b.paired.contains(a)
                    && (!stalled || self.online.contains(&pair))
                {
                    online.insert(pair);
                }
                if device_a.pairing && device_b.pairing && (!stalled || self.found.contains(&pair))
                {
                    found.insert(pair);
                }
                for (one, id, other, other_id) in
                    [(device_a, *a, device_b, *b), (device_b, *b, device_a, *a)]
                {
                    let turned_away = one.paired.contains(&other_id)
                        && other.knows_peers
                        && !other.paired.contains(&id);
                    if turned_away && (!stalled || self.refused.contains(&(id, other_id))) {
                        refused.insert((id, other_id));
                    }
                }
            }
        }

        for pair in self.online.difference(&online) {
            self.tell_both(pair, LinkEvent::Offline);
        }
        for pair in self.found.difference(&found) {
            self.tell_both(pair, LinkEvent::Lost);
        }
        for (turned_away, by) in refused.difference(&self.refused) {
            self.devices[turned_away].tell(LinkEvent::Refused(*by));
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
            let stalled = self.stalled.contains(&open.between);
            open.stalled
                .send_if_modified(|was| std::mem::replace(was, stalled) != stalled);
            if open.lost_reply && !stalled {
                return false;
            }
            if open.pairing {
                let both_run = self.devices.contains_key(&a) && self.devices.contains_key(&b);
                both_run && !self.cut.contains(&open.between)
            } else {
                online.contains(&open.between)
            }
        });
        self.online = online;
        self.found = found;
        self.refused = refused;
        self.settled.send_replace(());
    }
}

impl Device {
    /// False when nobody listens to the events any more.
    fn tell(&self, event: LinkEvent) -> bool {
        match self.events.try_send(event) {
            Ok(()) => true,
            Err(TrySendError::Closed(_)) => false,
            // A second panic, in a link's `Drop`, would abort and hide the first.
            Err(TrySendError::Full(_)) if std::thread::panicking() => false,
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
        self.change(|device| {
            device.paired = peers.into_iter().map(|(id, _)| id).collect();
            device.knows_peers = true;
        });
    }

    fn set_pairing(&self, open: bool) {
        self.change(|device| device.pairing = open);
    }

    fn open(&self, to: PeerId) -> BoxFuture<'static, io::Result<Stream>> {
        let (network, from, start) = (self.network.clone(), self.id, self.start);
        async move {
            let to = PeerTarget::Id(to);
            let (_, stream) = network.connect(from, start, to, false).await?;
            Ok(stream)
        }
        .boxed()
    }

    fn open_pairing(&self, to: PeerTarget) -> BoxFuture<'static, io::Result<(PeerId, Stream)>> {
        let (network, from, start) = (self.network.clone(), self.id, self.start);
        network.connect(from, start, to, true).boxed()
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

/// One end's view of its connection.
struct Line {
    stalled: bool,
    /// Resolves at the next change, to nothing when the connection is broken; `None` after that.
    change: Option<BoxFuture<'static, Option<watch::Receiver<bool>>>>,
}

impl Line {
    fn new(stalled: &watch::Sender<bool>) -> Self {
        Line {
            stalled: *stalled.borrow(),
            change: Some(Self::next(stalled.subscribe())),
        }
    }

    fn next(mut line: watch::Receiver<bool>) -> BoxFuture<'static, Option<watch::Receiver<bool>>> {
        async move { line.changed().await.ok().map(|()| line) }.boxed()
    }

    /// Whether the line is stalled, or an error once broken. Wakes the task when that changes.
    fn is_stalled(&mut self, cx: &mut Context<'_>) -> io::Result<bool> {
        while let Some(change) = &mut self.change {
            let Poll::Ready(line) = change.poll_unpin(cx) else {
                return Ok(self.stalled);
            };
            self.change = line.map(|line| {
                self.stalled = *line.borrow();
                Self::next(line)
            });
        }
        Err(io::Error::new(
            ErrorKind::ConnectionReset,
            "the connection to the device was lost",
        ))
    }
}

struct RecvEnd {
    pipe: DuplexStream,
    line: Line,
}

impl AsyncRead for RecvEnd {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.line.is_stalled(cx)? {
            return Poll::Pending;
        }
        Pin::new(&mut self.pipe).poll_read(cx, buf)
    }
}

struct SendEnd {
    pipe: DuplexStream,
    line: Line,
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
        let stalled = self.line.is_stalled(cx)?;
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
        match Pin::new(&mut self.pipe).poll_write(cx, buf) {
            // That the other side stopped reading is not known here until the line is back.
            Poll::Ready(Err(_)) if stalled => Poll::Pending,
            written => written,
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if let Reply::Lost = self.reply {
            return Poll::Ready(Ok(()));
        }
        self.line.is_stalled(cx)?;
        Pin::new(&mut self.pipe).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if let Reply::Lost = self.reply {
            return Poll::Ready(Ok(()));
        }
        self.line.is_stalled(cx)?;
        Pin::new(&mut self.pipe).poll_shutdown(cx)
    }
}
