//! The one connection to the PC: what was asked over it, and what came back.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr, UdpSocket};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use feresa_phone_protocol::{Reply, Request, RequestFrame, VERSION, encode};
use iroh::TransportAddr;
use iroh::endpoint::{Connection, Path};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use crate::{LinkPath, PhoneError};

/// How long the PC may send nothing at all, not even an acknowledgement, after it was asked
/// something. iOS can take an app's sockets without a word, and a connection's own limit is far
/// longer than the owner waits.
const SILENCE: Duration = Duration::from_millis(2500);
/// The same just after connecting, which has shown that the PC is there but not yet how slow
/// the way to it is.
const NEW_SILENCE: Duration = Duration::from_secs(8);
const NEW: Duration = Duration::from_secs(5);

/// What a reply answers.
pub enum What {
    Hello,
    Home,
    Chat(String),
    Older {
        thread_id: String,
        before: u32,
        tell: oneshot::Sender<Result<(), PhoneError>>,
    },
    Answer(String),
    Push(u64),
    /// A message, or a part of a picture that goes with it.
    Message(String),
    /// Anything asked for once, whose reply is all there is to it.
    Call(oneshot::Sender<Result<Reply, PhoneError>>),
    Log,
    /// What the PC has for this phone.
    Offered,
    /// Which other devices take this phone.
    Devices,
    /// A part of a file, or something about a batch of them, answered with whatever comes.
    File(oneshot::Sender<Reply>),
    /// A batch of files that is called off.
    Dropped(String),
    Unpair(oneshot::Sender<bool>),
    Nothing,
}

impl What {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Hello => "hello",
            Self::Home => "home",
            Self::Chat(_) => "chat",
            Self::Older { .. } => "older rows",
            Self::Answer(_) => "answer",
            Self::Push(_) => "push setup",
            Self::Message(_) => "message",
            Self::Call(_) => "call",
            Self::Log => "log",
            Self::Offered => "offered files",
            Self::Devices => "other devices",
            Self::File(_) => "file",
            Self::Dropped(_) => "dropped files",
            Self::Unpair(_) => "unpair",
            Self::Nothing => "close chat",
        }
    }
}

pub struct Link {
    pub conn: Connection,
    far: watch::Receiver<bool>,
    out: mpsc::UnboundedSender<Vec<u8>>,
    since: Instant,
    version: AtomicU32,
    asked: Mutex<Asked>,
}

#[derive(Default)]
struct Asked {
    ended: bool,
    last_id: u64,
    waiting: HashMap<u64, What>,
    unheard: Option<Unheard>,
}

struct Unheard {
    give_up: Instant,
    /// Datagrams received when it was asked.
    received: u64,
}

impl Link {
    /// While `far` is set, the PC counts as reached over the internet.
    pub fn new(
        conn: Connection,
        out: mpsc::UnboundedSender<Vec<u8>>,
        far: watch::Receiver<bool>,
    ) -> Self {
        Self {
            conn,
            far,
            out,
            since: Instant::now(),
            version: AtomicU32::new(VERSION),
            asked: Mutex::default(),
        }
    }

    fn asked(&self) -> MutexGuard<'_, Asked> {
        self.asked.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn ask(&self, request: Request, what: What) {
        let received = self.received();
        let mut asked = self.asked();
        if asked.ended {
            return;
        }
        asked.last_id += 1;
        let id = asked.last_id;
        let Ok(bytes) = encode(&RequestFrame { id, request }) else {
            return;
        };
        asked.waiting.insert(id, what);
        asked.unheard.get_or_insert_with(|| {
            let now = Instant::now();
            let limit = match now - self.since < NEW {
                true => NEW_SILENCE,
                false => SILENCE,
            };
            Unheard {
                give_up: now + limit,
                received,
            }
        });
        let _ = self.out.send(bytes);
    }

    pub fn answered(&self, id: u64) -> Option<What> {
        self.asked().waiting.remove(&id)
    }

    /// Lets go of everything that still waits; whoever asked finds out by that.
    pub fn end(&self) {
        let mut asked = self.asked();
        asked.ended = true;
        asked.waiting.clear();
    }

    fn received(&self) -> u64 {
        self.conn.stats().udp_rx.datagrams
    }

    /// Returns once the PC has left a request without any sign of life for too long.
    pub async fn silent(&self) {
        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let received = self.received();
            let mut asked = self.asked();
            match &asked.unheard {
                Some(unheard) if received > unheard.received => asked.unheard = None,
                Some(unheard) if Instant::now() > unheard.give_up => return,
                _ => {}
            }
        }
    }

    /// The way the connection takes now, and the PC's address on it.
    pub fn path(&self) -> Option<(LinkPath, TransportAddr)> {
        let (path, addr) = path_of(&self.conn)?;
        match *self.far.borrow() {
            true => Some((LinkPath::Internet, addr)),
            false => Some((path, addr)),
        }
    }

    /// The version both sides speak is the lower one; this is the PC's.
    pub fn version(&self) -> u32 {
        self.version.load(Ordering::Relaxed)
    }

    pub fn set_version(&self, version: u32) {
        self.version.store(version, Ordering::Relaxed);
    }
}

fn path_of(conn: &Connection) -> Option<(LinkPath, TransportAddr)> {
    let paths = conn.paths();
    let path = paths.iter().find(Path::is_selected)?;
    let addr = path.remote_addr().clone();
    let kind = match &addr {
        TransportAddr::Ip(addr) if same_network(addr.ip().to_canonical()) => LinkPath::SameNetwork,
        TransportAddr::Ip(_) => LinkPath::Internet,
        _ => LinkPath::Relay,
    };
    Some((kind, addr))
}

fn same_network(pc: IpAddr) -> bool {
    match pc {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || ip.is_loopback(),
        IpAddr::V6(ip) => {
            ip.is_loopback()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || own_v6().is_some_and(|own| own.segments()[..4] == ip.segments()[..4])
        }
    }
}

/// This phone's public IPv6 address. Connecting a UDP socket only picks a route; it sends
/// nothing.
fn own_v6() -> Option<Ipv6Addr> {
    let socket = UdpSocket::bind("[::]:0").ok()?;
    socket.connect("[2606:4700:4700::1111]:53").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V6(ip) => Some(ip),
        IpAddr::V4(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_addresses_are_told_from_far_ones() {
        for near in ["192.168.1.4", "10.0.0.9", "127.0.0.1", "fe80::1", "fd12::3"] {
            assert!(same_network(near.parse().unwrap()), "{near}");
        }
        for far in ["203.0.113.5", "100.64.0.1", "2001:db8::1"] {
            assert!(!same_network(far.parse().unwrap()), "{far}");
        }
    }
}
