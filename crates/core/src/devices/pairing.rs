//! Pairing: one press of Pair a device looks for two minutes and is good for one try, in which
//! both devices show the same digits and both owners say so.

use std::io::{self, ErrorKind};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Weak};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use feresa_link::pairing::{Side, confirm, exchange};
use feresa_link::{PeerId, PeerTarget, Stream, frame};
use feresa_protocol::{DeviceId, Devices as DeviceList, FoundDevice, PairConfirm, RpcError};
use rusqlite::Connection;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, BufReader, ReadBuf};
use tokio::sync::{oneshot, watch};
use tokio::time::{sleep, timeout};

use super::{State, change, device_id, name_or_id, note, open_link, peer};
use crate::Core;
use crate::moves::wire::one_line;
use crate::router::{bad_request, conflict, internal, not_found, unavailable};
use crate::store::devices::{self as store, PairedDevice};
use crate::store::now_ms;

const PAIRING: Duration = Duration::from_secs(2 * 60);
/// How long another device has for its part of the exchange that gives the digits.
const EXCHANGE: Duration = Duration::from_secs(10);

const PRESS_FIRST: &str = "Press Pair a device on both devices first.";
const DIFFERENT: &str = "The digits did not match, so nothing was paired.";
const NOT_SAVED: &str = "This device could not save the pairing. Try again.";
const TIME_OVER: &str =
    "The two minutes ended before both devices said yes, so nothing was paired.";

/// One press of Pair a device, good for one try.
pub(super) struct Pairing {
    press: u64,
    pub(super) until_ms: i64,
    /// Dropping it ends whatever still runs for this press; gone once the try has failed.
    open: Option<watch::Sender<()>>,
    /// What is being dialed, each shared by its dial for as long as that runs.
    dialing: Vec<Weak<PeerTarget>>,
    current: Option<Current>,
    pub(super) confirm: Option<PairConfirm>,
    /// Takes whether the owner sees the same digits.
    answer: Option<oneshot::Sender<bool>>,
    pub(super) failed: Option<String>,
}

/// The one try of a press.
struct Current {
    number: u64,
    with: PeerId,
    side: Side,
    /// The address it was reached at, where the owner typed one.
    at: Option<SocketAddr>,
    /// The other device has answered on this stream, so no other may take over. From here on it
    /// can learn the digits, and one it did not like would give it a second try.
    settled: bool,
    /// The other device's own stream, where both asked. Dropping it before the try ends would
    /// tell that device that pairing stopped here.
    spare: Option<Stream>,
    /// Dropping it ends the try.
    _ends: watch::Sender<()>,
}

/// What the task that sees a try through needs of it.
struct Try {
    number: u64,
    /// Closes when the try or its press ends.
    ends: watch::Receiver<()>,
    side: Side,
    with: PeerId,
    stream: Stream,
}

impl State {
    /// The pairing, while it still takes a try or is in one.
    fn open_pairing(&mut self) -> Option<&mut Pairing> {
        self.pairing.as_mut().filter(|it| it.open.is_some())
    }

    /// As `open_pairing`, for work begun at `press`.
    fn pressed(&mut self, press: u64) -> Option<&mut Pairing> {
        self.open_pairing().filter(|it| it.press == press)
    }

    /// The pairing, while the try of that number goes on.
    fn trying(&mut self, number: u64) -> Option<&mut Pairing> {
        let is_it = |it: &Current| it.number == number;
        self.open_pairing()
            .filter(|it| it.current.as_ref().is_some_and(is_it))
    }

    fn is_trying_with(&mut self, with: PeerId) -> bool {
        let current = self.open_pairing().and_then(|it| it.current.as_ref());
        current.is_some_and(|it| it.with == with)
    }

    /// Takes the one try of the press for `stream`; `None` when it is taken.
    ///
    /// When both devices ask each other at once, the one with the lower id decides which of the
    /// two streams goes on, by the one it takes first. It says nothing on the other, so the
    /// device with the higher id changes to a stream of the lower once something came on it.
    fn take_try(&mut self, press: u64, side: Side, with: PeerId, stream: Stream) -> Option<Try> {
        let mine = self.link.as_ref()?.id();
        self.count += 1;
        let number = self.count;
        let pairing = self.pressed(press)?;
        let mut at = None;
        if let Some(current) = &mut pairing.current {
            let both_asked =
                current.with == with && current.side == Side::Asks && side == Side::Answers;
            if both_asked && mine < with {
                current.spare = Some(stream);
                return None;
            }
            if !both_asked || current.settled {
                return None;
            }
            at = current.at;
        }
        let (end, ends) = watch::channel(());
        pairing.current = Some(Current {
            number,
            with,
            side,
            at,
            settled: false,
            spare: None,
            _ends: end,
        });
        Some(Try {
            number,
            ends,
            side,
            with,
            stream,
        })
    }

    /// Keeps the try of that number to its stream; `false` when it is over already.
    fn settle(&mut self, number: u64) -> bool {
        let pairing = self.trying(number);
        let current = pairing.and_then(|it| it.current.as_mut());
        current.map(|it| it.settled = true).is_some()
    }

    fn close_pairing(&mut self) {
        self.pairing = None;
        self.set_pairing(false);
    }

    fn fail_pairing(&mut self, why: String) {
        if let Some(pairing) = &mut self.pairing {
            pairing.open = None;
            pairing.current = None;
            pairing.confirm = None;
            pairing.answer = None;
            pairing.failed = Some(why);
        }
        self.set_pairing(false);
    }

    fn set_pairing(&self, open: bool) {
        if let Some(link) = &self.link {
            link.set_pairing(open);
        }
    }
}

/// Looks for other devices for two minutes, opening the link if this is the first time.
pub(crate) async fn start_pairing(core: &Arc<Core>) -> Result<DeviceList, RpcError> {
    let no_link = |err: anyhow::Error| {
        tracing::error!("the link to other devices did not open: {err:#}");
        unavailable("Feresa could not open its link on your network. Try again in a moment.")
    };
    open_link(core, true).await.map_err(no_link)?;
    let timed = core.clone();
    change(core, move |_, state| {
        let (open, closed) = watch::channel(());
        state.count += 1;
        let press = state.count;
        state.pairing = Some(Pairing {
            press,
            until_ms: now_ms() + PAIRING.as_millis() as i64,
            open: Some(open),
            dialing: Vec::new(),
            current: None,
            confirm: None,
            answer: None,
            failed: None,
        });
        state.set_pairing(true);
        state.mind(close_in_time(timed, press, closed));
        Ok(())
    })
    .await
    .map_err(internal)?;
    Ok(core.devices.list())
}

async fn close_in_time(core: Arc<Core>, press: u64, mut closed: watch::Receiver<()>) {
    tokio::select! {
        () = sleep(PAIRING) => {}
        _ = closed.changed() => return,
    }
    note(&core, move |_, state| {
        match state.pressed(press).map(|it| it.current.is_some()) {
            Some(true) => state.fail_pairing(TIME_OVER.into()),
            Some(false) => state.close_pairing(),
            None => {}
        }
        Ok(())
    })
    .await;
}

pub(crate) async fn stop_pairing(core: &Arc<Core>) -> Result<DeviceList, RpcError> {
    change(core, |_, state| {
        state.close_pairing();
        Ok(())
    })
    .await
    .map_err(internal)?;
    Ok(core.devices.list())
}

pub(crate) async fn pick(core: &Arc<Core>, id: DeviceId) -> Result<(), RpcError> {
    let name = {
        let mut state = core.devices.state();
        state.open_pairing().ok_or_else(|| conflict(PRESS_FIRST))?;
        let found = state.found.iter().find(|it| it.id == id);
        let found = found.ok_or_else(|| not_found("That device is no longer pairing."))?;
        found.name.clone()
    };
    let id = peer(&id).map_err(|err| internal(err.into()))?;
    ask_to_pair(core, PeerTarget::Id(id), name).await
}

pub(crate) async fn pick_address(core: &Arc<Core>, address: &str) -> Result<(), RpcError> {
    if core.devices.state().open_pairing().is_none() {
        return Err(conflict(PRESS_FIRST));
    }
    let bind = core.config.link_bind;
    let address = address.trim().parse().ok();
    let address = address.filter(|it| bind.reaches(it)).ok_or_else(|| {
        bad_request(
            "Type the address shown on the other device. Both need to be on the same Wi-Fi.",
        )
    })?;
    ask_to_pair(core, PeerTarget::Address(address), address.to_string()).await
}

/// Returns once the device `target` is reached, or cannot be, or the press is over; at once when
/// it is being dialed already. Only one that is reached costs the try, so another device can take
/// it meanwhile.
async fn ask_to_pair(core: &Arc<Core>, target: PeerTarget, name: String) -> Result<(), RpcError> {
    let taken = || conflict("Another device is pairing with this one already.");
    let is_target = |with| target == PeerTarget::Id(with);
    let (link, press, mut open, _dialing) = {
        let mut state = core.devices.state();
        let link = state.link().map_err(|_| conflict(PRESS_FIRST))?;
        let pairing = state.open_pairing().ok_or_else(|| conflict(PRESS_FIRST))?;
        if let Some(current) = &pairing.current {
            // It picked this device a moment ago.
            return is_target(current.with).then_some(()).ok_or_else(taken);
        }
        let open = pairing.open.as_ref().map(watch::Sender::subscribe);
        let open = open.ok_or_else(|| conflict(PRESS_FIRST))?;
        pairing.dialing.retain(|it| it.strong_count() > 0);
        let is_dialed = |it: &Weak<_>| it.upgrade().is_some_and(|it| *it == target);
        if pairing.dialing.iter().any(is_dialed) {
            return Ok(());
        }
        let dialing = Arc::new(target);
        pairing.dialing.push(Arc::downgrade(&dialing));
        (link, pairing.press, open, dialing)
    };
    let opened = tokio::select! {
        opened = timeout(EXCHANGE, link.open_pairing(target)) => opened,
        _ = open.changed() => return Ok(()),
    };
    let mut state = core.devices.state();
    let (with, stream) = match opened.map_err(io::Error::from).flatten() {
        Ok(opened) => opened,
        Err(err) => {
            tracing::warn!("a device to pair with was not reached: {err}");
            if matches!(target, PeerTarget::Id(id) if state.is_trying_with(id)) {
                return Ok(());
            }
            return Err(unavailable(format!(
                "{name} did not answer. Check that Pair a device is open on it too."
            )));
        }
    };
    let this = state.take_try(press, Side::Asks, with, stream);
    let is_trying = state.is_trying_with(with);
    let Some(pairing) = state.pressed(press) else {
        return Ok(());
    };
    if !is_trying {
        return Err(taken());
    }
    if let (PeerTarget::Address(at), Some(current)) = (target, &mut pairing.current) {
        current.at = Some(at);
    }
    if let Some(this) = this {
        state.mind(try_to_pair(core.clone(), this));
    }
    Ok(())
}

/// Gives the try to a device that picked this one, if it is still free.
pub(super) fn asked_to_pair(core: &Arc<Core>, from: PeerId, stream: Stream) {
    let mut state = core.devices.state();
    let Some(pairing) = state.open_pairing() else {
        return;
    };
    let press = pairing.press;
    let dials = pairing.dialing.iter().any(|it| it.strong_count() > 0);
    let trying = pairing.current.is_some();
    let open = pairing.open.as_ref().map(watch::Sender::subscribe);
    if !dials && !trying {
        if let Some(this) = state.take_try(press, Side::Answers, from, stream) {
            state.mind(try_to_pair(core.clone(), this));
        }
        return;
    }
    if trying && !state.is_trying_with(from) {
        return;
    }
    // This device may be asking that one too, which then goes on with only one of the streams.
    let Some(mut open) = open else { return };
    let waiting = core.clone();
    state.mind(async move {
        let stream = tokio::select! {
            stream = speaking(stream) => stream,
            _ = open.changed() => return,
        };
        let Some(stream) = stream else { return };
        let mut state = waiting.devices.state();
        if let Some(this) = state.take_try(press, Side::Answers, from, stream) {
            state.mind(try_to_pair(waiting.clone(), this));
        }
    });
}

/// The stream once something came on it, with that still to be read; `None` if nothing does.
async fn speaking(stream: Stream) -> Option<Stream> {
    let mut recv = BufReader::new(stream.recv);
    let spoke = timeout(EXCHANGE, recv.fill_buf()).await;
    matches!(spoke, Ok(Ok(said)) if !said.is_empty()).then(|| Stream {
        send: stream.send,
        recv: Box::new(recv),
    })
}

/// Takes the owner's word on the digits.
pub(crate) async fn confirm_digits(core: &Arc<Core>, same: bool) -> Result<(), RpcError> {
    change(core, move |_, state| {
        let Some(pairing) = state.open_pairing() else {
            return Ok(Err(conflict(PRESS_FIRST)));
        };
        let Some(shown) = &mut pairing.confirm else {
            return Ok(Err(conflict("Pick a device first.")));
        };
        let Some(answer) = pairing.answer.take() else {
            return Ok(Err(conflict("You have answered on this device already.")));
        };
        shown.confirmed_here = same;
        // Fails only for a try that ends at this moment, which then says why itself.
        let _ = answer.send(same);
        Ok(Ok(()))
    })
    .await
    .map_err(internal)?
}

/// Sees one try through, unless it is ended first, and pairs the device or shows why not.
async fn try_to_pair(core: Arc<Core>, this: Try) {
    let Try {
        number,
        mut ends,
        side,
        with,
        stream,
    } = this;
    let outcome = tokio::select! {
        outcome = agree(&core, number, side, with, stream) => outcome,
        _ = ends.changed() => return,
    };
    note(&core, move |db, state| {
        let Some(pairing) = state.trying(number) else {
            return Ok(());
        };
        let at = pairing.current.as_ref().and_then(|it| it.at);
        let name = match outcome {
            Ok(name) => name,
            Err(why) => {
                state.fail_pairing(why);
                return Ok(());
            }
        };
        let saved = save(db, with, name, at);
        match &saved {
            Ok(()) => state.close_pairing(),
            Err(_) => state.fail_pairing(NOT_SAVED.into()),
        }
        saved
    })
    .await;
}

fn save(db: &Connection, with: PeerId, name: String, at: Option<SocketAddr>) -> anyhow::Result<()> {
    let id = device_id(with);
    let before = store::get(db, &id)?;
    let (kind, known) = before.map_or_else(Default::default, |it| (it.kind, it.addresses));
    let device = PairedDevice {
        id,
        name,
        addresses: at.map_or(known, |at| vec![at]),
        last_seen_ms: Some(now_ms()),
        paired_ms: now_ms(),
        kind,
    };
    store::upsert(db, &device)
}

/// The other device's name once both owners said the digits are the same, or why not.
async fn agree(
    core: &Arc<Core>,
    number: u64,
    side: Side,
    with: PeerId,
    mut stream: Stream,
) -> Result<String, String> {
    let left = |name: &str| format!("{name} stopped pairing, so nothing was paired.");
    let (link, name) = {
        let state = core.devices.state();
        (state.link(), state.name.clone())
    };
    let mine = link.map_err(|_| left("This device"))?.id();
    let settling = core.clone();
    stream.recv = Box::new(Heard {
        recv: stream.recv,
        first: Some(move || settling.devices.state().settle(number)),
    });
    let agreed = timeout(EXCHANGE, exchange(&mut stream, side, mine, with, &name)).await;
    let agreed = agreed.map_err(io::Error::from).flatten().map_err(|err| {
        tracing::warn!("pairing broke off: {}", one_line(&err.to_string()));
        left("The other device")
    })?;

    let name = name_or_id(&agreed.name, with);
    let (answer, answered) = oneshot::channel();
    let shown = PairConfirm {
        device: FoundDevice {
            id: device_id(with),
            name: name.clone(),
        },
        digits: agreed.digits,
        confirmed_here: false,
    };
    note(core, move |_, state| {
        if let Some(pairing) = state.trying(number) {
            pairing.confirm = Some(shown);
            pairing.answer = Some(answer);
        }
        Ok(())
    })
    .await;

    let Stream { send, recv } = stream;
    let mut recv = BufReader::new(recv);
    let same = tokio::select! {
        same = answered => same.map_err(|_| left("This device"))?,
        said_no = turned_down(&mut recv) => {
            return Err(if said_no { DIFFERENT.into() } else { left(&name) });
        }
    };
    let mut stream = Stream {
        send,
        recv: Box::new(recv),
    };
    match confirm(&mut stream, same).await {
        Ok(true) => Ok(name),
        Ok(false) => Err(DIFFERENT.into()),
        Err(_) => Err(left(&name)),
    }
}

/// Calls `first` when the first bytes come, and passes them on only if that says to.
struct Heard<R, F> {
    recv: R,
    first: Option<F>,
}

impl<R: AsyncRead + Unpin, F: FnOnce() -> bool + Unpin> AsyncRead for Heard<R, F> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        ready!(Pin::new(&mut self.recv).poll_read(cx, buf))?;
        if buf.filled().len() > before
            && let Some(first) = self.first.take()
            && !first()
        {
            return Poll::Ready(Err(ErrorKind::ConnectionAborted.into()));
        }
        Poll::Ready(Ok(()))
    }
}

/// Returns once the other device says the digits differ, `true`, or hangs up, `false`. Reads
/// ahead without taking anything, so a yes is still there for `confirm`.
async fn turned_down(recv: &mut (impl AsyncBufRead + Unpin)) -> bool {
    match recv.fill_buf().await {
        Ok(said) if !said.is_empty() => match frame::read(&mut &*said).await {
            Ok(false) => true,
            _ => std::future::pending().await,
        },
        _ => false,
    }
}
