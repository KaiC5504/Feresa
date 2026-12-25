//! One call to the core, on a connection of its own. It is asked again while no core answers, as in
//! an update or after a crash, with the same `once`, so that it is still done a single time.

use std::path::Path;
use std::time::{Duration, Instant};

use feresa_protocol::{
    AgentCall, ClientFrame, Hello, HelloParams, MAYBE_DONE, Method, PROTOCOL_VERSION, UPDATING,
};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::Value;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

use super::{HELLO_CLIENT, NOT_RUNNING};
use crate::instance::{INSTANCE_FILE, InstanceFile};
use crate::store::new_id;

/// An update is over in 3 s and a crashed core is back after 1 s, on a PC that is not busy.
pub(crate) const COMES_BACK: Duration = Duration::from_secs(20);
/// It may be the call itself that ends the core.
const MOST_CUT_OFF: u32 = 3;
const LOOK_AGAIN: Duration = Duration::from_millis(200);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const ANSWERS_WITHIN: Duration = Duration::from_secs(30);

/// What the caller hears before the answer.
pub(crate) enum Heard<'a> {
    Event(&'a str, Value),
    /// The core went away with the call, and with whatever it had not sent yet.
    CutOff,
}

/// How one try ended.
enum Tried {
    Answered(Result<Value, String>),
    /// Nothing was done, for this reason.
    NotTaken(String),
    /// The core may have done it.
    CutOff,
}

/// A frame of the core. Read loosely: a newer core may send what this program does not know.
#[derive(Deserialize)]
struct Frame {
    id: Option<u64>,
    result: Option<Value>,
    error: Option<Refused>,
    event: Option<String>,
    #[serde(default)]
    data: Value,
}

#[derive(Deserialize)]
struct Refused {
    message: String,
}

/// `None` when the core may have done it and its answer is not to be had. `comes_back` is how long
/// to wait for a core while there is none.
pub(crate) async fn call<M: AgentCall>(
    data_dir: &Path,
    params: M::Params,
    comes_back: Duration,
    mut hear: impl FnMut(Heard<'_>),
) -> Option<Result<M::Result, String>> {
    let once = M::acts(&params).then(new_id);
    let params = match serde_json::to_value(params) {
        Ok(params) => params,
        Err(err) => return Some(Err(err.to_string())),
    };
    let request = ClientFrame::Request {
        id: 2,
        once,
        method: M::NAME.into(),
        params,
    };
    let mut away_since = Instant::now();
    let mut cut_off = 0;
    loop {
        match try_once(data_dir, &request, &mut hear).await {
            Tried::Answered(Err(why)) if why == MAYBE_DONE => return None,
            Tried::Answered(answer) => {
                return Some(answer.and_then(|result| {
                    serde_json::from_value(result).map_err(|err| err.to_string())
                }));
            }
            Tried::CutOff => {
                cut_off += 1;
                away_since = Instant::now();
                hear(Heard::CutOff);
                if cut_off == MOST_CUT_OFF {
                    return None;
                }
            }
            Tried::NotTaken(why) if away_since.elapsed() >= comes_back => {
                return (cut_off == 0).then_some(Err(why));
            }
            Tried::NotTaken(_) => {}
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Several requests to the running core on one connection, in the protocol that core speaks.
pub(crate) struct Asker {
    ws: Ws,
    asked: u64,
}

impl Asker {
    pub(crate) async fn connect(data_dir: &Path) -> Result<Asker, String> {
        let speaks = instance(data_dir)?.protocol_version;
        let mut asker = Asker {
            ws: connect(data_dir).await?,
            asked: 0,
        };
        let hello = HelloParams {
            protocol_version: speaks,
            client: HELLO_CLIENT.into(),
        };
        let hello = serde_json::to_value(hello).map_err(|err| err.to_string())?;
        asker.ask(Hello::NAME, hello).await?;
        Ok(asker)
    }

    pub(crate) async fn ask(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.asked += 1;
        let request = ClientFrame::Request {
            id: self.asked,
            once: None,
            method: method.into(),
            params,
        };
        let mut deaf = |_: Heard<'_>| ();
        let answer = tokio::time::timeout(ANSWERS_WITHIN, ask(&mut self.ws, &request, &mut deaf));
        let answer = answer.await.map_err(|_| format!("no answer to {method}"))?;
        answer.unwrap_or_else(|| Err(NOT_RUNNING.into()))
    }
}

async fn try_once(
    data_dir: &Path,
    request: &ClientFrame,
    hear: &mut impl FnMut(Heard<'_>),
) -> Tried {
    let mut ws = match connect(data_dir).await {
        Ok(ws) => ws,
        Err(why) => return Tried::NotTaken(why),
    };
    let hello = ClientFrame::Request {
        id: 1,
        once: None,
        method: Hello::NAME.into(),
        params: serde_json::to_value(HelloParams {
            protocol_version: PROTOCOL_VERSION,
            client: HELLO_CLIENT.into(),
        })
        .unwrap_or_default(),
    };
    match ask(&mut ws, &hello, hear).await {
        Some(Ok(_)) => {}
        Some(Err(why)) if why == UPDATING => return Tried::NotTaken(why),
        Some(Err(why)) => return Tried::Answered(Err(why)),
        None => return Tried::NotTaken(NOT_RUNNING.into()),
    }
    let tried = match ask(&mut ws, request, hear).await {
        Some(Err(why)) if why == UPDATING => Tried::NotTaken(why),
        Some(answer) => Tried::Answered(answer),
        None => Tried::CutOff,
    };
    let _ = ws.close(None).await;
    tried
}

fn instance(data_dir: &Path) -> Result<InstanceFile, String> {
    let instance = std::fs::read(data_dir.join(INSTANCE_FILE)).map_err(|_| NOT_RUNNING)?;
    serde_json::from_slice(&instance).map_err(|_| "Feresa's core.json cannot be read.".into())
}

/// Connects to the core that `core.json` names now.
async fn connect(data_dir: &Path) -> Result<Ws, String> {
    let instance = instance(data_dir)?;
    let mut request = format!("ws://127.0.0.1:{}/", instance.port)
        .into_client_request()
        .map_err(|err| err.to_string())?;
    let protocols = format!("feresa.v1, feresa.token.{}", instance.token);
    let protocols = HeaderValue::from_str(&protocols).map_err(|err| err.to_string())?;
    request
        .headers_mut()
        .insert("Sec-WebSocket-Protocol", protocols);
    let (ws, _) = tokio::time::timeout(CONNECT_TIMEOUT, connect_async(request))
        .await
        .map_err(|_| NOT_RUNNING)?
        .map_err(|_| NOT_RUNNING)?;
    Ok(ws)
}

/// `None` when the connection ended before the answer.
async fn ask(
    ws: &mut Ws,
    request: &ClientFrame,
    hear: &mut impl FnMut(Heard<'_>),
) -> Option<Result<Value, String>> {
    let ClientFrame::Request { id: asked, .. } = request;
    let text = match serde_json::to_string(request) {
        Ok(text) => text,
        Err(err) => return Some(Err(err.to_string())),
    };
    ws.send(Message::text(text)).await.ok()?;
    loop {
        let Message::Text(text) = ws.next().await?.ok()? else {
            continue;
        };
        let Ok(frame) = serde_json::from_str::<Frame>(&text) else {
            continue;
        };
        match frame {
            Frame {
                event: Some(event), ..
            } => hear(Heard::Event(&event, frame.data)),
            Frame {
                error: Some(error), ..
            } if frame.id == Some(*asked) => return Some(Err(error.message)),
            Frame {
                result: Some(result),
                ..
            } if frame.id == Some(*asked) => return Some(Ok(result)),
            _ => {}
        }
    }
}
