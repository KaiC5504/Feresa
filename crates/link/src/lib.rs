//! How the owner's devices reach each other. The core uses only the traits here, so its tests
//! run two cores in one process over `memory` with nothing on the network.

use std::fmt;
use std::io::{self, ErrorKind};
use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::Arc;

use futures_util::future::BoxFuture;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;

pub mod frame;
pub mod memory;
pub mod net;
pub mod pairing;

/// The version of what devices say to each other over a link.
pub const LINK_VERSION: u32 = 4;

/// A device, by its public key. Written as 64 hex digits.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PeerId(pub [u8; 32]);

impl fmt::Display for PeerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for PeerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PeerId({self})")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadPeerId;

impl fmt::Display for BadPeerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a device id is 64 hex digits")
    }
}

impl std::error::Error for BadPeerId {}

impl FromStr for PeerId {
    type Err = BadPeerId;

    fn from_str(text: &str) -> Result<Self, BadPeerId> {
        let digit = |c: u8| char::from(c).to_digit(16).ok_or(BadPeerId);
        if text.len() != 64 {
            return Err(BadPeerId);
        }
        let mut id = [0; 32];
        for (byte, pair) in id.iter_mut().zip(text.as_bytes().as_chunks::<2>().0) {
            *byte = (digit(pair[0])? << 4 | digit(pair[1])?) as u8;
        }
        Ok(PeerId(id))
    }
}

/// Dropping `send` ends the other side's reads once they have everything written before it.
pub struct Stream {
    pub send: Box<dyn AsyncWrite + Send + Unpin>,
    pub recv: Box<dyn AsyncRead + Send + Unpin>,
}

impl fmt::Debug for Stream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Stream").finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub enum Incoming {
    /// From a paired device.
    Stream { from: PeerId, stream: Stream },
    /// From any device, and only while pairing is open.
    Pairing { from: PeerId, stream: Stream },
}

#[derive(Debug)]
pub enum LinkEvent {
    Incoming(Incoming),
    /// Another device with pairing open, seen while it is open here too.
    Found {
        id: PeerId,
        name: String,
    },
    /// It closed pairing or went away, or pairing closed here.
    Lost(PeerId),
    /// A paired device can be reached, and has this one paired too.
    Online(PeerId),
    /// It went away, or either side unpaired the other.
    Offline(PeerId),
    /// A paired device that is not online turned this one away: it does not have it paired. Told
    /// again each time.
    Refused(PeerId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerTarget {
    Id(PeerId),
    Address(SocketAddr),
}

/// This device's end of the link. Dropping it closes it.
pub trait Link: Send + Sync {
    fn id(&self) -> PeerId;

    fn addresses(&self) -> Vec<SocketAddr>;

    /// Replaces the whole list, each with its last known addresses. Leaving a device out closes
    /// its connection and every stream on it, but not its pairing streams.
    fn set_paired(&self, peers: Vec<(PeerId, Vec<SocketAddr>)>);

    /// Announces this device by name and accepts strangers, for pairing only. Closing it does
    /// not end a pairing stream that is already open.
    fn set_pairing(&self, open: bool);

    /// The stream reaches `to` without waiting for the first bytes written here. Fails when `to`
    /// is out of reach or either side has not paired the other, and then `to` hears nothing of
    /// it. Can wait long on a device that stopped answering, so callers set their own limit.
    fn open(&self, to: PeerId) -> BoxFuture<'static, io::Result<Stream>>;

    /// As `open`, but fails unless `to` has pairing open, paired or not.
    fn open_pairing(&self, to: PeerTarget) -> BoxFuture<'static, io::Result<(PeerId, Stream)>>;

    /// Ends every stream, and then the events.
    fn close(&self) -> BoxFuture<'static, ()>;
}

/// Makes this device's link when it is first needed.
pub trait Links: Send + Sync {
    fn start(&self, key: [u8; 32], name: String) -> BoxFuture<'static, io::Result<Started>>;
}

pub type Started = (Arc<dyn Link>, mpsc::Receiver<LinkEvent>);

fn refused() -> io::Error {
    io::Error::new(
        ErrorKind::ConnectionRefused,
        "the device refused the connection",
    )
}
