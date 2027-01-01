//! Pushes to Apple, sent straight from this PC with the owner's key.

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use feresa_phone_protocol::card::{self, ATTRIBUTES, Card, CardKind, CardLine, CardText, visible};
use feresa_phone_protocol::{AppInfo, AppleService, Ask, NOTE_ASK, NOTE_OPEN, Note};
use reqwest::{Client, StatusCode, redirect};
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
use rustls::pki_types::PrivatePkcs8KeyDer;
use rustls::pki_types::pem::PemObject;
use serde_json::{Value, json};

use super::cards::TOKEN_WAIT_MS;
use super::secrets::AppleKey;
use crate::store::now_ms;

/// Apple's limit on a push's body, in bytes.
pub const MAX_BODY: usize = 4096;
const MAX_COLLAPSE_ID: usize = 64;
/// Apple refuses a signed token after an hour, and one renewed within 20 minutes.
const SIGNED_FOR_S: i64 = 40 * 60;
const TIMEOUT: Duration = Duration::from_secs(20);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const PING: Duration = Duration::from_secs(5);
/// A phone that was off for this long is woken all the same.
const WAKE_FOR_S: i64 = 24 * 60 * 60;
const EXPIRED: &str = "ExpiredProviderToken";
/// How much of an ask a notification carries, which leaves room for its ids in `MAX_BODY`.
const NOTE_CHARS: usize = 500;
const NOTE_LINES: usize = 12;
const NOTE_TITLE_CHARS: usize = 60;
/// What shows when the phone cannot read the scrambled text.
const NEEDS_YOU: (&str, &str) = ("Feresa needs you", "Open Feresa to read it");

/// Apple's push service, over one connection that is kept.
pub struct Apple {
    base: Option<String>,
    client: Client,
    signed: Mutex<Option<Signed>>,
}

/// What proves to Apple that a push comes from the owner.
struct Signed {
    key_id: String,
    pem: String,
    team_id: String,
    at_s: i64,
    token: String,
}

/// The device a push comes from, for a phone that has several.
#[derive(Clone, Default)]
pub struct Sender {
    /// As the phone knows it on the link.
    pub id: String,
    /// Shown to the owner; `None` for the only device.
    pub name: Option<String>,
}

impl Sender {
    pub(super) fn called(&self) -> &str {
        card::called(self.name.as_deref())
    }
}

/// Ready for Apple: its headers, and a body in which all chat text is scrambled.
pub struct Push {
    kind: Kind,
    priority: u8,
    collapse_id: Option<String>,
    expires_s: Option<i64>,
    pub(super) body: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Card,
    Banner,
    /// Shows nothing: iOS runs the app for a moment.
    Wake,
}

/// How a push calls for the owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alert {
    Banner,
    BannerAndSound,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushError {
    /// The token leads nowhere any more: the phone must send a new one.
    Gone,
    KeyRefused(String),
    /// The body's size in bytes.
    TooLong(usize),
    /// It may work later.
    Unreachable(String),
    Refused(String),
}

impl fmt::Display for PushError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PushError::Gone => {
                f.write_str("The iPhone can no longer be reached this way. Open Feresa on it once.")
            }
            PushError::TooLong(bytes) => write!(
                f,
                "The notification is {bytes} bytes long, and Apple takes at most {MAX_BODY}."
            ),
            PushError::KeyRefused(why) | PushError::Unreachable(why) | PushError::Refused(why) => {
                f.write_str(why)
            }
        }
    }
}

impl std::error::Error for PushError {}

impl PushError {
    /// Apple would not take this push, but may well take another.
    pub fn is_refusal(&self) -> bool {
        matches!(self, PushError::TooLong(_) | PushError::Refused(_))
    }
}

struct Reply {
    status: StatusCode,
    reason: String,
}

impl Apple {
    /// `base` stands in for Apple's own servers.
    pub fn new(base: Option<String>) -> Apple {
        let client = Client::builder()
            .tls_backend_preconfigured(tls())
            // Apple speaks nothing older.
            .http2_prior_knowledge()
            .redirect(redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(TIMEOUT)
            // Without these a connection that died silently takes every push down with it.
            .http2_keep_alive_interval(PING)
            .http2_keep_alive_timeout(PING)
            .build()
            .expect("the client's settings are fixed");
        Apple {
            base,
            client,
            signed: Mutex::default(),
        }
    }

    pub async fn send(
        &self,
        key: &AppleKey,
        app: &AppInfo,
        token: &str,
        push: &Push,
    ) -> Result<(), PushError> {
        if push.body.len() > MAX_BODY {
            return Err(PushError::TooLong(push.body.len()));
        }
        if token.is_empty() || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(PushError::Gone);
        }
        let mut signed = self.signed(key, &app.team_id, now_ms() / 1000, None)?;
        let mut reply = self.post(app, token, push, &signed).await?;
        if reply.reason == EXPIRED {
            signed = self.signed(key, &app.team_id, now_ms() / 1000, Some(&signed))?;
            reply = self.post(app, token, push, &signed).await?;
        }
        judge(reply, app.apple, push.body.len())
    }

    /// Whether Apple can be reached: it turns this down, but only a service that is there does.
    pub async fn answers(&self, service: AppleService) -> bool {
        let asked = self.client.get(self.base(service)).send().await;
        asked.is_ok_and(|answer| !answer.status().is_server_error())
    }

    fn base(&self, service: AppleService) -> &str {
        self.base.as_deref().unwrap_or(match service {
            AppleService::Test => "https://api.sandbox.push.apple.com",
            AppleService::Live => "https://api.push.apple.com",
        })
    }

    async fn post(
        &self,
        app: &AppInfo,
        token: &str,
        push: &Push,
        signed: &str,
    ) -> Result<Reply, PushError> {
        let base = self.base(app.apple);
        let (kind, suffix) = match push.kind {
            Kind::Card => ("liveactivity", ".push-type.liveactivity"),
            Kind::Banner => ("alert", ""),
            Kind::Wake => ("background", ""),
        };
        let mut request = self
            .client
            .post(format!("{base}/3/device/{token}"))
            .bearer_auth(signed)
            .header("apns-push-type", kind)
            .header("apns-topic", format!("{}{suffix}", app.bundle_id))
            .header("apns-priority", push.priority.to_string())
            .body(push.body.clone());
        if let Some(id) = &push.collapse_id {
            request = request.header("apns-collapse-id", id);
        }
        if let Some(expires_s) = push.expires_s {
            request = request.header("apns-expiration", expires_s.to_string());
        }
        let response = request.send().await.map_err(unsent)?;
        let status = response.status();
        let text = response.bytes().await.map_err(unsent)?;
        Ok(Reply {
            status,
            reason: reason(&text),
        })
    }

    /// The signed token for this key, a new one when the last is old or is the `refused` one.
    fn signed(
        &self,
        key: &AppleKey,
        team_id: &str,
        now_s: i64,
        refused: Option<&str>,
    ) -> Result<String, PushError> {
        let mut signed = self.signed.lock().unwrap();
        if let Some(last) = signed.as_ref()
            && (&last.key_id, &last.pem) == (&key.key_id, &key.pem)
            && last.team_id == team_id
            && (0..SIGNED_FOR_S).contains(&(now_s - last.at_s))
            && refused != Some(&last.token)
        {
            return Ok(last.token.clone());
        }
        let token = sign(key, team_id, now_s)?;
        *signed = Some(Signed {
            key_id: key.key_id.clone(),
            pem: key.pem.clone(),
            team_id: team_id.to_owned(),
            at_s: now_s,
            token: token.clone(),
        });
        Ok(token)
    }
}

// ring is deprecated only for lacking post-quantum key exchange; the other provider needs build
// tools the project does not ask for.
#[allow(deprecated)]
fn tls() -> rustls::ClientConfig {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("ring speaks TLS 1.2 and 1.3")
    .with_root_certificates(roots)
    .with_no_client_auth();
    config.alpn_protocols = vec![b"h2".to_vec()];
    config
}

fn sign(key: &AppleKey, team_id: &str, now_s: i64) -> Result<String, PushError> {
    let unreadable = || {
        PushError::KeyRefused(
            "The push key cannot be read. Choose the .p8 file from Apple's developer site again."
                .to_owned(),
        )
    };
    let random = SystemRandom::new();
    let der = PrivatePkcs8KeyDer::from_pem_slice(key.pem.as_bytes()).map_err(|_| unreadable())?;
    let pair = EcdsaKeyPair::from_pkcs8(
        &ECDSA_P256_SHA256_FIXED_SIGNING,
        der.secret_pkcs8_der(),
        &random,
    )
    .map_err(|_| unreadable())?;
    let part = |value: Value| URL_SAFE_NO_PAD.encode(value.to_string());
    let text = format!(
        "{}.{}",
        part(json!({ "alg": "ES256", "kid": key.key_id })),
        part(json!({ "iss": team_id, "iat": now_s })),
    );
    let signature = pair
        .sign(&random, text.as_bytes())
        .map_err(|_| unreadable())?;
    Ok(format!("{text}.{}", URL_SAFE_NO_PAD.encode(signature)))
}

fn reason(body: &[u8]) -> String {
    let body: Value = serde_json::from_slice(body).unwrap_or_default();
    body["reason"].as_str().unwrap_or_default().to_owned()
}

/// The error's own text holds the phone's token, so it goes no further.
fn unsent(error: reqwest::Error) -> PushError {
    if error.is_builder() {
        return PushError::Refused("The app's name does not fit in a push.".to_owned());
    }
    let why = if error.is_timeout() {
        "Apple's push service did not answer in time."
    } else if error.is_connect() {
        "This PC cannot reach Apple's push service."
    } else {
        "The connection to Apple's push service broke off."
    };
    PushError::Unreachable(why.to_owned())
}

fn judge(reply: Reply, apple: AppleService, bytes: usize) -> Result<(), PushError> {
    let Reply { status, reason } = reply;
    let named = match reason.as_str() {
        "" => status.as_u16().to_string(),
        reason => reason.to_owned(),
    };
    match (status.as_u16(), reason.as_str()) {
        (200..=299, _) => Ok(()),
        (410, _) | (400, "BadDeviceToken" | "DeviceTokenNotForTopic") => Err(PushError::Gone),
        (403, reason) => Err(PushError::KeyRefused(refused_key(reason, &named, apple))),
        (413, _) => Err(PushError::TooLong(bytes)),
        (500.., _) => Err(PushError::Unreachable(format!(
            "Apple's push service has a problem of its own ({named})."
        ))),
        _ => Err(PushError::Refused(format!(
            "Apple refused the notification ({named})."
        ))),
    }
}

fn refused_key(reason: &str, named: &str, apple: AppleService) -> String {
    match reason {
        "InvalidProviderToken" => {
            "Apple does not accept the push key. Check that its key ID is right and that it has \
             not been revoked."
                .to_owned()
        }
        EXPIRED => {
            "Apple finds the push key's signature out of date. Check this PC's clock.".to_owned()
        }
        "BadEnvironmentKeyIdInToken" | "BadEnvironmentKeyInToken" => {
            let service = match apple {
                AppleService::Test => "test",
                AppleService::Live => "live",
            };
            format!(
                "The push key is not allowed on Apple's {service} service, which this app needs."
            )
        }
        _ => format!("Apple refused the push key ({named})."),
    }
}

impl Push {
    /// `card_id` comes back from the phone beside the card's token.
    pub fn start(
        card_id: &str,
        card: &Card,
        alert: Alert,
        from: &Sender,
        key: &[u8; 32],
        now_ms: i64,
    ) -> Push {
        let mut aps = card_body("start", card, key, now_ms);
        aps["attributes-type"] = ATTRIBUTES.into();
        aps["attributes"] = json!({ "id": card_id, "device": from.id });
        aps["input-push-token"] = 1.into();
        aps["alert"] = card_alert(alert);
        Push {
            // By then a notification has taken over, and a late card would only repeat it.
            expires_s: Some((now_ms + TOKEN_WAIT_MS) / 1000),
            ..Push::for_card(10, aps)
        }
    }

    pub fn update(card: &Card, alert: Option<Alert>, key: &[u8; 32], now_ms: i64) -> Push {
        let mut aps = card_body("update", card, key, now_ms);
        if let Some(alert) = alert {
            aps["alert"] = card_alert(alert);
        }
        Push::for_card(if alert.is_some() { 10 } else { 5 }, aps)
    }

    /// Takes the card off the screen at once.
    pub fn end(key: &[u8; 32], now_ms: i64) -> Push {
        let nothing = Card {
            kind: CardKind::Working,
            thread_id: String::new(),
            item_id: String::new(),
            waiting: 0,
            working: 0,
            cut: false,
            text: CardText {
                title: String::new(),
                detail: String::new(),
                sessions: Vec::new(),
                more: 0,
                device: None,
                asks: None,
            },
        };
        let mut aps = card_body("end", &nothing, key, now_ms);
        aps["dismissal-date"] = (now_ms / 1000).into();
        Push::for_card(10, aps)
    }

    /// An ordinary notification. A repeat takes the place of the one before it.
    pub fn note(ask: &Ask, alert: Alert, from: &Sender, key: &[u8; 32]) -> Push {
        let (kind, asked) = card::asked(ask, from.name.as_deref());
        let whole = !card::shown(&asked).1;
        let category = match kind {
            CardKind::Permission if whole => NOTE_ASK,
            _ => NOTE_OPEN,
        };
        let title = card::cut(&ask.session_title, NOTE_TITLE_CHARS, 1).0;
        let note = Note {
            title: visible(&format!("{title} needs you")),
            body: visible(&card::cut(&asked, NOTE_CHARS, NOTE_LINES).0),
            device: from.name.clone(),
        };
        let mut aps = banner(NEEDS_YOU, alert == Alert::BannerAndSound);
        aps["category"] = category.into();
        let body = json!({
            "aps": aps,
            "thread": ask.thread_id,
            "session": ask.session_id,
            "item": ask.item_id,
            "device": from.id,
            "sealed": seal_json(key, &note),
        });
        Push::for_banner(collapse_id(&ask.item_id), &body)
    }

    /// Shows the owner that notifications arrive; opening it leads nowhere in particular.
    pub fn test(from: &Sender, key: &[u8; 32]) -> Push {
        let note = Note {
            title: "Feresa".to_owned(),
            body: format!("Notifications from {} arrive here.", from.called()),
            device: None,
        };
        let body = json!({
            "aps": banner(("Feresa", "Notifications arrive"), true),
            "sealed": seal_json(key, &note),
        });
        Push::for_banner("test".to_owned(), &body)
    }

    /// Files wait on this PC until the app is opened, which it then does on their page.
    pub fn files(count: u32, sound: bool, from: &Sender, key: &[u8; 32]) -> Push {
        let (what, them) = match count {
            1 => ("A file waits".to_owned(), "it"),
            _ => (format!("{count} files wait"), "them"),
        };
        let note = Note {
            title: format!("{what} on {}", from.called()),
            body: format!("Open Feresa to get {them}."),
            device: None,
        };
        let body = json!({
            "aps": banner(("Files wait for you", "Open Feresa to get them"), sound),
            "files": true,
            "device": from.id,
            "sealed": seal_json(key, &note),
        });
        // Those of another device must not take the place of these.
        Push::for_banner(collapse_id(&format!("files-{}", from.id)), &body)
    }

    /// Lets the app send what the owner left on the phone while this PC was away.
    pub fn wake(now_ms: i64) -> Push {
        let body = json!({ "aps": { "content-available": 1 } });
        Push {
            kind: Kind::Wake,
            // Apple refuses any other for a push that shows nothing.
            priority: 5,
            collapse_id: Some("wake".to_owned()),
            expires_s: Some(now_ms / 1000 + WAKE_FOR_S),
            body: body.to_string().into_bytes(),
        }
    }

    fn for_banner(collapse_id: String, body: &Value) -> Push {
        Push {
            kind: Kind::Banner,
            priority: 10,
            collapse_id: Some(collapse_id),
            expires_s: None,
            body: body.to_string().into_bytes(),
        }
    }

    fn for_card(priority: u8, aps: Value) -> Push {
        Push {
            kind: Kind::Card,
            priority,
            collapse_id: None,
            expires_s: None,
            body: json!({ "aps": aps }).to_string().into_bytes(),
        }
    }
}

fn card_body(event: &str, card: &Card, key: &[u8; 32], now_ms: i64) -> Value {
    let line = |session: &CardLine| CardLine {
        title: visible(&session.title),
        project: session.project.as_deref().map(visible),
        ..session.clone()
    };
    let text = CardText {
        title: visible(&card.text.title),
        detail: visible(&card.text.detail),
        sessions: card.text.sessions.iter().map(line).collect(),
        more: card.text.more,
        device: card.text.device.clone(),
        asks: card.text.asks.as_ref().map(line),
    };
    json!({
        "event": event,
        "timestamp": now_ms / 1000,
        "content-state": card.state(seal_json(key, &text)),
    })
}

fn banner((title, body): (&str, &str), sound: bool) -> Value {
    let mut aps = json!({
        "alert": { "title": title, "body": body },
        "category": NOTE_OPEN,
        "mutable-content": 1,
    });
    if sound {
        aps["sound"] = "default".into();
    }
    aps
}

fn card_alert(alert: Alert) -> Value {
    let mut value = json!({ "title": NEEDS_YOU.0, "body": NEEDS_YOU.1 });
    if alert == Alert::BannerAndSound {
        value["sound"] = "default".into();
    }
    value
}

fn collapse_id(item_id: &str) -> String {
    let fits = !item_id.is_empty()
        && item_id.len() <= MAX_COLLAPSE_ID
        && item_id.bytes().all(|byte| byte.is_ascii_graphic());
    if fits {
        item_id.to_owned()
    } else {
        URL_SAFE_NO_PAD.encode(digest(&SHA256, item_id.as_bytes()))
    }
}

fn seal_json(key: &[u8; 32], value: &impl serde::Serialize) -> String {
    seal(
        key,
        &serde_json::to_string(value).expect("it is plain JSON"),
    )
}

/// Nonce, scrambled text and tag together in base64: the layout CryptoKit calls `combined`.
pub fn seal(key: &[u8; 32], text: &str) -> String {
    let mut nonce = [0; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce)
        .expect("Windows gives random bytes");
    let mut sealed = text.as_bytes().to_vec();
    let key = UnboundKey::new(&CHACHA20_POLY1305, key).expect("the key is 32 bytes");
    LessSafeKey::new(key)
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::empty(),
            &mut sealed,
        )
        .expect("the text is short");
    STANDARD.encode([&nonce[..], &sealed].concat())
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use feresa_phone_protocol::card::CardState;
    use feresa_phone_protocol::{AskKind, Group, PlanProgress};
    use ring::signature::{ECDSA_P256_SHA256_FIXED, KeyPair, UnparsedPublicKey};
    use ureq::http::{HeaderMap, Response};

    use super::super::cards::samples::{ask, permission, session};
    use super::*;

    const KEY: [u8; 32] = [7; 32];
    const NOW_MS: i64 = 1_800_000_000_000;

    struct Seen {
        path: String,
        headers: HeaderMap,
        body: Value,
    }

    /// Answers as Apple does, over plain HTTP/2: each push the next answer, then 200.
    struct Fake {
        base: String,
        seen: Arc<Mutex<Vec<Seen>>>,
        connections: Arc<AtomicUsize>,
    }

    impl Fake {
        async fn start(answers: &[(u16, &str)]) -> Fake {
            let answers: VecDeque<(u16, String)> = answers
                .iter()
                .map(|(status, reason)| (*status, format!(r#"{{"reason":"{reason}"}}"#)))
                .collect();
            let answers = Arc::new(Mutex::new(answers));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
            let connections: Arc<AtomicUsize> = Arc::default();
            let (keep, count) = (seen.clone(), connections.clone());
            tokio::spawn(async move {
                while let Ok((socket, _)) = listener.accept().await {
                    count.fetch_add(1, Ordering::SeqCst);
                    let (keep, answers) = (keep.clone(), answers.clone());
                    tokio::spawn(async move {
                        let mut connection = h2::server::handshake(socket).await.unwrap();
                        while let Some(Ok((request, mut reply))) = connection.accept().await {
                            let (keep, answers) = (keep.clone(), answers.clone());
                            tokio::spawn(async move {
                                let (head, mut stream) = request.into_parts();
                                let mut body = Vec::new();
                                while let Some(Ok(part)) = stream.data().await {
                                    body.extend_from_slice(&part);
                                }
                                keep.lock().unwrap().push(Seen {
                                    path: head.uri.path().to_owned(),
                                    headers: head.headers,
                                    body: serde_json::from_slice(&body).unwrap(),
                                });
                                let answer = answers.lock().unwrap().pop_front();
                                let (status, text) = answer.unwrap_or((200, String::new()));
                                let head = Response::builder().status(status).body(()).unwrap();
                                let mut body = reply.send_response(head, false).unwrap();
                                body.send_data(text.into(), true).unwrap();
                            });
                        }
                    });
                }
            });
            Fake {
                base,
                seen,
                connections,
            }
        }

        fn apple(&self) -> Apple {
            Apple::new(Some(self.base.clone()))
        }

        fn take(&self) -> Vec<Seen> {
            std::mem::take(&mut self.seen.lock().unwrap())
        }
    }

    /// A key made for this run, in the layout of Apple's own files, which name the curve twice.
    fn apple_key() -> AppleKey {
        let der =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
                .unwrap();
        let der = der.as_ref();
        let (algorithm, private, public) = (&der[6..27], &der[36..68], &der[73..138]);
        let mut out = vec![0x30, 0x81, 0x93, 0x02, 0x01, 0x00];
        out.extend_from_slice(algorithm);
        out.extend_from_slice(&[0x04, 0x79, 0x30, 0x77, 0x02, 0x01, 0x01, 0x04, 0x20]);
        out.extend_from_slice(private);
        out.extend_from_slice(&[0xa0, 0x0a, 0x06, 0x08]);
        out.extend_from_slice(&[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07]);
        out.extend_from_slice(&[0xa1, 0x44, 0x03, 0x42, 0x00]);
        out.extend_from_slice(public);
        let text = STANDARD.encode(out);
        let lines: Vec<&str> = text
            .as_bytes()
            .chunks(64)
            .map(|line| std::str::from_utf8(line).unwrap())
            .collect();
        AppleKey {
            key_id: "KEY".into(),
            file_name: "key.p8".into(),
            pem: format!(
                "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----",
                lines.join("\n")
            ),
        }
    }

    fn app() -> AppInfo {
        AppInfo {
            bundle_id: "com.example.app".into(),
            team_id: "TEAM".into(),
            apple: AppleService::Test,
            version: "1".into(),
        }
    }

    fn opened(key: [u8; 32], sealed: &str) -> Option<String> {
        let mut bytes = STANDARD.decode(sealed).unwrap();
        let mut rest = bytes.split_off(NONCE_LEN);
        let nonce = Nonce::try_assume_unique_for_key(&bytes).unwrap();
        let text = LessSafeKey::new(UnboundKey::new(&CHACHA20_POLY1305, &key).unwrap())
            .open_in_place(nonce, Aad::empty(), &mut rest)
            .ok()?;
        Some(String::from_utf8(text.to_vec()).unwrap())
    }

    /// As long as the real ones get.
    fn sender() -> Sender {
        Sender {
            id: "d".repeat(64),
            name: Some("\u{1}".repeat(60)),
        }
    }

    fn body(push: &Push) -> Value {
        serde_json::from_slice(&push.body).unwrap()
    }

    fn card_for(ask: Ask) -> Card {
        card::content(&[session(Group::NeedsYou, vec![ask])], None).unwrap()
    }

    fn all(ask: &Ask) -> Vec<Push> {
        let card = card_for(ask.clone());
        vec![
            Push::start(
                "card-1",
                &card,
                Alert::BannerAndSound,
                &sender(),
                &KEY,
                NOW_MS,
            ),
            Push::update(&card, Some(Alert::BannerAndSound), &KEY, NOW_MS),
            Push::update(&card, None, &KEY, NOW_MS),
            Push::end(&KEY, NOW_MS),
            Push::note(ask, Alert::BannerAndSound, &sender(), &KEY),
        ]
    }

    async fn one_push(answers: &[(u16, &str)]) -> (Result<(), PushError>, Vec<Seen>) {
        let fake = Fake::start(answers).await;
        let push = Push::note(
            &permission("item-1", 1, "cargo test"),
            Alert::Banner,
            &sender(),
            &KEY,
        );
        let sent = fake.apple().send(&apple_key(), &app(), "ab12", &push).await;
        (sent, fake.take())
    }

    #[test]
    fn sealed_text_opens_only_with_its_key() {
        let sealed = seal(&KEY, "cargo test --all");
        assert_eq!(opened(KEY, &sealed).unwrap(), "cargo test --all");
        assert_eq!(opened([8; 32], &sealed), None);
        assert_ne!(sealed, seal(&KEY, "cargo test --all"));
    }

    #[tokio::test]
    async fn a_card_reaches_apple_with_its_headers() {
        let fake = Fake::start(&[]).await;
        let key = apple_key();
        let card = card_for(permission("item-1", 1, "cargo test"));
        let push = Push::start("card-1", &card, Alert::Banner, &sender(), &KEY, NOW_MS);
        fake.apple()
            .send(&key, &app(), "ab12", &push)
            .await
            .unwrap();
        let seen = fake.take().remove(0);
        assert_eq!(seen.path, "/3/device/ab12");
        assert_eq!(
            seen.headers["apns-topic"],
            "com.example.app.push-type.liveactivity"
        );
        assert_eq!(seen.headers["apns-push-type"], "liveactivity");
        assert_eq!(seen.headers["apns-priority"], "10");
        assert_eq!(seen.headers["apns-expiration"], "1800000010");

        let jwt = seen.headers["authorization"].to_str().unwrap();
        let (signed, signature) = jwt
            .strip_prefix("Bearer ")
            .unwrap()
            .rsplit_once('.')
            .unwrap();
        let der = PrivatePkcs8KeyDer::from_pem_slice(key.pem.as_bytes()).unwrap();
        let pair = EcdsaKeyPair::from_pkcs8(
            &ECDSA_P256_SHA256_FIXED_SIGNING,
            der.secret_pkcs8_der(),
            &SystemRandom::new(),
        )
        .unwrap();
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, pair.public_key().as_ref())
            .verify(
                signed.as_bytes(),
                &URL_SAFE_NO_PAD.decode(signature).unwrap(),
            )
            .unwrap();
        let parts: Vec<Value> = signed
            .split('.')
            .map(|part| serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).unwrap()).unwrap())
            .collect();
        assert_eq!(parts[0]["alg"], "ES256");
        assert_eq!(parts[0]["kid"], "KEY");
        assert_eq!(parts[1]["iss"], "TEAM");
        assert!(parts[1]["iat"].is_i64());
    }

    #[test]
    fn a_card_starts_changes_and_ends_as_ios_reads_it() {
        let card = card_for(permission("item-1", 1, "cargo test"));
        let start = body(&Push::start(
            "card-1",
            &card,
            Alert::Banner,
            &sender(),
            &KEY,
            NOW_MS,
        ));
        let aps = &start["aps"];
        assert_eq!(aps["event"], "start");
        assert_eq!(aps["timestamp"], NOW_MS / 1000);
        assert_eq!(aps["attributes-type"], card::ATTRIBUTES);
        assert_eq!(
            aps["attributes"],
            json!({ "id": "card-1", "device": sender().id })
        );
        assert_eq!(aps["input-push-token"], 1);
        assert_eq!(aps["alert"]["title"], "Feresa needs you");
        let state: CardState = serde_json::from_value(aps["content-state"].clone()).unwrap();
        assert_eq!((state.item.as_str(), state.waiting), ("item-1", 1));
        let text: CardText = serde_json::from_str(&opened(KEY, &state.sealed).unwrap()).unwrap();
        assert_eq!(text, card.text);

        let silent = Push::update(&card, None, &KEY, NOW_MS);
        assert_eq!(silent.priority, 5);
        assert_eq!(body(&silent)["aps"]["event"], "update");
        assert_eq!(body(&silent)["aps"].get("alert"), None);

        let end = body(&Push::end(&KEY, NOW_MS));
        assert_eq!(end["aps"]["event"], "end");
        assert_eq!(end["aps"]["dismissal-date"], NOW_MS / 1000);
        assert_eq!(end["aps"].get("alert"), None);
        serde_json::from_value::<CardState>(end["aps"]["content-state"].clone()).unwrap();
    }

    #[tokio::test]
    async fn a_note_carries_what_the_phone_needs() {
        let (sent, seen) = one_push(&[]).await;
        sent.unwrap();
        let seen = &seen[0];
        assert_eq!(seen.headers["apns-topic"], "com.example.app");
        assert_eq!(seen.headers["apns-push-type"], "alert");
        assert_eq!(seen.headers["apns-collapse-id"], "item-1");
        assert!(!seen.headers.contains_key("apns-expiration"));
        assert_eq!(seen.body["aps"]["category"], "ASK");
        assert_eq!(seen.body["aps"]["mutable-content"], 1);
        assert_eq!(seen.body["thread"], "t");
        assert_eq!(seen.body["session"], "s");
        assert_eq!(seen.body["item"], "item-1");
        let text = opened(KEY, seen.body["sealed"].as_str().unwrap()).unwrap();
        let note: Note = serde_json::from_str(&text).unwrap();
        assert_eq!(note.title, "Queue needs you");
        assert_eq!(note.body, "cargo test");
    }

    #[test]
    fn only_a_command_in_full_view_can_be_allowed() {
        let category = |ask: &Ask| {
            body(&Push::note(ask, Alert::Banner, &sender(), &KEY))["aps"]["category"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        assert_eq!(category(&permission("i", 1, "cargo test")), "ASK");
        let long = "x".repeat(200);
        assert_eq!(category(&permission("i", 1, &long)), "OPEN");
        assert_eq!(category(&permission("i", 1, "a\nb\nc\nd")), "OPEN");
        let question = AskKind::Question {
            prompts: vec![],
            answers: None,
        };
        let plan = AskKind::Plan {
            markdown: "# Plan".into(),
        };
        for kind in [question, plan, AskKind::Unknown] {
            assert_eq!(category(&ask("i", 1, kind)), "OPEN");
        }
    }

    #[test]
    fn waiting_files_name_the_device_only_where_apple_cannot_read_it() {
        for (name, title) in [
            (Some("Laptop"), "2 files wait on Laptop"),
            (None, "2 files wait on your PC"),
        ] {
            let from = Sender {
                name: name.map(str::to_owned),
                ..sender()
            };
            let push = body(&Push::files(2, false, &from, &KEY));
            assert_eq!(push["aps"]["alert"]["title"], "Files wait for you");
            assert!(!push.to_string().contains("Laptop"));
            let text = opened(KEY, push["sealed"].as_str().unwrap()).unwrap();
            let note: Note = serde_json::from_str(&text).unwrap();
            assert_eq!(note.title, title);
        }
    }

    #[test]
    fn only_a_wanted_sound_is_sent() {
        let ask = permission("item-1", 1, "cargo test");
        let card = card_for(ask.clone());
        for (alert, sound) in [(Alert::Banner, false), (Alert::BannerAndSound, true)] {
            for push in [
                Push::start("card-1", &card, alert, &sender(), &KEY, NOW_MS),
                Push::update(&card, Some(alert), &KEY, NOW_MS),
                Push::note(&ask, alert, &sender(), &KEY),
            ] {
                assert_eq!(body(&push).to_string().contains("sound"), sound);
            }
        }
    }

    #[test]
    fn a_long_item_id_still_names_its_notification() {
        let name = |item: &str| {
            Push::note(&permission(item, 1, "ls"), Alert::Banner, &sender(), &KEY)
                .collapse_id
                .unwrap()
        };
        let (one, two) = (
            format!("{}1", "x".repeat(80)),
            format!("{}2", "x".repeat(80)),
        );
        assert!(name(&one).len() <= 64);
        assert_eq!(name(&one), name(&one));
        assert_ne!(name(&one), name(&two));
    }

    #[test]
    fn apple_sees_no_chat_text() {
        let mut ask = permission("item-1", 1, "SECRET-COMMAND");
        ask.session_title = "SECRET-TITLE".into();
        ask.project = "SECRET-PROJECT".into();
        for push in all(&ask) {
            let text = String::from_utf8(push.body).unwrap();
            assert!(!text.contains("SECRET"), "{text}");
        }
    }

    #[test]
    fn every_push_fits_4096_bytes() {
        for filler in ["𒀀", "\u{1}", "\"", "x\n"] {
            let mut ask = permission(&"i".repeat(80), 1, &filler.repeat(5000));
            ask.session_title = filler.repeat(200);
            let mut home = vec![session(Group::NeedsYou, vec![ask.clone()])];
            for _ in 0..12 {
                let mut working = session(Group::Working, vec![]);
                working.title = filler.repeat(200);
                working.project = filler.repeat(200);
                working.icon = Some("0123456789abcdef".into());
                working.plan = Some(PlanProgress {
                    done: 1000,
                    steps: 1000,
                });
                home.push(working);
            }
            let device = Some("A laptop with quite a long name of its own");
            let card = card::content(&home, device).unwrap();
            let working = card::content(&home[1..], device).unwrap();
            let alert = Alert::BannerAndSound;
            for push in [
                Push::start("card-1800000000000", &card, alert, &sender(), &KEY, NOW_MS),
                Push::update(&card, Some(alert), &KEY, NOW_MS),
                Push::start(
                    "card-1800000000000",
                    &working,
                    alert,
                    &sender(),
                    &KEY,
                    NOW_MS,
                ),
                Push::note(&ask, alert, &sender(), &KEY),
            ] {
                assert!(
                    push.body.len() <= MAX_BODY,
                    "{filler:?}: {}",
                    push.body.len()
                );
            }
        }
    }

    #[tokio::test]
    async fn one_connection_and_one_signed_token_serve_many_pushes() {
        let fake = Fake::start(&[]).await;
        let (apple, key) = (fake.apple(), apple_key());
        for push in all(&permission("item-1", 1, "cargo test")) {
            apple.send(&key, &app(), "ab12", &push).await.unwrap();
        }
        let seen = fake.take();
        assert_eq!(seen.len(), 5);
        assert!(
            seen.iter()
                .all(|push| push.headers["authorization"] == seen[0].headers["authorization"])
        );
        assert_eq!(fake.connections.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_signed_token_is_renewed_every_40_minutes() {
        let (apple, key) = (Apple::new(None), apple_key());
        let token = |now_s| apple.signed(&key, "TEAM", now_s, None).unwrap();
        let first = token(10_000);
        assert_eq!(first, token(10_000 + 40 * 60 - 1));
        let second = token(10_000 + 40 * 60);
        assert_ne!(first, second);
        // A clock set back must not leave one in use that Apple finds too new.
        assert_ne!(second, token(10_000));
    }

    #[test]
    fn another_key_gets_its_own_signed_token() {
        let (apple, one, two) = (Apple::new(None), apple_key(), apple_key());
        let first = apple.signed(&one, "TEAM", 10_000, None).unwrap();
        assert_ne!(first, apple.signed(&two, "TEAM", 10_000, None).unwrap());
    }

    #[tokio::test]
    async fn an_expired_signed_token_is_renewed_at_once() {
        let expired = (403, "ExpiredProviderToken");
        let (sent, seen) = one_push(&[expired]).await;
        sent.unwrap();
        assert_eq!(seen.len(), 2);
        assert_ne!(
            seen[0].headers["authorization"],
            seen[1].headers["authorization"]
        );

        let (sent, seen) = one_push(&[expired, expired, expired]).await;
        assert!(matches!(sent, Err(PushError::KeyRefused(_))));
        assert_eq!(seen.len(), 2);
    }

    #[tokio::test]
    async fn a_token_that_leads_nowhere_is_gone() {
        for answer in [
            (410, "Unregistered"),
            (410, "ExpiredToken"),
            (400, "BadDeviceToken"),
            (400, "DeviceTokenNotForTopic"),
        ] {
            assert_eq!(one_push(&[answer]).await.0, Err(PushError::Gone));
        }
        let fake = Fake::start(&[]).await;
        let push = Push::end(&KEY, NOW_MS);
        for odd in ["", "../ab12"] {
            let sent = fake.apple().send(&apple_key(), &app(), odd, &push).await;
            assert_eq!(sent, Err(PushError::Gone));
        }
        assert!(fake.take().is_empty());
    }

    #[tokio::test]
    async fn a_refused_key_says_so() {
        for (reason, says) in [
            ("InvalidProviderToken", "does not accept"),
            ("BadEnvironmentKeyIdInToken", "test"),
            ("SomethingNew", "SomethingNew"),
        ] {
            let error = one_push(&[(403, reason)]).await.0.unwrap_err();
            assert!(matches!(error, PushError::KeyRefused(_)));
            assert!(error.to_string().contains(says), "{error}");
        }
        let broken = AppleKey {
            key_id: "KEY".into(),
            file_name: "key.p8".into(),
            pem: "not a key".into(),
        };
        let fake = Fake::start(&[]).await;
        let push = Push::end(&KEY, NOW_MS);
        let sent = fake.apple().send(&broken, &app(), "ab12", &push).await;
        assert!(matches!(sent, Err(PushError::KeyRefused(_))));
        assert!(fake.take().is_empty());
    }

    #[tokio::test]
    async fn other_answers_tell_a_busy_apple_from_a_refusal() {
        let busy = one_push(&[(503, "ServiceUnavailable")]).await.0;
        assert!(matches!(busy, Err(PushError::Unreachable(_))));
        let refused = one_push(&[(400, "BadTopic")]).await.0.unwrap_err();
        assert!(matches!(&refused, PushError::Refused(why) if why.contains("BadTopic")));
    }

    #[tokio::test]
    async fn a_push_that_cannot_go_says_why() {
        let nobody = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", nobody.local_addr().unwrap());
        drop(nobody);
        let apple = Apple::new(Some(base));
        let mut push = Push::end(&KEY, NOW_MS);
        let error = apple.send(&apple_key(), &app(), "ab12", &push).await;
        let error = error.unwrap_err();
        assert!(matches!(error, PushError::Unreachable(_)));
        assert!(!error.to_string().contains("ab12"));

        push.body = vec![b' '; MAX_BODY + 1];
        let sent = apple.send(&apple_key(), &app(), "ab12", &push).await;
        assert_eq!(sent, Err(PushError::TooLong(MAX_BODY + 1)));
    }
}
