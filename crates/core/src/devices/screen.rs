//! A window that shows the screen of another device. Its own core seals what the window says with this device's key;
//! the core there passes the sealed bytes on to the service with the screen, which does nothing for anybody else.

use std::io::{self, ErrorKind};
use std::sync::Arc;
use std::time::Duration;

use feresa_link::{PeerId, Stream};
use feresa_protocol::{
    DeviceId, SCREEN_AWAY, SCREEN_NOT_SET_UP, SCREEN_SET_UP, SCREEN_UPDATE, ScreenTold,
};
use feresa_screen::seal::{self, Knocked, Opener, Said, Sealer};
use futures_util::future::BoxFuture;
use futures_util::{SinkExt, StreamExt};
use tokio::io::copy;
use tokio::sync::{oneshot, watch};
use tokio::task::spawn_blocking;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

use super::files::UnderWay;
use super::{SILENCE, device_key, window};
use crate::Core;
use crate::moves::wire::{self, Answer, Opening, Reply};
use crate::server::{self, Ws};

/// Where a window connects to see the screen of the device whose id follows.
pub(crate) const PATH: &str = "/screen/";
const SET_UP: &str = "/setup";
/// How long the owner may take to accept it there, and the work after it.
const SET_UP_WITHIN: Duration = Duration::from_secs(240);

/// The service with this device's screen.
pub trait ScreenPart: Send + Sync {
    /// The way to it; `None` when it is not there.
    fn open(&self) -> BoxFuture<'_, io::Result<Option<Stream>>>;

    /// Asks at this device to put it in, for the devices with these ids. An error is for the owner.
    fn set_up(&self, ids: Vec<String>) -> BoxFuture<'_, Result<(), String>>;

    /// Has it let the device with this id in no more.
    fn forget(&self, id: PeerId) -> BoxFuture<'_, io::Result<()>>;
}

/// Feresa's own service.
pub struct SystemScreen;

impl ScreenPart for SystemScreen {
    fn open(&self) -> BoxFuture<'_, io::Result<Option<Stream>>> {
        Box::pin(async {
            let Some(pipe) = feresa_screen::connect().await? else {
                return Ok(None);
            };
            let (recv, send) = tokio::io::split(pipe);
            Ok(Some(Stream {
                send: Box::new(send),
                recv: Box::new(recv),
            }))
        })
    }

    fn set_up(&self, ids: Vec<String>) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            let done = spawn_blocking(move || feresa_screen::set_up(&ids)).await;
            done.unwrap_or_else(|err| Err(err.to_string()))
        })
    }

    fn forget(&self, id: PeerId) -> BoxFuture<'_, io::Result<()>> {
        Box::pin(async move {
            match feresa_screen::connect().await? {
                Some(mut pipe) => seal::forget(&mut pipe, &id.0).await,
                None => Ok(()),
            }
        })
    }
}

/// Has this device's screen forget one that is no longer paired.
pub(super) fn forget(screen: &Option<Arc<dyn ScreenPart>>, id: DeviceId) {
    let (Some(screen), Ok(id)) = (screen.clone(), id.0.parse()) else {
        return;
    };
    tokio::spawn(async move {
        if let Err(err) = screen.forget(id).await {
            tracing::warn!("the screen's service still knows a device that was unpaired: {err}");
        }
    });
}

/// Why a window is closed: the code, and the reason for the owner.
type Closed = (u16, String);

/// Shows the screen of the device that `path` names in the window, or puts its part in there.
pub(crate) async fn reach(
    core: &Arc<Core>,
    path: &str,
    mut window: Ws,
    mut stop: watch::Receiver<bool>,
) {
    let (id, set_up) = match path.strip_suffix(SET_UP) {
        Some(id) => (id, true),
        None => (path, false),
    };
    let to = DeviceId(id.to_owned());
    let _shown = UnderWay::count(&core.devices.screens);
    let done = async {
        if set_up {
            put_in(core, &to).await
        } else {
            match open(core, &to).await {
                Ok(way) => show(way, &mut window, &core.devices.name_of(&to)).await,
                Err(closed) => closed,
            }
        }
    };
    let (code, reason) = tokio::select! {
        closed = done => closed,
        () = server::stopped(&mut stop) => return,
    };
    window::close(&mut window, code, &reason).await;
}

async fn ask(
    core: &Core,
    to: &DeviceId,
    set_up: bool,
    within: Duration,
) -> Result<(Stream, Reply), Closed> {
    let name = core.devices.name_of(to);
    let asked = async {
        let mut stream = core.devices.open(to, &Opening::Screen { set_up }).await?;
        loop {
            match timeout(SILENCE, wire::read_reply(&mut stream, &name)).await?? {
                Reply::Working => {}
                reply => return io::Result::Ok((stream, reply)),
            }
        }
    };
    match timeout(within, asked)
        .await
        .map_err(io::Error::from)
        .flatten()
    {
        // One that does not know what a screen is drops the stream.
        Err(err) if err.kind() == ErrorKind::UnexpectedEof => {
            Err((SCREEN_UPDATE, format!("Update Feresa on {name} first.")))
        }
        Err(err) => {
            tracing::debug!("a window did not reach another device's screen: {err}");
            Err((SCREEN_AWAY, format!("{name} did not answer.")))
        }
        Ok((_, Reply::Answer(Answer::Refused(why)))) => Err((SCREEN_AWAY, why)),
        Ok((_, Reply::NotSetUp)) => Err(not_set_up(&name)),
        Ok(answered) => Ok(answered),
    }
}

fn not_set_up(name: &str) -> Closed {
    (
        SCREEN_NOT_SET_UP,
        format!("{name} is not set up for this yet."),
    )
}

async fn put_in(core: &Core, to: &DeviceId) -> Closed {
    match ask(core, to, true, SET_UP_WITHIN).await {
        Ok((_, Reply::Received)) => (SCREEN_SET_UP, String::new()),
        Ok(_) => (SCREEN_AWAY, makes_no_sense(&core.devices.name_of(to))),
        Err(closed) => closed,
    }
}

fn makes_no_sense(name: &str) -> String {
    format!("{name} gave an answer that makes no sense.")
}

async fn open(core: &Core, to: &DeviceId) -> Result<(Stream, Sealer, Opener), Closed> {
    let name = core.devices.name_of(to);
    let (mut stream, reply) = ask(core, to, false, SILENCE * 2).await?;
    if !matches!(reply, Reply::Received) {
        return Err((SCREEN_AWAY, makes_no_sense(&name)));
    }
    let data_dir = core.config.data_dir.clone();
    let key = spawn_blocking(move || device_key(&data_dir, false)).await;
    let Ok(Ok(Some(key))) = key else {
        return Err((SCREEN_AWAY, "This device's key cannot be read.".into()));
    };
    let knock = seal::knock(&mut stream.recv, &mut stream.send, &key);
    match timeout(SILENCE, knock)
        .await
        .map_err(io::Error::from)
        .flatten()
    {
        Ok(Knocked::In(both)) => Ok((stream, both.0, both.1)),
        // Its part is from an older pairing or an older Feresa, and is put in anew.
        Ok(Knocked::Unknown | Knocked::OtherVersion) => Err(not_set_up(&name)),
        Err(err) => {
            tracing::warn!("the screen's service did not let this device in: {err}");
            Err((SCREEN_AWAY, format!("The screen of {name} did not answer.")))
        }
    }
}

/// Passes frames between the window and the screen until one of them ends it.
async fn show(
    (stream, mut sealer, mut opener): (Stream, Sealer, Opener),
    window: &mut Ws,
    name: &str,
) -> Closed {
    let Stream { mut send, mut recv } = stream;
    let (mut to_window, mut from_window) = window.split();
    let mut why = None;
    let asked = async {
        while let Some(Ok(message)) = from_window.next().await {
            if let Message::Text(text) = message {
                let said = Said::Text(text.to_string());
                if sealer.write(&mut send, &said).await.is_err() {
                    return;
                }
            }
        }
    };
    let told = async {
        while let Ok(said) = opener.read(&mut recv).await {
            let message = match said {
                Said::Text(text) => {
                    if let Ok(ScreenTold::Ended { why: said }) = serde_json::from_str(&text) {
                        why = Some(said);
                    }
                    Message::text(text)
                }
                Said::Bytes(bytes) => Message::binary(bytes),
            };
            if to_window.send(message).await.is_err() {
                return;
            }
        }
    };
    tokio::select! {
        () = asked => {}
        () = told => {}
    }
    (
        SCREEN_AWAY,
        why.unwrap_or_else(|| format!("{name} went away.")),
    )
}

/// Lets a paired device at this one's screen, or puts the part for it in.
pub(super) async fn serve(core: &Arc<Core>, mut stream: Stream, set_up: bool) {
    let _shown = UnderWay::count(&core.devices.screens);
    let work = async {
        let refuse = |why: String| Reply::Answer(Answer::Refused(why));
        let Some(part) = core.config.screen.clone() else {
            let why = format!(
                "The screen of {} cannot be shown.",
                core.devices.state().name
            );
            return (refuse(why), None);
        };
        if set_up {
            let ids = core
                .devices
                .state()
                .paired
                .iter()
                .map(|it| it.id.0.clone())
                .collect();
            let (tell, told) = oneshot::channel();
            // The prompt stays there when the device that asked goes away.
            tokio::spawn(async move {
                let _ = tell.send(part.set_up(ids).await);
            });
            let done = wire::while_working(&mut stream, told).await;
            return match done.unwrap_or_else(|err| Err(err.to_string())) {
                Ok(()) => (Reply::Received, None),
                Err(why) => (refuse(why), None),
            };
        }
        match part.open().await {
            Ok(Some(way)) => (Reply::Received, Some(way)),
            Ok(None) => (Reply::NotSetUp, None),
            Err(err) => {
                tracing::warn!("the screen's service cannot be reached: {err}");
                (
                    refuse("Feresa's service there does not answer.".into()),
                    None,
                )
            }
        }
    };
    let (reply, way) = tokio::select! {
        done = work => done,
        () = core.devices.closing() => return,
    };
    let said = timeout(SILENCE, wire::write(&mut stream, &reply)).await;
    let (Ok(Ok(())), Some(mut way)) = (said, way) else {
        return;
    };
    tokio::select! {
        _ = copy(&mut stream.recv, &mut way.send) => {}
        _ = copy(&mut way.recv, &mut stream.send) => {}
        () = core.devices.closing() => {}
    }
}

#[cfg(test)]
mod tests {
    use ring::signature::{Ed25519KeyPair, KeyPair};

    #[test]
    fn a_device_proves_the_id_it_is_paired_under() {
        let seed = [7; 32];
        let paired_as = iroh::SecretKey::from_bytes(&seed).public();
        let proves = Ed25519KeyPair::from_seed_unchecked(&seed).unwrap();
        assert_eq!(proves.public_key().as_ref(), paired_as.as_bytes());
    }
}
