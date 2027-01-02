//! A real core on this PC's loopback, an agent the test plays by hand, the window's socket and
//! a phone made of nothing but iroh.

use std::collections::VecDeque;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use feresa_agents::driver::{HookAsk, HookPoint, Output};
use feresa_agents::{AgentDriver, Input, Running, ThreadStart};
use feresa_core::{CoreConfig, PhoneNet, RunningCore, StartError, Stop, base_router, start};
use feresa_phone_protocol::{
    AppInfo, AppleService, Event, Failure, HomeSession, MAX_FRAME, PAIR_ALPN, PHONE_ALPN, PairCode,
    PairReply, PairRequest, PcFrame, Reply, Request, RequestFrame, VERSION, body_length, decode,
    encode,
};
use feresa_protocol::*;
use futures_util::future::BoxFuture;
use futures_util::{SinkExt, StreamExt};
use iroh::endpoint::{
    ConnectError, ConnectingError, Connection, ConnectionError, PortmapperConfig, RecvStream,
    SendStream,
};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, endpoint::presets};
use serde_json::Value;
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

pub const TIMEOUT: Duration = Duration::from_secs(60);
const SOON: Duration = Duration::from_secs(5);
pub const PUSH_KEY: [u8; 32] = [7; 32];

pub async fn within<T>(what: &str, work: impl Future<Output = T>) -> T {
    match tokio::time::timeout(TIMEOUT, work).await {
        Ok(done) => done,
        Err(_) => panic!("timed out: {what}"),
    }
}

pub struct ScriptedDriver(pub mpsc::UnboundedSender<Agent>);

/// The other ends of an agent the core started.
pub struct Agent {
    input: mpsc::Receiver<Input>,
    output: mpsc::Sender<Output>,
}

impl AgentDriver for ScriptedDriver {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn start(&self, _: ThreadStart, _: &str) -> BoxFuture<'static, io::Result<Running>> {
        let (input_tx, input) = mpsc::channel(256);
        let (output, output_rx) = mpsc::channel(256);
        let _ = self.0.send(Agent { input, output });
        Box::pin(async move {
            Ok(Running {
                input: input_tx,
                output: output_rx,
                link: None,
            })
        })
    }
}

impl Agent {
    pub async fn emit(&self, event: ThreadEvent) {
        self.output.send(Output::Event(event)).await.unwrap();
    }

    pub async fn put(&self, item: Item) {
        self.emit(ThreadEvent::Upsert { item }).await;
    }

    pub async fn status(&self, status: ThreadStatus) {
        self.emit(ThreadEvent::Status { status }).await;
    }

    pub async fn takes(&self, item: &str) {
        let taken = Output::Taken(ItemId(item.into()));
        self.output.send(taken).await.unwrap();
    }

    pub async fn session(&self, id: &str) {
        let session = Output::AgentSession(id.into());
        self.output.send(session).await.unwrap();
    }

    pub async fn begins(&self, turn: &str) {
        let turn_id = TurnId(turn.into());
        self.emit(ThreadEvent::TurnStarted { turn_id }).await;
        self.status(ThreadStatus::Running).await;
    }

    pub async fn ends(&self, turn: &str) {
        self.emit(ThreadEvent::TurnEnded {
            turn_id: TurnId(turn.into()),
            outcome: TurnOutcome::Completed,
            usage: None,
        })
        .await;
        self.status(ThreadStatus::Idle).await;
    }

    /// The next answer to something it asked.
    pub async fn answer(&mut self) -> Input {
        within("the agent was not answered", self.input.recv())
            .await
            .expect("the agent was dropped")
    }

    /// Asks for an edit in `folder` as Claude Code does before one, which waits until the files
    /// are copied.
    pub async fn edits(&mut self, folder: &str) {
        let id = "edit".to_owned();
        let ask = HookAsk {
            id: id.clone(),
            point: HookPoint::BeforeWork,
            tool: "Edit".into(),
            call: Some(id),
            input: serde_json::json!({ "file_path": "a.txt" }),
            output: Value::Null,
            cwd: folder.into(),
            agent_id: None,
        };
        self.output.send(Output::Hook(ask)).await.unwrap();
        while !matches!(self.answer().await, Input::Hook { .. }) {}
    }

    /// Leaves once the core lets it go, which otherwise waits for it.
    pub async fn leaves_when_let_go(mut self) {
        while self.input.recv().await.is_some() {}
    }

    /// Its input is closed, but the core has not heard of its end while the rest is held.
    pub fn stops_listening(self) -> impl Sized {
        self.output
    }

    /// An answer that has reached it by now.
    pub fn has_answer(&mut self) -> Option<Input> {
        self.input.try_recv().ok()
    }

    pub fn has_no_answer(&mut self) {
        if let Some(input) = self.has_answer() {
            panic!("the agent got {input:?}");
        }
    }
}

pub struct Lab {
    pub dir: feresa_testing::TempDir,
    pub folders: feresa_testing::TempDir,
    pub running: RunningCore,
    pub window: Window,
    pub project: Project,
    agents: mpsc::UnboundedReceiver<Agent>,
}

impl Lab {
    pub async fn new() -> Lab {
        Lab::with(|_| {}).await
    }

    pub async fn with(configure: impl FnOnce(&mut CoreConfig)) -> Lab {
        let dir = feresa_testing::tempdir().unwrap();
        let folders = feresa_testing::tempdir().unwrap();
        let (starts, agents) = mpsc::unbounded_channel();
        let mut config = CoreConfig::new(dir.path().to_path_buf(), true);
        config.phone_net = PhoneNet::Local;
        config.drivers.register(Arc::new(ScriptedDriver(starts)));
        configure(&mut config);
        let running = start_core(config).await;
        let mut window = Window::connect(&running).await;
        let project = window.add_project(folders.path()).await;
        Lab {
            dir,
            folders,
            running,
            window,
            project,
            agents,
        }
    }

    /// Another core on the same data folder, and a window on it.
    pub async fn restart(self) -> Lab {
        self.restart_after(|_| ()).await.0
    }

    /// As `restart`, with something done to the data folder in between, which is over once the
    /// core has started.
    pub async fn restart_after<T>(self, between: impl FnOnce(&Path) -> T) -> (Lab, T) {
        self.restart_with(between, |_| {}).await
    }

    pub async fn restart_with<T>(
        self,
        between: impl FnOnce(&Path) -> T,
        configure: impl FnOnce(&mut CoreConfig),
    ) -> (Lab, T) {
        self.running.stop(Stop::Quit).await;
        let done = between(self.dir.path());
        let (starts, agents) = mpsc::unbounded_channel();
        let mut config = CoreConfig::new(self.dir.path().to_path_buf(), true);
        config.phone_net = PhoneNet::Local;
        config.drivers.register(Arc::new(ScriptedDriver(starts)));
        configure(&mut config);
        let running = start_core(config).await;
        let window = Window::connect(&running).await;
        let lab = Lab {
            running,
            window,
            agents,
            ..self
        };
        (lab, done)
    }

    /// A chat in a session of its own, with its agent started and a turn begun.
    pub async fn chat(&mut self, title: &str) -> (Thread, Agent) {
        let thread = self.window.new_chat(&self.project.id, title).await;
        self.window.send(&thread.id, "go").await;
        let mut agent = self.agent().await;
        let Input::Send { item_id, .. } = agent.answer().await else {
            panic!("it was not given the message");
        };
        agent.output.send(Output::Taken(item_id)).await.unwrap();
        agent.begins("turn").await;
        (thread, agent)
    }

    /// The next agent the core starts.
    pub async fn agent(&mut self) -> Agent {
        within("no agent was started", self.agents.recv())
            .await
            .unwrap()
    }

    /// Shows a code and reads it off its picture.
    pub async fn code(&mut self) -> PairCode {
        let status = self.window.call::<PhonePairStart>(Empty {}).await.unwrap();
        read_code(&status.code.expect("no code shows"))
    }

    /// A new phone, paired and connected.
    pub async fn phone(&mut self) -> (Phone, Link) {
        let code = self.code().await;
        let phone = Phone::new(&code).await;
        assert!(phone.pair(&code).await.is_some(), "the phone was refused");
        let link = phone.link().await;
        (phone, link)
    }

    pub async fn status(&mut self) -> PhoneStatus {
        self.window.call::<PhoneStatusGet>(Empty {}).await.unwrap()
    }

    pub async fn stop(self) {
        self.running.stop(Stop::Quit).await;
    }
}

pub async fn start_core(config: CoreConfig) -> RunningCore {
    match start(config, base_router()).await {
        Ok(running) => running,
        Err(StartError::AlreadyRunning) => panic!("a core is already running there"),
        Err(StartError::Other(err)) => panic!("the core failed to start: {err:#}"),
    }
}

/// What a camera makes of the picture the window draws, with a quiet zone around it.
pub fn read_code(code: &PhoneCode) -> PairCode {
    const SCALE: usize = 4;
    const QUIET: usize = 4;
    let size = code.size as usize;
    let modules = code.modules.as_bytes();
    assert_eq!(modules.len(), size * size);
    let side = (size + 2 * QUIET) * SCALE;
    let mut picture = rqrr::PreparedImage::prepare_from_greyscale(side, side, |x, y| {
        let (x, y) = (x / SCALE, y / SCALE);
        let inside = |at: usize| (QUIET..QUIET + size).contains(&at);
        let dark = inside(x) && inside(y) && modules[(y - QUIET) * size + x - QUIET] == b'1';
        if dark { 0 } else { 255 }
    });
    let (_, text) = picture.detect_grids()[0].decode().unwrap();
    PairCode::parse(&text).unwrap()
}

pub struct Phone {
    pub endpoint: Endpoint,
    pub pc: EndpointAddr,
}

impl Phone {
    /// A phone that knows where the PC is from its code.
    pub async fn new(code: &PairCode) -> Phone {
        let endpoint = Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .portmapper_config(PortmapperConfig::Disabled)
            .clear_ip_transports()
            .bind_addr((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .bind()
            .await
            .unwrap();
        Phone {
            endpoint,
            pc: address(code),
        }
    }

    pub fn moved_to(&mut self, code: &PairCode) {
        self.pc = address(code);
    }

    pub fn id(&self) -> String {
        self.endpoint.id().to_string()
    }

    /// A phone away from home: it reaches the PC through the internet alone.
    pub async fn far_away(code: &PairCode) -> Phone {
        let endpoint = Endpoint::builder(presets::N0).bind().await.unwrap();
        let id: EndpointId = code.pc.parse().unwrap();
        let relay = code.relay.as_ref().expect("the code names no relay");
        let pc = EndpointAddr::new(id).with_relay_url(relay.parse().unwrap());
        Phone { endpoint, pc }
    }

    /// `None` when it is refused, or nobody there takes a phone.
    pub async fn pair(&self, code: &PairCode) -> Option<(u32, String)> {
        let connecting = self.endpoint.connect(self.pc.clone(), PAIR_ALPN);
        let conn = tokio::time::timeout(SOON, connecting).await.ok()?.ok()?;
        let (mut tx, mut rx) = within("no stream", conn.open_bi()).await.unwrap();
        let request = PairRequest {
            version: VERSION,
            secret: code.secret.clone(),
            name: "Test phone".into(),
            push_key: URL_SAFE_NO_PAD.encode(PUSH_KEY),
            app: app(),
        };
        tx.write_all(&encode(&request).unwrap()).await.unwrap();
        tx.finish().unwrap();
        let reply = within("no reply to pairing", read_body(&mut rx)).await?;
        conn.close(0u32.into(), b"");
        match decode(&reply).unwrap() {
            PairReply::Paired { version, pc_name } => Some((version, pc_name)),
            PairReply::Refused => None,
        }
    }

    pub async fn connect(&self) -> Result<Connection, ConnectError> {
        let connecting = self.endpoint.connect(self.pc.clone(), PHONE_ALPN);
        within("the PC is not there", connecting).await
    }

    /// The code the PC turns this phone away with.
    pub async fn turned_away(&self) -> u64 {
        let refused = async {
            loop {
                let ended = match self.connect().await {
                    Ok(conn) => conn.closed().await,
                    // The refusal can come before the phone has finished connecting.
                    Err(ConnectError::Connecting {
                        source: ConnectingError::ConnectionError { source, .. },
                        ..
                    }) => source,
                    Err(err) => panic!("the PC is not there: {err}"),
                };
                if let ConnectionError::ApplicationClosed(close) = ended {
                    return close.error_code.into_inner();
                }
                // A core that has just stopped can still answer at its old address.
                feresa_testing::look_again().await;
            }
        };
        within("the PC does not turn the phone away", refused).await
    }

    /// Connected and greeted.
    pub async fn link(&self) -> Link {
        let mut link = self.silent_link().await;
        let version = VERSION;
        let welcome = link
            .ask(Request::Hello {
                version,
                app: app(),
            })
            .await;
        assert!(matches!(welcome, Reply::Welcome { .. }), "{welcome:?}");
        link
    }

    pub async fn silent_link(&self) -> Link {
        let conn = self.connect().await.expect("the PC is not there");
        let (tx, rx) = within("no stream", conn.open_bi()).await.unwrap();
        Link {
            conn,
            tx,
            rx,
            next_id: 1,
            replies: Vec::new(),
            events: VecDeque::new(),
        }
    }
}

fn address(code: &PairCode) -> EndpointAddr {
    let id: EndpointId = code.pc.parse().unwrap();
    code.addrs.iter().fold(EndpointAddr::new(id), |to, addr| {
        to.with_ip_addr(addr.parse::<SocketAddr>().unwrap())
    })
}

pub fn app() -> AppInfo {
    AppInfo {
        bundle_id: "app.example.phone".into(),
        team_id: "EXAMPLE123".into(),
        apple: AppleService::Test,
        version: "1.0".into(),
    }
}

pub struct Link {
    pub conn: Connection,
    tx: SendStream,
    rx: RecvStream,
    next_id: u64,
    replies: Vec<(u64, Reply)>,
    events: VecDeque<Event>,
}

impl Link {
    /// Sends a request without waiting for its reply.
    pub async fn fire(&mut self, request: Request) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.write(&encode(&RequestFrame { id, request }).unwrap())
            .await;
        id
    }

    /// Sends any JSON as a request, as an app newer than this PC would.
    pub async fn fire_raw(&mut self, request: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let frame = serde_json::json!({ "id": id, "request": request });
        self.write(&encode(&frame).unwrap()).await;
        id
    }

    async fn write(&mut self, frame: &[u8]) {
        within("the PC reads nothing", self.tx.write_all(frame))
            .await
            .unwrap();
    }

    pub async fn ask(&mut self, request: Request) -> Reply {
        let id = self.fire(request).await;
        self.reply(id).await
    }

    pub async fn reply(&mut self, id: u64) -> Reply {
        loop {
            if let Some(at) = self.replies.iter().position(|(of, _)| *of == id) {
                return self.replies.remove(at).1;
            }
            self.read().await;
        }
    }

    pub async fn event(&mut self) -> Event {
        loop {
            if let Some(event) = self.events.pop_front() {
                return event;
            }
            self.read().await;
        }
    }

    /// Sends each of `requests` and has `hear` told all the PC says, until there are no more.
    pub async fn worked_by(
        self,
        mut requests: mpsc::UnboundedReceiver<Value>,
        hear: impl Fn(PcFrame) + Send + 'static,
    ) {
        let Link {
            conn, tx, mut rx, ..
        } = self;
        let hearing = tokio::spawn(async move {
            while let Some(body) = read_body(&mut rx).await {
                hear(decode(&body).unwrap());
            }
        });
        let mut tx = tx;
        while let Some(frame) = requests.recv().await {
            tx.write_all(&encode(&frame).unwrap()).await.unwrap();
        }
        hearing.abort();
        conn.close(0u32.into(), b"");
    }

    async fn read(&mut self) {
        let body = within("the PC says nothing", read_body(&mut self.rx)).await;
        match decode(&body.expect("the PC closed the stream")).unwrap() {
            PcFrame::Reply { id, body } => self.replies.push((id, body)),
            PcFrame::Event { body } => self.events.push_back(body),
        }
    }

    pub async fn watch_home(&mut self) -> Vec<HomeSession> {
        match self.ask(Request::WatchHome {}).await {
            Reply::Home { sessions } => sessions,
            other => panic!("expected Home, got {other:?}"),
        }
    }

    /// Follows Home from `home` until it is as `wanted`.
    pub async fn home_until(
        &mut self,
        home: &mut Vec<HomeSession>,
        wanted: impl Fn(&[HomeSession]) -> bool,
    ) {
        while !wanted(home) {
            let Event::Home { changed, removed } = self.event().await else {
                continue;
            };
            home.retain(|session| {
                !removed.contains(&session.session_id)
                    && !changed
                        .iter()
                        .any(|new| new.session_id == session.session_id)
            });
            home.extend(changed);
        }
    }

    pub async fn open(&mut self, thread: &ThreadId) -> feresa_phone_protocol::ChatPage {
        let request = Request::OpenChat {
            thread_id: thread.0.clone(),
            items: 50,
        };
        match self.ask(request).await {
            Reply::Chat { page } => page,
            other => panic!("expected the chat, got {other:?}"),
        }
    }

    /// Why the PC does not do as asked.
    pub async fn fails(&mut self, request: Request) -> Failure {
        match self.ask(request).await {
            Reply::Failed { code, .. } => code,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    /// The code the PC closed the connection with.
    pub async fn closed(&self) -> u64 {
        close_code(&self.conn).await
    }
}

pub async fn close_code(conn: &Connection) -> u64 {
    match within("the PC keeps the connection", conn.closed()).await {
        ConnectionError::ApplicationClosed(close) => close.error_code.into_inner(),
        other => panic!("the connection ended by {other}"),
    }
}

async fn read_body(rx: &mut RecvStream) -> Option<Vec<u8>> {
    let mut length = [0; 4];
    rx.read_exact(&mut length).await.ok()?;
    let length = body_length(length).unwrap();
    assert!(length <= MAX_FRAME);
    let mut body = vec![0; length];
    rx.read_exact(&mut body).await.ok()?;
    Some(body)
}

/// The desktop window's side.
pub struct Window {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
    events: VecDeque<(String, Value)>,
}

impl Window {
    pub async fn connect(running: &RunningCore) -> Window {
        let mut request = format!("ws://127.0.0.1:{}/", running.port)
            .into_client_request()
            .unwrap();
        let protocols = format!("feresa.v1, feresa.token.{}", running.token);
        request.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_str(&protocols).unwrap(),
        );
        let (ws, _) = within("the window cannot connect", connect_async(request))
            .await
            .unwrap();
        let mut window = Window {
            ws,
            next_id: 1,
            events: VecDeque::new(),
        };
        let hello = HelloParams {
            protocol_version: PROTOCOL_VERSION,
            client: "phone tests".into(),
        };
        window.call::<Hello>(hello).await.unwrap();
        window
    }

    pub async fn call<M: Method>(&mut self, params: M::Params) -> Result<M::Result, RpcError> {
        let id = self.next_id;
        self.next_id += 1;
        let frame = ClientFrame::Request {
            id,
            once: None,
            method: M::NAME.into(),
            params: serde_json::to_value(params).unwrap(),
        };
        let text = serde_json::to_string(&frame).unwrap();
        self.ws.send(Message::text(text)).await.unwrap();
        loop {
            match self.frame().await {
                ServerFrame::Result { id: of, result } if of == id => {
                    return Ok(serde_json::from_value(result).unwrap());
                }
                ServerFrame::Error { id: of, error } if of == id => return Err(error),
                ServerFrame::Event { event, data } => self.events.push_back((event, data)),
                other => panic!("unexpected frame {other:?}"),
            }
        }
    }

    async fn frame(&mut self) -> ServerFrame {
        loop {
            let message = within("the core says nothing", self.ws.next()).await;
            if let Message::Text(text) = message.expect("the window was cut off").unwrap() {
                return serde_json::from_str(&text).unwrap();
            }
        }
    }

    /// The next event of kind `E` that is `wanted`, passing over those before it.
    pub async fn event<E: EventKind>(&mut self, wanted: impl Fn(&E::Data) -> bool) -> E::Data {
        loop {
            while let Some((name, data)) = self.events.pop_front() {
                if name == E::NAME {
                    let data: E::Data = serde_json::from_value(data).unwrap();
                    if wanted(&data) {
                        return data;
                    }
                }
            }
            if let ServerFrame::Event { event, data } = self.frame().await {
                self.events.push_back((event, data));
            }
        }
    }

    pub async fn add_project(&mut self, folders: &Path) -> Project {
        let folder = folders.join("app");
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.to_str().unwrap().into();
        self.call::<ProjectAdd>(ProjectAddParams { path })
            .await
            .unwrap()
    }

    pub async fn new_chat(&mut self, project: &ProjectId, title: &str) -> Thread {
        let session = self
            .call::<SessionCreate>(SessionCreateParams {
                project_id: project.clone(),
                title: Some(title.into()),
                worktree: false,
                from: None,
                more_issues: Vec::new(),
            })
            .await
            .unwrap();
        self.call::<ThreadCreate>(ThreadCreateParams {
            session_id: session.id,
            agent: AgentKind::Claude,
        })
        .await
        .unwrap()
    }

    pub async fn send(&mut self, thread: &ThreadId, text: &str) {
        self.call::<ThreadSend>(ThreadSendParams {
            thread_id: thread.clone(),
            text: text.into(),
            images: vec![],
            mentions: vec![],
            attachments: vec![],
        })
        .await
        .unwrap();
    }

    pub async fn unread(&mut self, thread: &Thread) -> bool {
        let params = ThreadListParams {
            session_id: thread.session_id.clone(),
        };
        let threads = self.call::<ThreadList>(params).await.unwrap();
        threads.iter().any(|one| one.id == thread.id && one.unread)
    }

    pub async fn decide(
        &mut self,
        thread: &ThreadId,
        item: &str,
        decision: Decision,
    ) -> Result<(), RpcError> {
        let params = ApprovalAnswerParams {
            thread_id: thread.clone(),
            item_id: ItemId(item.into()),
            decision,
        };
        self.call::<ApprovalAnswer>(params).await.map(|_| ())
    }
}

pub fn item(id: &str, body: ItemBody) -> Item {
    Item {
        id: ItemId(id.into()),
        turn_id: None,
        parent_id: None,
        at_ms: 1_766_200_000_000,
        body,
    }
}

pub fn text(id: &str, text: &str, streaming: bool) -> Item {
    let text = text.into();
    item(id, ItemBody::AssistantText { text, streaming })
}

/// Leave to run a command, which `id` names.
pub fn permission(id: &str, state: Decision) -> Item {
    item(
        id,
        ItemBody::Approval(Approval {
            tool_item_id: None,
            kind: ToolKind::Command,
            title: format!("run {id}"),
            detail: None,
            can_allow_for_session: true,
            state,
            held: None,
        }),
    )
}
