//! A PC that speaks the contract and nothing more, and a phone that writes down what it is told.

#![allow(dead_code, reason = "no test program uses all of it")]

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_phone::{
    HomeView, LinkState, Listener, PagePicture, PagesView, Phone, PhoneError, Surroundings,
    TerminalsView, Transfer, new_key,
};
use feresa_phone_protocol::{
    Answer, Answered, AppInfo, AppleService, Ask, AskKind, AskState, CLOSE_NOT_PAIRED, ChatPage,
    Event, Failure, Group, HomeSession, LogLine, Mark, NewSession, NotifyTrouble, OpenIssue,
    OtherDevice, PAIR_ALPN, PHONE_ALPN, PICTURE_PART, PairCode, PairReply, PairRequest, PcFrame,
    Reply, Request, RequestFrame, Row, RowBody, SentPicture, StartOptions, StartProject, VERSION,
    body_length, decode, encode,
};
use iroh::endpoint::{Connection, RecvStream, SendStream, VarInt, presets};
use iroh::{Endpoint, EndpointId, RelayMode, SecretKey};
use tokio::sync::{mpsc, watch};

pub const SECRET: &str = "on the screen";
const LIMIT: Duration = Duration::from_secs(20);

#[derive(Clone)]
pub struct Pc {
    pub endpoint: Endpoint,
    said: Arc<Mutex<Said>>,
}

pub struct Off {
    key: SecretKey,
    port: u16,
    said: Arc<Mutex<Said>>,
}

impl Off {
    pub async fn on(self) -> Pc {
        Pc::start(self.key, self.port, self.said).await
    }
}

pub struct Said {
    pub name: String,
    pub others: Vec<OtherDevice>,
    /// What `WatchNotify` gives; `None` is a PC too old to say.
    pub trouble: Option<Option<NotifyTrouble>>,
    /// Each request with the connection it came on, counted from 1.
    pub requests: Vec<(u32, Request)>,
    pub connections: u32,
    pub open_now: u32,
    pub paired: Vec<EndpointId>,
    pub pair_requests: Vec<PairRequest>,
    pub home: Vec<HomeSession>,
    /// `false` leaves a phone that asks for Home without a reply.
    pub tells_home: bool,
    pub chats: HashMap<String, Vec<Row>>,
    pub answers: HashMap<String, Answered>,
    /// How many times an answer decided something.
    pub decided: u32,
    pub on_answer: OnAnswer,
    /// The parts of pictures that came over the connection there is.
    pub parts: HashMap<String, Vec<u8>>,
    /// Each with its name.
    pub page_files: HashMap<String, (String, Vec<u8>)>,
    /// Each message once, by its id, with its pictures.
    pub messages: Vec<(String, String, Vec<Vec<u8>>)>,
    pub on_send: OnAnswer,
    /// Each session once, by the id of its first message, with the message's text.
    pub starts: Vec<(String, NewSession, String)>,
    /// Leaves a session being made without a reply.
    pub makes_slowly: bool,
    /// The connection breaks at the next `Stop`.
    pub breaks_on_stop: bool,
    /// Why a session may not be deleted.
    pub keeps_session: Option<String>,
    /// What `Picture` gives.
    pub picture: Vec<u8>,
    pub lets_go: bool,
    pub takes_log: bool,
    /// Leaves a batch with this line without a reply.
    pub holds_log: Option<String>,
    /// Keeps the batch with this line, but the connection breaks before the reply is out.
    pub breaks_on_log: Option<String>,
    /// Each line once.
    pub log: Vec<LogLine>,
    out: Option<mpsc::UnboundedSender<PcFrame>>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum OnAnswer {
    Confirm,
    /// Decides, but the connection breaks before the reply is out.
    DecideThenBreak,
    Nothing,
    /// Asks the phone to try again soon, once.
    Busy,
    Refuse,
}

impl Pc {
    pub async fn new() -> Self {
        let said = Said {
            name: "Desk".into(),
            others: Vec::new(),
            trouble: Some(None),
            requests: Vec::new(),
            connections: 0,
            open_now: 0,
            paired: Vec::new(),
            pair_requests: Vec::new(),
            home: vec![session("one", Group::NeedsYou, vec![ask("item", 5)])],
            tells_home: true,
            chats: HashMap::from([("chat".into(), vec![reply("a", "one"), reply("b", "two")])]),
            answers: HashMap::new(),
            decided: 0,
            on_answer: OnAnswer::Confirm,
            parts: HashMap::new(),
            page_files: HashMap::new(),
            messages: Vec::new(),
            on_send: OnAnswer::Confirm,
            starts: Vec::new(),
            makes_slowly: false,
            breaks_on_stop: false,
            keeps_session: None,
            picture: Vec::new(),
            lets_go: true,
            takes_log: true,
            holds_log: None,
            breaks_on_log: None,
            log: Vec::new(),
            out: None,
        };
        Self::start(SecretKey::generate(), 0, Arc::new(Mutex::new(said))).await
    }

    /// Nobody answers there until it is on again.
    pub async fn off(self) -> Off {
        let off = Off {
            key: self.endpoint.secret_key().clone(),
            port: self.port(),
            said: self.said.clone(),
        };
        self.said().out = None;
        self.endpoint.close().await;
        off
    }

    /// The same PC once more, as after its core has started anew in the same place.
    pub async fn again(self) -> Self {
        let (key, port) = (self.endpoint.secret_key().clone(), self.port());
        let said = self.said.clone();
        // The writer holds the endpoint, and so its port, for as long as this is there.
        self.said().out = None;
        drop(self);
        Self::start(key, port, said).await
    }

    fn port(&self) -> u16 {
        let sockets = self.endpoint.bound_sockets();
        sockets.iter().find(|addr| addr.is_ipv4()).unwrap().port()
    }

    async fn start(key: SecretKey, port: u16, said: Arc<Mutex<Said>>) -> Self {
        // A port just left can stay taken for a moment.
        let endpoint = soon(async {
            loop {
                let endpoint = Endpoint::builder(presets::Minimal)
                    .relay_mode(RelayMode::Disabled)
                    .secret_key(key.clone())
                    .alpns(vec![PHONE_ALPN.to_vec(), PAIR_ALPN.to_vec()])
                    .bind_addr(("127.0.0.1", port))
                    .unwrap()
                    .bind();
                match endpoint.await {
                    Ok(endpoint) => return endpoint,
                    Err(_) => feresa_testing::look_again().await,
                }
            }
        })
        .await;
        let pc = Self { endpoint, said };
        tokio::spawn(pc.clone().serve());
        pc
    }

    pub fn said(&self) -> MutexGuard<'_, Said> {
        self.said.lock().unwrap()
    }

    pub fn code(&self) -> String {
        PairCode {
            pc: self.endpoint.id().to_string(),
            relay: None,
            addrs: vec![format!("127.0.0.1:{}", self.port())],
            secret: SECRET.into(),
        }
        .to_text()
    }

    /// How another device tells of this one.
    pub fn as_other(&self) -> OtherDevice {
        let name = self.said().name.clone();
        OtherDevice {
            id: self.endpoint.id().to_string(),
            laptop: name == "Laptop",
            name,
            relay: None,
            addrs: vec![format!("127.0.0.1:{}", self.port())],
        }
    }

    pub fn tell(&self, event: Event) {
        let said = self.said();
        let out = said.out.as_ref().expect("no phone is connected");
        out.send(PcFrame::Event { body: event }).unwrap();
    }

    pub fn count(&self, wanted: impl Fn(&Request) -> bool) -> usize {
        let said = self.said();
        said.requests.iter().filter(|(_, r)| wanted(r)).count()
    }

    async fn serve(self) {
        while let Some(incoming) = self.endpoint.accept().await {
            let pc = self.clone();
            tokio::spawn(async move {
                let Ok(conn) = incoming.await else { return };
                if conn.alpn() == PAIR_ALPN {
                    pc.pair(conn).await;
                } else {
                    pc.talk(conn).await;
                }
            });
        }
    }

    async fn pair(&self, conn: Connection) {
        let (mut tx, mut rx) = conn.accept_bi().await.unwrap();
        let request: PairRequest = decode(&frame(&mut rx).await.unwrap()).unwrap();
        let reply = if request.secret == SECRET {
            self.said().paired.push(conn.remote_id());
            PairReply::Paired {
                version: VERSION,
                pc_name: "Desk".into(),
            }
        } else {
            PairReply::Refused
        };
        self.said().pair_requests.push(request);
        tx.write_all(&encode(&reply).unwrap()).await.unwrap();
        tx.finish().unwrap();
        conn.closed().await;
    }

    async fn talk(&self, conn: Connection) {
        if !self.said().paired.contains(&conn.remote_id()) {
            conn.close(VarInt::from_u32(CLOSE_NOT_PAIRED), b"");
            return;
        }
        let Ok((tx, mut rx)) = conn.accept_bi().await else {
            return;
        };
        let (out, outgoing) = mpsc::unbounded_channel();
        let number = {
            let mut said = self.said();
            said.connections += 1;
            said.open_now += 1;
            said.parts.clear();
            said.out = Some(out.clone());
            said.connections
        };
        tokio::spawn(write(tx, outgoing));
        while let Some(body) = frame(&mut rx).await {
            let frame: RequestFrame = decode(&body).unwrap();
            self.said().requests.push((number, frame.request.clone()));
            match self.reply(frame.request) {
                Some(Reply::Failed {
                    code: Failure::Other,
                    ..
                }) => conn.close(VarInt::from_u32(7), b""),
                Some(body) => {
                    let _ = out.send(PcFrame::Reply { id: frame.id, body });
                }
                None => {}
            }
        }
        self.said().open_now -= 1;
    }

    /// `Failure::Other` stands for a connection that breaks here.
    fn reply(&self, request: Request) -> Option<Reply> {
        let mut said = self.said();
        let failed = |code| Reply::Failed {
            code,
            message: "Try again.".into(),
        };
        Some(match request {
            Request::Hello { .. } => Reply::Welcome {
                version: VERSION,
                pc_name: said.name.clone(),
                core_version: "1".into(),
                laptop: said.name == "Laptop",
            },
            Request::WatchHome {} if !said.tells_home => return None,
            Request::WatchHome {} => Reply::Home {
                sessions: said.home.clone(),
            },
            Request::OpenChat { thread_id, items } => match said.chats.get(&thread_id) {
                Some(rows) => Reply::Chat {
                    page: page(&thread_id, rows, rows.len().saturating_sub(items as usize)),
                },
                None => failed(Failure::NotFound),
            },
            Request::OlderRows {
                thread_id,
                before,
                items,
            } => {
                let rows = &said.chats[&thread_id][..before as usize];
                Reply::Chat {
                    page: page(&thread_id, rows, rows.len().saturating_sub(items as usize)),
                }
            }
            Request::Answer { answer_id, .. } => {
                match said.on_answer {
                    OnAnswer::Nothing => return None,
                    OnAnswer::Refuse => return Some(failed(Failure::NotFound)),
                    OnAnswer::Busy => {
                        said.on_answer = OnAnswer::Confirm;
                        return Some(failed(Failure::Unavailable));
                    }
                    OnAnswer::Confirm | OnAnswer::DecideThenBreak => {}
                }
                if !said.answers.contains_key(&answer_id) {
                    let answered = Answered {
                        state: AskState::Allowed,
                        yours: said.decided == 0,
                    };
                    said.decided += 1;
                    said.answers.insert(answer_id.clone(), answered);
                }
                if said.on_answer == OnAnswer::DecideThenBreak {
                    said.on_answer = OnAnswer::Confirm;
                    return Some(failed(Failure::Other));
                }
                Reply::Answered(said.answers[&answer_id].clone())
            }
            Request::Look { .. }
            | Request::TerminalInput { .. }
            | Request::EndTerminal { .. }
            | Request::UsePage { .. }
            | Request::PictureSeen { .. } => Reply::Done {},
            Request::StartTerminal { .. } => Reply::Terminal {
                terminal_id: "new".into(),
            },
            Request::OpenPage { .. } => Reply::Page {
                page_id: "new".into(),
            },
            Request::Unpair {} if !said.lets_go => failed(Failure::Unavailable),
            Request::PicturePart {
                picture_id,
                at,
                data,
            } => {
                let picture = said.parts.entry(picture_id).or_default();
                if at == 0 {
                    picture.clear();
                }
                assert_eq!(picture.len() as u64, at, "a part is missing");
                picture.extend(BASE64.decode(data).unwrap());
                Reply::Done {}
            }
            Request::PageFilePart {
                file_id,
                folders,
                name,
                at,
                data,
            } => {
                let path = folders.iter().chain([&name]).map(String::as_str);
                let path = path.collect::<Vec<_>>().join("/");
                let key = if folders.is_empty() {
                    file_id
                } else {
                    format!("{file_id}/{path}")
                };
                let (_, file) = said.page_files.entry(key).or_insert((path, Vec::new()));
                assert_eq!(file.len() as u64, at, "a part is missing");
                file.extend(BASE64.decode(data).unwrap());
                Reply::Done {}
            }
            Request::Log { .. } if !said.takes_log => failed(Failure::Unsupported),
            Request::Log { lines } => {
                let held = said.holds_log.clone();
                let holds = held.is_some_and(|text| lines.iter().any(|line| line.text == text));
                let same =
                    |line: &LogLine, had: &LogLine| line.run == had.run && line.seq == had.seq;
                for line in lines {
                    if !said.log.iter().any(|had| same(&line, had)) {
                        said.log.push(line);
                    }
                }
                let breaks_on = said.breaks_on_log.clone();
                if breaks_on.is_some_and(|text| said.log.iter().any(|line| line.text == text)) {
                    said.breaks_on_log = None;
                    return Some(failed(Failure::Other));
                }
                if holds {
                    return None;
                }
                Reply::Done {}
            }
            Request::Send {
                send_id,
                text,
                pictures,
                ..
            } => {
                match said.on_send {
                    OnAnswer::Nothing => return None,
                    OnAnswer::Refuse => return Some(failed(Failure::NotFound)),
                    OnAnswer::Busy => {
                        said.on_send = OnAnswer::Confirm;
                        return Some(failed(Failure::Unavailable));
                    }
                    OnAnswer::Confirm | OnAnswer::DecideThenBreak => {}
                }
                let whole = |picture: SentPicture| {
                    let bytes = said.parts.remove(&picture.picture_id).unwrap();
                    assert_eq!(bytes.len() as u64, picture.size);
                    bytes
                };
                let pictures = pictures.into_iter().map(whole).collect();
                if said.messages.iter().all(|(id, ..)| *id != send_id) {
                    said.messages.push((send_id, text, pictures));
                }
                if said.on_send == OnAnswer::DecideThenBreak {
                    said.on_send = OnAnswer::Confirm;
                    return Some(failed(Failure::Other));
                }
                Reply::Sent {}
            }
            Request::Start { .. } if said.makes_slowly => return None,
            Request::Start {
                send_id,
                session,
                text,
                ..
            } => {
                if said.on_send == OnAnswer::Refuse {
                    return Some(Reply::Failed {
                        code: Failure::Unsupported,
                        message: String::new(),
                    });
                }
                if said.starts.iter().all(|(id, ..)| *id != send_id) {
                    let row = you(&send_id, &text);
                    said.chats.insert(session.thread_id.clone(), vec![row]);
                    said.starts.push((send_id, *session, text));
                }
                if said.on_send == OnAnswer::DecideThenBreak {
                    said.on_send = OnAnswer::Confirm;
                    return Some(failed(Failure::Other));
                }
                Reply::Sent {}
            }
            Request::StartOptions {} => Reply::StartOptions(start_options()),
            Request::Issues { query, .. } => Reply::Issues {
                issues: vec![OpenIssue {
                    number: 7,
                    title: query,
                    url: "https://example.com/7".into(),
                    labels: Vec::new(),
                    has_session: false,
                    message: "Work on issue #7".into(),
                }],
            },
            Request::ProjectIcon { icon } => Reply::Picture {
                size: icon.len() as u64,
                data: BASE64.encode(icon),
            },
            Request::Picture { at, .. } => {
                let (at, size) = (at as usize, said.picture.len());
                Reply::Picture {
                    size: size as u64,
                    data: BASE64.encode(&said.picture[at..size.min(at + PICTURE_PART)]),
                }
            }
            Request::Stop { .. } if said.breaks_on_stop => {
                said.breaks_on_stop = false;
                failed(Failure::Other)
            }
            Request::DeleteSession { session_id } => match said.keeps_session.clone() {
                Some(message) => Reply::Failed {
                    code: Failure::Unavailable,
                    message,
                },
                None => {
                    said.home.retain(|session| session.session_id != session_id);
                    Reply::Deleted {
                        note: Some("Its branch stays.".into()),
                    }
                }
            },
            Request::Changes { .. } => Reply::Changes { files: Vec::new() },
            Request::Diff { .. } => failed(Failure::NotFound),
            Request::Stop { .. }
            | Request::Retry { .. }
            | Request::SendNow { .. }
            | Request::CheckHeld { .. }
            | Request::SetModel { .. }
            | Request::SetMode { .. }
            | Request::RewindUndo { .. }
            | Request::Rewind { .. }
            | Request::CloseChat { .. }
            | Request::SetPush { .. }
            | Request::Unpair {} => Reply::Done {},
            Request::WatchFiles {} => Reply::Offered { files: None },
            Request::WatchDevices {} => Reply::Devices {
                devices: said.others.clone(),
            },
            Request::WatchNotify {} => match said.trouble {
                Some(trouble) => Reply::Notify { trouble },
                None => failed(Failure::Unsupported),
            },
            Request::Folders { .. }
            | Request::BringFiles { .. }
            | Request::BringVideos { .. }
            | Request::FilePart { .. }
            | Request::PlaceFiles { .. }
            | Request::DropFiles { .. }
            | Request::FetchPart { .. }
            | Request::FilesFetched { .. }
            // As a PC that is older than these.
            | Request::RewindCheck { .. }
            | Request::ForkCheck { .. }
            | Request::Fork { .. } => failed(Failure::Unsupported),
        })
    }
}

pub fn start_options() -> StartOptions {
    StartOptions {
        projects: vec![StartProject {
            id: "project".into(),
            name: "Feresa".into(),
            is_git: true,
            has_issues: true,
        }],
        mode: Some("auto".into()),
        ..StartOptions::default()
    }
}

/// The owner's message as the page shows it.
pub fn you(send_id: &str, text: &str) -> Row {
    Row {
        id: send_id.into(),
        at_ms: 0,
        title: text.into(),
        body: RowBody::You {
            text: text.into(),
            pictures: 0,
            picture_ids: Vec::new(),
            files: Vec::new(),
            queued: false,
            given: false,
            worked: None,
        },
    }
}

fn page(thread_id: &str, rows: &[Row], first: usize) -> ChatPage {
    ChatPage {
        thread_id: thread_id.into(),
        session_id: "one".into(),
        title: "Queue".into(),
        project: "Feresa".into(),
        mark: Mark::Running,
        first_item: first as u32,
        rows: rows[first..].to_vec(),
        about: None,
        read: None,
    }
}

async fn frame(rx: &mut RecvStream) -> Option<Vec<u8>> {
    let mut length = [0; 4];
    rx.read_exact(&mut length).await.ok()?;
    let mut body = vec![0; body_length(length).unwrap()];
    rx.read_exact(&mut body).await.ok()?;
    Some(body)
}

async fn write(mut tx: SendStream, mut outgoing: mpsc::UnboundedReceiver<PcFrame>) {
    while let Some(frame) = outgoing.recv().await {
        if tx.write_all(&encode(&frame).unwrap()).await.is_err() {
            return;
        }
    }
}

pub fn reply(id: &str, text: &str) -> Row {
    Row {
        id: id.into(),
        at_ms: 0,
        title: text.into(),
        body: RowBody::Reply {
            text: text.into(),
            streaming: false,
            turn: None,
        },
    }
}

pub fn ask(item_id: &str, at_ms: i64) -> Ask {
    Ask {
        session_id: "one".into(),
        thread_id: "chat".into(),
        item_id: item_id.into(),
        session_title: "Queue".into(),
        project: "Feresa".into(),
        at_ms,
        state: AskState::Pending,
        kind: AskKind::Permission {
            title: "Run a command".into(),
            detail: Some("cargo test".into()),
            command: true,
            can_allow_for_session: false,
            held: None,
        },
    }
}

pub fn session(id: &str, group: Group, asks: Vec<Ask>) -> HomeSession {
    HomeSession {
        session_id: id.into(),
        thread_id: "chat".into(),
        title: id.into(),
        project: "Feresa".into(),
        group,
        mark: Mark::Idle,
        line: None,
        asks,
        at_ms: 1,
        ..HomeSession::default()
    }
}

#[derive(Default)]
pub struct Ears {
    pub homes: Mutex<Vec<HomeView>>,
    pub pages: Mutex<Vec<(Instant, ChatPage)>>,
    pub gone: Mutex<Vec<String>>,
    pub links: Mutex<Vec<LinkState>>,
    pub refused: Mutex<Vec<(String, PhoneError)>>,
    pub unsent: Mutex<Vec<(String, PhoneError)>>,
    pub terminals: Mutex<Vec<TerminalsView>>,
    pub web: Mutex<Vec<PagesView>>,
    pub pictures: Mutex<Vec<Option<PagePicture>>>,
}

impl Listener for Ears {
    fn home_changed(&self, home: HomeView) {
        self.homes.lock().unwrap().push(home);
    }
    fn chat_changed(&self, page: ChatPage) {
        self.pages.lock().unwrap().push((Instant::now(), page));
    }
    fn chat_gone(&self, thread_id: String) {
        self.gone.lock().unwrap().push(thread_id);
    }
    fn link_changed(&self, link: LinkState) {
        self.links.lock().unwrap().push(link);
    }
    fn message_refused(&self, thread_id: String, error: PhoneError) {
        self.unsent.lock().unwrap().push((thread_id, error));
    }
    fn transfers_changed(&self, _: Vec<Transfer>) {}
    fn terminals_changed(&self, terminals: TerminalsView) {
        self.terminals.lock().unwrap().push(terminals);
    }
    fn pages_changed(&self, pages: PagesView) {
        self.web.lock().unwrap().push(pages);
    }
    fn picture_changed(&self, picture: Option<PagePicture>) {
        self.pictures.lock().unwrap().push(picture);
    }
    fn answer_refused(&self, _: String, item_id: String, error: PhoneError) {
        self.refused.lock().unwrap().push((item_id, error));
    }
}

pub struct TestPhone {
    pub phone: Arc<Phone>,
    pub ears: Arc<Ears>,
    ahead_ms: Arc<AtomicU64>,
    pub far: watch::Sender<bool>,
}

impl std::ops::Deref for TestPhone {
    type Target = Phone;
    fn deref(&self) -> &Phone {
        &self.phone
    }
}

impl TestPhone {
    /// The same `dir` and key again are the same phone, started anew.
    pub fn new(dir: &Path, key: &[u8]) -> Self {
        // A busy machine may need longer to connect than the app would wait.
        Self::with_goodbye(dir, key, LIMIT)
    }

    /// One that tries for `goodbye` to tell the PC that it is unpaired.
    pub fn with_goodbye(dir: &Path, key: &[u8], goodbye: Duration) -> Self {
        let ahead_ms = Arc::new(AtomicU64::new(0));
        let ahead = ahead_ms.clone();
        let (far, is_far) = watch::channel(false);
        let surroundings = Surroundings {
            local: true,
            far: is_far,
            goodbye,
            clock: Arc::new(move || {
                SystemTime::now() + Duration::from_millis(ahead.load(Ordering::Relaxed))
            }),
        };
        let ears = Arc::new(Ears::default());
        let app = AppInfo {
            bundle_id: "app".into(),
            team_id: "team".into(),
            apple: AppleService::Test,
            version: "1".into(),
        };
        let phone = Phone::within(
            surroundings,
            dir.to_str().unwrap().into(),
            key.to_vec(),
            new_key(),
            app,
            ears.clone(),
        )
        .unwrap();
        Self {
            phone,
            ears,
            ahead_ms,
            far,
        }
    }

    pub async fn paired(dir: &Path, key: &[u8], pc: &Pc) -> Self {
        let phone = Self::new(dir, key);
        let name = soon(phone.pair(pc.code(), "Pocket".into())).await.unwrap();
        assert_eq!(name, "Desk");
        phone
    }

    pub async fn connected(dir: &Path, key: &[u8], pc: &Pc) -> Self {
        let phone = Self::paired(dir, key, pc).await;
        soon(phone.connect()).await;
        phone.wait_for_home().await;
        phone
    }

    pub fn is_connected(&self) -> bool {
        matches!(self.home().link, LinkState::Connected { .. })
    }

    pub async fn wait_for_home(&self) {
        until("the phone has Home", || {
            self.is_connected() && !self.home().sessions.is_empty()
        })
        .await;
    }

    /// As if iOS had stopped the app for this long.
    pub fn sleep_for(&self, time: Duration) {
        self.ahead_ms
            .fetch_add(time.as_millis() as u64, Ordering::Relaxed);
    }

    pub async fn allow(&self, within_ms: u64) -> Result<Answered, PhoneError> {
        soon(self.answer("chat".into(), "item".into(), Answer::Allow, within_ms)).await
    }

    pub fn row_texts(&self, thread_id: &str) -> Vec<String> {
        let page = self.saved_chat(thread_id.into());
        let rows = page.map(|page| page.rows).unwrap_or_default();
        rows.into_iter()
            .map(|row| match row.body {
                RowBody::Reply { text, .. } => text,
                other => format!("{other:?}"),
            })
            .collect()
    }
}

pub async fn soon<T>(work: impl Future<Output = T>) -> T {
    tokio::time::timeout(LIMIT, work)
        .await
        .expect("it took too long")
}

pub async fn until(what: &str, holds: impl Fn() -> bool) {
    let start = Instant::now();
    while !holds() {
        assert!(start.elapsed() < LIMIT, "waited too long until {what}");
        feresa_testing::look_again().await;
    }
}
