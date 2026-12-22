//! Pairing: the code on the PC's screen, and the one phone that reads it.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64;
use feresa_phone_protocol::{PairCode, PairReply, PairRequest, PushSetup, VERSION, decode, encode};
use feresa_protocol::{PhoneCode, PhoneStatus, RpcError};
use iroh::Endpoint;
use iroh::endpoint::{Connection, SendStream};
use qrcodegen::{QrCode, QrCodeEcc};
use tokio::time::Instant;

use super::link::read_frame;
use super::secrets::Key;
use super::{CLOSE_TRY_AGAIN, Known, PhoneNet, Phones, close, pc_name, store};
use crate::Core;
use crate::events::Conn;
use crate::router::{internal, unavailable};
use crate::server::same_secret;
use crate::store::now_ms;

const WRONG_TRIES: u32 = 5;
const REQUEST_WAIT: Duration = Duration::from_secs(10);
const REQUEST_BYTES: usize = 16 * 1024;
/// How long the phone gets to read the reply and close the connection itself.
const REPLY_WAIT: Duration = Duration::from_secs(5);
/// How long a new code waits for a relay to name. Without one the phone looks the PC up.
const RELAY_WAIT: Duration = Duration::from_secs(3);
/// More addresses than this only make the code harder to read.
const ADDRS: usize = 3;
const NAME_CHARS: usize = 60;

pub(super) struct Code {
    secret: String,
    until: Instant,
    expires_ms: i64,
    wrong: u32,
    /// Absent until this PC knows where it can be reached.
    shown: Option<PhoneCode>,
}

impl Code {
    pub(super) fn shown(&self) -> Option<PhoneCode> {
        self.shown.clone().filter(|_| Instant::now() < self.until)
    }
}

/// Uses the code up when `secret` is its own and it still counts. Whoever keeps guessing closes it.
fn redeem(code: &mut Option<Code>, secret: &str) -> bool {
    let Some(open) = code else { return false };
    if Instant::now() >= open.until {
        *code = None;
        return false;
    }
    if same_secret(secret, &open.secret) {
        *code = None;
        return true;
    }
    open.wrong += 1;
    if open.wrong >= WRONG_TRIES {
        *code = None;
    }
    false
}

impl Phones {
    /// Shows a new code in place of any before it, for as long as `window` is there to show it.
    pub(crate) async fn pair_start(
        &self,
        core: &Arc<Core>,
        window: &Conn,
    ) -> Result<PhoneStatus, RpcError> {
        if self.net == PhoneNet::Off {
            return Err(unavailable("This Feresa does not take phones."));
        }
        if self
            .secrets()
            .is_some_and(|secrets| secrets.link().is_none())
        {
            self.keep_secret(|secrets| match secrets.link() {
                Some(_) => Ok(()),
                None => secrets.set_link(Key::random()?),
            })
            .await
            .map_err(internal)?;
        }
        let secret = new_secret().map_err(internal)?;
        let until = Instant::now() + self.code_life;
        self.lock().code = Some(Code {
            secret: secret.clone(),
            until,
            expires_ms: now_ms() + self.code_life.as_millis() as i64,
            wrong: 0,
            shown: None,
        });
        let expiring = core.clone();
        let (mine, window) = (secret.clone(), window.clone());
        self.spawn(async move {
            let _ = tokio::time::timeout_at(until, window.gone()).await;
            expiring.phones.end_code(&expiring, Some(&mine)).await;
        });
        self.settle(core).await;
        let endpoint = self.running.lock().await.endpoint.clone();
        let Some(endpoint) = endpoint else {
            self.end_code(core, Some(&secret)).await;
            return Err(unavailable(
                "Feresa could not open its link for iPhones. Try again in a moment.",
            ));
        };
        if self.net == PhoneNet::Internet {
            let _ = tokio::time::timeout(RELAY_WAIT, endpoint.online()).await;
        }
        let text = self.code_for(&endpoint, &secret).to_text();
        let picture = QrCode::encode_text(&text, QrCodeEcc::Low)
            .map_err(|err| internal(anyhow::anyhow!("drawing the pairing code: {err:?}")))?;
        if let Some(code) = self
            .lock()
            .code
            .as_mut()
            .filter(|code| code.secret == secret)
        {
            code.shown = Some(drawn(&picture, code.expires_ms));
        }
        Ok(self.announce(core).await)
    }

    pub(crate) async fn pair_stop(&self, core: &Arc<Core>) -> PhoneStatus {
        self.end_code(core, None).await;
        self.status()
    }

    /// Closes the code, or only the one with this secret.
    async fn end_code(&self, core: &Arc<Core>, only: Option<&str>) {
        let ended = {
            let mut state = self.lock();
            let mine = |code: &mut Code| only.is_none_or(|secret| code.secret == secret);
            state.code.take_if(mine).is_some()
        };
        if ended {
            self.settle(core).await;
            self.announce(core).await;
        }
    }

    fn code_for(&self, endpoint: &Endpoint, secret: &str) -> PairCode {
        let addr = endpoint.addr();
        let mut addrs = match self.net {
            // What the endpoint tells others leaves out this PC's own loopback.
            PhoneNet::Local => endpoint.bound_sockets(),
            _ => addr.ip_addrs().copied().collect(),
        };
        // The home network's plain address is the likeliest to work.
        addrs.sort_by_key(|addr| match addr.ip() {
            std::net::IpAddr::V4(ip) if ip.is_private() => 0,
            std::net::IpAddr::V4(_) => 1,
            std::net::IpAddr::V6(_) => 2,
        });
        addrs.truncate(ADDRS);
        PairCode {
            pc: endpoint.id().to_string(),
            relay: addr.relay_urls().next().map(ToString::to_string),
            addrs: addrs.iter().map(ToString::to_string).collect(),
            secret: secret.to_owned(),
        }
    }

    /// Keeps the phone that sent the code's secret; `None` refuses it.
    async fn pair(&self, core: &Arc<Core>, id: &str, request: PairRequest) -> Option<PairReply> {
        let Some(key) = Key::from_base64(&request.push_key) else {
            tracing::warn!("a phone that wants to pair sent no key for its pushes");
            return None;
        };
        if !redeem(&mut self.lock().code, &request.secret) {
            return None;
        }
        let phone = store::Phone {
            id: id.to_owned(),
            name: name_of(&request.name),
            app: request.app,
            push: PushSetup::default(),
            paired_ms: now_ms(),
            last_seen_ms: Some(now_ms()),
        };
        if let Err(err) = self.keep_phone(core, phone, key).await {
            tracing::error!("keeping a new phone failed: {err:#}");
            return None;
        }
        tracing::info!("a phone was paired");
        Some(PairReply::Paired {
            version: VERSION.min(request.version),
            pc_name: pc_name(),
        })
    }

    async fn keep_phone(
        &self,
        core: &Arc<Core>,
        phone: store::Phone,
        key: Key,
    ) -> anyhow::Result<()> {
        let id = phone.id.clone();
        self.keep_secret(move |secrets| secrets.set_push_key(&id, key))
            .await?;
        let saved = phone.clone();
        core.store.call(move |db| store::save(db, &saved)).await?;
        let replaced = {
            let mut state = self.lock();
            state.keys_problem = None;
            let at = state
                .phones
                .iter()
                .position(|known| known.phone.id == phone.id);
            let replaced = at.map(|at| state.phones.remove(at));
            state.phones.push(Known {
                phone,
                conns: Vec::new(),
            });
            replaced
        };
        for conn in replaced.into_iter().flat_map(|known| known.conns) {
            close(&conn, CLOSE_TRY_AGAIN, "Paired again.");
        }
        self.tell_pushes();
        Ok(())
    }
}

/// Answers one phone that wants to pair.
pub(super) async fn serve(core: &Arc<Core>, conn: Connection) {
    let asked = tokio::time::timeout(REQUEST_WAIT, async {
        let (tx, mut rx) = conn.accept_bi().await.ok()?;
        let body = read_frame(&mut rx, REQUEST_BYTES).await?;
        Some((tx, decode::<PairRequest>(&body).ok()?))
    });
    let Ok(Some((tx, request))) = asked.await else {
        close(&conn, CLOSE_TRY_AGAIN, "That is not a request to pair.");
        return;
    };
    let id = conn.remote_id().to_string();
    let reply = core.phones.pair(core, &id, request).await;
    // Before the reply, so a phone that connects right behind it is known.
    if reply.is_some() {
        core.phones.settle(core).await;
        core.phones.announce(core).await;
    }
    send(tx, reply.as_ref().unwrap_or(&PairReply::Refused)).await;
    let _ = tokio::time::timeout(REPLY_WAIT, conn.closed()).await;
    close(&conn, CLOSE_TRY_AGAIN, "");
    // One wrong try too many has closed the code.
    if reply.is_none() {
        core.phones.settle(core).await;
        core.phones.announce(core).await;
    }
}

async fn send(mut tx: SendStream, reply: &PairReply) {
    let Ok(bytes) = encode(reply) else { return };
    if tx.write_all(&bytes).await.is_ok() {
        let _ = tx.finish();
    }
}

fn new_secret() -> anyhow::Result<String> {
    Ok(BASE64.encode(&Key::random()?.0[..16]))
}

fn name_of(given: &str) -> String {
    let words: Vec<&str> = given.split_whitespace().collect();
    let name: String = words.join(" ").chars().take(NAME_CHARS).collect();
    if name.is_empty() {
        "iPhone".into()
    } else {
        name
    }
}

fn drawn(picture: &QrCode, expires_ms: i64) -> PhoneCode {
    let side = picture.size();
    let modules = (0..side)
        .flat_map(|y| (0..side).map(move |x| (x, y)))
        .map(|(x, y)| if picture.get_module(x, y) { '1' } else { '0' })
        .collect();
    PhoneCode {
        size: side.unsigned_abs(),
        modules,
        expires_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(life: Duration) -> Option<Code> {
        Some(Code {
            secret: "right".into(),
            until: Instant::now() + life,
            expires_ms: 0,
            wrong: 0,
            shown: None,
        })
    }

    #[test]
    fn a_code_is_used_once_and_closes_after_five_wrong_tries() {
        let mut open = code(Duration::from_secs(60));
        assert!(!redeem(&mut open, "wrong"));
        assert!(redeem(&mut open, "right"));
        assert!(!redeem(&mut open, "right"));

        let mut guessed = code(Duration::from_secs(60));
        for _ in 0..WRONG_TRIES {
            assert!(!redeem(&mut guessed, "wrong"));
        }
        assert!(!redeem(&mut guessed, "right"));

        let mut old = code(Duration::ZERO);
        assert!(!redeem(&mut old, "right"));
    }

    #[test]
    fn a_name_is_one_short_line() {
        assert_eq!(name_of("  My \n iPhone "), "My iPhone");
        assert_eq!(name_of(" "), "iPhone");
        assert_eq!(name_of(&"x".repeat(500)).len(), NAME_CHARS);
    }
}
