use std::sync::Arc;
use std::time::Duration;

use feresa_protocol::{ClientFrame, CoreHandover, DeviceId, Hello, Method, RpcError, UPDATING};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use serde_json::Value;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode, header};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::{Message, Utf8Bytes};
use tokio_tungstenite::{WebSocketStream, accept_hdr_async_with_config};

use crate::Core;
use crate::devices::{screen, window};
use crate::events::{Conn, OUTBOUND_QUEUE};
use crate::once::once;
use crate::router::{Ctx, Router, bad_request, unavailable};

const SUBPROTOCOL: &str = "feresa.v1";
const TOKEN_PREFIX: &str = "feresa.token.";
const MAX_FRAME: usize = 32 << 20;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a closing connection gets to deliver its close frame.
const CLOSE_GRACE: Duration = Duration::from_secs(2);
/// How long a stop waits for connections to finish before cutting them off.
const STOP_GRACE: Duration = Duration::from_secs(5);

pub(crate) struct Shared {
    pub core: Arc<Core>,
    pub router: Arc<Router>,
    pub token: String,
}

pub(crate) type Ws = WebSocketStream<TcpStream>;

/// Accepts connections until `stop` turns true, then closes them all.
pub(crate) async fn serve(
    listener: TcpListener,
    shared: Arc<Shared>,
    mut stop: watch::Receiver<bool>,
) {
    let mut connections = JoinSet::new();
    let stop_connection = stop.clone();
    loop {
        tokio::select! {
            _ = stopped(&mut stop) => break,
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    connections.spawn(connection(stream, shared.clone(), stop_connection.clone()));
                }
                Err(err) => {
                    tracing::warn!("accepting a connection failed: {err}");
                    // Errors like running out of handles repeat at once; do not spin on them.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
        }
    }
    drop(listener);
    let drained = tokio::time::timeout(STOP_GRACE, async {
        while connections.join_next().await.is_some() {}
    })
    .await;
    if drained.is_err() {
        tracing::warn!(
            "{} connections did not close in time; cutting them off",
            connections.len()
        );
        connections.shutdown().await;
    }
}

pub(crate) async fn stopped(stop: &mut watch::Receiver<bool>) {
    // A dropped sender also means stop.
    let _ = stop.wait_for(|stop| *stop).await;
}

enum End {
    /// The client went away, or the socket failed.
    Gone,
    /// The client's queue overflowed.
    Stalled,
    /// The core closes the connection with this frame.
    Close(CloseFrame),
}

async fn connection(stream: TcpStream, shared: Arc<Shared>, stop: watch::Receiver<bool>) {
    let _ = stream.set_nodelay(true);
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME))
        .max_frame_size(Some(MAX_FRAME));
    let origins = &shared.core.config.allowed_origins;
    let mut path = String::new();
    let handshake = accept_hdr_async_with_config(
        stream,
        |request: &Request, response: Response| {
            path = request.uri().path().to_owned();
            authorize(request, response, &shared.token, origins)
        },
        Some(config),
    );
    let ws = match tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake).await {
        Ok(Ok(ws)) => ws,
        Ok(Err(err)) => {
            tracing::debug!("refused a connection: {err}");
            return;
        }
        Err(_) => {
            tracing::debug!("a connection never finished its handshake");
            return;
        }
    };

    if let Some(device) = path.strip_prefix(window::PATH) {
        return window::reach(&shared.core, DeviceId(device.to_owned()), ws, stop).await;
    }
    if let Some(device) = path.strip_prefix(screen::PATH) {
        return screen::reach(&shared.core, device, ws, stop).await;
    }
    let (sink, stream) = ws.split();
    talk(&shared.core, &shared.router, sink, stream, stop, |_| true).await;
}

/// Answers a client until either side ends it. Methods that are not `allowed` are refused, and
/// events that are not are never sent.
pub(crate) async fn talk<E: std::fmt::Display>(
    core: &Arc<Core>,
    router: &Arc<Router>,
    sink: impl Sink<Message> + Send + Unpin + 'static,
    mut stream: impl Stream<Item = Result<Message, E>> + Send + Unpin,
    mut stop: watch::Receiver<bool>,
    allowed: fn(&str) -> bool,
) {
    let (frames, queue) = mpsc::channel(OUTBOUND_QUEUE);
    let conn = core.events.open(frames, allowed);
    tracing::debug!(conn = conn.id().0, "connection opened");
    let mut writer = tokio::spawn(write_frames(sink, queue));
    let mut requests = JoinSet::new();

    let end = tokio::select! {
        end = read_frames(&mut stream, &conn, core, router, allowed, &mut requests) => end,
        _ = &mut writer => End::Gone,
        _ = conn.stalled() => End::Stalled,
        _ = stopped(&mut stop) => End::Close(close_frame(CloseCode::Away, "Feresa is stopping.")),
    };

    conn.end();
    // Requests already running finish even when their client is gone, so their changes are
    // made whole and broadcast to everyone else.
    while requests.join_next().await.is_some() {}
    core.events.close(conn.id());
    if let End::Close(frame) = end {
        conn.push(Message::Close(Some(frame)));
        let _ = tokio::time::timeout(CLOSE_GRACE, &mut writer).await;
    }
    writer.abort();
    tracing::debug!(conn = conn.id().0, "connection closed");
}

async fn read_frames<E: std::fmt::Display>(
    stream: &mut (impl Stream<Item = Result<Message, E>> + Unpin),
    conn: &Conn,
    core: &Arc<Core>,
    router: &Arc<Router>,
    allowed: fn(&str) -> bool,
    requests: &mut JoinSet<()>,
) -> End {
    let mut said_hello = false;
    loop {
        let text = match stream.next().await {
            Some(Ok(Message::Text(text))) => text,
            Some(Ok(Message::Binary(_))) => {
                return End::Close(close_frame(
                    CloseCode::Unsupported,
                    "Feresa takes text frames only.",
                ));
            }
            // Pings and the close handshake are answered by tungstenite itself.
            Some(Ok(_)) => continue,
            Some(Err(err)) => {
                tracing::debug!(conn = conn.id().0, "reading failed: {err}");
                return End::Gone;
            }
            None => return End::Gone,
        };
        while requests.try_join_next().is_some() {}

        let Some((id, request)) = parse(&text) else {
            return End::Close(close_frame(
                CloseCode::Invalid,
                "Each frame must be a JSON request with an id.",
            ));
        };
        let (once_id, method, params) = match request {
            Ok(ClientFrame::Request {
                once,
                method,
                params,
                ..
            }) => (once, method, params),
            Err(err) => {
                conn.reply(id, Err(err));
                continue;
            }
        };
        if core.handing_over() {
            conn.reply(id, Err(unavailable(UPDATING)));
            continue;
        }
        // The hand-over itself waits for every other one to end. It may have begun, and let go of
        // the lock again, since the look above.
        let asking = match method == CoreHandover::NAME {
            true => None,
            false => match core.asked.clone().try_read_owned() {
                Ok(asking) if !core.handing_over() => Some(asking),
                _ => {
                    conn.reply(id, Err(unavailable(UPDATING)));
                    continue;
                }
            },
        };
        if !allowed(&method) {
            conn.reply(
                id,
                Err(bad_request("Only the window on that device can do this.")),
            );
            continue;
        }
        let ctx = Ctx {
            core: core.clone(),
            conn: conn.clone(),
        };

        // Hello runs before the next frame is read, so a client that sends more right behind it
        // is already known by then.
        if !said_hello {
            if method != Hello::NAME {
                conn.reply(id, Err(bad_request("Say hello first.")));
                continue;
            }
            let reply = router.dispatch(ctx, &method, params).await;
            said_hello = reply.is_ok();
            conn.reply(id, reply);
            if said_hello {
                core.events.said_hello(conn);
            }
            continue;
        }

        let conn = conn.clone();
        if let Some(once_id) = once_id {
            let router = router.clone();
            requests.spawn(async move {
                let core = ctx.core.clone();
                let work = || router.dispatch(ctx, &method, params);
                conn.reply(id, once(&core, &once_id, work).await);
                drop(asking);
            });
            continue;
        }

        // Dispatched here rather than in the spawned task, so a thread.close and the thread.open
        // right behind it reach the thread in the order they were sent.
        let reply = router.dispatch(ctx, &method, params);
        requests.spawn(async move {
            conn.reply(id, reply.await);
            drop(asking);
        });
    }
}

/// The frame's id and its request; `None` when there is no id to answer to.
fn parse(text: &str) -> Option<(u64, Result<ClientFrame, RpcError>)> {
    let value: Value = serde_json::from_str(text).ok()?;
    let id = value.get("id")?.as_u64()?;
    let request = serde_json::from_value(value)
        .map_err(|err| bad_request(format!("That frame is not a request: {err}.")));
    Some((id, request))
}

async fn write_frames(mut sink: impl Sink<Message> + Unpin, mut queue: mpsc::Receiver<Message>) {
    while let Some(first) = queue.recv().await {
        let mut closing = first.is_close();
        if sink.feed(first).await.is_err() {
            return;
        }
        // Whatever else is already waiting goes out with the same flush.
        while !closing {
            let Ok(next) = queue.try_recv() else { break };
            closing = next.is_close();
            if sink.feed(next).await.is_err() {
                return;
            }
        }
        if sink.flush().await.is_err() || closing {
            return;
        }
    }
}

fn authorize(
    request: &Request,
    mut response: Response,
    token: &str,
    origins: &[String],
) -> Result<Response, ErrorResponse> {
    if let Some(origin) = request.headers().get(header::ORIGIN) {
        let allowed = origin
            .to_str()
            .is_ok_and(|origin| origins.iter().any(|allowed| allowed == origin));
        if !allowed {
            return Err(refusal(
                StatusCode::FORBIDDEN,
                "This origin may not connect to Feresa.",
            ));
        }
    }
    let offered: Vec<&str> = request
        .headers()
        .get_all(header::SEC_WEBSOCKET_PROTOCOL)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .collect();
    let token_matches = offered.iter().any(|offer| {
        offer
            .strip_prefix(TOKEN_PREFIX)
            .is_some_and(|offered| same_secret(offered, token))
    });
    if !token_matches {
        return Err(refusal(
            StatusCode::UNAUTHORIZED,
            "Connecting to Feresa needs the token from core.json.",
        ));
    }
    if !offered.contains(&SUBPROTOCOL) {
        return Err(refusal(
            StatusCode::BAD_REQUEST,
            "Offer the feresa.v1 subprotocol.",
        ));
    }
    response.headers_mut().insert(
        header::SEC_WEBSOCKET_PROTOCOL,
        HeaderValue::from_static(SUBPROTOCOL),
    );
    Ok(response)
}

fn refusal(status: StatusCode, message: &str) -> ErrorResponse {
    let mut response = ErrorResponse::new(Some(message.to_owned()));
    *response.status_mut() = status;
    response
}

/// Compares in time that does not depend on where the inputs differ, so timing cannot be used
/// to guess the token a character at a time.
pub(crate) fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |diff, (x, y)| diff | (x ^ y))
            == 0
}

fn close_frame(code: CloseCode, reason: &'static str) -> CloseFrame {
    CloseFrame {
        code,
        reason: Utf8Bytes::from_static(reason),
    }
}
