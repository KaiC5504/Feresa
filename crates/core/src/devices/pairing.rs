//! Pairing: one press of Pair a device looks for two minutes and is good for one try, in which
//! both devices show the same digits and both owners say so.

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use feresa_link::pairing::{Side, confirm, exchange};
use feresa_link::{PeerId, PeerTarget, Stream, frame};
use feresa_protocol::{
    DeviceId, DeviceKind, Devices as DeviceList, FoundDevice, PairConfirm, RpcError,
};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, BufReader};
use tokio::sync::{oneshot, watch};
use tokio::time::{sleep, timeout};

use super::{State, change, device_id, name_or_id, note, open_link, peer};
use crate::Core;
use crate::router::{bad_request, conflict, internal, not_found, unavailable};
use crate::store::devices::{self as store, PairedDevice};
use crate::store::now_ms;

const PAIRING: Duration = Duration::from_secs(2 * 60);
/// How long another device has for its part of the exchange that gives the digits.
const EXCHANGE: Duration = Duration::from_secs(10);

const PRESS_FIRST: &str = "Press Pair a device on both devices first.";
const DIFFERENT: &str = "The digits did not match, so nothing was paired.";
const TIME_OVER: &str =
    "The two minutes ended before both devices said yes, so nothing was paired.";

/// One press of Pair a device, good for one try.
pub(super) struct Pairing {
    press: u64,
    pub(super) until_ms: i64,
    /// Dropping it ends whatever still runs for this press; gone once the try has failed.
    open: Option<watch::Sender<()>>,
    tried: bool,
    pub(super) confirm: Option<PairConfirm>,
    /// Takes whether the owner sees the same digits.
    answer: Option<oneshot::Sender<bool>>,
    pub(super) failed: Option<String>,
}

/// The try of a press: the stream to the other device, and which side of the exchange is ours.
pub(super) struct Try {
    pub(super) press: u64,
    /// Closes when the press ends.
    pub(super) open: watch::Receiver<()>,
    pub(super) side: Side,
    pub(super) with: PeerId,
    /// The address it was reached at, where the owner typed one.
    pub(super) at: Option<SocketAddr>,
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

    /// Takes the one try of the open pairing: its press, and what ends with it.
    pub(super) fn take_try(&mut self) -> Option<(u64, watch::Receiver<()>)> {
        let pairing = self.open_pairing().filter(|it| !it.tried)?;
        pairing.tried = true;
        let open = pairing.open.as_ref()?;
        Some((pairing.press, open.subscribe()))
    }

    fn close_pairing(&mut self) {
        self.pairing = None;
        self.set_pairing(false);
    }

    fn fail_pairing(&mut self, why: String) {
        if let Some(pairing) = &mut self.pairing {
            pairing.open = None;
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
    let (open, mut closed) = watch::channel(());
    let press = change(core, move |_, state| {
        state.presses += 1;
        state.pairing = Some(Pairing {
            press: state.presses,
            until_ms: now_ms() + PAIRING.as_millis() as i64,
            open: Some(open),
            tried: false,
            confirm: None,
            answer: None,
            failed: None,
        });
        state.set_pairing(true);
        Ok(state.presses)
    })
    .await
    .map_err(internal)?;

    let timed = core.clone();
    tokio::spawn(async move {
        tokio::select! {
            () = sleep(PAIRING) => {}
            _ = closed.changed() => return,
        }
        note(&timed, move |_, state| {
            match state.pressed(press).map(|it| it.tried) {
                Some(true) => state.fail_pairing(TIME_OVER.into()),
                Some(false) => state.close_pairing(),
                None => {}
            }
            Ok(())
        })
        .await;
    });
    Ok(core.devices.list())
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

/// Returns once the device `target` has taken the try, or cannot be reached, which costs none.
async fn ask_to_pair(core: &Arc<Core>, target: PeerTarget, name: String) -> Result<(), RpcError> {
    let (link, taken) = {
        let mut state = core.devices.state();
        (state.link(), state.take_try())
    };
    let link = link.map_err(|_| conflict(PRESS_FIRST))?;
    let (press, mut open) =
        taken.ok_or_else(|| conflict("Another device is pairing with this one already."))?;
    let opened = tokio::select! {
        opened = timeout(EXCHANGE, link.open_pairing(target)) => opened,
        _ = open.changed() => return Err(conflict(PRESS_FIRST)),
    };
    let (with, stream) = match opened.map_err(io::Error::from).flatten() {
        Ok(opened) => opened,
        Err(err) => {
            tracing::warn!("a device to pair with was not reached: {err}");
            if let Some(pairing) = core.devices.state().pressed(press) {
                pairing.tried = false;
            }
            return Err(unavailable(format!(
                "{name} did not answer. Check that Pair a device is open on it too."
            )));
        }
    };
    let this = Try {
        press,
        open,
        side: Side::Asks,
        with,
        at: match target {
            PeerTarget::Address(address) => Some(address),
            PeerTarget::Id(_) => None,
        },
    };
    tokio::spawn(try_to_pair(core.clone(), this, stream));
    Ok(())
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

/// Sees one try through, unless its press ends first, and pairs the device or shows why not.
pub(super) async fn try_to_pair(core: Arc<Core>, mut this: Try, stream: Stream) {
    let Try {
        press, with, at, ..
    } = this;
    let outcome = tokio::select! {
        outcome = agree(&core, press, this.side, with, stream) => outcome,
        _ = this.open.changed() => return,
    };
    note(&core, move |db, state| {
        if state.pressed(press).is_none() {
            return Ok(());
        }
        let name = match outcome {
            Ok(name) => name,
            Err(why) => {
                state.fail_pairing(why);
                return Ok(());
            }
        };
        let id = device_id(with);
        let before = store::get(db, &id)?;
        let device = PairedDevice {
            id,
            name,
            addresses: at.map_or_else(
                || before.map(|it| it.addresses).unwrap_or_default(),
                |at| vec![at],
            ),
            last_seen_ms: Some(now_ms()),
            paired_ms: now_ms(),
            kind: DeviceKind::default(),
        };
        store::upsert(db, &device)?;
        state.close_pairing();
        Ok(())
    })
    .await;
}

/// The other device's name once both owners said the digits are the same, or why not.
async fn agree(
    core: &Arc<Core>,
    press: u64,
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
    let agreed = timeout(EXCHANGE, exchange(&mut stream, side, mine, with, &name)).await;
    let agreed = agreed.map_err(io::Error::from).flatten().map_err(|err| {
        tracing::warn!("pairing broke off: {err}");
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
        if let Some(pairing) = state.pressed(press) {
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
