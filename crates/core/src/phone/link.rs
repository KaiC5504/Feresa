//! The endpoint phones reach this PC on, and how frames go over it.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, UdpSocket};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use feresa_phone_protocol::{PAIR_ALPN, PHONE_ALPN, body_length};
use feresa_protocol::PhoneLink;
use iroh::endpoint::{
    Connection, Incoming, PortmapperConfig, QuicTransportConfig, RecvStream, VarInt, presets,
};
use iroh::{Endpoint, RelayMode, SecretKey, TransportAddr, Watcher};
use tokio::sync::Semaphore;
use tokio::time::Instant;

use super::secrets::Key;
use super::{CLOSE_TRY_AGAIN, PhoneNet, close, pairing, talk};
use crate::Core;

/// Long enough for a first packet to be lost twice over.
const HANDSHAKE: Duration = Duration::from_secs(5);
/// Connections that have not yet shown who they are; any more are turned away.
const UNKNOWN_AT_ONCE: usize = 32;
/// Those from an address that may be made up. Past these the sender first has to show that it
/// hears the PC, which costs a phone one more round trip but no place.
const UNPROVEN_AT_ONCE: usize = 8;
const PAIRING_AT_ONCE: usize = 8;
/// What a connection may have sent before it is read. The phone's one stream is read as it
/// comes, so this limits its speed, not the length of a frame.
const UNREAD_BYTES: u32 = 256 << 10;
/// How long the way to the internet may be gone before the owner is told.
const REACH_GRACE: Duration = Duration::from_secs(20);

/// Pairing is answered only while a code shows.
pub(super) fn alpns(code: bool) -> Vec<Vec<u8>> {
    let mut alpns = vec![PHONE_ALPN.to_vec()];
    if code {
        alpns.push(PAIR_ALPN.to_vec());
    }
    alpns
}

pub(super) async fn bind(net: PhoneNet, key: Key, code: bool) -> anyhow::Result<Endpoint> {
    let builder = match net {
        PhoneNet::Internet => Endpoint::builder(presets::N0),
        PhoneNet::Local | PhoneNet::Off => Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .portmapper_config(PortmapperConfig::Disabled)
            .clear_ip_transports()
            .bind_addr((Ipv4Addr::LOCALHOST, 0))?,
    };
    builder
        .transport_config(limits())
        .secret_key(SecretKey::from_bytes(&key.0))
        .alpns(alpns(code))
        .bind()
        .await
        .context("binding the phone endpoint")
}

/// A stranger may connect too, and what it sends is held in memory until it is read.
fn limits() -> QuicTransportConfig {
    QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(VarInt::from_u32(1))
        .max_concurrent_uni_streams(VarInt::from_u32(0))
        .stream_receive_window(VarInt::from_u32(UNREAD_BYTES))
        .receive_window(VarInt::from_u32(UNREAD_BYTES))
        .datagram_receive_buffer_size(None)
        .build()
}

/// Answers phones until the endpoint closes.
pub(super) async fn accept(core: Arc<Core>, endpoint: Endpoint) {
    let unknown = Arc::new(Semaphore::new(UNKNOWN_AT_ONCE));
    let unproven = Arc::new(Semaphore::new(UNPROVEN_AT_ONCE));
    let pairing = Arc::new(Semaphore::new(PAIRING_AT_ONCE));
    while let Some(incoming) = endpoint.accept().await {
        let proven = incoming.remote_addr_validated();
        let places = if proven { &unknown } else { &unproven };
        let Ok(place) = places.clone().try_acquire_owned() else {
            if proven {
                incoming.refuse();
            } else if let Err(err) = incoming.retry() {
                tracing::debug!("a phone could not be asked to try again: {err}");
            }
            continue;
        };
        let answering = core.clone();
        let pairing = pairing.clone();
        core.phones.spawn(async move {
            let Some(conn) = shake_hands(incoming).await else {
                return;
            };
            if conn.alpn() == PAIR_ALPN {
                drop(place);
                let Ok(_place) = pairing.try_acquire_owned() else {
                    return close(&conn, CLOSE_TRY_AGAIN, "Too many are pairing.");
                };
                pairing::serve(&answering, conn).await;
            } else {
                talk::serve(answering, conn, place).await;
            }
        });
    }
}

async fn shake_hands(incoming: Incoming) -> Option<Connection> {
    match tokio::time::timeout(HANDSHAKE, async { incoming.await }).await {
        Ok(Ok(conn)) => Some(conn),
        Ok(Err(err)) => {
            tracing::debug!("a phone's connection failed: {err}");
            None
        }
        Err(_) => None,
    }
}

/// Says so on the Phone page while this PC has no way to the internet.
pub(super) async fn watch_reach(core: Arc<Core>, endpoint: Endpoint) {
    let mut relays = endpoint.home_relay_status();
    let closed = endpoint.closed();
    drop(endpoint);
    let watching = async {
        let mut lost: Option<Instant> = None;
        let mut told = false;
        loop {
            let reached = relays.get().iter().any(|relay| relay.is_connected());
            let since = match reached {
                true => None,
                false => Some(lost.unwrap_or_else(Instant::now)),
            };
            lost = since;
            let overdue = since.is_some_and(|since| since.elapsed() >= REACH_GRACE);
            if overdue != told {
                told = overdue;
                core.phones.lock().link_problem = told.then(|| {
                    "This PC can't reach the internet, so an iPhone can only connect on the same network."
                        .to_owned()
                });
                core.phones.announce(&core).await;
            }
            let changed = relays.updated();
            let over = match since.filter(|_| !told) {
                None => changed.await.is_err(),
                Some(since) => tokio::time::timeout_at(since + REACH_GRACE, changed)
                    .await
                    .is_ok_and(|changed| changed.is_err()),
            };
            if over {
                return;
            }
        }
    };
    closed.run_until(watching).await;
}

/// How a connected phone reaches this PC now.
pub(super) fn link_of(conn: &Connection) -> PhoneLink {
    if conn.close_reason().is_some() {
        return PhoneLink::Away;
    }
    let paths = conn.paths();
    let selected = paths.iter().find(|path| path.is_selected());
    match selected.map(|path| path.remote_addr().clone()) {
        Some(TransportAddr::Ip(addr)) if is_near(addr.ip().to_canonical()) => {
            PhoneLink::SameNetwork
        }
        Some(TransportAddr::Ip(_)) => PhoneLink::Internet,
        _ => PhoneLink::Relay,
    }
}

fn is_near(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private() || ip.is_link_local() || ip.is_loopback(),
        IpAddr::V6(ip) => {
            ip.is_loopback()
                || ip.is_unicast_link_local()
                || ip.is_unique_local()
                || own_v6().is_some_and(|own| own.segments()[..4] == ip.segments()[..4])
        }
    }
}

/// This PC's public IPv6 address. Connecting a UDP socket only picks a route; it sends nothing.
fn own_v6() -> Option<Ipv6Addr> {
    let socket = UdpSocket::bind("[::]:0").ok()?;
    socket.connect("[2606:4700:4700::1111]:53").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V6(ip) => Some(ip),
        IpAddr::V4(_) => None,
    }
}

/// The next frame's body; `None` once the phone has closed its side or the frame is not one.
pub(super) async fn read_frame(rx: &mut RecvStream, most: usize) -> Option<Vec<u8>> {
    let mut length = [0; 4];
    rx.read_exact(&mut length).await.ok()?;
    let length = body_length(length).ok().filter(|length| *length <= most)?;
    // Grown as it arrives, so a length alone takes no memory.
    let mut body = Vec::new();
    while body.len() < length {
        let chunk = rx.read_chunk(length - body.len()).await.ok()??;
        body.extend_from_slice(&chunk);
    }
    Some(body)
}
