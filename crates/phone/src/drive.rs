//! Keeps the connection for as long as it is wanted: dials, tries again, and replaces it when
//! iOS has paused the app. One task does all of it, so there is never a second connection.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_phone_protocol::{
    AppInfo, CLOSE_NOT_PAIRED, LogLevel, PAIR_ALPN, PHONE_ALPN, PairCode, PairReply, PairRequest,
    PcFrame, Request, VERSION, body_length, decode, decode_pc, encode,
};
use futures_util::StreamExt;
use iroh::endpoint::{
    ConnectError, ConnectingError, Connection, ConnectionError, RecvStream, SendStream,
    TransportErrorCode, VarInt,
};
use iroh::{Endpoint, EndpointAddr, RelayUrl, TransportAddr};
use tokio::sync::{mpsc, watch};
use tokio::time::{sleep, sleep_until, timeout};

use crate::door::Door;
use crate::link::{Link, What};
use crate::saved::Pairing;
use crate::state::{Due, Shared, ms};
use crate::{LinkPath, LinkState, PhoneError};

/// How long one try may take, up to the PC's `Welcome`.
const DIAL: Duration = Duration::from_secs(12);
const PAIR: Duration = Duration::from_secs(20);
/// A code does not say what its device is called.
const UNREACHED: PhoneError = PhoneError::OutOfReach { device: None };
const LONGEST_WAIT: Duration = Duration::from_secs(30);
/// A connection that did not last this long counts as a failed try.
const LASTED: Duration = Duration::from_secs(5);
/// Tries in a row before the endpoint, whose sockets may be what is wrong, is replaced too.
const TRIES: u32 = 3;
/// A clock that jumped this far between two looks shows that iOS paused the app.
const PAUSE: Duration = Duration::from_secs(3);
const LOOK: Duration = Duration::from_millis(500);
pub const ADDRS: usize = 8;

pub struct Driver {
    pub shared: Arc<Shared>,
    pub push_key: Vec<u8>,
    pub app: AppInfo,
    /// Makes a PC next to this phone count as far, for tests.
    pub far: watch::Receiver<bool>,
    pub door: Arc<Door>,
    /// This device's at the door.
    pub place: u64,
}

/// Why a connection or a try for one ended.
enum End {
    Unwanted,
    /// iOS paused the app; it still ran at the time given.
    Paused(SystemTime),
    /// The PC does not know this phone, or no longer.
    NotPaired,
    Failed,
    Lost {
        lasted: bool,
    },
}

impl Driver {
    pub async fn run(&self) {
        let shared = &self.shared;
        loop {
            let (epoch, pairing) = shared
                .until(|state| {
                    let pairing = state.pairing.clone()?;
                    state.wants(state.epoch).then_some((state.epoch, pairing))
                })
                .await;
            let nudges = shared.lock().nudges;
            let end = self.connection(epoch, &pairing).await;
            match end {
                End::Unwanted => {}
                End::Paused(_) => {}
                End::NotPaired => {
                    shared.forget(epoch);
                }
                End::Lost { lasted: true } => shared.with(|state| state.failures = 0),
                End::Failed | End::Lost { lasted: false } => {
                    self.wait_after_failure(epoch, nudges).await;
                }
            }
            let wanted = shared.with(|state| {
                if state.wants(epoch) {
                    return true;
                }
                state.failures = 0;
                // Said ahead of time, so that the app never comes back to a stale "away".
                if state.epoch == epoch && state.link_state == LinkState::Away {
                    state.set_link_state(LinkState::Connecting);
                }
                state.wants(state.epoch)
            });
            // iOS may pause the app before it is next wanted, which its sockets do not survive.
            if !wanted {
                self.door.leave(self.place).await;
            }
        }
    }

    fn note(&self, level: LogLevel, text: &str) {
        self.shared.with(|state| state.note(level, "link", text));
    }

    async fn wait_after_failure(&self, epoch: u64, nudges: u64) {
        let failures = self.shared.with(|state| {
            state.failures += 1;
            if state.epoch == epoch {
                state.set_link_state(LinkState::Away);
            }
            state.failures
        });
        if failures.is_multiple_of(TRIES) {
            self.door.suspect().await;
        }
        let made = self.door.made().await;
        let wait = Duration::from_secs(1 << (failures - 1).min(5)).min(LONGEST_WAIT);
        let asked_for = self
            .shared
            .until(|state| (!state.wants(epoch) || state.nudges != nudges).then_some(()));
        tokio::select! {
            () = sleep(wait) => {}
            () = asked_for => {}
            _ = self.paused() => self.door.dead(made).await,
        }
    }

    async fn connection(&self, epoch: u64, pairing: &Pairing) -> End {
        let Some((endpoint, made)) = self.door.open(self.place).await else {
            self.note(LogLevel::Warn, "could not connect: no endpoint");
            return End::Failed;
        };
        let end = self.connection_over(&endpoint, epoch, pairing).await;
        self.door.connected(self.place, false).await;
        if let End::Paused(_) = end {
            self.door.dead(made).await;
        }
        end
    }

    async fn connection_over(&self, endpoint: &Endpoint, epoch: u64, pairing: &Pairing) -> End {
        // The link goes in the same moment, or the next act could be given one that is closing.
        let unwanted = || {
            self.shared
                .until(|state| (!state.wants(epoch)).then(|| state.link = None))
        };
        let dialled = tokio::select! {
            dialled = timeout(DIAL, self.dial(endpoint, pairing)) => dialled,
            () = unwanted() => return End::Unwanted,
            last = self.paused() => return End::Paused(last),
        };
        let (conn, tx, rx) = match dialled {
            Ok(Ok(dialled)) => {
                self.door.connected(self.place, true).await;
                dialled
            }
            Ok(Err(Some(reason))) if not_paired(&reason) => return End::NotPaired,
            Ok(Err(reason)) => {
                let reason = reason.map_or("no way to it".into(), |reason| reason.to_string());
                self.note(LogLevel::Warn, &format!("could not connect: {reason}"));
                return End::Failed;
            }
            Err(_) => {
                self.note(LogLevel::Warn, "could not connect in time");
                return End::Failed;
            }
        };

        let (out, outgoing) = mpsc::unbounded_channel();
        let link = Arc::new(Link::new(conn.clone(), out, self.far.clone()));
        let hello = Request::Hello {
            version: VERSION,
            app: self.app.clone(),
        };
        link.ask(hello, What::Hello);
        let began = tokio::time::Instant::now();
        let now_ms = self.shared.now_ms();
        let wanted = self.shared.with(|state| {
            let wanted = state.wants(epoch);
            if wanted {
                state.link_up(link.clone(), now_ms);
            }
            wanted
        });
        if !wanted {
            conn.close(VarInt::from_u32(0), b"");
            return End::Unwanted;
        }

        let (why, end) = tokio::select! {
            () = read(&self.shared, epoch, &link, rx) => ("the PC stopped talking", None),
            () = write(tx, outgoing) => ("nothing can be sent", None),
            () = link.silent() => ("the PC is silent", None),
            () = self.no_welcome() => ("no welcome", None),
            () = self.send_what_waited() => ("over", None),
            () = self.follow_path(&link, epoch) => ("the PC is far now", None),
            () = unwanted() => ("not needed now", Some(End::Unwanted)),
            last = self.paused() => ("iOS paused the app", Some(End::Paused(last))),
        };
        let reason = conn
            .close_reason()
            .map_or(String::new(), |reason| format!(" ({reason})"));
        let level = match end {
            Some(_) => LogLevel::Info,
            None => LogLevel::Warn,
        };
        let lasted = began.elapsed().as_millis();
        self.shared.with(|state| {
            // A pairing that is over leaves nothing behind.
            if state.epoch == epoch {
                let ended = format!("ended after {lasted} ms: {why}{reason}");
                state.note(level, "link", &ended);
            }
        });
        let end = end.unwrap_or_else(|| match conn.close_reason() {
            Some(reason) if not_paired(&reason) => End::NotPaired,
            _ => End::Lost {
                lasted: began.elapsed() > LASTED,
            },
        });
        link.end();
        conn.close(VarInt::from_u32(0), b"");
        let last_ms = match end {
            End::Paused(last) => ms(last),
            _ => self.shared.now_ms(),
        };
        self.shared.with(|state| state.link_down(last_ms));
        end
    }

    async fn dial(
        &self,
        endpoint: &Endpoint,
        pairing: &Pairing,
    ) -> Result<(Connection, SendStream, RecvStream), Option<ConnectionError>> {
        let addr = self
            .address(&pairing.pc, pairing.relay.as_deref(), &pairing.addrs)
            .ok_or(None)?;
        let conn = endpoint
            .connect(addr, PHONE_ALPN)
            .await
            .map_err(closed_by)?;
        let (tx, rx) = conn.open_bi().await.map_err(Some)?;
        Ok((conn, tx, rx))
    }

    async fn no_welcome(&self) {
        sleep(DIAL).await;
        let connected = |state: LinkState| matches!(state, LinkState::Connected { .. });
        if connected(self.shared.lock().link_state) {
            std::future::pending().await
        }
    }

    async fn send_what_waited(&self) {
        loop {
            let due = self.shared.until(|state| state.next_due()).await;
            sleep_until(due).await;
            self.shared.with(|state| state.send_due());
        }
    }

    /// Tells how the PC is reached, and keeps its address for a quicker start next time. Returns
    /// when the connection has to end so that a batch of the log stays off the new path: QUIC
    /// sends there again what was lost on the old one.
    async fn follow_path(&self, link: &Link, epoch: u64) {
        let mut paths = link.conn.paths_stream();
        let mut far = self.far.clone();
        loop {
            tokio::select! {
                more = paths.next() => if more.is_none() { break },
                Ok(()) = far.changed() => {}
            }
            let Some((path, addr)) = link.path() else {
                continue;
            };
            let log_would_leak = self.shared.with(|state| {
                if state.epoch != epoch {
                    return false;
                }
                if path != LinkPath::SameNetwork && state.log.due() == Due::Sent {
                    return true;
                }
                if matches!(state.link_state, LinkState::Connected { .. }) {
                    state.set_link_state(LinkState::Connected { path });
                    state.log.hurry();
                    state.send_due();
                }
                let Some(pairing) = &mut state.pairing else {
                    return false;
                };
                state.unsaved.pairing |= match addr {
                    TransportAddr::Ip(addr) => remember(&mut pairing.addrs, addr),
                    TransportAddr::Relay(url) => {
                        let url = Some(url.to_string());
                        let new = pairing.relay != url;
                        pairing.relay = url;
                        new
                    }
                    _ => false,
                };
                false
            });
            if log_would_leak {
                return;
            }
        }
        std::future::pending().await
    }

    /// Returns when iOS turns out to have paused the app, with the time it last ran before.
    /// Its sockets are then gone, whatever the connection still says of itself.
    async fn paused(&self) -> SystemTime {
        let mut last = (self.shared.clock)();
        loop {
            sleep(LOOK).await;
            let now = (self.shared.clock)();
            if now.duration_since(last).unwrap_or_default() > PAUSE {
                return last;
            }
            last = now;
        }
    }

    fn address(&self, pc: &str, relay: Option<&str>, addrs: &[String]) -> Option<EndpointAddr> {
        let addrs = addrs
            .iter()
            .filter_map(|addr| addr.parse::<SocketAddr>().ok())
            .fold(EndpointAddr::new(pc.parse().ok()?), |addr, ip| {
                addr.with_ip_addr(ip)
            });
        let relay = relay.and_then(|url| url.parse::<RelayUrl>().ok());
        Some(match relay {
            Some(url) if !self.door.local => addrs.with_relay_url(url),
            _ => addrs,
        })
    }

    pub async fn pair(&self, code: &str, name: String) -> Result<String, PhoneError> {
        let code = PairCode::parse(code).map_err(|_| PhoneError::NotACode)?;
        let addr = self
            .address(&code.pc, code.relay.as_deref(), &code.addrs)
            .ok_or(PhoneError::NotACode)?;
        let request = PairRequest {
            version: VERSION,
            secret: code.secret,
            name,
            push_key: BASE64.encode(&self.push_key),
            app: self.app.clone(),
        };
        let reply = timeout(PAIR, self.ask_to_pair(addr, &request))
            .await
            .unwrap_or(Err(UNREACHED));
        let result = match reply {
            Ok(PairReply::Paired { pc_name, .. }) => {
                let pairing = Pairing {
                    pc: code.pc,
                    relay: code.relay,
                    addrs: code.addrs,
                    name: pc_name.clone(),
                    laptop: false,
                    via: None,
                };
                self.shared.pair(pairing);
                Ok(pc_name)
            }
            Ok(PairReply::Refused) => Err(PhoneError::CodeRefused),
            Err(error) => Err(error),
        };
        let how = match &result {
            Ok(_) => "paired",
            Err(error) => error.name(),
        };
        self.note(LogLevel::Info, &format!("pairing: {how}"));
        if !self.shared.with(|state| state.wants(state.epoch)) {
            self.door.leave(self.place).await;
        }
        result
    }

    async fn ask_to_pair(
        &self,
        addr: EndpointAddr,
        request: &PairRequest,
    ) -> Result<PairReply, PhoneError> {
        let bytes = encode(request).map_err(|err| failed(&err))?;
        let opened = self.door.open(self.place).await;
        let (endpoint, _) = opened.ok_or(UNREACHED)?;
        let conn = match endpoint.connect(addr, PAIR_ALPN).await {
            Ok(conn) => conn,
            Err(err) => return Err(closed_by(err).map_or(UNREACHED, refused)),
        };
        let exchange = async {
            let (mut tx, mut rx) = conn.open_bi().await.ok()?;
            tx.write_all(&bytes).await.ok()?;
            tx.finish().ok()?;
            next_frame(&mut rx).await
        };
        let reply = match exchange.await {
            Some(body) => decode(&body).map_err(|err| failed(&err)),
            None => Err(conn.close_reason().map_or(UNREACHED, refused)),
        };
        conn.close(VarInt::from_u32(0), b"");
        reply
    }
}

/// Whether the address was not the first one already.
fn remember(addrs: &mut Vec<String>, addr: SocketAddr) -> bool {
    let addr = addr.to_string();
    if addrs.first() == Some(&addr) {
        return false;
    }
    addrs.retain(|have| *have != addr);
    addrs.insert(0, addr);
    addrs.truncate(ADDRS);
    true
}

fn failed(err: &dyn std::fmt::Display) -> PhoneError {
    PhoneError::Failed {
        message: err.to_string(),
    }
}

fn closed_by(err: ConnectError) -> Option<ConnectionError> {
    match err {
        ConnectError::Connection { source, .. }
        | ConnectError::Connecting {
            source: ConnectingError::ConnectionError { source, .. },
            ..
        } => Some(source),
        _ => None,
    }
}

fn not_paired(reason: &ConnectionError) -> bool {
    matches!(reason, ConnectionError::ApplicationClosed(close)
        if close.error_code == VarInt::from_u32(CLOSE_NOT_PAIRED))
}

/// A PC that shows no code does not speak the pairing protocol at all.
fn refused(reason: ConnectionError) -> PhoneError {
    const NO_SUCH_PROTOCOL: u8 = 120;
    match reason {
        ConnectionError::ApplicationClosed(_) => PhoneError::CodeRefused,
        ConnectionError::ConnectionClosed(close)
            if close.error_code == TransportErrorCode::crypto(NO_SUCH_PROTOCOL) =>
        {
            PhoneError::CodeRefused
        }
        _ => UNREACHED,
    }
}

async fn next_frame(rx: &mut RecvStream) -> Option<Vec<u8>> {
    let mut length = [0; 4];
    rx.read_exact(&mut length).await.ok()?;
    let mut body = vec![0; body_length(length).ok()?];
    rx.read_exact(&mut body).await.ok()?;
    Some(body)
}

/// Applies what the PC sends, in its order, until the connection ends or is of no use.
async fn read(shared: &Shared, epoch: u64, link: &Link, mut rx: RecvStream) {
    while let Some(body) = next_frame(&mut rx).await {
        let Ok(Some(frame)) = decode_pc(&body) else {
            continue;
        };
        let goes_on = shared.with(|state| {
            if state.epoch != epoch {
                return false;
            }
            match frame {
                PcFrame::Event { body } => {
                    state.take_event(body);
                    true
                }
                PcFrame::Reply { id, body } => link.answered(id).is_none_or(|what| {
                    let path = link.path().map_or(LinkPath::Relay, |(path, _)| path);
                    state.take_reply(what, body, path)
                }),
            }
        });
        if !goes_on {
            return;
        }
    }
}

async fn write(mut tx: SendStream, mut outgoing: mpsc::UnboundedReceiver<Vec<u8>>) {
    while let Some(bytes) = outgoing.recv().await {
        if tx.write_all(&bytes).await.is_err() {
            return;
        }
    }
}
