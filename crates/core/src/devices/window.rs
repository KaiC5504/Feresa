//! A window that works with the sessions of another device. Its own core passes the frames on
//! over the link, and the core there answers them as it does its own window's.

use std::io::{self, ErrorKind};
use std::sync::Arc;

use feresa_link::{Stream, frame};
use feresa_protocol::DeviceId;
use futures_util::{SinkExt, StreamExt, sink, stream};
use tokio::sync::watch;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

use super::SILENCE;
use crate::Core;
use crate::moves::wire::{self, Answer, Opening, Reply};
use crate::server::{self, Ws};

/// Where a window connects to reach the device whose id follows.
pub(crate) const PATH: &str = "/device/";
/// The device is off, went away or did not answer.
const AWAY: u16 = 4000;
/// It answers, but cannot do this until one of the two is updated.
const UPDATE: u16 = 4001;
/// The most bytes of the reason in a close frame, less the three that a cut character needs.
const MAX_REASON: usize = 120;

/// Whether another device may ask for it or hear of it: not what belongs to this one or to the window in front of it.
fn may_from_afar(name: &str) -> bool {
    const OWN: [&str; 10] = [
        "core.",
        "browser.",
        "simulator.",
        "screen.",
        "app.",
        "mac.",
        "ssh.",
        "phone.",
        "device.",
        "devices.",
    ];
    // Approving a skill is for the owner at the device that gets it.
    const AT_IT: [&str; 3] = ["skill.approve", "skill.lock", "skill.set_lock"];
    !AT_IT.contains(&name) && !OWN.iter().any(|own| name.starts_with(own))
}

/// Passes frames between a window here and the core of `to` until one of them ends it.
pub(crate) async fn reach(
    core: &Arc<Core>,
    to: DeviceId,
    mut window: Ws,
    mut stop: watch::Receiver<bool>,
) {
    let opened = tokio::select! {
        opened = open(core, &to) => opened,
        () = server::stopped(&mut stop) => return,
    };
    let (code, reason) = match opened {
        Err(refused) => refused,
        Ok(Stream { mut send, mut recv }) => {
            let (mut to_window, mut from_window) = (&mut window).split();
            let asked = async {
                while let Some(Ok(message)) = from_window.next().await {
                    if let Message::Text(text) = message
                        && frame::write_text(&mut send, &text).await.is_err()
                    {
                        return;
                    }
                }
            };
            let told = async {
                while let Ok(text) = frame::read_text(&mut recv).await {
                    if to_window.send(Message::text(text)).await.is_err() {
                        return;
                    }
                }
            };
            tokio::select! {
                () = asked => {}
                () = told => {}
                () = server::stopped(&mut stop) => {}
            }
            (AWAY, format!("{} went away.", core.devices.name_of(&to)))
        }
    };
    close(&mut window, code, &reason).await;
}

/// Tells a window why it ends.
pub(super) async fn close(window: &mut Ws, code: u16, reason: &str) {
    let end = reason.floor_char_boundary(MAX_REASON);
    let close = CloseFrame {
        code: CloseCode::from(code),
        reason: reason[..end].into(),
    };
    let told = async {
        if window.send(Message::Close(Some(close))).await.is_ok() {
            // Windows resets a connection dropped with something unread, and the reason is lost with it.
            while let Some(Ok(_)) = window.next().await {}
        }
    };
    let _ = timeout(SILENCE, told).await;
}

async fn open(core: &Core, to: &DeviceId) -> Result<Stream, (u16, String)> {
    let name = core.devices.name_of(to);
    let opening = async {
        let mut stream = core.devices.open(to, &Opening::Window).await?;
        let reply = timeout(SILENCE, wire::read_reply(&mut stream, &name)).await??;
        io::Result::Ok((stream, reply))
    };
    match opening.await {
        Ok((stream, Reply::Received)) => Ok(stream),
        Ok((_, Reply::Answer(Answer::Refused(why)))) => Err((UPDATE, why)),
        // One that does not know what a window is drops the stream.
        Err(err) if err.kind() == ErrorKind::UnexpectedEof => {
            Err((UPDATE, format!("Update Feresa on {name} first.")))
        }
        Ok((_, other)) => Err((AWAY, other.refusal(&name))),
        Err(err) => {
            tracing::debug!("a window did not reach another device: {err}");
            Err((AWAY, format!("{name} did not answer.")))
        }
    }
}

/// Answers a window of a paired device.
pub(super) async fn serve(core: &Arc<Core>, mut stream: Stream) {
    let Some(router) = core.devices.router.get() else {
        return;
    };
    let said = timeout(SILENCE, wire::write(&mut stream, &Reply::Received)).await;
    if !matches!(said, Ok(Ok(()))) {
        return;
    }
    let Stream { send, recv } = stream;
    let sink = sink::unfold(send, |mut send, message: Message| async move {
        if let Message::Text(text) = message {
            frame::write_text(&mut send, &text).await?;
        }
        io::Result::Ok(send)
    });
    let asked = stream::unfold(recv, |mut recv| async move {
        let read = frame::read_text(&mut recv).await.ok()?;
        Some((io::Result::Ok(Message::text(read)), recv))
    });
    let closing = core.devices.state().closing.subscribe();
    let (sink, asked) = (Box::pin(sink), Box::pin(asked));
    server::talk(core, router, sink, asked, closing, may_from_afar).await;
}
