//! The thread runtime over a real core and socket, with a driver the test plays by hand.

#![expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]

use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_agents::claude::map::{Effect, Mapper};
use feresa_agents::driver::Output;
use feresa_agents::{AgentDriver, Exit, Input, Install, Running, ThreadStart};
use feresa_core::claude_update::{ClaudeReleases, check_claude_code};
use feresa_core::store::{prefs, sessions};
use feresa_core::titles::Titler;
use feresa_core::{CoreConfig, Drivers, RunningCore, StartError, Stop, base_router, start};
use feresa_protocol::*;
use futures_util::future::BoxFuture;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TryRecvError;
use tokio::sync::oneshot;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

const TIMEOUT: Duration = Duration::from_secs(60);

/// A driver whose agents are played by the test: each start hands the test the other ends.
struct ScriptedDriver {
    kind: AgentKind,
    starts: mpsc::UnboundedSender<Agent>,
}

struct Agent {
    spec: ThreadStart,
    input: mpsc::Receiver<Input>,
    output: mpsc::Sender<Output>,
}

impl AgentDriver for ScriptedDriver {
    fn kind(&self) -> AgentKind {
        self.kind
    }

    fn start(&self, spec: ThreadStart, _: &str) -> BoxFuture<'static, io::Result<Running>> {
        let (input_tx, input) = mpsc::channel(256);
        let (output, output_rx) = mpsc::channel(256);
        let _ = self.starts.send(Agent {
            spec,
            input,
            output,
        });
        Box::pin(async move {
            Ok(Running {
                input: input_tx,
                output: output_rx,
                link: None,
            })
        })
    }
}

/// A driver whose program cannot be started.
struct FailingDriver(io::ErrorKind);

impl AgentDriver for FailingDriver {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn start(&self, _: ThreadStart, _: &str) -> BoxFuture<'static, io::Result<Running>> {
        let kind = self.0;
        Box::pin(async move { Err(io::Error::from(kind)) })
    }
}

/// A driver with a bug: starting panics. Counts how often it was asked.
#[derive(Default)]
struct PanickingDriver(AtomicUsize);

impl AgentDriver for PanickingDriver {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn start(&self, _: ThreadStart, _: &str) -> BoxFuture<'static, io::Result<Running>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        panic!("this driver panics on purpose")
    }
}

impl Agent {
    async fn emit(&self, event: ThreadEvent) {
        self.output.send(Output::Event(event)).await.unwrap();
    }

    async fn session(&self, id: &str) {
        self.output
            .send(Output::AgentSession(id.into()))
            .await
            .unwrap();
    }

    /// Says it started on a message it was given.
    async fn takes(&self, id: &ItemId) {
        self.output.send(Output::Taken(id.clone())).await.unwrap();
    }

    /// Starts on the next input, which must be a message.
    async fn takes_next(&mut self) -> ItemId {
        let (id, ..) = self.message().await;
        self.takes(&id).await;
        id
    }

    /// Has a whole turn on the next input, which must be a message.
    async fn does_next(&mut self, turn: &str) -> ItemId {
        let id = self.takes_next().await;
        turn_starts(self, turn).await;
        turn_ends(self, turn).await;
        id
    }

    /// A message the owner sent now, given in the middle of a turn.
    async fn given_now(&mut self) -> ItemId {
        let (item_id, ..) = self.message().await;
        assert_eq!(
            self.input().await,
            Input::SendNow {
                item_id: item_id.clone()
            }
        );
        item_id
    }

    /// Ends the agent the way the Claude driver does when its program dies mid-turn: it
    /// closes the open turn itself, without usage, then reports the exit.
    async fn die_closing(self, turn: &str) {
        self.emit(ThreadEvent::TurnEnded {
            turn_id: TurnId(turn.into()),
            outcome: TurnOutcome::Failed,
            usage: None,
        })
        .await;
        self.die().await;
    }

    async fn die(self) {
        self.exit_with(1, "it crashed").await;
    }

    async fn exit_with(&self, code: i32, stderr: &str) {
        let _ = self
            .output
            .send(Output::Exited(Exit {
                code: Some(code),
                stderr_tail: stderr.into(),
            }))
            .await;
    }

    async fn input(&mut self) -> Input {
        tokio::time::timeout(TIMEOUT, self.input.recv())
            .await
            .expect("the agent got no input")
            .expect("the agent was dropped")
    }

    /// The next input, which must be a message; the uuid the core made for it is checked and
    /// left out.
    async fn message(&mut self) -> (ItemId, String, Vec<ImageInput>) {
        match self.input().await {
            Input::Send {
                item_id,
                text,
                images,
                uuid,
            } => {
                let uuid = uuid::Uuid::parse_str(&uuid).expect("a message has a uuid");
                assert_eq!(uuid.get_version_num(), 7);
                (item_id, text, images)
            }
            other => panic!("expected a message, got {other:?}"),
        }
    }

    /// Waits until the runtime lets go of the agent, which then exits.
    async fn dropped(&mut self) {
        tokio::time::timeout(TIMEOUT, async {
            while self.input.recv().await.is_some() {}
        })
        .await
        .expect("the agent was never dropped");
        self.exit_with(0, "").await;
    }

    fn alive(&mut self) -> bool {
        matches!(self.input.try_recv(), Err(TryRecvError::Empty))
    }
}

struct Harness {
    dir: feresa_testing::TempDir,
    _folders: feresa_testing::TempDir,
    running: Option<RunningCore>,
    driver: Arc<dyn AgentDriver>,
    starts: mpsc::UnboundedReceiver<Agent>,
    session: Session,
    thread: Thread,
}

async fn harness() -> Harness {
    Harness::with(|_| {}).await
}

impl Harness {
    /// A core with the scripted Claude driver, one project, one session and one chat.
    async fn with(configure: impl FnOnce(&mut CoreConfig)) -> Harness {
        let dir = feresa_testing::tempdir().unwrap();
        let folders = feresa_testing::tempdir().unwrap();
        let (starts_tx, starts) = mpsc::unbounded_channel();
        let driver = Arc::new(ScriptedDriver {
            kind: AgentKind::Claude,
            starts: starts_tx,
        });
        let mut config = CoreConfig::new(dir.path().to_path_buf(), true);
        config.drivers.register(driver.clone());
        configure(&mut config);
        let running = start_core(config).await;

        let mut client = Client::connect(running.port, &running.token).await;
        let folder = folders.path().join("app");
        std::fs::create_dir_all(&folder).unwrap();
        let project = client
            .call::<ProjectAdd>(ProjectAddParams {
                path: folder.to_str().unwrap().into(),
            })
            .await
            .unwrap();
        let session = client
            .call::<SessionCreate>(SessionCreateParams {
                project_id: project.id,
                title: None,
                worktree: false,
                from: None,
                more_issues: Vec::new(),
            })
            .await
            .unwrap();
        let thread = client
            .call::<ThreadCreate>(ThreadCreateParams {
                session_id: session.id.clone(),
                agent: AgentKind::Claude,
            })
            .await
            .unwrap();
        Harness {
            dir,
            _folders: folders,
            running: Some(running),
            driver,
            starts,
            session,
            thread,
        }
    }

    fn running(&self) -> &RunningCore {
        self.running.as_ref().unwrap()
    }

    async fn client(&self) -> Client {
        Client::connect(self.running().port, &self.running().token).await
    }

    async fn new_thread(&self, client: &mut Client, agent: AgentKind) -> Thread {
        client
            .call::<ThreadCreate>(ThreadCreateParams {
                session_id: self.session.id.clone(),
                agent,
            })
            .await
            .unwrap()
    }

    /// The next agent the runtime started.
    async fn agent(&mut self) -> Agent {
        tokio::time::timeout(TIMEOUT, self.starts.recv())
            .await
            .expect("no agent was started")
            .unwrap()
    }

    fn no_new_agent(&mut self) {
        assert!(self.starts.try_recv().is_err(), "an agent was started");
    }

    async fn restart(&mut self) {
        self.running.take().unwrap().stop(Stop::Quit).await;
        let config = CoreConfig::new(self.dir.path().to_path_buf(), true);
        config.drivers.register(self.driver.clone());
        self.running = Some(start_core(config).await);
    }

    async fn stop(mut self) {
        self.running.take().unwrap().stop(Stop::Quit).await;
    }
}

async fn start_core(config: CoreConfig) -> RunningCore {
    match start(config, base_router()).await {
        Ok(running) => running,
        Err(StartError::AlreadyRunning) => panic!("a core is already running there"),
        Err(StartError::Other(err)) => panic!("the core failed to start: {err:#}"),
    }
}

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Client {
    ws: Ws,
    next_id: u64,
    events: VecDeque<(String, Value)>,
}

impl Client {
    /// Connects and says hello.
    async fn connect(port: u16, token: &str) -> Client {
        let mut request = format!("ws://127.0.0.1:{port}/")
            .into_client_request()
            .unwrap();
        request.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_str(&format!("feresa.v1, feresa.token.{token}")).unwrap(),
        );
        let (ws, _) = tokio::time::timeout(TIMEOUT, connect_async(request))
            .await
            .expect("the handshake timed out")
            .unwrap();
        let mut client = Client {
            ws,
            next_id: 1,
            events: VecDeque::new(),
        };
        client
            .call::<Hello>(HelloParams {
                protocol_version: PROTOCOL_VERSION,
                client: "thread tests".into(),
            })
            .await
            .unwrap();
        client
    }

    async fn call<M: Method>(&mut self, params: M::Params) -> Result<M::Result, RpcError> {
        let id = self.next_id;
        self.next_id += 1;
        let frame = ClientFrame::Request {
            id,
            once: None,
            method: M::NAME.into(),
            params: serde_json::to_value(params).unwrap(),
        };
        self.ws
            .send(Message::text(serde_json::to_string(&frame).unwrap()))
            .await
            .unwrap();
        loop {
            match self.read_frame().await {
                ServerFrame::Result { id: got, result } if got == id => {
                    return Ok(serde_json::from_value(result).unwrap());
                }
                ServerFrame::Error { id: got, error } if got == id => return Err(error),
                ServerFrame::Event { event, data } => self.events.push_back((event, data)),
                other => panic!("unexpected frame {other:?}"),
            }
        }
    }

    async fn read_frame(&mut self) -> ServerFrame {
        loop {
            let message = tokio::time::timeout(TIMEOUT, self.ws.next())
                .await
                .expect("timed out waiting for a frame")
                .expect("the connection closed")
                .expect("reading a frame failed");
            match message {
                Message::Text(text) => return serde_json::from_str(&text).unwrap(),
                Message::Ping(_) | Message::Pong(_) => {}
                other => panic!("unexpected message {other:?}"),
            }
        }
    }

    /// The oldest event of kind `E` that `matches`; events of other kinds stay queued in order.
    async fn event_where<E: EventKind>(&mut self, matches: impl Fn(&E::Data) -> bool) -> E::Data {
        let mut checked = 0;
        loop {
            while checked < self.events.len() {
                let (name, data) = &self.events[checked];
                if name == E::NAME {
                    let parsed: E::Data = serde_json::from_value(data.clone()).unwrap();
                    if matches(&parsed) {
                        self.events.remove(checked);
                        return parsed;
                    }
                }
                checked += 1;
            }
            match self.read_frame().await {
                ServerFrame::Event { event, data } => self.events.push_back((event, data)),
                other => panic!("unexpected frame {other:?}"),
            }
        }
    }

    async fn thread_event(&mut self) -> ThreadEventData {
        self.event_where::<OnThreadEvent>(|_| true).await
    }

    /// Thread events in arrival order, up to and including the first that `last` accepts.
    async fn thread_events_until(
        &mut self,
        last: impl Fn(&ThreadEvent) -> bool,
    ) -> Vec<ThreadEventData> {
        let mut events = Vec::new();
        loop {
            let event = self.thread_event().await;
            let done = last(&event.event);
            events.push(event);
            if done {
                return events;
            }
        }
    }

    fn queued<E: EventKind>(&self) -> usize {
        self.events
            .iter()
            .filter(|(name, _)| name == E::NAME)
            .count()
    }

    /// Sends a request without waiting for its answer.
    async fn fire<M: Method>(&mut self, params: M::Params) {
        let frame = ClientFrame::Request {
            id: self.next_id,
            once: None,
            method: M::NAME.into(),
            params: serde_json::to_value(params).unwrap(),
        };
        self.next_id += 1;
        self.ws
            .send(Message::text(serde_json::to_string(&frame).unwrap()))
            .await
            .unwrap();
    }

    /// Waits for `count` answers, which must all be results.
    async fn results(&mut self, count: usize) {
        let mut seen = 0;
        while seen < count {
            match self.read_frame().await {
                ServerFrame::Result { .. } => seen += 1,
                ServerFrame::Event { event, data } => self.events.push_back((event, data)),
                ServerFrame::Error { error, .. } => panic!("a request failed: {error:?}"),
            }
        }
    }

    /// One round trip, so whatever the core sent before it has arrived.
    async fn sync(&mut self) {
        self.call::<ProjectList>(ProjectListParams {})
            .await
            .unwrap();
    }

    async fn open(&mut self, thread: &ThreadId) -> ThreadSnapshot {
        self.call::<ThreadOpen>(ThreadOpenParams {
            thread_id: thread.clone(),
            tail: None,
        })
        .await
        .unwrap()
    }

    async fn send(&mut self, thread: &ThreadId, text: &str) -> ItemId {
        self.call::<ThreadSend>(ThreadSendParams {
            thread_id: thread.clone(),
            text: text.into(),
            images: vec![],
            mentions: vec![],
            attachments: vec![],
        })
        .await
        .unwrap()
        .item_id
    }

    async fn send_now(&mut self, thread: &ThreadId, item: &ItemId) {
        self.call::<ThreadSendNow>(ThreadSendNowParams {
            thread_id: thread.clone(),
            item_id: item.clone(),
        })
        .await
        .unwrap();
    }

    /// Closes the socket and waits until the core has let go of the connection.
    async fn hang_up(mut self) {
        self.ws.close(None).await.unwrap();
        tokio::time::timeout(TIMEOUT, async {
            while let Some(Ok(_)) = self.ws.next().await {}
        })
        .await
        .expect("the core never closed the connection");
    }
}

fn state_of(snapshot: &ThreadSnapshot) -> ThreadState {
    ThreadState {
        seq: snapshot.seq,
        items: snapshot.items.clone(),
        status: snapshot.thread.status,
        meta: snapshot.meta.clone(),
    }
}

fn apply_all(state: &mut ThreadState, events: &[ThreadEventData]) {
    for event in events {
        state
            .apply(event.seq, &event.event)
            .unwrap_or_else(|err| panic!("applying {event:?}: {err}"));
    }
}

fn is_status(status: ThreadStatus) -> impl Fn(&ThreadEvent) -> bool {
    move |event| matches!(event, ThreadEvent::Status { status: got } if *got == status)
}

fn is_upsert_of(id: &ItemId) -> impl Fn(&ThreadEvent) -> bool + '_ {
    move |event| matches!(event, ThreadEvent::Upsert { item } if item.id == *id)
}

fn notices(events: &[ThreadEventData], kind: NoticeKind) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match &event.event {
            ThreadEvent::Upsert { item } => notice_text(item, kind),
            _ => None,
        })
        .collect()
}

fn notice_text(item: &Item, wanted: NoticeKind) -> Option<String> {
    match &item.body {
        ItemBody::Notice { kind, text, .. } if *kind == wanted => Some(text.clone()),
        _ => None,
    }
}

fn statuses(events: &[ThreadEventData]) -> Vec<ThreadStatus> {
    events
        .iter()
        .filter_map(|event| match event.event {
            ThreadEvent::Status { status } => Some(status),
            _ => None,
        })
        .collect()
}

fn item(id: &str, body: ItemBody) -> Item {
    Item {
        id: ItemId(id.into()),
        turn_id: None,
        parent_id: None,
        at_ms: 1_766_200_000_000,
        body,
    }
}

fn text(id: &str, text: &str, streaming: bool) -> Item {
    item(
        id,
        ItemBody::AssistantText {
            text: text.into(),
            streaming,
        },
    )
}

fn approval(id: &str, state: Decision) -> Item {
    item(
        id,
        ItemBody::Approval(Approval {
            tool_item_id: None,
            kind: ToolKind::Command,
            title: "rm -rf build".into(),
            detail: None,
            can_allow_for_session: true,
            state,
            held: None,
        }),
    )
}

fn usage() -> Usage {
    Usage {
        input_tokens: 10,
        output_tokens: 20,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        cost_usd: None,
        duration_ms: 900,
    }
}

async fn turn_starts(agent: &Agent, turn: &str) {
    agent
        .emit(ThreadEvent::TurnStarted {
            turn_id: TurnId(turn.into()),
        })
        .await;
    agent
        .emit(ThreadEvent::Status {
            status: ThreadStatus::Running,
        })
        .await;
}

async fn turn_ends(agent: &Agent, turn: &str) {
    agent
        .emit(ThreadEvent::TurnEnded {
            turn_id: TurnId(turn.into()),
            outcome: TurnOutcome::Completed,
            usage: Some(usage()),
        })
        .await;
    agent
        .emit(ThreadEvent::Status {
            status: ThreadStatus::Idle,
        })
        .await;
}

/// A whole turn as the Claude driver sends it: the answer streams in word by word.
async fn answer(agent: &Agent, turn: &str, words: &str) {
    turn_starts(agent, turn).await;
    let id = format!("{turn}-answer");
    agent
        .emit(ThreadEvent::Upsert {
            item: text(&id, "", true),
        })
        .await;
    for word in words.split_inclusive(' ') {
        agent
            .emit(ThreadEvent::TextDelta {
                item_id: ItemId(id.clone()),
                field: DeltaField::Text,
                text: word.into(),
            })
            .await;
    }
    agent
        .emit(ThreadEvent::Upsert {
            item: text(&id, words, false),
        })
        .await;
    turn_ends(agent, turn).await;
}

fn assert_code(result: Result<impl std::fmt::Debug, RpcError>, code: ErrorCode) -> RpcError {
    match result {
        Err(err) => {
            assert_eq!(err.code, code, "{err:?}");
            assert!(!err.message.is_empty());
            err
        }
        Ok(value) => panic!("expected {code:?}, got {value:?}"),
    }
}

fn same_folder(a: impl AsRef<Path>, b: impl AsRef<Path>) -> bool {
    dunce::canonicalize(a).unwrap() == dunce::canonicalize(b).unwrap()
}

#[tokio::test]
async fn send_streams_events_in_order_to_a_subscriber() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let snapshot = a.open(&h.thread.id).await;
    assert_eq!(snapshot.seq, 0);
    assert_eq!(snapshot.total_items, 0);
    assert!(snapshot.items.is_empty());
    let mut state = state_of(&snapshot);

    let sent = a.send(&h.thread.id, "Tell me a story").await;
    let mut agent = h.agent().await;
    assert!(same_folder(&agent.spec.cwd, &h.session.workdir));
    assert_eq!(agent.spec.resume, None);
    assert!(!agent.spec.continue_interrupted);
    assert_eq!(
        agent.message().await,
        (sent.clone(), "Tell me a story".into(), vec![])
    );
    answer(&agent, "t1", "Once upon a time there was a core").await;

    let events = a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    let seqs: Vec<u64> = events.iter().map(|event| event.seq).collect();
    let expected: Vec<u64> = (1..=events.len() as u64).collect();
    assert_eq!(seqs, expected, "every event gets the next seq");
    assert!(events.iter().all(|event| event.thread_id == h.thread.id));
    assert_eq!(
        statuses(&events),
        [
            ThreadStatus::Starting,
            ThreadStatus::Running,
            ThreadStatus::Idle
        ]
    );

    apply_all(&mut state, &events);
    assert_eq!(state.items.len(), 2);
    assert_eq!(state.items[0].id, sent);
    match &state.items[0].body {
        ItemBody::UserMessage { text, queued, .. } => {
            assert_eq!(text, "Tell me a story");
            assert!(!queued);
        }
        other => panic!("the first item is {other:?}"),
    }
    assert_eq!(
        state.items[1].body,
        text("x", "Once upon a time there was a core", false).body
    );
    assert_eq!(state, state_of(&a.open(&h.thread.id).await));
    h.stop().await;
}

#[tokio::test]
async fn two_subscribers_get_the_same_events() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let mut b = h.client().await;
    a.open(&h.thread.id).await;
    b.open(&h.thread.id).await;

    a.send(&h.thread.id, "Hello").await;
    let mut agent = h.agent().await;
    agent.input().await;
    answer(&agent, "t1", "Hello to you both").await;

    let seen_by_a = a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    let seen_by_b = b.thread_events_until(is_status(ThreadStatus::Idle)).await;
    assert!(seen_by_a.len() >= 9, "{seen_by_a:?}");
    assert_eq!(seen_by_a, seen_by_b);
    h.stop().await;
}

#[tokio::test]
async fn open_returns_a_snapshot_that_later_events_continue_from() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let mut b = h.client().await;
    a.open(&h.thread.id).await;
    a.send(&h.thread.id, "Count to four").await;
    let mut agent = h.agent().await;
    agent.input().await;
    turn_starts(&agent, "t1").await;
    let answer_id = ItemId("t1-answer".into());
    agent
        .emit(ThreadEvent::Upsert {
            item: text("t1-answer", "one", true),
        })
        .await;
    let before = a.thread_events_until(is_upsert_of(&answer_id)).await;

    // b joins in the middle of the turn.
    let snapshot = b.open(&h.thread.id).await;
    assert_eq!(snapshot.seq, before.last().unwrap().seq);
    assert_eq!(snapshot.thread.status, ThreadStatus::Running);
    let mut joined = state_of(&snapshot);

    for word in [" two", " three"] {
        agent
            .emit(ThreadEvent::TextDelta {
                item_id: answer_id.clone(),
                field: DeltaField::Text,
                text: word.into(),
            })
            .await;
    }
    agent
        .emit(ThreadEvent::Upsert {
            item: text("t1-answer", "one two three four", false),
        })
        .await;
    turn_ends(&agent, "t1").await;

    let rest_for_b = b.thread_events_until(is_status(ThreadStatus::Idle)).await;
    let rest_for_a = a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    assert_eq!(rest_for_b[0].seq, snapshot.seq + 1);
    assert_eq!(rest_for_a, rest_for_b);
    apply_all(&mut joined, &rest_for_b);
    assert_eq!(joined, state_of(&a.open(&h.thread.id).await));

    let tail = b
        .call::<ThreadOpen>(ThreadOpenParams {
            thread_id: h.thread.id.clone(),
            tail: Some(1),
        })
        .await
        .unwrap();
    assert_eq!(tail.total_items, 2);
    assert_eq!(tail.first_index, 1);
    assert_eq!(tail.items, joined.items[1..]);
    let older = b
        .call::<ThreadItems>(ThreadItemsParams {
            thread_id: h.thread.id.clone(),
            start: 0,
            limit: 1,
        })
        .await
        .unwrap();
    assert_eq!(older, joined.items[..1]);
    h.stop().await;
}

#[tokio::test]
async fn a_closed_or_dropped_connection_gets_nothing_more() {
    let mut h = harness().await;
    let mut watcher = h.client().await;
    let mut a = h.client().await;
    let mut dropped = h.client().await;
    a.open(&h.thread.id).await;
    dropped.open(&h.thread.id).await;

    a.send(&h.thread.id, "Run the tests").await;
    let mut agent = h.agent().await;
    agent.takes_next().await;
    turn_starts(&agent, "t1").await;
    a.thread_events_until(is_status(ThreadStatus::Running))
        .await;

    a.call::<ThreadClose>(ThreadCloseParams {
        thread_id: h.thread.id.clone(),
    })
    .await
    .unwrap();
    dropped.hang_up().await;
    // Queued behind the close and the hang-up, so both are handled when it answers.
    watcher
        .call::<ThreadItems>(ThreadItemsParams {
            thread_id: h.thread.id.clone(),
            start: 0,
            limit: 10,
        })
        .await
        .unwrap();

    agent
        .emit(ThreadEvent::Upsert {
            item: text("t1-answer", "All green", false),
        })
        .await;
    turn_ends(&agent, "t1").await;

    // Nobody is subscribed any more, so the finished turn is unread.
    let changed = watcher
        .event_where::<OnThreadChanged>(|thread| thread.unread)
        .await;
    assert_eq!(changed.id, h.thread.id);
    a.sync().await;
    assert_eq!(a.queued::<OnThreadEvent>(), 0, "{:?}", a.events);
    h.stop().await;
}

#[tokio::test]
async fn items_survive_a_restart() {
    let mut h = harness().await;
    let mut a = h.client().await;
    a.open(&h.thread.id).await;
    a.send(&h.thread.id, "Remember this").await;
    let mut agent = h.agent().await;
    agent.takes_next().await;
    agent.session("claude-session-1").await;
    agent
        .emit(ThreadEvent::Meta {
            meta: ThreadMeta {
                model: Some("opus".into()),
                ..ThreadMeta::default()
            },
        })
        .await;
    answer(&agent, "t1", "Noted").await;
    a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    let before = a.open(&h.thread.id).await;
    drop(a);

    h.restart().await;
    let mut a = h.client().await;
    let after = a.open(&h.thread.id).await;
    assert_eq!(after.seq, before.seq);
    assert_eq!(after.items, before.items);
    assert_eq!(after.meta, before.meta);
    assert_eq!(after.total_items, 2);
    assert_eq!(after.thread.status, ThreadStatus::Idle);
    assert_eq!(
        after.thread.agent_session_id.as_deref(),
        Some("claude-session-1")
    );
    h.no_new_agent();

    a.send(&h.thread.id, "Keep going").await;
    let mut agent = h.agent().await;
    assert_eq!(agent.spec.resume.as_deref(), Some("claude-session-1"));
    assert!(!agent.spec.continue_interrupted);
    assert_eq!(agent.spec.model.as_deref(), Some("opus"));
    agent.takes_next().await;
    turn_starts(&agent, "t2").await;
    a.thread_events_until(is_status(ThreadStatus::Running))
        .await;
    drop(a);

    // Stopped in the middle of a turn: the first open resumes it, and the chat says so.
    h.restart().await;
    let mut a = h.client().await;
    let snapshot = a.open(&h.thread.id).await;
    let agent = h.agent().await;
    assert_eq!(agent.spec.resume.as_deref(), Some("claude-session-1"));
    assert!(agent.spec.continue_interrupted);
    assert_eq!(snapshot.thread.status, ThreadStatus::Resuming);
    assert_eq!(snapshot.total_items, 4);
    let warning = snapshot
        .items
        .iter()
        .find_map(|item| notice_text(item, NoticeKind::Resumed));
    let warning = warning.expect("a notice says the answer is being picked up again");
    assert!(warning.contains("carry on"), "{warning}");
    h.stop().await;
}

#[tokio::test]
async fn a_follow_up_waits_for_the_turn_to_end() {
    let mut h = harness().await;
    let mut a = h.client().await;
    a.open(&h.thread.id).await;
    a.send(&h.thread.id, "Refactor the parser").await;
    let mut agent = h.agent().await;
    agent.takes_next().await;
    turn_starts(&agent, "t1").await;
    a.thread_events_until(is_status(ThreadStatus::Running))
        .await;

    let follow_up = a.send(&h.thread.id, "Keep the old API too").await;
    let events = a.thread_events_until(is_upsert_of(&follow_up)).await;
    match &events.last().unwrap().event {
        ThreadEvent::Upsert { item } => assert!(matches!(
            item.body,
            ItemBody::UserMessage { queued: true, .. }
        )),
        other => panic!("{other:?}"),
    }
    a.sync().await;
    assert!(agent.alive(), "given in the middle of the turn");

    turn_ends(&agent, "t1").await;
    assert_eq!(
        agent.message().await,
        (follow_up.clone(), "Keep the old API too".into(), vec![])
    );
    h.no_new_agent();
    agent.takes(&follow_up).await;
    turn_starts(&agent, "t2").await;
    turn_ends(&agent, "t2").await;
    let events = a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    let picked_up = events.iter().any(|event| {
        matches!(&event.event, ThreadEvent::Upsert { item }
            if item.id == follow_up && matches!(item.body, ItemBody::UserMessage { queued: false, .. }))
    });
    assert!(picked_up, "{events:?}");
    h.stop().await;
}

/// A chat in a turn with messages behind it.
struct Queue {
    h: Harness,
    a: Client,
    agent: Agent,
    ids: Vec<ItemId>,
}

impl Queue {
    async fn behind(texts: &[&str]) -> Queue {
        let mut h = harness().await;
        let mut a = h.client().await;
        let thread_id = h.thread.id.clone();
        let mut agent = answered_once(&mut h, &mut a).await;
        a.send(&thread_id, "Build it").await;
        agent.takes_next().await;
        turn_starts(&agent, "t2").await;
        a.thread_events_until(is_status(ThreadStatus::Running))
            .await;
        let mut ids = Vec::new();
        for text in texts {
            ids.push(a.send(&thread_id, text).await);
        }
        Queue { h, a, agent, ids }
    }

    fn thread(&self) -> ThreadId {
        self.h.thread.id.clone()
    }

    async fn turn_ends(&mut self) {
        turn_ends(&self.agent, "t2").await;
        self.a
            .thread_events_until(is_status(ThreadStatus::Idle))
            .await;
    }

    async fn hold(&mut self, at: usize, hold: bool) {
        let params = QueueHoldParams {
            thread_id: self.thread(),
            item_id: self.ids[at].clone(),
            hold,
        };
        self.a.call::<QueueHold>(params).await.unwrap();
    }

    async fn close_chat(&mut self) {
        let thread_id = self.thread();
        self.a
            .call::<ThreadClose>(ThreadCloseParams { thread_id })
            .await
            .unwrap();
    }

    async fn remove(&mut self, at: usize) -> Result<Empty, RpcError> {
        let params = QueueRemoveParams {
            thread_id: self.thread(),
            item_id: self.ids[at].clone(),
        };
        self.a.call::<QueueRemove>(params).await
    }

    async fn place(&mut self, at: usize, before: Option<usize>) -> Result<Empty, RpcError> {
        let params = QueueMoveParams {
            thread_id: self.thread(),
            item_id: self.ids[at].clone(),
            before: before.map(|before| self.ids[before].clone()),
        };
        self.a.call::<QueueMove>(params).await
    }

    async fn edit(&mut self, at: usize, text: &str) -> Result<Empty, RpcError> {
        let params = QueueEditParams {
            thread_id: self.thread(),
            item_id: self.ids[at].clone(),
            text: text.into(),
            images: vec![],
            mentions: vec![],
            attachments: vec![],
        };
        self.a.call::<QueueEdit>(params).await
    }

    /// The texts still queued, in order. The chat's task answers after all it was told before.
    async fn waiting(&mut self) -> Vec<String> {
        let params = ThreadItemsParams {
            thread_id: self.thread(),
            start: 0,
            limit: 100,
        };
        let items = self.a.call::<ThreadItems>(params).await.unwrap();
        let queued = messages_of(&items)
            .into_iter()
            .filter(|(_, queued)| *queued);
        queued.map(|(text, _)| text.into()).collect()
    }

    async fn nothing_goes_out(&mut self, why: &str) {
        self.waiting().await;
        assert!(self.agent.alive(), "{why}");
    }
}

#[tokio::test]
async fn queued_messages_go_out_one_a_turn_and_the_chat_finishes_once() {
    let mut q = Queue::behind(&["Then test it", "Then ship it"]).await;
    q.a.events.clear();
    turn_ends(&q.agent, "t2").await;
    assert_eq!(q.agent.takes_next().await, q.ids[0]);
    turn_starts(&q.agent, "t3").await;
    q.a.thread_events_until(
        |event| matches!(event, ThreadEvent::TurnStarted { turn_id, .. } if turn_id.0 == "t3"),
    )
    .await;
    q.nothing_goes_out("the second came in the first's turn")
        .await;
    assert_eq!(q.a.queued::<OnThreadAlert>(), 0, "it is not finished yet");
    turn_ends(&q.agent, "t3").await;
    assert_eq!(q.agent.does_next("t4").await, q.ids[1]);
    let alert = q.a.event_where::<OnThreadAlert>(|_| true).await;
    assert_eq!(alert.kind, AlertKind::Finished);
    q.waiting().await;
    assert_eq!(q.a.queued::<OnThreadAlert>(), 0);
    q.h.stop().await;
}

#[tokio::test]
async fn a_queue_is_changed_and_keeps_its_order_through_a_restart() {
    let mut q = Queue::behind(&["One", "Two", "Three", "Four"]).await;
    q.remove(1).await.unwrap();
    q.edit(2, "Three, but better").await.unwrap();
    q.place(3, Some(0)).await.unwrap();
    q.place(0, None).await.unwrap();
    let order = ["Four", "Three, but better", "One"];
    assert_eq!(q.waiting().await, order);
    assert_code(q.remove(1).await, ErrorCode::Conflict);

    let Queue { mut h, a, ids, .. } = q;
    drop(a);
    h.restart().await;
    let mut a = h.client().await;
    let chat = a.open(&h.thread.id).await;
    let shown: Vec<_> = messages_of(&chat.items).into_iter().skip(2).collect();
    assert_eq!(shown, order.map(|text| (text, true)));
    let mut agent = h.agent().await;
    turn_starts(&agent, "t3").await;
    turn_ends(&agent, "t3").await;
    assert_eq!(agent.does_next("t4").await, ids[3]);
    let (id, text, _) = agent.message().await;
    assert_eq!((&id, text.as_str()), (&ids[2], "Three, but better"));
    h.stop().await;
}

#[tokio::test]
async fn a_message_open_to_change_is_not_sent_until_it_is_saved_or_let_go() {
    for how in ["save", "cancel", "hang up"] {
        let mut q = Queue::behind(&["Then test it"]).await;
        q.hold(0, true).await;
        q.turn_ends().await;
        q.nothing_goes_out("sent while it was open").await;
        // The owner looks at another chat meanwhile.
        q.close_chat().await;
        q.nothing_goes_out("sent as the chat was closed").await;
        let mut wanted = "Then test it";
        match how {
            "save" => {
                wanted = "Then test it twice";
                q.edit(0, wanted).await.unwrap();
            }
            "cancel" => q.hold(0, false).await,
            _ => {
                let next = q.h.client().await;
                std::mem::replace(&mut q.a, next).hang_up().await;
            }
        }
        let (id, text, _) = q.agent.message().await;
        assert_eq!((&id, text.as_str()), (&q.ids[0], wanted), "{how}");
        q.h.stop().await;
    }
}

/// Nor is the chat let go of, which would forget that the message is open.
#[tokio::test]
async fn an_open_message_outlives_its_agent() {
    let mut q = Queue::behind(&["Then test it"]).await;
    q.hold(0, true).await;
    q.turn_ends().await;
    q.close_chat().await;
    let Queue {
        mut h,
        mut a,
        agent,
        ids,
    } = q;
    agent.exit_with(0, "").await;
    let thread_id = h.thread.id.clone();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(300);
    while tokio::time::Instant::now() < deadline {
        a.sync().await;
        h.no_new_agent();
        feresa_testing::pause(
            Duration::from_millis(20),
            "no agent may start, and a slow machine only starts one later",
        )
        .await;
    }
    let hold = QueueHoldParams {
        thread_id,
        item_id: ids[0].clone(),
        hold: false,
    };
    a.call::<QueueHold>(hold).await.unwrap();
    assert_eq!(h.agent().await.message().await.0, ids[0]);
    h.stop().await;
}

#[tokio::test]
async fn an_open_message_holds_back_only_what_is_behind_it() {
    let mut q = Queue::behind(&["Then test it", "Then ship it"]).await;
    q.hold(1, true).await;
    turn_ends(&q.agent, "t2").await;
    assert_eq!(q.agent.does_next("t3").await, q.ids[0]);
    q.nothing_goes_out("sent while it was open").await;
    let thread_id = q.thread();
    let last = q.a.send(&thread_id, "Then rest").await;
    q.nothing_goes_out("a new one went past it").await;
    q.remove(1).await.unwrap();
    assert_eq!(q.agent.message().await.0, last);
    q.h.stop().await;
}

#[tokio::test]
async fn send_now_puts_a_later_message_first_and_leaves_the_rest_waiting() {
    let mut q = Queue::behind(&["Then test it", "Then ship it"]).await;
    let thread_id = q.thread();
    let urgent = q.ids[1].clone();
    q.a.send_now(&thread_id, &urgent).await;
    assert_eq!(q.agent.given_now().await, urgent);
    assert_eq!(q.waiting().await, ["Then ship it", "Then test it"]);
    let mut again = q.h.client().await;
    assert_eq!(
        given(&again.open(&thread_id).await.items),
        std::slice::from_ref(&urgent)
    );

    // The agent has it, so it is no longer the owner's to change.
    let refusals = [
        q.edit(1, "Never mind").await,
        q.remove(1).await,
        q.place(1, None).await,
    ];
    for refused in refusals {
        let err = assert_code(refused, ErrorCode::Conflict);
        assert_eq!(err.message, "Claude already has that message.");
    }

    q.agent.takes(&urgent).await;
    turn_ends(&q.agent, "t2").await;
    assert_eq!(q.agent.message().await.0, q.ids[0]);
    q.h.stop().await;
}

#[tokio::test]
async fn a_message_sent_now_that_waits_for_the_turn_to_end_leaves_the_chat_unfinished() {
    let mut q = Queue::behind(&["Then test it"]).await;
    let thread_id = q.thread();
    let urgent = q.ids[0].clone();
    q.a.send_now(&thread_id, &urgent).await;
    assert_eq!(q.agent.given_now().await, urgent);
    q.a.events.clear();
    turn_ends(&q.agent, "t2").await;
    q.a.thread_events_until(|event| matches!(event, ThreadEvent::TurnEnded { .. }))
        .await;
    q.waiting().await;
    assert_eq!(q.a.queued::<OnThreadAlert>(), 0, "its own turn is to come");
    q.agent.takes(&urgent).await;
    turn_starts(&q.agent, "t3").await;
    turn_ends(&q.agent, "t3").await;
    let alert = q.a.event_where::<OnThreadAlert>(|_| true).await;
    assert_eq!(alert.kind, AlertKind::Finished);
    q.h.stop().await;
}

/// As a build that gave every message at once left them.
#[tokio::test]
async fn send_now_makes_way_for_a_message_the_agent_has_already() {
    let mut q = Queue::behind(&["Then test it"]).await;
    let thread_id = q.thread();
    let id = q.ids[0].clone();
    q.a.send_now(&thread_id, &id).await;
    assert_eq!(q.agent.given_now().await, id);
    q.a.send_now(&thread_id, &id).await;
    assert_eq!(q.agent.input().await, Input::SendNow { item_id: id });
    q.h.stop().await;
}

#[tokio::test]
async fn send_now_between_two_turns_sends_an_open_message_as_it_was() {
    let mut q = Queue::behind(&["Then test it"]).await;
    q.hold(0, true).await;
    q.turn_ends().await;
    let thread_id = q.thread();
    let id = q.ids[0].clone();
    q.a.send_now(&thread_id, &id).await;
    assert_eq!(q.agent.message().await.1, "Then test it");
    q.nothing_goes_out("asked to make way for nothing").await;
    q.h.stop().await;
}

#[tokio::test]
async fn retry_waits_with_a_message_that_is_open_to_change() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    let first = a.send(&thread_id, "Hello").await;
    let agent = h.agent().await;
    agent.exit_with(3, "Error: boom").await;
    a.thread_events_until(is_status(ThreadStatus::Failed)).await;
    let refused = a
        .call::<ThreadSendNow>(ThreadSendNowParams {
            thread_id: thread_id.clone(),
            item_id: first.clone(),
        })
        .await;
    let err = assert_code(refused, ErrorCode::Conflict);
    assert!(err.message.contains("Retry"), "{}", err.message);

    let hold = |hold| QueueHoldParams {
        thread_id: thread_id.clone(),
        item_id: first.clone(),
        hold,
    };
    a.call::<QueueHold>(hold(true)).await.unwrap();
    a.call::<ThreadRetry>(ThreadRetryParams {
        thread_id: thread_id.clone(),
    })
    .await
    .unwrap();
    let mut agent = h.agent().await;
    assert!(agent.alive(), "sent while it was open");
    a.call::<QueueHold>(hold(false)).await.unwrap();
    assert_eq!(agent.message().await.0, first);
    h.stop().await;
}

#[tokio::test]
async fn send_now_hands_a_queued_message_to_the_agent() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    let first = a.send(&thread_id, "Write the release notes").await;
    let mut agent = h.agent().await;
    agent.input().await;
    turn_starts(&agent, "t1").await;
    a.thread_events_until(is_status(ThreadStatus::Running))
        .await;
    let send_now = |item_id: &ItemId| ThreadSendNowParams {
        thread_id: thread_id.clone(),
        item_id: item_id.clone(),
    };

    // One that has gone out by itself is sent already.
    a.call::<ThreadSendNow>(send_now(&first)).await.unwrap();
    let unknown = send_now(&ItemId("unknown".into()));
    let err = a.call::<ThreadSendNow>(unknown).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);

    let urgent = a.send(&thread_id, "Stop, use the new version number").await;
    a.thread_events_until(is_upsert_of(&urgent)).await;
    assert!(agent.alive(), "given in the middle of the turn");
    a.call::<ThreadSendNow>(send_now(&urgent)).await.unwrap();
    let events = a.thread_events_until(is_upsert_of(&urgent)).await;
    assert!(matches!(
        &events.last().unwrap().event,
        ThreadEvent::Upsert { item } if given(std::slice::from_ref(item)) == std::slice::from_ref(&urgent)
    ));
    assert_eq!(agent.message().await.0, urgent);
    assert_eq!(
        agent.input().await,
        Input::SendNow {
            item_id: urgent.clone()
        }
    );

    // Once the agent says it has taken the message in, it is queued no longer.
    agent
        .output
        .send(Output::Taken(urgent.clone()))
        .await
        .unwrap();
    let events = a.thread_events_until(is_upsert_of(&urgent)).await;
    assert!(matches!(
        &events.last().unwrap().event,
        ThreadEvent::Upsert { item } if matches!(item.body, ItemBody::UserMessage { queued: false, .. })
    ));
    a.call::<ThreadSendNow>(send_now(&urgent)).await.unwrap();
    assert!(agent.alive(), "asked to make way for what it has read");
    h.stop().await;
}

#[tokio::test]
async fn stop_and_answers_reach_the_driver_and_a_stale_answer_is_a_conflict() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Clean the build").await;
    let mut agent = h.agent().await;
    agent.input().await;
    turn_starts(&agent, "t1").await;

    agent
        .emit(ThreadEvent::Upsert {
            item: approval("ap1", Decision::Pending),
        })
        .await;
    agent
        .emit(ThreadEvent::Status {
            status: ThreadStatus::NeedsApproval,
        })
        .await;
    a.thread_events_until(is_status(ThreadStatus::NeedsApproval))
        .await;
    let ap1 = ItemId("ap1".into());
    let params = ThreadCardsParams {
        thread_id: thread_id.clone(),
    };
    let waits = a.call::<ThreadCards>(params).await.unwrap();
    assert_eq!(waits.iter().map(|it| &it.id).collect::<Vec<_>>(), [&ap1]);
    let answer = |item_id: &ItemId| ApprovalAnswerParams {
        thread_id: thread_id.clone(),
        item_id: item_id.clone(),
        decision: Decision::Allowed,
    };
    a.call::<ApprovalAnswer>(answer(&ap1)).await.unwrap();
    assert_eq!(
        agent.input().await,
        Input::Approval {
            item_id: ap1.clone(),
            decision: Decision::Allowed,
        }
    );

    agent
        .emit(ThreadEvent::Upsert {
            item: approval("ap1", Decision::Allowed),
        })
        .await;
    agent
        .emit(ThreadEvent::Status {
            status: ThreadStatus::Running,
        })
        .await;
    a.thread_events_until(is_status(ThreadStatus::Running))
        .await;
    assert_code(
        a.call::<ApprovalAnswer>(answer(&ap1)).await,
        ErrorCode::Conflict,
    );
    assert_code(
        a.call::<ApprovalAnswer>(answer(&ItemId("no-such-item".into())))
            .await,
        ErrorCode::NotFound,
    );

    let question = Question {
        prompts: vec![QuestionPrompt {
            header: "Scope".into(),
            question: "Delete the cache too?".into(),
            multi_select: false,
            options: vec![QuestionOption {
                label: "Yes".into(),
                description: "Everything".into(),
                preview: None,
            }],
        }],
        answers: None,
        state: Decision::Pending,
    };
    agent
        .emit(ThreadEvent::Upsert {
            item: item("q1", ItemBody::Question(question)),
        })
        .await;
    let plan = ItemBody::PlanProposal {
        markdown: "1. Delete build\n".into(),
        state: Decision::Pending,
    };
    agent
        .emit(ThreadEvent::Upsert {
            item: item("p1", plan),
        })
        .await;
    let q1 = ItemId("q1".into());
    let p1 = ItemId("p1".into());
    a.thread_events_until(is_upsert_of(&p1)).await;

    assert_code(
        a.call::<ApprovalAnswer>(answer(&q1)).await,
        ErrorCode::Conflict,
    );
    a.call::<QuestionAnswer>(QuestionAnswerParams {
        thread_id: thread_id.clone(),
        item_id: q1.clone(),
        answers: vec![vec!["Yes".into()]],
    })
    .await
    .unwrap();
    assert_eq!(
        agent.input().await,
        Input::Question {
            item_id: q1,
            answers: vec![vec!["Yes".into()]],
        }
    );
    a.call::<PlanAnswer>(PlanAnswerParams {
        thread_id: thread_id.clone(),
        item_id: p1.clone(),
        approve: false,
        feedback: Some("Smaller steps".into()),
    })
    .await
    .unwrap();
    assert_eq!(
        agent.input().await,
        Input::Plan {
            item_id: p1,
            approve: false,
            feedback: Some("Smaller steps".into()),
        }
    );

    a.call::<ThreadSetModel>(ThreadSetModelParams {
        thread_id: thread_id.clone(),
        model: "sonnet".into(),
        effort: Some("high".into()),
    })
    .await
    .unwrap();
    assert_eq!(
        agent.input().await,
        Input::SetModel {
            model: "sonnet".into(),
            effort: Some("high".into()),
        }
    );
    a.call::<ThreadSetMode>(ThreadSetModeParams {
        thread_id: thread_id.clone(),
        mode: "plan".into(),
    })
    .await
    .unwrap();
    assert_eq!(
        agent.input().await,
        Input::SetMode {
            mode: "plan".into()
        }
    );
    a.call::<ThreadStop>(ThreadStopParams {
        thread_id: thread_id.clone(),
    })
    .await
    .unwrap();
    assert_eq!(agent.input().await, Input::Stop);
    h.stop().await;
}

#[tokio::test]
async fn agent_exit_mid_turn_resumes_then_fails_after_three() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Build it").await;
    let mut agent = h.agent().await;
    agent.takes_next().await;
    agent.session("s-1").await;
    turn_starts(&agent, "t1").await;
    agent
        .emit(ThreadEvent::Upsert {
            item: approval("ap1", Decision::Pending),
        })
        .await;
    let ap1 = ItemId("ap1".into());
    let mut seen = a.thread_events_until(is_upsert_of(&ap1)).await;

    // Mostly as the Claude driver reports it (the turn closed without usage); once with the
    // turn left open.
    agent.die_closing("t1").await;
    for attempt in 1..=3 {
        let events = a
            .thread_events_until(is_status(ThreadStatus::Resuming))
            .await;
        let warnings = notices(&events, NoticeKind::Resumed);
        assert_eq!(warnings.len(), 1, "attempt {attempt}: {events:?}");
        assert!(warnings[0].contains("it crashed"), "{}", warnings[0]);
        if attempt == 1 {
            let expired = events.iter().any(|event| {
                matches!(&event.event, ThreadEvent::Upsert { item }
                    if item.id == ap1 && item.body == approval("ap1", Decision::Expired).body)
            });
            assert!(expired, "{events:?}");
            let stale = a
                .call::<ApprovalAnswer>(ApprovalAnswerParams {
                    thread_id: thread_id.clone(),
                    item_id: ap1.clone(),
                    decision: Decision::Allowed,
                })
                .await;
            assert_code(stale, ErrorCode::Conflict);
        }
        let resumed = h.agent().await;
        assert_eq!(
            resumed.spec.resume.as_deref(),
            Some("s-1"),
            "attempt {attempt}"
        );
        assert!(resumed.spec.continue_interrupted, "attempt {attempt}");
        let turn = format!("t1-{attempt}");
        turn_starts(&resumed, &turn).await;
        if attempt == 2 {
            resumed.die().await;
        } else {
            resumed.die_closing(&turn).await;
        }
        seen.extend(events);
    }

    let events = a.thread_events_until(is_status(ThreadStatus::Failed)).await;
    seen.extend(events.iter().cloned());
    let mut open = false;
    for event in &seen {
        match event.event {
            ThreadEvent::TurnStarted { .. } => {
                assert!(!open, "a turn started before the last one ended: {seen:?}");
                open = true;
            }
            ThreadEvent::TurnEnded { .. } => {
                assert!(open, "a turn ended twice: {seen:?}");
                open = false;
            }
            _ => {}
        }
    }
    assert!(!open, "the cut-off turn is closed: {seen:?}");
    let notice = notices(&events, NoticeKind::Error);
    let notice = notice.first().expect("a notice says what happened");
    assert!(notice.contains("Retry"), "{notice}");
    assert!(notice.contains("it crashed"), "{notice}");
    let failed = a
        .event_where::<OnThreadChanged>(|thread| thread.status == ThreadStatus::Failed)
        .await;
    assert_eq!(failed.id, thread_id);
    h.no_new_agent();

    // Sending a new message starts over as well.
    a.send(&thread_id, "Try again").await;
    let agent = h.agent().await;
    assert_eq!(agent.spec.resume.as_deref(), Some("s-1"));
    assert!(!agent.spec.continue_interrupted);
    h.stop().await;
}

fn background(agents: u32) -> ThreadEvent {
    ThreadEvent::Meta {
        meta: ThreadMeta {
            background_agents: agents,
            ..ThreadMeta::default()
        },
    }
}

/// Claude's turn ended while agents it started in the background still work: the chat counts as
/// working until the last of them ends, and its agent is not let go meanwhile.
#[tokio::test]
async fn background_agents_keep_a_chat_working_and_its_agent_alive() {
    let mut h = Harness::with(|config| {
        config.policy.idle_timeout = Duration::from_millis(50);
        config.policy.max_idle_agents = 0;
    })
    .await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Map the folders in the background")
        .await;
    let mut agent = h.agent().await;
    agent.takes_next().await;
    turn_starts(&agent, "t1").await;
    a.event_where::<OnSessionChanged>(|session| session.status == SessionStatus::Running)
        .await;
    agent.emit(background(1)).await;
    turn_ends(&agent, "t1").await;
    a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    a.sync().await;

    // The turn is over and the thread is idle, but the session and the thread still work.
    let sessions = a
        .call::<SessionList>(SessionListParams { project_id: None })
        .await
        .unwrap();
    assert_eq!(sessions[0].status, SessionStatus::Running);
    let threads = a
        .call::<ThreadList>(ThreadListParams {
            session_id: h.session.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(threads[0].status, ThreadStatus::Idle);
    assert_eq!(threads[0].background_agents, 1);

    // Neither the idle timeout nor the limit of idle agents lets it go.
    feresa_testing::pause(
        Duration::from_millis(400),
        "the agent may not be let go in this time",
    )
    .await;
    assert!(
        agent.alive(),
        "an agent with background agents working was let go"
    );

    // The last background agent ends: the session is idle and the idle clock starts.
    agent.emit(background(0)).await;
    a.event_where::<OnSessionChanged>(|session| session.status == SessionStatus::Idle)
        .await;
    agent.dropped().await;
    h.no_new_agent();
    h.stop().await;
}

#[tokio::test]
async fn background_agents_end_with_the_agent() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Map the folders in the background")
        .await;
    let mut agent = h.agent().await;
    agent.input().await;
    turn_starts(&agent, "t1").await;
    agent.emit(background(1)).await;
    turn_ends(&agent, "t1").await;
    a.event_where::<OnSessionChanged>(|session| session.status == SessionStatus::Running)
        .await;
    agent.exit_with(0, "").await;
    a.thread_events_until(
        |e| matches!(e, ThreadEvent::Meta { meta } if meta.background_agents == 0),
    )
    .await;
    a.event_where::<OnSessionChanged>(|session| session.status == SessionStatus::Idle)
        .await;
    h.stop().await;
}

/// What ran in the background lived in the agent's process: it shows as stopped once that ends.
#[tokio::test]
async fn background_tasks_stop_with_the_agent() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Build it in the background").await;
    let mut agent = h.agent().await;
    agent.input().await;
    turn_starts(&agent, "t1").await;
    let running = |id: &str, kind: TaskKind| BackgroundTask {
        id: id.into(),
        kind,
        name: format!("Task {id}"),
        detail: None,
        by_subagent: false,
        for_good: false,
        item_id: None,
        started_ms: 1_000,
        ended: None,
    };
    let done = BackgroundTask {
        ended: Some(TaskEnd {
            outcome: TaskOutcome::Done,
            at_ms: 2_000,
        }),
        ..running("c0", TaskKind::Command)
    };
    agent
        .emit(ThreadEvent::Meta {
            meta: ThreadMeta {
                background_agents: 1,
                background_tasks: vec![
                    running("a1", TaskKind::Agent),
                    running("c1", TaskKind::Command),
                    done.clone(),
                ],
                ..ThreadMeta::default()
            },
        })
        .await;
    turn_ends(&agent, "t1").await;
    agent.exit_with(0, "").await;
    let stopped = |meta: &ThreadMeta| {
        !meta.background_tasks.is_empty() && meta.background_tasks.iter().all(|t| t.ended.is_some())
    };
    let events = a
        .thread_events_until(|e| matches!(e, ThreadEvent::Meta { meta } if stopped(meta)))
        .await;
    let Some(ThreadEvent::Meta { meta }) = events.last().map(|e| &e.event) else {
        panic!("{events:?}");
    };
    assert_eq!(meta.background_agents, 0);
    let ends: Vec<(&str, Option<TaskOutcome>)> = meta
        .background_tasks
        .iter()
        .map(|t| (t.id.as_str(), t.ended.map(|e| e.outcome)))
        .collect();
    assert_eq!(
        ends,
        [
            ("a1", Some(TaskOutcome::Stopped)),
            ("c1", Some(TaskOutcome::Stopped)),
            ("c0", Some(TaskOutcome::Done)),
        ]
    );
    assert_eq!(meta.background_tasks[2], done);
    h.stop().await;
}

fn builds(ended: Option<TaskOutcome>) -> ThreadEvent {
    runs_in_background("cargo bench", ended)
}

fn runs_in_background(command: &str, ended: Option<TaskOutcome>) -> ThreadEvent {
    let task = BackgroundTask {
        id: "c1".into(),
        kind: TaskKind::Command,
        name: "Measure the pages".into(),
        detail: Some(command.into()),
        by_subagent: false,
        for_good: false,
        item_id: None,
        started_ms: 1_000,
        ended: ended.map(|outcome| TaskEnd {
            outcome,
            at_ms: 2_000,
        }),
    };
    ThreadEvent::Meta {
        meta: ThreadMeta {
            background_tasks: vec![task],
            ..ThreadMeta::default()
        },
    }
}

/// A chat whose turn has ended while a command of it still runs.
async fn waits_for_a_command(h: &mut Harness, a: &mut Client) -> Agent {
    rests_with(h, a, builds(None)).await
}

async fn rests_with(h: &mut Harness, a: &mut Client, running: ThreadEvent) -> Agent {
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Measure it in the background").await;
    let mut agent = h.agent().await;
    agent.session("s1").await;
    agent.takes_next().await;
    turn_starts(&agent, "t1").await;
    agent.emit(running).await;
    turn_ends(&agent, "t1").await;
    a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    agent
}

fn serves() -> ThreadEvent {
    runs_in_background("npm run dev", None)
}

fn now_ms() -> i64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    i64::try_from(since.unwrap().as_millis()).unwrap()
}

fn wakes_in(ms: i64) -> ThreadEvent {
    let wake_up = WakeUp {
        id: "w1".into(),
        prompt: "Look at the build".into(),
        at_ms: now_ms() + ms,
        repeats: false,
    };
    ThreadEvent::Meta {
        meta: ThreadMeta {
            wake_ups: vec![wake_up],
            ..ThreadMeta::default()
        },
    }
}

async fn session_status(a: &mut Client) -> SessionStatus {
    a.sync().await;
    let listed = a.call::<SessionList>(SessionListParams { project_id: None });
    listed.await.unwrap()[0].status
}

/// Nothing waits for the end of a server, which has none.
#[tokio::test]
async fn a_chat_works_while_it_waits_for_a_command_but_not_for_a_server() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let agent = waits_for_a_command(&mut h, &mut a).await;
    assert_eq!(session_status(&mut a).await, SessionStatus::Running);
    let session_id = h.session.id.clone();
    let listed = a.call::<ThreadList>(ThreadListParams { session_id });
    let thread = listed.await.unwrap().remove(0);
    assert_eq!(
        (thread.background_agents, thread.background_commands),
        (1, 1)
    );
    assert_eq!(thread.agents_at_work(), 0);
    let waiting = thread.waiting.unwrap();
    assert_eq!(waiting.what.as_deref(), Some("Measure the pages"));

    agent.emit(builds(Some(TaskOutcome::Done))).await;
    a.event_where::<OnSessionChanged>(|session| {
        session.status == SessionStatus::Idle && session.waiting.is_none()
    })
    .await;

    agent.emit(serves()).await;
    let events = a.thread_events_until(
        |e| matches!(e, ThreadEvent::Meta { meta } if meta.background_tasks[0].ended.is_none()),
    );
    let events = events.await;
    let Some(ThreadEvent::Meta { meta }) = events.last().map(|it| &it.event) else {
        unreachable!()
    };
    assert!(meta.background_tasks[0].for_good);
    assert_eq!(session_status(&mut a).await, SessionStatus::Idle);
    h.stop().await;
}

#[tokio::test]
async fn a_background_command_keeps_its_agent_until_it_has_ended() {
    let mut h = Harness::with(|config| {
        config.policy.idle_timeout = Duration::from_millis(50);
        config.policy.max_idle_agents = 0;
    })
    .await;
    let mut a = h.client().await;
    let mut agent = waits_for_a_command(&mut h, &mut a).await;
    feresa_testing::pause(
        Duration::from_millis(400),
        "the agent may not be let go in this time",
    )
    .await;
    assert!(agent.alive(), "an agent with a command running was let go");

    agent.emit(builds(Some(TaskOutcome::Done))).await;
    agent.dropped().await;
    h.no_new_agent();
    h.stop().await;
}

#[tokio::test]
async fn an_archived_sessions_server_ends_with_its_agent_and_wakes_nobody() {
    ends_with_its_agent_once(|db, id| {
        feresa_core::store::sessions::update(db, id, None, None, Some(true))
    })
    .await;
}

#[tokio::test]
async fn so_does_that_of_a_session_that_is_safe_to_remove() {
    ends_with_its_agent_once(|db, id| {
        feresa_core::store::sessions::set_safe_to_remove(db, id, true)
    })
    .await;
}

async fn ends_with_its_agent_once(
    done_with: fn(&rusqlite::Connection, &SessionId) -> anyhow::Result<Option<Session>>,
) {
    let mut h =
        Harness::with(|config| config.policy.idle_timeout = Duration::from_millis(50)).await;
    let mut a = h.client().await;
    let mut agent = rests_with(&mut h, &mut a, serves()).await;
    feresa_testing::pause(
        Duration::from_millis(400),
        "the agent may not be let go in this time",
    )
    .await;
    assert!(agent.alive(), "let go while the session was still wanted");
    let id = h.thread.session_id.clone();
    let core = h.running.as_ref().unwrap().core.clone();
    core.commit(move |db, out| {
        out.broadcast::<OnSessionChanged>(&done_with(db, &id)?.unwrap());
        Ok(())
    })
    .await
    .unwrap();
    agent.dropped().await;
    a.sync().await;
    h.no_new_agent();
    h.stop().await;
}

/// Nothing it waits for may be lost, also once the owner is done with the session.
#[tokio::test]
async fn a_chat_that_waits_is_closed_by_no_limit() {
    for waits in [builds(None), background(1), wakes_in(60 * 60 * 1000)] {
        let mut h = Harness::with(|config| {
            config.policy.idle_timeout = Duration::from_millis(50);
            config.policy.background_timeout = Duration::from_millis(50);
            config.policy.max_idle_agents = 0;
            config.policy.max_tape_bytes = 1;
        })
        .await;
        let mut a = h.client().await;
        let mut agent = rests_with(&mut h, &mut a, waits.clone()).await;
        let id = h.thread.session_id.clone();
        let core = h.running.as_ref().unwrap().core.clone();
        core.commit(move |db, out| {
            let done = feresa_core::store::sessions::update(db, &id, None, None, Some(true))?;
            out.broadcast::<OnSessionChanged>(&done.unwrap());
            Ok(())
        })
        .await
        .unwrap();
        feresa_testing::pause(
            Duration::from_millis(400),
            "the agent may not be let go in this time",
        )
        .await;
        assert!(agent.alive(), "let go while it waited: {waits:?}");
        assert_eq!(session_status(&mut a).await, SessionStatus::Running);
        h.stop().await;
    }
}

#[tokio::test]
async fn a_wake_up_that_does_not_come_is_given_up() {
    let mut h = Harness::with(|config| config.policy.wake_up_grace = Duration::from_secs(5)).await;
    let mut a = h.client().await;
    let agent = rests_with(&mut h, &mut a, background(0)).await;
    agent.emit(wakes_in(0)).await;
    let given_up = |session: &Session| session.status == SessionStatus::Idle;
    a.event_where::<OnSessionChanged>(|it| {
        it.status == SessionStatus::Running
            && it.waiting.as_ref().is_some_and(|it| it.until_ms.is_some())
    })
    .await;
    a.event_where::<OnSessionChanged>(given_up).await;
    h.stop().await;
}

#[tokio::test]
async fn a_chat_is_told_of_a_wake_up_that_was_lost_with_its_agent() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let agent = rests_with(&mut h, &mut a, wakes_in(60 * 60 * 1000)).await;
    agent.exit_with(1, "").await;
    let told = h.agent().await.message().await.1;
    assert!(told.contains("to: Look at the build"), "{told}");
    h.stop().await;
}

#[tokio::test]
async fn a_chat_is_told_at_once_of_a_command_that_ended_with_its_agent() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let agent = waits_for_a_command(&mut h, &mut a).await;
    agent.exit_with(1, "out of memory").await;

    let mut next = h.agent().await;
    assert_eq!(next.spec.resume.as_deref(), Some("s1"));
    let told = next.message().await.1;
    assert!(told.contains("- Measure the pages"), "{told}");
    assert!(told.contains("out of memory"), "{told}");
    h.stop().await;
}

#[tokio::test]
async fn a_chat_whose_commands_keep_being_cut_off_waits_for_the_owner() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let mut agent = waits_for_a_command(&mut h, &mut a).await;
    for turn in ["t2", "t3", "t4"] {
        agent.exit_with(1, "").await;
        agent = h.agent().await;
        agent.takes_next().await;
        turn_starts(&agent, turn).await;
        agent.emit(builds(None)).await;
        turn_ends(&agent, turn).await;
        a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    }
    agent.exit_with(1, "").await;
    let events = a.thread_events_until(is_notice).await;
    let said = notices(&events, NoticeKind::Error);
    assert!(said[0].contains("Measure the pages"), "{said:?}");
    a.sync().await;
    h.no_new_agent();
    h.stop().await;
}

/// A command that takes the whole PC down each time ends after the same number of tries.
#[tokio::test]
async fn starts_of_feresa_do_not_begin_the_count_of_cut_off_commands_anew() {
    let mut h = harness().await;
    let thread_id = h.thread.id.clone();
    let mut a = h.client().await;
    let mut agent = waits_for_a_command(&mut h, &mut a).await;
    for turn in ["t2", "t3", "t4"] {
        h.restart().await;
        agent = h.agent().await;
        a = h.client().await;
        a.open(&thread_id).await;
        agent.takes_next().await;
        turn_starts(&agent, turn).await;
        agent.emit(builds(None)).await;
        turn_ends(&agent, turn).await;
        a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    }
    drop(agent);
    h.restart().await;
    a = h.client().await;
    let gave_up = |items: &[Item]| {
        items.iter().any(|item| {
            matches!(&item.body, ItemBody::Notice { kind: NoticeKind::Error, text, .. }
                if text.contains("Measure the pages"))
        })
    };
    let chat = a.open(&thread_id).await;
    if !gave_up(&chat.items) {
        let events = a.thread_events_until(is_notice).await;
        let said = notices(&events, NoticeKind::Error);
        assert!(said[0].contains("Measure the pages"), "{said:?}");
    }
    h.no_new_agent();

    a.send(&thread_id, "Measure it once more").await;
    agent = h.agent().await;
    agent.takes_next().await;
    turn_starts(&agent, "t5").await;
    agent.emit(builds(None)).await;
    turn_ends(&agent, "t5").await;
    a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    agent.exit_with(1, "").await;
    let told = h.agent().await.message().await.1;
    assert!(told.contains("- Measure the pages"), "{told}");
    h.stop().await;
}

#[tokio::test]
async fn a_chat_let_go_with_a_server_running_is_told_so() {
    let mut h =
        Harness::with(|config| config.policy.background_timeout = Duration::from_millis(50)).await;
    let mut a = h.client().await;
    let mut agent = rests_with(&mut h, &mut a, serves()).await;
    assert_eq!(agent.input().await, Input::Kill);
    agent.exit_with(0, "").await;

    let told = h.agent().await.message().await.1;
    assert!(told.contains("- Measure the pages"), "{told}");
    h.stop().await;
}

#[tokio::test]
async fn stop_task_reaches_the_driver_only_for_a_running_task() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Map the code in the background").await;
    let mut agent = h.agent().await;
    agent.input().await;
    turn_starts(&agent, "t1").await;
    let agent_task = BackgroundTask {
        id: "a1".into(),
        kind: TaskKind::Agent,
        name: "Map the code".into(),
        detail: None,
        by_subagent: false,
        for_good: false,
        item_id: None,
        started_ms: 1_000,
        ended: None,
    };
    let finished = BackgroundTask {
        id: "c1".into(),
        kind: TaskKind::Command,
        ended: Some(TaskEnd {
            outcome: TaskOutcome::Done,
            at_ms: 2_000,
        }),
        ..agent_task.clone()
    };
    agent
        .emit(ThreadEvent::Meta {
            meta: ThreadMeta {
                background_agents: 1,
                background_tasks: vec![agent_task, finished],
                ..ThreadMeta::default()
            },
        })
        .await;
    a.thread_events_until(
        |e| matches!(e, ThreadEvent::Meta { meta } if meta.background_tasks.len() == 2),
    )
    .await;
    let stop_task = |task_id: &str| ThreadStopTaskParams {
        thread_id: thread_id.clone(),
        task_id: task_id.into(),
    };

    a.call::<ThreadStopTask>(stop_task("a1")).await.unwrap();
    assert_eq!(
        agent.input().await,
        Input::StopTask {
            task_id: "a1".into()
        }
    );
    for task_id in ["c1", "gone"] {
        let err = a
            .call::<ThreadStopTask>(stop_task(task_id))
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::Conflict, "{task_id}");
    }
    h.stop().await;
}

#[tokio::test]
async fn idle_agents_are_dropped_by_time_and_by_count() {
    // Long enough that the two newest agents are surely still warm when the oldest goes, on a
    // slow machine too.
    let mut h = Harness::with(|config| {
        config.policy.idle_timeout = Duration::from_secs(4);
        config.policy.max_idle_agents = 2;
    })
    .await;
    let mut a = h.client().await;

    let busy = h.thread.id.clone();
    a.send(&busy, "Take your time").await;
    let mut busy_agent = h.agent().await;
    busy_agent.input().await;
    turn_starts(&busy_agent, "t1").await;

    let mut idle = Vec::new();
    for _ in 0..3 {
        let thread = h.new_thread(&mut a, AgentKind::Claude).await;
        a.call::<ThreadPrewarm>(ThreadPrewarmParams {
            thread_id: thread.id,
        })
        .await
        .unwrap();
        idle.push(h.agent().await);
    }
    // A third idle agent is one too many: the one idle longest goes.
    idle[0].dropped().await;
    assert!(idle[1].alive() && idle[2].alive());
    // The others go once they have been idle too long.
    idle[1].dropped().await;
    idle[2].dropped().await;
    assert!(busy_agent.alive(), "a running agent is never dropped");
    h.no_new_agent();
    h.stop().await;
}

#[tokio::test]
async fn prewarm_starts_the_agent_quietly_for_the_next_message() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.sync().await;
    let changed = a.queued::<OnThreadChanged>();
    a.call::<ThreadPrewarm>(ThreadPrewarmParams {
        thread_id: thread_id.clone(),
    })
    .await
    .unwrap();
    let mut agent = h.agent().await;
    assert!(!agent.spec.continue_interrupted);
    a.sync().await;
    assert_eq!(a.queued::<OnThreadEvent>(), 0, "the status never moved");
    assert_eq!(a.queued::<OnThreadChanged>(), changed);

    a.send(&thread_id, "Hello").await;
    assert!(matches!(agent.input().await, Input::Send { .. }));
    h.no_new_agent();
    h.stop().await;
}

#[tokio::test]
async fn first_message_names_the_thread_and_session() {
    let h = harness().await;
    let mut a = h.client().await;
    let first = "Fix the flaky login test on Windows: it fails one run in five on CI";
    let title: String = first.chars().take(60).collect();
    a.send(&h.thread.id, first).await;
    let named = a
        .event_where::<OnThreadChanged>(|thread| thread.title != "New chat")
        .await;
    assert_eq!(named.title, title);
    let session = a
        .event_where::<OnSessionChanged>(|session| session.title != "New session")
        .await;
    assert_eq!(session.title, title);

    let other = h.new_thread(&mut a, AgentKind::Claude).await;
    a.send(&other.id, "Second chat").await;
    a.event_where::<OnThreadChanged>(|thread| {
        thread.id == other.id && thread.title == "Second chat"
    })
    .await;
    a.send(&h.thread.id, "Another message").await;
    a.sync().await;
    let threads = a
        .call::<ThreadList>(ThreadListParams {
            session_id: h.session.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(threads[0].title, title, "later messages keep the name");
    let sessions = a
        .call::<SessionList>(SessionListParams { project_id: None })
        .await
        .unwrap();
    assert_eq!(sessions[0].title, title, "the session keeps its first name");
    h.stop().await;
}

/// The sidebar orders sessions and says how long ago each was active by `updated_ms`.
#[tokio::test]
async fn a_turn_starting_or_ending_is_activity_in_its_session() {
    let mut h = harness().await;
    let mut a = h.client().await;
    a.send(&h.thread.id, "Take your time").await;
    let mut first = h.agent().await;
    first.input().await;
    turn_starts(&first, "t1").await;
    let running = a
        .event_where::<OnSessionChanged>(|session| session.status == SessionStatus::Running)
        .await;

    // The session is running already, so only the activity can change it.
    let other = h.new_thread(&mut a, AgentKind::Claude).await;
    feresa_testing::pause(
        Duration::from_millis(5),
        "the next change gets a later millisecond",
    )
    .await;
    a.send(&other.id, "And this").await;
    let started = a
        .event_where::<OnSessionChanged>(|session| session.updated_ms > running.updated_ms)
        .await;
    assert_eq!(started.status, SessionStatus::Running);
    let mut second = h.agent().await;
    second.input().await;
    feresa_testing::pause(
        Duration::from_millis(5),
        "the next change gets a later millisecond",
    )
    .await;
    answer(&second, "t1", "Done").await;
    let ended = a
        .event_where::<OnSessionChanged>(|session| session.updated_ms > started.updated_ms)
        .await;
    assert_eq!(ended.status, SessionStatus::Running);
    h.stop().await;
}

/// Runs git in `folder` with no global or system config, so the owner's settings do not matter.
fn git(folder: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(folder)
        .env(
            "GIT_CONFIG_GLOBAL",
            folder.join("..").join("empty.gitconfig"),
        )
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn a_branch_switched_in_the_terminal_shows_after_the_next_turn() {
    let mut h = harness().await;
    let folder = PathBuf::from(&h.session.workdir);
    git(&folder, &["-c", "init.defaultBranch=main", "init", "-q"]);
    let mut a = h.client().await;
    a.send(&h.thread.id, "Start").await;
    let mut agent = h.agent().await;
    agent.takes_next().await;
    answer(&agent, "t1", "Done").await;
    a.event_where::<OnSessionChanged>(|session| session.branch.as_deref() == Some("main"))
        .await;

    git(&folder, &["checkout", "-q", "-b", "feature/login"]);
    a.send(&h.thread.id, "Again").await;
    agent.input().await;
    answer(&agent, "t2", "Done").await;
    let switched = a
        .event_where::<OnSessionChanged>(|session| {
            session
                .branch
                .as_ref()
                .is_some_and(|branch| branch != "main")
        })
        .await;
    assert_eq!(switched.branch.as_deref(), Some("feature/login"));
    h.stop().await;
}

#[tokio::test]
async fn a_finished_turn_alerts_and_marks_the_chat_unread() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Long job").await;
    let mut agent = h.agent().await;
    agent.takes_next().await;
    let long = "x".repeat(200);
    answer(
        &agent,
        "t1",
        &format!(
            "{long}
Second line"
        ),
    )
    .await;

    let alert = a.event_where::<OnThreadAlert>(|_| true).await;
    assert_eq!(alert.thread_id, thread_id);
    assert_eq!(alert.session_id, h.session.id);
    assert_eq!(alert.kind, AlertKind::Finished);
    assert_eq!(alert.item_id, None);
    assert_eq!(alert.text, "x".repeat(120));
    let unread = a
        .event_where::<OnThreadChanged>(|thread| thread.unread)
        .await;
    assert_eq!(unread.id, thread_id);

    a.sync().await;
    a.events.clear();
    let snapshot = a.open(&thread_id).await;
    assert!(!snapshot.thread.unread);
    h.stop().await;
}

#[tokio::test]
async fn a_stopped_turn_does_not_alert() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Long job").await;
    let mut agent = h.agent().await;
    agent.input().await;
    turn_starts(&agent, "t1").await;
    agent
        .emit(ThreadEvent::Upsert {
            item: text("t1-answer", "Half an answer", false),
        })
        .await;
    agent
        .emit(ThreadEvent::TurnEnded {
            turn_id: TurnId("t1".into()),
            outcome: TurnOutcome::Stopped,
            usage: Some(usage()),
        })
        .await;
    agent
        .emit(ThreadEvent::Status {
            status: ThreadStatus::Idle,
        })
        .await;
    a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    a.sync().await;
    assert_eq!(a.queued::<OnThreadAlert>(), 0);
    assert!(
        !a.events.iter().any(
            |(name, data)| name == OnThreadChanged::NAME && data["unread"] == Value::Bool(true)
        ),
        "a stopped turn is not unread"
    );
    h.stop().await;
}

#[tokio::test]
async fn an_approval_alert_carries_the_item_id() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Clean the build").await;
    let mut agent = h.agent().await;
    agent.input().await;
    turn_starts(&agent, "t1").await;
    agent
        .emit(ThreadEvent::Upsert {
            item: approval("ap1", Decision::Pending),
        })
        .await;

    let alert = a.event_where::<OnThreadAlert>(|_| true).await;
    assert_eq!(alert.kind, AlertKind::Approval);
    assert_eq!(alert.item_id, Some(ItemId("ap1".into())));
    assert_eq!(alert.text, "Wants to rm -rf build");
    a.event_where::<OnThreadChanged>(|thread| thread.unread)
        .await;

    // The same card again, answered, is no new alert.
    agent
        .emit(ThreadEvent::Upsert {
            item: approval("ap1", Decision::Allowed),
        })
        .await;
    a.thread_events_until(|event| {
        matches!(event, ThreadEvent::Upsert { item } if item.body == approval("ap1", Decision::Allowed).body)
    })
    .await;
    a.sync().await;
    assert_eq!(a.queued::<OnThreadAlert>(), 0);
    h.stop().await;
}

#[tokio::test]
async fn a_session_is_unread_while_any_of_its_chats_is() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    let session_id = h.session.id.clone();
    a.send(&thread_id, "Long job").await;
    let mut agent = h.agent().await;
    agent.takes_next().await;
    answer(&agent, "t1", "Done").await;
    let unread = a
        .event_where::<OnSessionChanged>(|session| session.unread)
        .await;
    assert_eq!(unread.id, session_id);
    let listed = a
        .call::<SessionList>(SessionListParams { project_id: None })
        .await
        .unwrap();
    assert!(listed.iter().any(|s| s.id == session_id && s.unread));

    a.call::<ThreadMarkRead>(ThreadMarkReadParams {
        thread_id: thread_id.clone(),
    })
    .await
    .unwrap();
    let read = a
        .event_where::<OnSessionChanged>(|session| !session.unread)
        .await;
    assert_eq!(read.id, session_id);
    h.stop().await;
}

#[tokio::test]
async fn mark_read_clears_unread() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.send(&thread_id, "Long job").await;
    let mut agent = h.agent().await;
    agent.takes_next().await;
    answer(&agent, "t1", "Done").await;
    a.event_where::<OnThreadChanged>(|thread| thread.unread)
        .await;

    a.call::<ThreadMarkRead>(ThreadMarkReadParams {
        thread_id: thread_id.clone(),
    })
    .await
    .unwrap();
    let read = a
        .event_where::<OnThreadChanged>(|thread| !thread.unread)
        .await;
    assert_eq!(read.id, thread_id);
    let listed = a
        .call::<ThreadList>(ThreadListParams {
            session_id: h.session.id.clone(),
        })
        .await
        .unwrap();
    assert!(!listed.iter().any(|thread| thread.unread));

    let missing = a
        .call::<ThreadMarkRead>(ThreadMarkReadParams {
            thread_id: ThreadId("no-such-chat".into()),
        })
        .await;
    assert_code(missing, ErrorCode::NotFound);
    h.stop().await;
}

#[tokio::test]
async fn writing_back_reads_what_was_said_before() {
    let h = harness().await;
    let mut a = h.client().await;
    let mut b = h.client().await;
    let thread_id = h.thread.id.clone();
    let begun = h.thread.read.clone().unwrap();
    a.call::<ThreadRead>(ThreadReadParams {
        thread_id: thread_id.clone(),
        read: ReadMark {
            to_ms: begun.to_ms,
            after: vec![ItemId("late".into())],
        },
    })
    .await
    .unwrap();
    a.send(&thread_id, "And now?").await;
    let thread = b
        .event_where::<OnThreadChanged>(|thread| {
            thread
                .read
                .as_ref()
                .is_some_and(|read| read.after.is_empty())
        })
        .await;
    assert!(thread.read.unwrap().to_ms > begun.to_ms);
    h.stop().await;
}

#[tokio::test]
async fn an_answer_still_being_written_as_the_owner_writes_is_not_read() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Long job").await;
    let mut agent = h.agent().await;
    agent.takes_next().await;
    let at_ms = h.thread.read.clone().unwrap().to_ms + 60_000;
    let item = Item {
        id: ItemId("half".into()),
        turn_id: Some(TurnId("t1".into())),
        parent_id: None,
        at_ms,
        body: ItemBody::AssistantText {
            text: "So far".into(),
            streaming: true,
        },
    };
    agent.emit(ThreadEvent::Upsert { item }).await;
    a.thread_events_until(
        |event| matches!(event, ThreadEvent::Upsert { item } if item.id.0 == "half"),
    )
    .await;
    a.send(&thread_id, "And this too").await;
    let read = a
        .event_where::<OnThreadChanged>(|thread| {
            thread
                .read
                .as_ref()
                .is_some_and(|read| read.to_ms >= at_ms - 1)
        })
        .await;
    assert_eq!(read.read.unwrap().to_ms, at_ms - 1);
    h.stop().await;
}

#[tokio::test]
async fn what_was_read_is_only_added_to() {
    let h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    let begun = h.thread.read.clone().unwrap();
    assert!(begun.after.is_empty() && begun.to_ms > 0);
    let id = |id: &str| ItemId(id.into());
    let mark = |ahead: i64, after: &[&str]| ReadMark {
        to_ms: begun.to_ms + ahead,
        after: after.iter().map(|it| id(it)).collect(),
    };
    for (read, stands) in [
        (mark(0, &["late"]), mark(0, &["late"])),
        (mark(-5, &["later", "late"]), mark(0, &["late", "later"])),
        (mark(9, &["later"]), mark(9, &["later"])),
        (mark(3, &[]), mark(9, &["later"])),
    ] {
        a.call::<ThreadRead>(ThreadReadParams {
            thread_id: thread_id.clone(),
            read,
        })
        .await
        .unwrap();
        let listed = a
            .call::<ThreadList>(ThreadListParams {
                session_id: h.session.id.clone(),
            })
            .await
            .unwrap();
        assert_eq!(listed[0].read, Some(stands));
    }
    a.event_where::<OnThreadChanged>(|thread| thread.read == Some(mark(9, &["later"])))
        .await;

    let missing = a
        .call::<ThreadRead>(ThreadReadParams {
            thread_id: ThreadId("no-such-chat".into()),
            read: ReadMark::default(),
        })
        .await;
    assert_code(missing, ErrorCode::NotFound);
    h.stop().await;
}

#[tokio::test]
async fn files_search_matches_and_honours_gitignore() {
    let h = harness().await;
    let mut a = h.client().await;
    let root = PathBuf::from(&h.session.workdir);
    for (path, contents) in [
        (".gitignore", "target/\n*.log\n"),
        ("src/main.rs", "fn main() {}"),
        ("src/domain/manifest.txt", ""),
        ("notes/Main Ideas.md", ""),
        ("README.md", ""),
        ("target/debug/main.exe", ""),
        ("main.log", ""),
    ] {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }
    let mut search = async |query: &str, limit: u32| {
        a.call::<FileSearch>(FileSearchParams {
            session_id: h.session.id.clone(),
            query: query.into(),
            limit,
            works_in: false,
        })
        .await
    };

    let found = search("main", 10).await.unwrap();
    assert_eq!(found[0], "src/main.rs", "{found:?}");
    assert!(
        found.contains(&"notes/Main Ideas.md".to_string()),
        "{found:?}"
    );
    assert!(
        found.contains(&"src/domain/manifest.txt".to_string()),
        "{found:?}"
    );
    assert!(
        !found
            .iter()
            .any(|path| path.starts_with("target/") || path.ends_with(".log")),
        "{found:?}"
    );
    assert!(!found.contains(&"README.md".to_string()));
    assert_eq!(search("MAIN", 1).await.unwrap(), ["src/main.rs"]);
    assert_eq!(search("smr", 10).await.unwrap(), ["src/main.rs"]);
    assert!(search("zzz", 10).await.unwrap().is_empty());
    let missing = a
        .call::<FileSearch>(FileSearchParams {
            session_id: SessionId("no-such-session".into()),
            query: "main".into(),
            limit: 10,
            works_in: false,
        })
        .await;
    assert_code(missing, ErrorCode::NotFound);
    h.stop().await;
}

#[tokio::test]
async fn files_exist_answers_exactly_even_for_ignored_files() {
    let h = harness().await;
    let mut a = h.client().await;
    let root = PathBuf::from(&h.session.workdir);
    for (path, contents) in [
        (".gitignore", ".env\n"),
        (".env", "SECRET=1"),
        ("src/main.rs", "fn main() {}"),
    ] {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }
    std::fs::write(root.with_file_name("outside.txt"), "").unwrap();
    let absolute = root.join("src/main.rs").to_string_lossy().into_owned();

    let paths = [
        ".env",
        "src/main.rs",
        "SRC\\Main.rs",
        "src",
        "src/mai",
        "missing.txt",
        "../outside.txt",
        absolute.as_str(),
    ];
    let found = a
        .call::<FilesExist>(FilesExistParams {
            session_id: h.session.id.clone(),
            paths: paths.iter().map(|p| p.to_string()).collect(),
        })
        .await
        .unwrap();
    // Windows' file system ignores case, so `SRC\Main.rs` is the same file.
    assert_eq!(found, [true, true, true, true, false, false, false, false]);
    let missing = a
        .call::<FilesExist>(FilesExistParams {
            session_id: SessionId("no-such-session".into()),
            paths: vec!["src/main.rs".into()],
        })
        .await;
    assert_code(missing, ErrorCode::NotFound);
    h.stop().await;
}

#[tokio::test]
async fn image_round_trip() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];
    let image = ImageInput {
        media_type: "image/png".into(),
        data_base64: BASE64.encode(png),
    };
    let sent = a
        .call::<ThreadSend>(ThreadSendParams {
            thread_id: thread_id.clone(),
            text: "What is this?".into(),
            images: vec![image.clone()],
            mentions: vec!["src/main.rs".into()],
            attachments: vec![],
        })
        .await
        .unwrap()
        .item_id;
    let mut agent = h.agent().await;
    assert_eq!(
        agent.message().await,
        (sent.clone(), "What is this?".into(), vec![image.clone()])
    );
    let events = a.thread_events_until(is_upsert_of(&sent)).await;
    let refs = match &events.last().unwrap().event {
        ThreadEvent::Upsert { item } => match &item.body {
            ItemBody::UserMessage {
                images, mentions, ..
            } => {
                assert_eq!(mentions, &["src/main.rs"]);
                images.clone()
            }
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    };
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].media_type, "image/png");
    let stored = h
        .dir
        .path()
        .join("images")
        .join(&thread_id.0)
        .join(&refs[0].id);
    assert_eq!(std::fs::read(stored).unwrap(), png);
    let fetched = a
        .call::<ImageGet>(ImageGetParams {
            thread_id: thread_id.clone(),
            image_id: refs[0].id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(fetched, image);

    let get = |image_id: &str| ImageGetParams {
        thread_id: thread_id.clone(),
        image_id: image_id.into(),
    };
    assert_code(
        a.call::<ImageGet>(get("../../feresa.db")).await,
        ErrorCode::BadRequest,
    );
    assert_code(
        a.call::<ImageGet>(get("0198f00d-0000-7000-8000-000000000000.png"))
            .await,
        ErrorCode::NotFound,
    );
    let tiff = a
        .call::<ThreadSend>(ThreadSendParams {
            thread_id: thread_id.clone(),
            text: "And this?".into(),
            images: vec![ImageInput {
                media_type: "image/tiff".into(),
                data_base64: BASE64.encode([1, 2, 3]),
            }],
            mentions: vec![],
            attachments: vec![],
        })
        .await;
    assert_code(tiff, ErrorCode::BadRequest);
    h.stop().await;
}

#[tokio::test]
async fn attached_files_stay_on_the_message_and_claude_gets_the_text() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    let text = "Read these\n\n@\"C:\\My Files\\slip (2).pdf\" @docs";
    let attachments = vec![
        FileAttachment {
            path: "C:\\My Files\\slip (2).pdf".into(),
            folder: false,
        },
        FileAttachment {
            path: "docs".into(),
            folder: true,
        },
    ];
    let sent = a
        .call::<ThreadSend>(ThreadSendParams {
            thread_id: thread_id.clone(),
            text: text.into(),
            images: vec![],
            mentions: vec!["C:\\My Files\\slip (2).pdf".into(), "docs".into()],
            attachments: attachments.clone(),
        })
        .await
        .unwrap()
        .item_id;
    let mut agent = h.agent().await;
    assert_eq!(agent.message().await, (sent.clone(), text.into(), vec![]));
    a.thread_events_until(is_upsert_of(&sent)).await;
    // The name comes from what was typed, not from the paths after it.
    let named = a
        .event_where::<OnThreadChanged>(|thread| thread.title != "New chat")
        .await;
    assert_eq!(named.title, "Read these");
    drop(a);

    h.restart().await;
    let mut a = h.client().await;
    let snapshot = a.open(&thread_id).await;
    let kept = snapshot.items.iter().find(|item| item.id == sent).unwrap();
    match &kept.body {
        ItemBody::UserMessage {
            text: kept_text,
            attachments: kept_attachments,
            ..
        } => {
            assert_eq!(kept_text, text);
            assert_eq!(kept_attachments, &attachments);
        }
        other => panic!("{other:?}"),
    }
    h.stop().await;
}

#[tokio::test]
async fn no_driver_is_agent_missing() {
    let h = Harness::with(|config| config.drivers = Drivers::default()).await;
    let mut a = h.client().await;
    let sent = a
        .call::<ThreadSend>(ThreadSendParams {
            thread_id: h.thread.id.clone(),
            text: "Hello?".into(),
            images: vec![],
            mentions: vec![],
            attachments: vec![],
        })
        .await;
    let err = assert_code(sent, ErrorCode::AgentMissing);
    assert!(err.message.contains("Claude Code"), "{}", err.message);
    let prewarm = a
        .call::<ThreadPrewarm>(ThreadPrewarmParams {
            thread_id: h.thread.id.clone(),
        })
        .await;
    assert_code(prewarm, ErrorCode::AgentMissing);
    let snapshot = a.open(&h.thread.id).await;
    assert!(snapshot.items.is_empty(), "nothing was sent");
    assert_eq!(snapshot.thread.status, ThreadStatus::Idle);
    h.stop().await;

    // A core with a Claude driver has none for Codex.
    let h = harness().await;
    let mut a = h.client().await;
    let codex = h.new_thread(&mut a, AgentKind::Codex).await;
    let sent = a
        .call::<ThreadSend>(ThreadSendParams {
            thread_id: codex.id,
            text: "Hello?".into(),
            images: vec![],
            mentions: vec![],
            attachments: vec![],
        })
        .await;
    assert_code(sent, ErrorCode::AgentMissing);
    h.stop().await;
}

/// A chat view that unmounts and mounts again sends both at once on one socket; the open must
/// win, or the view silently stops streaming.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn close_then_open_on_one_connection_apply_in_order() {
    const ROUNDS: usize = 150;
    let mut h = harness().await;
    let mut a = h.client().await;
    let mut b = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    for round in 0..ROUNDS {
        a.fire::<ThreadClose>(ThreadCloseParams {
            thread_id: thread_id.clone(),
        })
        .await;
        a.fire::<ThreadOpen>(ThreadOpenParams {
            thread_id: thread_id.clone(),
            tail: None,
        })
        .await;
        a.results(2).await;

        // With no agent, a model change is a Meta event at once. It went into a's queue before
        // b was answered, so one round trip on a brings it in.
        b.call::<ThreadSetModel>(ThreadSetModelParams {
            thread_id: thread_id.clone(),
            model: format!("model-{round}"),
            effort: None,
        })
        .await
        .unwrap();
        a.sync().await;
        assert_eq!(
            a.queued::<OnThreadEvent>(),
            1,
            "round {round}: a is still subscribed"
        );
        a.events.clear();
    }

    a.send(&thread_id, "Still there?").await;
    let mut agent = h.agent().await;
    agent.input().await;
    answer(&agent, "t1", "Yes").await;
    let events = a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    let seqs: Vec<u64> = events.iter().map(|event| event.seq).collect();
    let expected: Vec<u64> = (ROUNDS as u64 + 1..).take(seqs.len()).collect();
    assert_eq!(seqs, expected, "every event of the turn arrived");
    h.stop().await;
}

#[tokio::test]
async fn a_missing_folder_fails_the_thread_with_a_notice() {
    let mut h = harness().await;
    let mut a = h.client().await;
    a.open(&h.thread.id).await;
    std::fs::remove_dir_all(&h.session.workdir).unwrap();

    a.send(&h.thread.id, "Hello").await;
    let events = a.thread_events_until(is_status(ThreadStatus::Failed)).await;
    let notice = events.iter().find_map(|event| match &event.event {
        ThreadEvent::Upsert { item } => match &item.body {
            ItemBody::Notice { text, .. } => Some(text.clone()),
            _ => None,
        },
        _ => None,
    });
    let notice = notice.expect("a notice says what happened");
    assert!(notice.contains("missing"), "{notice}");
    assert!(
        notice.ends_with("Put it back, then Retry sends your message again."),
        "{notice}"
    );
    h.no_new_agent();

    // A failed chat waits for a send or Retry; focusing its composer changes nothing.
    a.sync().await;
    let changed = a.queued::<OnThreadChanged>();
    a.call::<ThreadPrewarm>(ThreadPrewarmParams {
        thread_id: h.thread.id.clone(),
    })
    .await
    .unwrap();
    a.sync().await;
    assert_eq!(a.queued::<OnThreadEvent>(), 0);
    assert_eq!(a.queued::<OnThreadChanged>(), changed);
    h.no_new_agent();
    let search = a
        .call::<FileSearch>(FileSearchParams {
            session_id: h.session.id.clone(),
            query: "x".into(),
            limit: 5,
            works_in: false,
        })
        .await;
    assert_code(search, ErrorCode::NotFound);
    h.stop().await;
}

/// What a core given `finder` finds when a chat needs a Claude driver and has none: nothing
/// until `installed` is set, then `driver`. Counts the searches.
fn finder(
    installed: Arc<AtomicBool>,
    searches: Arc<AtomicUsize>,
    driver: Arc<ScriptedDriver>,
) -> impl Fn(AgentKind) -> BoxFuture<'static, Option<Arc<dyn AgentDriver>>> + Send + Sync + 'static
{
    move |kind| {
        searches.fetch_add(1, Ordering::SeqCst);
        let found = (kind == AgentKind::Claude && installed.load(Ordering::SeqCst))
            .then(|| driver.clone() as Arc<dyn AgentDriver>);
        Box::pin(async move { found })
    }
}

#[tokio::test]
async fn an_agent_that_cannot_start_fails_the_thread_with_a_notice() {
    let (starts_tx, mut starts) = mpsc::unbounded_channel();
    let reinstalled = Arc::new(ScriptedDriver {
        kind: AgentKind::Claude,
        starts: starts_tx,
    });
    let found = finder(Arc::new(AtomicBool::new(true)), Arc::default(), reinstalled);
    let h = Harness::with(|config| {
        config
            .drivers
            .register(Arc::new(FailingDriver(io::ErrorKind::NotFound)));
        config.drivers.find_with(found);
    })
    .await;
    let mut a = h.client().await;
    a.open(&h.thread.id).await;
    a.send(&h.thread.id, "Hello").await;
    let events = a.thread_events_until(is_status(ThreadStatus::Failed)).await;
    let notice = notices(&events, NoticeKind::Error);
    let notice = notice.first().expect("a notice says what happened");
    assert!(notice.contains("Install"), "{notice}");
    assert!(notice.contains("again"), "{notice}");
    assert!(!notice.contains("restart"), "{notice}");

    // The program it had is gone, so the next send looks for it again.
    a.send(&h.thread.id, "Hello again").await;
    let agent = tokio::time::timeout(TIMEOUT, starts.recv()).await.unwrap();
    assert!(agent.is_some());
    h.stop().await;
}

/// The core outlives the window, so Claude Code installed while it runs must be found
/// without restarting anything.
#[tokio::test]
async fn claude_installed_after_the_core_started_is_found_when_a_chat_needs_it() {
    let installed = Arc::new(AtomicBool::new(false));
    let searches = Arc::new(AtomicUsize::new(0));
    let (starts_tx, mut starts) = mpsc::unbounded_channel();
    let late = Arc::new(ScriptedDriver {
        kind: AgentKind::Claude,
        starts: starts_tx,
    });
    let found = finder(installed.clone(), searches.clone(), late);
    let h = Harness::with(|config| {
        config.drivers = Drivers::default();
        config.drivers.find_with(found);
    })
    .await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    let prewarm = a
        .call::<ThreadPrewarm>(ThreadPrewarmParams {
            thread_id: thread_id.clone(),
        })
        .await;
    assert_code(prewarm, ErrorCode::AgentMissing);
    let sent = a
        .call::<ThreadSend>(ThreadSendParams {
            thread_id: thread_id.clone(),
            text: "Hello?".into(),
            images: vec![],
            mentions: vec![],
            attachments: vec![],
        })
        .await;
    let err = assert_code(sent, ErrorCode::AgentMissing);
    assert!(!err.message.contains("restart"), "{}", err.message);
    assert_eq!(searches.load(Ordering::SeqCst), 2);

    installed.store(true, Ordering::SeqCst);
    a.send(&thread_id, "Hello").await;
    let mut agent = tokio::time::timeout(TIMEOUT, starts.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(agent.input.recv().await, Some(Input::Send { .. })));

    // Found once is kept.
    let other = h.new_thread(&mut a, AgentKind::Claude).await;
    a.send(&other.id, "Hello there").await;
    tokio::time::timeout(TIMEOUT, starts.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(searches.load(Ordering::SeqCst), 3);
    h.stop().await;
}

#[tokio::test]
async fn an_agent_that_dies_before_its_session_says_why() {
    let mut h = harness().await;
    let mut a = h.client().await;
    a.open(&h.thread.id).await;
    a.send(&h.thread.id, "Hello").await;
    let mut agent = h.agent().await;
    agent.input().await;
    turn_starts(&agent, "t1").await;
    agent
        .exit_with(
            3,
            "loading settings for kai@example.com\nError: the config file is broken\n",
        )
        .await;

    let events = a.thread_events_until(is_status(ThreadStatus::Failed)).await;
    let notice = notices(&events, NoticeKind::Error);
    let notice = notice.first().expect("a notice says what happened");
    assert!(notice.contains("code 3"), "{notice}");
    assert!(notice.contains("the config file is broken"), "{notice}");
    assert!(notice.contains("again"), "{notice}");
    assert!(!notice.contains("kai@example.com"), "{notice}");
    h.no_new_agent();
    h.stop().await;
}

#[tokio::test]
async fn a_signed_out_agent_says_to_sign_in_and_is_not_restarted() {
    let mut h = harness().await;
    let mut a = h.client().await;
    a.open(&h.thread.id).await;
    a.send(&h.thread.id, "Hello").await;
    let mut agent = h.agent().await;
    agent.input().await;
    agent.session("s-1").await;
    turn_starts(&agent, "t1").await;
    agent
        .exit_with(1, "Invalid API key · Please run /login\n")
        .await;

    let events = a.thread_events_until(is_status(ThreadStatus::Failed)).await;
    assert!(
        !statuses(&events).contains(&ThreadStatus::Resuming),
        "{events:?}"
    );
    let notice = notices(&events, NoticeKind::Error);
    let notice = notice.first().expect("a notice says what happened");
    assert!(notice.contains("sign in"), "{notice}");
    assert!(notice.contains("claude"), "{notice}");
    h.no_new_agent();
    h.stop().await;
}

#[tokio::test]
async fn turns_cut_off_by_a_stop_resume_when_the_core_starts_without_anyone_opening_them() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Build it").await;
    let mut agent = h.agent().await;
    agent.takes_next().await;
    agent.session("s-1").await;
    turn_starts(&agent, "t1").await;
    a.thread_events_until(is_status(ThreadStatus::Running))
        .await;
    // This one stops before its agent has a conversation to resume.
    let other = h.new_thread(&mut a, AgentKind::Claude).await;
    a.send(&other.id, "Hello").await;
    let mut other_agent = h.agent().await;
    other_agent.input().await;
    a.sync().await;
    drop(a);
    // Held until the core has stopped, so the stop cuts the turns off, not the agents' exits.
    h.restart().await;
    drop((agent, other_agent));

    let resumed = h.agent().await;
    assert_eq!(resumed.spec.resume.as_deref(), Some("s-1"));
    assert!(resumed.spec.continue_interrupted);
    let mut b = h.client().await;
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        let threads = b
            .call::<ThreadList>(ThreadListParams {
                session_id: h.session.id.clone(),
            })
            .await
            .unwrap();
        let status = |id: &ThreadId| threads.iter().find(|t| t.id == *id).unwrap().status;
        if status(&thread_id) == ThreadStatus::Resuming && status(&other.id) == ThreadStatus::Failed
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "statuses stayed {:?}",
            threads.iter().map(|t| t.status).collect::<Vec<_>>()
        );
        feresa_testing::look_again().await;
    }
    h.no_new_agent();
    h.stop().await;
}

#[tokio::test]
async fn shutdown_stops_the_core_and_leaves_turns_to_resume() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Build it").await;
    let mut agent = h.agent().await;
    agent.takes_next().await;
    agent.session("s-1").await;
    turn_starts(&agent, "t1").await;
    a.thread_events_until(is_status(ThreadStatus::Running))
        .await;

    a.call::<CoreShutdown>(Empty {}).await.unwrap();
    // What `main` does once a client asks: the same stop as Ctrl+C.
    tokio::time::timeout(TIMEOUT, h.running().shutdown_requested())
        .await
        .expect("the core was never asked to stop");
    let running = h.running.take().unwrap();
    running.stop(Stop::Quit).await;
    agent.dropped().await;
    assert!(
        !h.dir
            .path()
            .join(feresa_core::instance::INSTANCE_FILE)
            .exists()
    );

    let config = CoreConfig::new(h.dir.path().to_path_buf(), true);
    config.drivers.register(h.driver.clone());
    h.running = Some(start_core(config).await);
    let resumed = h.agent().await;
    assert_eq!(resumed.spec.resume.as_deref(), Some("s-1"));
    assert!(resumed.spec.continue_interrupted);
    h.stop().await;
}

/// A driver whose start waits until the test lets it go, then fails.
struct GatedDriver {
    entered: std::sync::mpsc::Sender<()>,
    gate: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl AgentDriver for GatedDriver {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn start(&self, _: ThreadStart, _: &str) -> BoxFuture<'static, io::Result<Running>> {
        let _ = self.entered.send(());
        let _ = self.gate.lock().unwrap().recv_timeout(TIMEOUT);
        Box::pin(async { Err(io::Error::other("let go by the test")) })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_socket_answers_while_cut_off_turns_are_still_being_resumed() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Build it").await;
    let mut agent = h.agent().await;
    agent.takes_next().await;
    agent.session("s-1").await;
    turn_starts(&agent, "t1").await;
    a.thread_events_until(is_status(ThreadStatus::Running))
        .await;
    drop(a);
    h.running.take().unwrap().stop(Stop::Quit).await;
    drop(agent);

    let (entered_tx, entered) = std::sync::mpsc::channel();
    let (open_gate, gate) = std::sync::mpsc::channel();
    let config = CoreConfig::new(h.dir.path().to_path_buf(), true);
    config.drivers.register(Arc::new(GatedDriver {
        entered: entered_tx,
        gate: std::sync::Mutex::new(gate),
    }));
    h.running = Some(start_core(config).await);
    tokio::task::spawn_blocking(move || entered.recv_timeout(TIMEOUT))
        .await
        .unwrap()
        .expect("the cut-off turn was never resumed");

    let mut b = h.client().await;
    let threads = b
        .call::<ThreadList>(ThreadListParams {
            session_id: h.session.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(threads[0].status, ThreadStatus::Resuming);
    open_gate.send(()).unwrap();
    h.stop().await;
}

/// Claude Code deletes conversations it has not used for a while, and `--resume` of one
/// exits at once with this on stderr (checked on the real CLI).
#[tokio::test]
async fn a_conversation_claude_no_longer_has_starts_afresh_on_the_next_message() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Hello").await;
    let mut agent = h.agent().await;
    agent.takes_next().await;
    agent.session("s-1").await;
    answer(&agent, "t1", "Hi").await;
    a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    drop((a, agent));
    h.restart().await;

    let mut a = h.client().await;
    a.open(&thread_id).await;
    a.send(&thread_id, "Again").await;
    let mut agent = h.agent().await;
    assert_eq!(agent.spec.resume.as_deref(), Some("s-1"));
    agent.input().await;
    turn_starts(&agent, "t2").await;
    agent
        .exit_with(1, "No conversation found with session ID: s-1\n")
        .await;

    let events = a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    let seen = statuses(&events);
    assert!(!seen.contains(&ThreadStatus::Resuming), "{seen:?}");
    assert!(!seen.contains(&ThreadStatus::Failed), "{seen:?}");
    let notice = notices(&events, NoticeKind::Info);
    let notice = notice.first().expect("a notice says what happened");
    assert!(notice.contains("new"), "{notice}");
    a.sync().await;
    h.no_new_agent();

    // Forgotten for good, not just until the core stops.
    drop(a);
    h.restart().await;
    let mut a = h.client().await;
    a.send(&thread_id, "Once more").await;
    let agent = h.agent().await;
    assert_eq!(agent.spec.resume, None);
    h.stop().await;
}

/// The driver documents that a turn it closes because its program died is followed by
/// `Exited`; a failed turn without usage while the program lives is an ordinary end.
#[tokio::test]
async fn a_failed_turn_without_usage_while_the_agent_lives_ends_the_turn() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Do it").await;
    let mut agent = h.agent().await;
    agent.takes_next().await;
    agent.session("s-1").await;
    turn_starts(&agent, "t1").await;
    agent
        .emit(ThreadEvent::TurnEnded {
            turn_id: TurnId("t1".into()),
            outcome: TurnOutcome::Failed,
            usage: None,
        })
        .await;
    agent
        .emit(ThreadEvent::Status {
            status: ThreadStatus::Idle,
        })
        .await;
    a.thread_events_until(is_status(ThreadStatus::Idle)).await;

    let next = a.send(&thread_id, "Try that again").await;
    let events = a.thread_events_until(is_upsert_of(&next)).await;
    match &events.last().unwrap().event {
        ThreadEvent::Upsert { item } => assert!(
            matches!(item.body, ItemBody::UserMessage { queued: false, .. }),
            "{item:?}"
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(agent.takes_next().await, next);
    answer(&agent, "t2", "Done").await;
    a.thread_events_until(is_status(ThreadStatus::Idle)).await;

    // Its program ending later, while idle, cuts nothing off.
    agent.die().await;
    feresa_testing::pause(
        Duration::from_millis(300),
        "no agent may start in this time",
    )
    .await;
    a.sync().await;
    h.no_new_agent();
    let later: Vec<ThreadEventData> = std::iter::from_fn(|| {
        a.events
            .iter()
            .position(|(name, _)| name == OnThreadEvent::NAME)
            .and_then(|at| a.events.remove(at))
            .map(|(_, data)| serde_json::from_value(data).unwrap())
    })
    .collect();
    assert!(statuses(&later).is_empty(), "{later:?}");
    h.stop().await;
}

#[tokio::test]
async fn a_panic_in_the_thread_is_internal_and_not_retried() {
    let driver = Arc::new(PanickingDriver::default());
    let registered = driver.clone();
    let h = Harness::with(move |config| config.drivers.register(registered)).await;
    let mut a = h.client().await;
    let sent = a
        .call::<ThreadSend>(ThreadSendParams {
            thread_id: h.thread.id.clone(),
            text: "Hello".into(),
            images: vec![],
            mentions: vec![],
            attachments: vec![],
        })
        .await;
    assert_code(sent, ErrorCode::Internal);
    assert_eq!(driver.0.load(Ordering::SeqCst), 1, "the send ran only once");
    h.stop().await;
}

#[tokio::test]
async fn deleting_a_session_lets_go_of_its_open_thread() {
    let mut h = harness().await;
    let mut a = h.client().await;
    a.open(&h.thread.id).await;
    a.call::<ThreadPrewarm>(ThreadPrewarmParams {
        thread_id: h.thread.id.clone(),
    })
    .await
    .unwrap();
    let mut agent = h.agent().await;

    // The agent is killed, and the delete answers only once it has exited: the session's
    // folder goes next, which a process still ending would keep in use.
    {
        let delete = a.call::<SessionDelete>(SessionDeleteParams {
            session_id: h.session.id.clone(),
            delete_branch: false,
            force: false,
            agreed: None,
        });
        tokio::pin!(delete);
        tokio::select! {
            deleted = &mut delete => panic!("the delete answered first: {deleted:?}"),
            input = agent.input() => assert_eq!(input, Input::Kill),
        }
        tokio::select! {
            deleted = &mut delete => panic!("the delete did not wait for the exit: {deleted:?}"),
            () = feresa_testing::pause(Duration::from_millis(300), "the delete may not end in this time") => {}
        }
        agent
            .output
            .send(Output::Exited(Exit {
                code: Some(1),
                stderr_tail: String::new(),
            }))
            .await
            .unwrap();
        delete.await.unwrap();
    }
    agent.dropped().await;
    let sent = a
        .call::<ThreadSend>(ThreadSendParams {
            thread_id: h.thread.id.clone(),
            text: "Still there?".into(),
            images: vec![],
            mentions: vec![],
            attachments: vec![],
        })
        .await;
    assert_code(sent, ErrorCode::NotFound);
    h.no_new_agent();
    h.stop().await;
}

#[tokio::test]
async fn deleting_a_session_or_project_deletes_its_images() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];
    let send_image = async |a: &mut Client, thread_id: &ThreadId| {
        a.call::<ThreadSend>(ThreadSendParams {
            thread_id: thread_id.clone(),
            text: "What is this?".into(),
            images: vec![ImageInput {
                media_type: "image/png".into(),
                data_base64: BASE64.encode(png),
            }],
            mentions: vec![],
            attachments: vec![],
        })
        .await
        .unwrap();
    };
    let images = h.dir.path().join("images");
    send_image(&mut a, &h.thread.id).await;
    h.agent().await;
    assert!(images.join(&h.thread.id.0).is_dir());
    a.call::<SessionDelete>(SessionDeleteParams {
        session_id: h.session.id.clone(),
        delete_branch: false,
        force: false,
        agreed: None,
    })
    .await
    .unwrap();
    assert!(!images.join(&h.thread.id.0).exists());

    let session = a
        .call::<SessionCreate>(SessionCreateParams {
            project_id: h.session.project_id.clone(),
            title: None,
            worktree: false,
            from: None,
            more_issues: Vec::new(),
        })
        .await
        .unwrap();
    let thread = a
        .call::<ThreadCreate>(ThreadCreateParams {
            session_id: session.id,
            agent: AgentKind::Claude,
        })
        .await
        .unwrap();
    send_image(&mut a, &thread.id).await;
    h.agent().await;
    assert!(images.join(&thread.id.0).is_dir());
    a.call::<ProjectRemove>(ProjectRemoveParams {
        project_id: h.session.project_id.clone(),
        agreed: None,
    })
    .await
    .unwrap();
    assert!(!images.join(&thread.id.0).exists());
    h.stop().await;
}

#[tokio::test]
async fn open_and_items_return_at_most_a_thousand_items() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Write a lot").await;
    let mut agent = h.agent().await;
    agent.input().await;
    turn_starts(&agent, "t1").await;
    for n in 0..1100 {
        agent
            .emit(ThreadEvent::Upsert {
                item: text(&format!("line-{n}"), "x", false),
            })
            .await;
    }
    turn_ends(&agent, "t1").await;
    a.thread_events_until(is_status(ThreadStatus::Idle)).await;

    let snapshot = a
        .call::<ThreadOpen>(ThreadOpenParams {
            thread_id: thread_id.clone(),
            tail: Some(5000),
        })
        .await
        .unwrap();
    assert_eq!(snapshot.total_items, 1101);
    assert_eq!(snapshot.items.len(), 1000);
    assert_eq!(snapshot.first_index, 101);
    let items = a
        .call::<ThreadItems>(ThreadItemsParams {
            thread_id,
            start: 0,
            limit: 5000,
        })
        .await
        .unwrap();
    assert_eq!(items.len(), 1000);
    h.stop().await;
}

/// Gives up on a turn the way three deaths in a row do, leaving the thread failed.
async fn give_up(h: &mut Harness, a: &mut Client, thread_id: &ThreadId) -> Vec<ThreadEventData> {
    a.send(thread_id, "Build it").await;
    let mut agent = h.agent().await;
    agent.takes_next().await;
    agent.session("s-1").await;
    turn_starts(&agent, "t1").await;
    agent.die_closing("t1").await;
    for attempt in 1..=3 {
        a.thread_events_until(is_status(ThreadStatus::Resuming))
            .await;
        let resumed = h.agent().await;
        let turn = format!("t1-{attempt}");
        turn_starts(&resumed, &turn).await;
        resumed.die_closing(&turn).await;
    }
    a.thread_events_until(is_status(ThreadStatus::Failed)).await
}

#[tokio::test]
async fn retry_carries_on_a_turn_that_gave_up() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    let events = give_up(&mut h, &mut a, &thread_id).await;
    let notice = notices(&events, NoticeKind::Error);
    assert!(notice[0].contains("Retry"), "{}", notice[0]);

    // What is retried outlives the core.
    drop(a);
    h.restart().await;
    let mut a = h.client().await;
    a.open(&thread_id).await;
    a.call::<ThreadRetry>(ThreadRetryParams {
        thread_id: thread_id.clone(),
    })
    .await
    .unwrap();
    a.thread_events_until(is_status(ThreadStatus::Resuming))
        .await;
    let resumed = h.agent().await;
    assert_eq!(resumed.spec.resume.as_deref(), Some("s-1"));
    assert!(resumed.spec.continue_interrupted);

    // The count starts over: one more death is resumed rather than given up on.
    turn_starts(&resumed, "t2").await;
    resumed.die_closing("t2").await;
    a.thread_events_until(is_status(ThreadStatus::Resuming))
        .await;
    let again = h.agent().await;
    assert!(again.spec.continue_interrupted);
    answer(&again, "t3", "Done").await;
    a.thread_events_until(is_status(ThreadStatus::Idle)).await;

    let not_failed = a.call::<ThreadRetry>(ThreadRetryParams { thread_id }).await;
    assert_code(not_failed, ErrorCode::Conflict);
    h.stop().await;
}

#[tokio::test]
async fn retry_carries_on_the_turn_and_then_sends_what_waited_behind_it() {
    for restarted in [false, true] {
        let mut h = harness().await;
        let mut a = h.client().await;
        let thread_id = h.thread.id.clone();
        a.open(&thread_id).await;
        a.send(&thread_id, "Build it").await;
        let mut agent = h.agent().await;
        agent.takes_next().await;
        agent.session("s-1").await;
        turn_starts(&agent, "t1").await;
        a.thread_events_until(is_status(ThreadStatus::Running))
            .await;
        let first = a.send(&thread_id, "Then test it").await;
        let second = a.send(&thread_id, "Then ship it").await;
        agent
            .exit_with(1, "Not logged in · Please run /login")
            .await;
        a.thread_events_until(is_status(ThreadStatus::Failed)).await;
        if restarted {
            drop(a);
            h.restart().await;
            a = h.client().await;
        }
        let chat = a.open(&thread_id).await;
        let waiting = [
            ("Build it", false),
            ("Then test it", true),
            ("Then ship it", true),
        ];
        assert_eq!(messages_of(&chat.items), waiting, "{restarted}");

        a.call::<ThreadRetry>(ThreadRetryParams {
            thread_id: thread_id.clone(),
        })
        .await
        .unwrap();
        let mut resumed = h.agent().await;
        assert_eq!(resumed.spec.resume.as_deref(), Some("s-1"));
        assert!(resumed.spec.continue_interrupted);
        turn_starts(&resumed, "t2").await;
        a.thread_events_until(is_status(ThreadStatus::Running))
            .await;
        let chat = a.open(&thread_id).await;
        assert_eq!(messages_of(&chat.items), waiting, "{restarted}");
        assert!(resumed.alive(), "sent before the turn was over");
        turn_ends(&resumed, "t2").await;
        assert_eq!(resumed.does_next("t3").await, first, "{restarted}");
        assert_eq!(resumed.does_next("t4").await, second, "{restarted}");
        let last = a.send(&thread_id, "Then rest").await;
        assert_eq!(resumed.message().await.0, last, "one was sent twice");
        h.stop().await;
    }
}

/// The crash or the restart ends the agent that had them, which forgets them.
#[tokio::test]
async fn messages_behind_a_turn_cut_off_by_a_crash_or_a_restart_are_sent_again() {
    for restarted in [false, true] {
        let mut h = harness().await;
        let mut a = h.client().await;
        let thread_id = h.thread.id.clone();
        a.open(&thread_id).await;
        a.send(&thread_id, "Build it").await;
        let mut agent = h.agent().await;
        agent.takes_next().await;
        agent.session("s-1").await;
        turn_starts(&agent, "t1").await;
        a.thread_events_until(is_status(ThreadStatus::Running))
            .await;
        let first = a.send(&thread_id, "Then test it").await;
        if restarted {
            h.restart().await;
            drop(agent);
            a = h.client().await;
            a.open(&thread_id).await;
        } else {
            agent.die_closing("t1").await;
            a.thread_events_until(is_status(ThreadStatus::Resuming))
                .await;
        }
        let mut resumed = h.agent().await;
        assert!(resumed.spec.continue_interrupted);
        // Sent before the resumed turn runs, it still goes after the one before it.
        let second = a.send(&thread_id, "Then ship it").await;
        turn_starts(&resumed, "t2").await;
        turn_ends(&resumed, "t2").await;
        assert_eq!(resumed.does_next("t3").await, first, "{restarted}");
        assert_eq!(resumed.does_next("t4").await, second);
        let third = a.send(&thread_id, "Then rest").await;
        assert_eq!(resumed.message().await.0, third);
        h.stop().await;
    }
}

/// A resumed agent that lists its commands with no turn under way has none to carry on.
#[tokio::test]
async fn messages_wait_no_longer_for_a_resumed_agent_without_a_turn() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Build it").await;
    let mut agent = h.agent().await;
    agent.takes_next().await;
    agent.session("s-1").await;
    turn_starts(&agent, "t1").await;
    agent
        .emit(ThreadEvent::Upsert {
            item: text("a1", "Building", false),
        })
        .await;
    a.thread_events_until(is_status(ThreadStatus::Running))
        .await;
    let behind = a.send(&thread_id, "Then test it").await;
    agent.die_closing("t1").await;
    let mut resumed = h.agent().await;
    resumed
        .output
        .send(Output::Commands(Vec::new()))
        .await
        .unwrap();
    assert_eq!(resumed.takes_next().await, behind);
    turn_starts(&resumed, "t2").await;
    let next = a.send(&thread_id, "Then ship it").await;
    turn_ends(&resumed, "t2").await;
    assert_eq!(resumed.message().await.0, next, "the first came twice");
    h.stop().await;
}

/// Has a first turn, so there is a conversation to resume, and ends it.
async fn answered_once(h: &mut Harness, a: &mut Client) -> Agent {
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    let first = a.send(&thread_id, "Hello").await;
    let mut agent = h.agent().await;
    assert_eq!(agent.message().await.0, first);
    agent.session("s-1").await;
    agent.takes(&first).await;
    answer(&agent, "t1", "Hi").await;
    a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    agent
}

/// The driver opens the turn as it writes the message, so a started turn does not show that Claude
/// Code has it.
#[tokio::test]
async fn a_message_the_agent_died_before_starting_on_goes_to_the_next_one() {
    for closes_its_turn in [true, false] {
        let mut h = harness().await;
        let mut a = h.client().await;
        let thread_id = h.thread.id.clone();
        let mut agent = answered_once(&mut h, &mut a).await;
        let sent = a.send(&thread_id, "Build it").await;
        assert_eq!(agent.message().await.0, sent);
        turn_starts(&agent, "t2").await;
        let behind = a.send(&thread_id, "Then test it").await;
        if closes_its_turn {
            agent.die_closing("t2").await;
        } else {
            agent.die().await;
        }
        let mut next = h.agent().await;
        assert_eq!(next.spec.resume.as_deref(), Some("s-1"));
        assert!(!next.spec.continue_interrupted, "no turn was cut off");
        assert_eq!(next.message().await.0, sent, "{closes_its_turn}");
        next.takes(&sent).await;
        turn_starts(&next, "t3").await;
        turn_ends(&next, "t3").await;
        assert_eq!(next.message().await.0, behind);
        a.sync().await;
        assert!(next.alive(), "each was given once");
        h.stop().await;
    }
}

/// Between two turns Claude Code still holds them, and the chat looks idle.
#[tokio::test]
async fn messages_behind_a_turn_that_ended_outlive_their_agent() {
    for outcome in [TurnOutcome::Completed, TurnOutcome::Stopped] {
        let mut h = harness().await;
        let mut a = h.client().await;
        let thread_id = h.thread.id.clone();
        let mut agent = answered_once(&mut h, &mut a).await;
        let first = a.send(&thread_id, "Build it").await;
        agent.message().await;
        agent.takes(&first).await;
        turn_starts(&agent, "t2").await;
        let second = a.send(&thread_id, "Then test it").await;
        let third = a.send(&thread_id, "Then ship it").await;
        agent
            .emit(ThreadEvent::TurnEnded {
                turn_id: TurnId("t2".into()),
                outcome,
                usage: Some(usage()),
            })
            .await;
        agent
            .emit(ThreadEvent::Status {
                status: ThreadStatus::Idle,
            })
            .await;
        a.thread_events_until(is_status(ThreadStatus::Idle)).await;
        agent.die().await;
        let mut next = h.agent().await;
        assert_eq!(next.does_next("t3").await, second, "{outcome:?}");
        assert_eq!(next.message().await.0, third);
        h.stop().await;
    }
}

#[tokio::test]
async fn a_resumed_agent_without_a_turn_leaves_the_chat_idle() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    let mut agent = answered_once(&mut h, &mut a).await;
    let sent = a.send(&thread_id, "Build it").await;
    agent.message().await;
    agent.takes(&sent).await;
    turn_starts(&agent, "t2").await;
    agent
        .emit(ThreadEvent::Upsert {
            item: text("a2", "Building", false),
        })
        .await;
    agent.die_closing("t2").await;
    a.thread_events_until(is_status(ThreadStatus::Resuming))
        .await;
    let mut resumed = h.agent().await;
    assert!(resumed.spec.continue_interrupted);
    list_commands(&resumed, &[]).await;
    a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    let next = a.send(&thread_id, "Go on").await;
    assert_eq!(resumed.message().await.0, next);
    h.stop().await;
}

/// Whoever runs the session next finds out, and says so there.
#[tokio::test]
async fn a_resumed_agent_without_a_turn_frozen_as_it_says_so_leaves_the_turn_cut_off() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    let mut agent = answered_once(&mut h, &mut a).await;
    a.send(&thread_id, "Build it").await;
    agent.takes_next().await;
    turn_starts(&agent, "t2").await;
    agent.die_closing("t2").await;
    let mut resumed = h.agent().await;
    put(&h, moving()).await;
    let ending = tokio::spawn(async move {
        assert_eq!(resumed.input().await, Input::Kill);
        list_commands(&resumed, &[]).await;
        resumed.exit_with(1, "").await;
    });
    let core = h.running().core.clone();
    let frozen = core.threads.freeze(&core, &h.session.id).await.unwrap();
    assert!(frozen[0].cut_off);
    ending.await.unwrap();

    put(&h, SessionPlace::Here).await;
    a.open(&thread_id).await;
    let next = h.agent().await;
    assert!(next.spec.continue_interrupted);
    list_commands(&next, &[]).await;
    a.thread_events_until(is_status(ThreadStatus::Failed)).await;
    let chat = a.open(&thread_id).await;
    assert_eq!(
        messages_of(&chat.items),
        [("Hello", false), ("Build it", true)]
    );
    h.stop().await;
}

/// The owner wants no answer any more, so the chat does not say that there is none.
#[tokio::test]
async fn a_message_stopped_as_its_turn_is_carried_on_is_not_offered_again() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    let mut agent = answered_once(&mut h, &mut a).await;
    a.send(&thread_id, "Build it").await;
    agent.takes_next().await;
    turn_starts(&agent, "t2").await;
    agent.die_closing("t2").await;
    let mut resumed = h.agent().await;
    a.call::<ThreadStop>(ThreadStopParams {
        thread_id: thread_id.clone(),
    })
    .await
    .unwrap();
    assert_eq!(resumed.input().await, Input::Stop);
    list_commands(&resumed, &[]).await;
    a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    let next = a.send(&thread_id, "Go on").await;
    assert_eq!(resumed.message().await.0, next);
    h.stop().await;
}

/// The turn it carries on ends with some of them still to be given.
#[tokio::test]
async fn messages_a_clogged_agent_did_not_take_are_given_once_it_does() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    let mut agent = answered_once(&mut h, &mut a).await;
    let sent = a.send(&thread_id, "Build it").await;
    agent.message().await;
    agent.takes(&sent).await;
    turn_starts(&agent, "t2").await;
    let first = a.send(&thread_id, "Then test it").await;
    let second = a.send(&thread_id, "Then ship it").await;
    agent.die_closing("t2").await;
    a.thread_events_until(is_status(ThreadStatus::Resuming))
        .await;
    let mut resumed = h.agent().await;
    // As many inputs as its queue holds.
    for _ in 0..256 {
        a.fire::<ThreadSetMode>(ThreadSetModeParams {
            thread_id: thread_id.clone(),
            mode: "plan".into(),
        })
        .await;
    }
    a.results(256).await;
    turn_starts(&resumed, "t3").await;
    a.thread_events_until(is_status(ThreadStatus::Running))
        .await;
    a.sync().await;
    for _ in 0..256 {
        assert!(matches!(resumed.input().await, Input::SetMode { .. }));
    }
    turn_ends(&resumed, "t3").await;
    assert_eq!(resumed.does_next("t4").await, first);
    assert_eq!(resumed.message().await.0, second);
    h.stop().await;
}

/// The core ends an agent that still has messages and hears it out, so what it started on in its
/// last moments is not given to the next one.
#[tokio::test]
async fn a_core_that_stops_knows_which_messages_its_agent_started_on() {
    for started_on in [false, true] {
        let mut h = harness().await;
        let mut a = h.client().await;
        let thread_id = h.thread.id.clone();
        let mut agent = answered_once(&mut h, &mut a).await;
        let first = a.send(&thread_id, "Build it").await;
        agent.message().await;
        agent.takes(&first).await;
        turn_starts(&agent, "t2").await;
        a.thread_events_until(is_status(ThreadStatus::Running))
            .await;
        let behind = a.send(&thread_id, "Then test it").await;
        a.send_now(&thread_id, &behind).await;
        agent.given_now().await;
        drop(a);
        let ending = tokio::spawn(async move {
            assert_eq!(agent.input().await, Input::Kill);
            if started_on {
                agent.takes(&behind).await;
            }
            agent.exit_with(1, "").await;
            behind
        });
        h.restart().await;
        let behind = ending.await.unwrap();
        let mut resumed = h.agent().await;
        assert!(resumed.spec.continue_interrupted);
        turn_starts(&resumed, "t3").await;
        let mut a = h.client().await;
        a.open(&thread_id).await;
        turn_ends(&resumed, "t3").await;
        a.thread_events_until(is_status(ThreadStatus::Idle)).await;
        if !started_on {
            assert_eq!(resumed.message().await.0, behind);
        }
        a.sync().await;
        assert!(resumed.alive(), "given again: {started_on}");
        h.stop().await;
    }
}

/// No turn of its own was cut off, so none is carried on.
#[tokio::test]
async fn a_message_its_agent_had_not_started_on_outlives_the_core() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    let mut agent = answered_once(&mut h, &mut a).await;
    let sent = a.send(&thread_id, "Build it").await;
    agent.message().await;
    turn_starts(&agent, "t2").await;
    a.thread_events_until(is_status(ThreadStatus::Running))
        .await;
    drop(a);
    let ending = tokio::spawn(async move {
        while agent
            .input
            .recv()
            .await
            .is_some_and(|input| input != Input::Kill)
        {}
        agent.exit_with(0, "").await;
    });
    h.restart().await;
    ending.await.unwrap();
    let mut next = h.agent().await;
    assert!(!next.spec.continue_interrupted);
    assert_eq!(next.message().await.0, sent);
    h.stop().await;
}

#[tokio::test]
async fn retry_without_a_turn_to_carry_on_starts_the_agent_for_the_next_message() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Hello").await;
    let mut agent = h.agent().await;
    agent.takes_next().await;
    // The message was answered, so Retry has nothing to send again.
    answer(&agent, "t1", "Hi").await;
    turn_starts(&agent, "t2").await;
    agent.exit_with(3, "Error: boom").await;
    a.thread_events_until(is_status(ThreadStatus::Failed)).await;

    a.call::<ThreadRetry>(ThreadRetryParams {
        thread_id: thread_id.clone(),
    })
    .await
    .unwrap();
    a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    let mut agent = h.agent().await;
    assert_eq!(agent.spec.resume, None);
    assert!(!agent.spec.continue_interrupted);

    a.send(&thread_id, "Hello again").await;
    match agent.input().await {
        Input::Send { text, .. } => assert_eq!(text, "Hello again"),
        other => panic!("{other:?}"),
    }
    h.no_new_agent();
    h.stop().await;
}

#[tokio::test]
async fn prewarm_after_the_idle_stop_starts_the_agent_again() {
    let mut h =
        Harness::with(|config| config.policy.idle_timeout = Duration::from_millis(50)).await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    let prewarm = ThreadPrewarmParams {
        thread_id: thread_id.clone(),
    };
    a.call::<ThreadPrewarm>(prewarm.clone()).await.unwrap();
    let mut first = h.agent().await;
    first.dropped().await;

    a.call::<ThreadPrewarm>(prewarm).await.unwrap();
    let mut again = h.agent().await;
    a.send(&thread_id, "Hello").await;
    assert!(matches!(again.input().await, Input::Send { .. }));
    h.no_new_agent();
    h.stop().await;
}

#[tokio::test]
async fn a_message_sent_as_the_agent_closes_its_input_goes_to_the_next_one() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    let mut agent = answered_once(&mut h, &mut a).await;

    agent.input.close();
    let sent = a.send(&thread_id, "And this").await;
    agent.exit_with(1, "it crashed").await;
    let mut next = h.agent().await;
    assert_eq!(next.does_next("t2").await, sent);
    let events = a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    let said = notices(&events, NoticeKind::Resumed);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("it crashed"), "{}", said[0]);
    let chat = a.open(&thread_id).await;
    assert_eq!(
        messages_of(&chat.items),
        [("Hello", false), ("And this", false)]
    );
    h.stop().await;
}

#[tokio::test]
async fn a_message_sent_to_an_agent_that_reads_nothing_waits_until_it_does() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    let mut agent = answered_once(&mut h, &mut a).await;
    // As many inputs as its queue holds.
    for _ in 0..256 {
        a.fire::<ThreadSetMode>(ThreadSetModeParams {
            thread_id: thread_id.clone(),
            mode: "plan".into(),
        })
        .await;
    }
    a.results(256).await;
    let sent = a.send(&thread_id, "And this").await;
    let chat = a.open(&thread_id).await;
    assert_eq!(
        messages_of(&chat.items),
        [("Hello", false), ("And this", true)]
    );
    for _ in 0..256 {
        assert!(matches!(agent.input().await, Input::SetMode { .. }));
    }
    assert_eq!(agent.does_next("t2").await, sent);
    a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    let chat = a.open(&thread_id).await;
    assert_eq!(
        messages_of(&chat.items),
        [("Hello", false), ("And this", false)]
    );
    h.stop().await;
}

#[tokio::test]
async fn retry_after_the_agent_could_not_start_sends_the_waiting_message() {
    let (starts_tx, mut starts) = mpsc::unbounded_channel();
    let reinstalled = Arc::new(ScriptedDriver {
        kind: AgentKind::Claude,
        starts: starts_tx,
    });
    let found = finder(Arc::new(AtomicBool::new(true)), Arc::default(), reinstalled);
    let h = Harness::with(|config| {
        config
            .drivers
            .register(Arc::new(FailingDriver(io::ErrorKind::NotFound)));
        config.drivers.find_with(found);
    })
    .await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    let image = ImageInput {
        media_type: "image/png".into(),
        data_base64: BASE64.encode([0x89, b'P', b'N', b'G', 1, 2, 3]),
    };
    let sent = a
        .call::<ThreadSend>(ThreadSendParams {
            thread_id: thread_id.clone(),
            text: "Hello".into(),
            images: vec![image.clone()],
            mentions: vec!["src/main.rs".into()],
            attachments: vec![],
        })
        .await
        .unwrap()
        .item_id;
    let events = a.thread_events_until(is_status(ThreadStatus::Failed)).await;
    let notice = notices(&events, NoticeKind::Error);
    assert!(
        notice[0].contains("Retry sends your message again"),
        "{}",
        notice[0]
    );

    a.call::<ThreadRetry>(ThreadRetryParams {
        thread_id: thread_id.clone(),
    })
    .await
    .unwrap();
    let mut agent = tokio::time::timeout(TIMEOUT, starts.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(agent.message().await, (sent, "Hello".into(), vec![image]));
    a.sync().await;
    assert!(agent.alive(), "the message went once");
    let snapshot = a.open(&thread_id).await;
    let messages = snapshot
        .items
        .iter()
        .filter(|item| matches!(item.body, ItemBody::UserMessage { .. }))
        .count();
    assert_eq!(messages, 1, "the message is not shown twice");
    h.stop().await;
}

#[tokio::test]
async fn retry_after_the_agent_stopped_before_its_session_sends_the_message_again() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    let sent = a.send(&thread_id, "Hello").await;
    let agent = h.agent().await;
    turn_starts(&agent, "t1").await;
    agent.exit_with(3, "Error: boom").await;
    a.thread_events_until(is_status(ThreadStatus::Failed)).await;

    a.call::<ThreadRetry>(ThreadRetryParams {
        thread_id: thread_id.clone(),
    })
    .await
    .unwrap();
    let mut agent = h.agent().await;
    match agent.input().await {
        Input::Send { item_id, text, .. } => {
            assert_eq!(item_id, sent);
            assert_eq!(text, "Hello");
        }
        other => panic!("{other:?}"),
    }
    h.stop().await;
}

#[tokio::test]
async fn retry_sends_every_message_no_agent_took_in_oldest_first() {
    // The driver closes the turn of a program that died, or leaves that to the chat.
    for closes_its_turn in [true, false] {
        let mut h = harness().await;
        let mut a = h.client().await;
        let thread_id = h.thread.id.clone();
        a.open(&thread_id).await;
        let first = a.send(&thread_id, "Hello").await;
        let agent = h.agent().await;
        turn_starts(&agent, "t1").await;
        a.thread_events_until(|event| matches!(event, ThreadEvent::TurnStarted { .. }))
            .await;
        let second = a.send(&thread_id, "And this").await;
        if closes_its_turn {
            agent.die_closing("t1").await;
        } else {
            agent.exit_with(3, "Error: boom").await;
        }
        a.thread_events_until(is_status(ThreadStatus::Failed)).await;

        // What is sent again outlives the core.
        drop(a);
        h.restart().await;
        let mut a = h.client().await;
        a.open(&thread_id).await;
        a.call::<ThreadRetry>(ThreadRetryParams {
            thread_id: thread_id.clone(),
        })
        .await
        .unwrap();
        let mut agent = h.agent().await;
        assert_eq!(agent.does_next("t2").await, first);
        assert_eq!(agent.message().await, (second, "And this".into(), vec![]));
        h.stop().await;
    }
}

/// A driver whose program ends before it takes any input, until `works` is set.
struct ClosedDriver {
    works: Arc<AtomicBool>,
    scripted: Arc<ScriptedDriver>,
}

impl AgentDriver for ClosedDriver {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn start(&self, spec: ThreadStart, thread_id: &str) -> BoxFuture<'static, io::Result<Running>> {
        if self.works.load(Ordering::SeqCst) {
            return self.scripted.start(spec, thread_id);
        }
        let (input, _) = mpsc::channel(1);
        let (_, output) = mpsc::channel(1);
        Box::pin(async move {
            Ok(Running {
                input,
                output,
                link: None,
            })
        })
    }
}

#[tokio::test]
async fn retry_can_be_pressed_again_after_the_agent_did_not_take_the_message() {
    let works = Arc::new(AtomicBool::new(true));
    let (starts_tx, mut starts) = mpsc::unbounded_channel();
    let driver = Arc::new(ClosedDriver {
        works: works.clone(),
        scripted: Arc::new(ScriptedDriver {
            kind: AgentKind::Claude,
            starts: starts_tx,
        }),
    });
    let h = Harness::with(|config| config.drivers.register(driver)).await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    let sent = a.send(&thread_id, "Hello").await;
    let agent: Agent = starts.recv().await.unwrap();
    turn_starts(&agent, "t1").await;
    agent.exit_with(3, "Error: boom").await;
    a.thread_events_until(is_status(ThreadStatus::Failed)).await;

    works.store(false, Ordering::SeqCst);
    let retry = ThreadRetryParams {
        thread_id: thread_id.clone(),
    };
    a.call::<ThreadRetry>(retry.clone()).await.unwrap();
    let events = a.thread_events_until(is_status(ThreadStatus::Failed)).await;
    let notice = notices(&events, NoticeKind::Error);
    assert!(
        notice[0].contains("Retry sends your message again"),
        "{}",
        notice[0]
    );

    works.store(true, Ordering::SeqCst);
    a.call::<ThreadRetry>(retry).await.unwrap();
    let mut agent: Agent = starts.recv().await.unwrap();
    assert_eq!(agent.message().await, (sent, "Hello".into(), vec![]));
    h.stop().await;
}

#[tokio::test]
async fn a_new_message_after_a_failure_starts_over_without_the_one_before() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    let left = a.send(&thread_id, "Hello").await;
    let agent = h.agent().await;
    turn_starts(&agent, "t1").await;
    agent.exit_with(3, "Error: boom").await;
    a.thread_events_until(is_status(ThreadStatus::Failed)).await;

    let sent = a.send(&thread_id, "Start here").await;
    let mut agent = h.agent().await;
    assert_eq!(agent.message().await, (sent, "Start here".into(), vec![]));
    let snapshot = a.open(&thread_id).await;
    assert!(
        snapshot.items.iter().any(|item| item.id == left
            && matches!(item.body, ItemBody::UserMessage { queued: false, .. })),
        "the message left behind does not show as queued"
    );
    h.stop().await;
}

#[tokio::test]
async fn retry_leaves_out_a_message_the_owner_stopped() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    let stopped = a.send(&thread_id, "Never mind").await;
    let agent = h.agent().await;
    turn_starts(&agent, "t1").await;
    agent
        .output
        .send(Output::Stopped(Some(stopped)))
        .await
        .unwrap();
    agent
        .emit(ThreadEvent::TurnEnded {
            turn_id: TurnId("t1".into()),
            outcome: TurnOutcome::Stopped,
            usage: None,
        })
        .await;
    agent
        .emit(ThreadEvent::Status {
            status: ThreadStatus::Idle,
        })
        .await;
    a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    let sent = a.send(&thread_id, "Hello").await;
    turn_starts(&agent, "t2").await;
    agent.exit_with(3, "Error: boom").await;
    a.thread_events_until(is_status(ThreadStatus::Failed)).await;

    a.call::<ThreadRetry>(ThreadRetryParams {
        thread_id: thread_id.clone(),
    })
    .await
    .unwrap();
    let mut agent = h.agent().await;
    assert_eq!(agent.message().await, (sent, "Hello".into(), vec![]));
    a.sync().await;
    assert!(agent.alive(), "nothing else was sent");
    h.stop().await;
}

#[tokio::test]
async fn retry_sends_the_text_without_an_image_that_is_missing() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    let sent = a
        .call::<ThreadSend>(ThreadSendParams {
            thread_id: thread_id.clone(),
            text: "What is this?".into(),
            images: vec![ImageInput {
                media_type: "image/png".into(),
                data_base64: BASE64.encode([0x89, b'P', b'N', b'G', 1, 2, 3]),
            }],
            mentions: vec![],
            attachments: vec![],
        })
        .await
        .unwrap()
        .item_id;
    let agent = h.agent().await;
    turn_starts(&agent, "t1").await;
    agent.exit_with(3, "Error: boom").await;
    a.thread_events_until(is_status(ThreadStatus::Failed)).await;
    std::fs::remove_dir_all(h.dir.path().join("images").join(&thread_id.0)).unwrap();

    a.call::<ThreadRetry>(ThreadRetryParams {
        thread_id: thread_id.clone(),
    })
    .await
    .unwrap();
    let mut agent = h.agent().await;
    assert_eq!(
        agent.message().await,
        (sent, "What is this?".into(), vec![])
    );
    let events = a
        .thread_events_until(|event| {
            matches!(event, ThreadEvent::Upsert { item } if notice_text(item, NoticeKind::Info).is_some())
        })
        .await;
    assert_eq!(
        notices(&events, NoticeKind::Info),
        ["An image from this message is missing; sent the text without it."]
    );
    h.stop().await;
}

/// The recorded line Claude Code prints when asked to resume a conversation it no longer has.
fn gone_result() -> (String, String) {
    let recording = include_str!("../../agents/tests/fixtures/resume-gone.jsonl");
    let line = recording
        .lines()
        .map(|record| serde_json::from_str::<Value>(record).unwrap())
        .find(|record| record["dir"] == "out")
        .unwrap()["line"]
        .as_str()
        .unwrap()
        .to_owned();
    let session = serde_json::from_str::<Value>(&line).unwrap()["session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    (line, session)
}

/// What the Claude driver sends the chat for an effect; `None` for what it writes and
/// for a hook, which no line played here asks.
fn said(effect: Effect) -> Option<Output> {
    Some(match effect {
        Effect::Write(_) | Effect::Hook(_) => return None,
        Effect::Event(event) => Output::Event(event),
        Effect::Session(id) => Output::AgentSession(id),
        Effect::Taken(item_id) => Output::Taken(item_id),
        Effect::Dropped(item_id) => Output::Dropped(item_id),
        Effect::Stopped(item_id) => Output::Stopped(item_id),
        Effect::Context(report) => Output::Context(report),
        Effect::Program(version) => Output::Program(version),
        Effect::Commands(commands) => Output::Commands(commands),
    })
}

/// Plays a resumed start the way the Claude driver maps Claude Code refusing it because the
/// conversation is gone; any other start is played by the test through `.0`.
struct GoneDriver(Arc<ScriptedDriver>);

impl AgentDriver for GoneDriver {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn start(&self, spec: ThreadStart, thread_id: &str) -> BoxFuture<'static, io::Result<Running>> {
        if spec.resume.is_none() {
            return self.0.start(spec, thread_id);
        }
        let (line, session) = gone_result();
        let (input, _) = mpsc::channel(1);
        let (output, output_rx) = mpsc::channel(256);
        let mut mapper = Mapper::new(&spec, "gone");
        for sent in mapper.line(&line, 0).into_iter().filter_map(said) {
            output.try_send(sent).unwrap();
        }
        let exit = Exit {
            code: Some(1),
            stderr_tail: format!("No conversation found with session ID: {session}\n"),
        };
        output.try_send(Output::Exited(exit)).unwrap();
        Box::pin(async move {
            Ok(Running {
                input,
                output: output_rx,
                link: None,
            })
        })
    }
}

#[tokio::test]
async fn prewarm_does_not_move_the_session_up_the_list() {
    let (starts_tx, mut starts) = mpsc::unbounded_channel();
    let scripted = Arc::new(ScriptedDriver {
        kind: AgentKind::Claude,
        starts: starts_tx,
    });
    let h = Harness::with(|config| {
        config.policy.idle_timeout = Duration::from_millis(50);
        config.drivers.register(Arc::new(GoneDriver(scripted)));
    })
    .await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Hello").await;
    let mut agent = tokio::time::timeout(TIMEOUT, starts.recv())
        .await
        .unwrap()
        .unwrap();
    agent.takes_next().await;
    agent.session(&gone_result().1).await;
    answer(&agent, "t1", "Hi").await;
    a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    agent.dropped().await;

    let updated = |sessions: Vec<Session>| {
        sessions
            .into_iter()
            .find(|session| session.id == h.session.id)
            .unwrap()
            .updated_ms
    };
    let list = SessionListParams { project_id: None };
    let before = updated(a.call::<SessionList>(list.clone()).await.unwrap());
    feresa_testing::pause(
        Duration::from_millis(5),
        "a change would get a later millisecond",
    )
    .await;
    a.call::<ThreadPrewarm>(ThreadPrewarmParams {
        thread_id: thread_id.clone(),
    })
    .await
    .unwrap();
    let events = a
        .thread_events_until(|event| {
            matches!(event, ThreadEvent::Upsert { item } if notice_text(item, NoticeKind::Info).is_some())
        })
        .await;
    assert!(
        notices(&events, NoticeKind::Error).is_empty(),
        "Claude Code's own words are not shown: {events:?}"
    );
    assert!(statuses(&events).is_empty(), "{events:?}");
    a.sync().await;
    let after = updated(a.call::<SessionList>(list).await.unwrap());
    assert_eq!(after, before);
    h.stop().await;
}

fn remote_on() -> ThreadMeta {
    ThreadMeta {
        remote_control: Some(RemoteControl {
            url: Some("https://claude.ai/code/session_x".into()),
            name: None,
        }),
        ..ThreadMeta::default()
    }
}

/// Turns Remote Control on as Claude Code would answer it, and waits until the core has it.
async fn turn_remote_control_on(h: &mut Harness, a: &mut Client, thread_id: &ThreadId) -> Agent {
    a.call::<ThreadRemoteControl>(ThreadRemoteControlParams {
        thread_id: thread_id.clone(),
        enabled: true,
    })
    .await
    .unwrap();
    let mut agent = h.agent().await;
    assert_eq!(agent.input().await, Input::RemoteControl { enabled: true });
    agent.emit(ThreadEvent::Meta { meta: remote_on() }).await;
    a.thread_events_until(
        |e| matches!(e, ThreadEvent::Meta { meta } if meta.remote_control.is_some()),
    )
    .await;
    agent
}

#[tokio::test]
async fn remote_control_keeps_the_agent_past_the_idle_stop() {
    let mut h =
        Harness::with(|config| config.policy.idle_timeout = Duration::from_millis(50)).await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    let mut agent = turn_remote_control_on(&mut h, &mut a, &thread_id).await;

    feresa_testing::pause(
        Duration::from_millis(400),
        "the agent may not be let go in this time",
    )
    .await;
    assert!(agent.alive(), "an agent under Remote Control was let go");

    a.call::<ThreadRemoteControl>(ThreadRemoteControlParams {
        thread_id: thread_id.clone(),
        enabled: false,
    })
    .await
    .unwrap();
    assert_eq!(agent.input().await, Input::RemoteControl { enabled: false });
    agent
        .emit(ThreadEvent::Meta {
            meta: ThreadMeta::default(),
        })
        .await;
    agent.dropped().await;
    h.no_new_agent();
    h.stop().await;
}

#[tokio::test]
async fn a_restarted_agent_has_remote_control_off() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;

    // The agent's process ends: Remote Control went with it.
    let agent = turn_remote_control_on(&mut h, &mut a, &thread_id).await;
    agent.exit_with(0, "").await;
    a.thread_events_until(
        |e| matches!(e, ThreadEvent::Meta { meta } if meta.remote_control.is_none()),
    )
    .await;

    // The core stops while it is on: it is off when the chat loads again.
    let agent = turn_remote_control_on(&mut h, &mut a, &thread_id).await;
    drop(a);
    h.restart().await;
    drop(agent);
    let mut b = h.client().await;
    let snapshot = b.open(&thread_id).await;
    assert_eq!(state_of(&snapshot).meta.remote_control, None);
    h.no_new_agent();
    h.stop().await;
}

#[tokio::test]
async fn an_agent_starts_without_remote_control_whatever_was_chosen_before() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    let agent = turn_remote_control_on(&mut h, &mut a, &thread_id).await;
    agent.exit_with(0, "").await;
    a.sync().await;
    a.send(&thread_id, "Again").await;
    let mut agent = h.agent().await;
    assert!(matches!(agent.input().await, Input::Send { text, .. } if text == "Again"));

    // The choice as earlier cores kept it.
    let other = h.new_thread(&mut a, AgentKind::Claude).await;
    let key = format!("remote.{}", other.id.0);
    h.running()
        .core
        .store
        .call(move |db| prefs::set(db, &key, &true))
        .await
        .unwrap();
    a.open(&other.id).await;
    a.send(&other.id, "Hello").await;
    let mut agent = h.agent().await;
    assert!(matches!(agent.input().await, Input::Send { text, .. } if text == "Hello"));
    h.stop().await;
}

fn report(used: u64) -> ContextReport {
    ContextReport {
        used,
        compact_at: Some(967_000),
        window: Some(1_000_000),
        categories: vec![ContextCategory {
            name: "Messages".into(),
            tokens: used,
        }],
        breakdown: vec![],
    }
}

#[tokio::test]
async fn thread_context_without_an_agent_returns_the_last_report() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    let ask = ThreadContextParams {
        thread_id: thread_id.clone(),
    };
    a.open(&thread_id).await;
    a.send(&thread_id, "Hello").await;
    let mut agent = h.agent().await;
    agent.input().await;
    turn_starts(&agent, "t1").await;
    turn_ends(&agent, "t1").await;

    // While the agent runs it is asked again.
    let (asked, ()) = tokio::join!(a.call::<ThreadContext>(ask.clone()), async {
        assert_eq!(agent.input().await, Input::ContextUsage);
        agent
            .output
            .send(Output::Context(Some(report(200))))
            .await
            .unwrap();
    });
    assert_eq!(asked.unwrap(), report(200));

    agent.exit_with(0, "").await;
    a.sync().await;
    assert_eq!(a.call::<ThreadContext>(ask).await.unwrap(), report(200));
    h.no_new_agent();

    // A chat with no report yet has the figure from its last turn's usage.
    let other = h.new_thread(&mut a, AgentKind::Claude).await;
    a.open(&other.id).await;
    a.call::<ThreadPrewarm>(ThreadPrewarmParams {
        thread_id: other.id.clone(),
    })
    .await
    .unwrap();
    let agent = h.agent().await;
    let meta = ThreadMeta {
        context: Some(ContextUse {
            used_tokens: 1200,
            max_tokens: 200_000,
        }),
        compact_at: Some(190_000),
        ..ThreadMeta::default()
    };
    agent.emit(ThreadEvent::Meta { meta }).await;
    a.thread_events_until(|e| matches!(e, ThreadEvent::Meta { .. }))
        .await;
    agent.exit_with(0, "").await;
    a.sync().await;
    let got = a
        .call::<ThreadContext>(ThreadContextParams {
            thread_id: other.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        got,
        ContextReport {
            used: 1200,
            compact_at: Some(190_000),
            window: Some(200_000),
            categories: vec![],
            breakdown: vec![],
        }
    );
    h.stop().await;
}

#[tokio::test]
async fn thread_context_answers_with_the_last_report_when_the_agent_never_does() {
    let mut h =
        Harness::with(|config| config.policy.context_timeout = Duration::from_millis(300)).await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    let ask = ThreadContextParams {
        thread_id: thread_id.clone(),
    };
    a.open(&thread_id).await;
    a.send(&thread_id, "Hello").await;
    let mut agent = h.agent().await;
    agent.input().await;
    turn_starts(&agent, "t1").await;
    // Before anything is asked, so a slow machine cannot run past the time limit here.
    agent
        .output
        .send(Output::Context(Some(report(200))))
        .await
        .unwrap();
    turn_ends(&agent, "t1").await;
    a.thread_events_until(|e| matches!(e, ThreadEvent::TurnEnded { .. }))
        .await;

    // Asked, the agent says nothing; the last report comes back after the time limit.
    let (asked, input) = tokio::join!(a.call::<ThreadContext>(ask.clone()), agent.input());
    assert_eq!(input, Input::ContextUsage);
    assert_eq!(asked.unwrap(), report(200));

    // A request left waiting cannot hold up the core's stop.
    a.fire::<ThreadContext>(ask).await;
    assert_eq!(agent.input().await, Input::ContextUsage);
    tokio::time::timeout(Duration::from_secs(5), h.stop())
        .await
        .expect("the core stopped");
}

/// A title request the test answers by hand.
struct TitleAsk {
    text: String,
    answer: oneshot::Sender<io::Result<String>>,
}

struct FakeTitler(mpsc::UnboundedSender<TitleAsk>);

impl Titler for FakeTitler {
    fn title(&self, text: String) -> BoxFuture<'static, io::Result<String>> {
        let (answer, answered) = oneshot::channel();
        let _ = self.0.send(TitleAsk { text, answer });
        Box::pin(async move {
            answered
                .await
                .unwrap_or_else(|_| Err(io::Error::other("the test dropped the request")))
        })
    }
}

async fn titled_harness() -> (Harness, mpsc::UnboundedReceiver<TitleAsk>) {
    let (asks_tx, asks) = mpsc::unbounded_channel();
    let h = Harness::with(move |config| config.titler = Arc::new(FakeTitler(asks_tx))).await;
    (h, asks)
}

async fn title_ask(asks: &mut mpsc::UnboundedReceiver<TitleAsk>) -> TitleAsk {
    tokio::time::timeout(TIMEOUT, asks.recv())
        .await
        .expect("no title was asked for")
        .unwrap()
}

async fn titles(client: &mut Client, h: &Harness) -> (String, String) {
    let threads = client
        .call::<ThreadList>(ThreadListParams {
            session_id: h.session.id.clone(),
        })
        .await
        .unwrap();
    let thread = threads.iter().find(|t| t.id == h.thread.id).unwrap();
    let sessions = client
        .call::<SessionList>(SessionListParams { project_id: None })
        .await
        .unwrap();
    (thread.title.clone(), sessions[0].title.clone())
}

/// Time for a title task to have done anything it was going to do.
async fn settle() {
    feresa_testing::pause(
        Duration::from_millis(200),
        "a title task would act in this time",
    )
    .await;
}

#[tokio::test]
async fn the_first_message_gets_claudes_title() {
    let (h, mut asks) = titled_harness().await;
    let mut a = h.client().await;
    let first = format!("Fix the flaky login test {}", "x".repeat(3000));
    a.send(&h.thread.id, &first).await;
    let ask = title_ask(&mut asks).await;
    assert_eq!(ask.text, first.chars().take(2000).collect::<String>());
    ask.answer
        .send(Ok("\"Flaky Login for the Test.\"\n".into()))
        .unwrap();
    let thread = a
        .event_where::<OnThreadChanged>(|thread| thread.title == "Flaky Login")
        .await;
    assert_eq!(thread.id, h.thread.id);
    a.event_where::<OnSessionChanged>(|session| session.title == "Flaky Login")
        .await;
    assert_eq!(
        titles(&mut a, &h).await,
        ("Flaky Login".into(), "Flaky Login".into())
    );
    h.stop().await;
}

#[tokio::test]
async fn a_command_ahead_of_the_first_message_stays_out_of_the_title() {
    let (h, mut asks) = titled_harness().await;
    let mut a = h.client().await;
    a.send(&h.thread.id, "/efficient Work on issue #58").await;
    assert_eq!(title_ask(&mut asks).await.text, "Work on issue #58");
    assert_eq!(
        titles(&mut a, &h).await,
        ("Work on issue #58".into(), "Work on issue #58".into())
    );

    let other = h.new_thread(&mut a, AgentKind::Claude).await;
    a.send(&other.id, "/compact").await;
    assert_eq!(title_ask(&mut asks).await.text, "/compact");
    h.stop().await;
}

#[tokio::test]
async fn a_chat_renamed_before_the_title_arrives_keeps_its_name() {
    let (h, mut asks) = titled_harness().await;
    let mut a = h.client().await;
    a.send(&h.thread.id, "Fix the flaky login test").await;
    let ask = title_ask(&mut asks).await;
    a.call::<ThreadRename>(ThreadRenameParams {
        thread_id: h.thread.id.clone(),
        title: "Mine".into(),
    })
    .await
    .unwrap();
    ask.answer.send(Ok("Flaky Login".into())).unwrap();
    settle().await;
    a.sync().await;
    assert_eq!(titles(&mut a, &h).await, ("Mine".into(), "Mine".into()));
    h.stop().await;
}

#[tokio::test]
async fn a_failed_title_call_keeps_the_cut_title_quietly() {
    let (h, mut asks) = titled_harness().await;
    let mut a = h.client().await;
    a.send(&h.thread.id, "Fix the flaky login test").await;
    let ask = title_ask(&mut asks).await;
    ask.answer
        .send(Err(io::Error::new(io::ErrorKind::TimedOut, "no answer")))
        .unwrap();
    let other = h.new_thread(&mut a, AgentKind::Claude).await;
    a.send(&other.id, "Explain the build script").await;
    let ask = title_ask(&mut asks).await;
    ask.answer
        .send(Ok("Here is a title for this chat".into()))
        .unwrap();
    settle().await;
    a.sync().await;
    let cut = "Fix the flaky login test".to_string();
    assert_eq!(titles(&mut a, &h).await, (cut.clone(), cut));
    let threads = a
        .call::<ThreadList>(ThreadListParams {
            session_id: h.session.id.clone(),
        })
        .await
        .unwrap();
    let other = threads.iter().find(|t| t.id == other.id).unwrap();
    assert_eq!(
        other.title, "Explain the build script",
        "an unusable answer changes nothing"
    );
    assert!(asks.try_recv().is_err(), "a failed call is not retried");
    h.stop().await;
}

#[tokio::test]
async fn a_second_message_never_asks_for_a_title() {
    let (h, mut asks) = titled_harness().await;
    let mut a = h.client().await;
    a.send(&h.thread.id, "Fix the flaky login test").await;
    title_ask(&mut asks)
        .await
        .answer
        .send(Ok("Flaky Login".into()))
        .unwrap();
    a.event_where::<OnThreadChanged>(|thread| thread.title == "Flaky Login")
        .await;
    a.send(&h.thread.id, "And the logout test too").await;

    let renamed = h.new_thread(&mut a, AgentKind::Claude).await;
    a.call::<ThreadRename>(ThreadRenameParams {
        thread_id: renamed.id.clone(),
        title: "Mine".into(),
    })
    .await
    .unwrap();
    a.send(&renamed.id, "A chat named before its first message")
        .await;
    settle().await;
    assert!(asks.try_recv().is_err(), "a title was asked for again");
    h.stop().await;
}

#[tokio::test]
async fn a_session_renamed_before_the_title_arrives_keeps_its_name() {
    let (h, mut asks) = titled_harness().await;
    let mut a = h.client().await;
    a.send(&h.thread.id, "Fix the flaky login test").await;
    let ask = title_ask(&mut asks).await;
    rename_session(&mut a, &h.session.id, "My session").await;
    ask.answer.send(Ok("Flaky Login".into())).unwrap();
    settle().await;
    a.sync().await;
    assert_eq!(
        titles(&mut a, &h).await,
        ("My session".into(), "My session".into())
    );

    let other = h.new_thread(&mut a, AgentKind::Claude).await;
    a.send(&other.id, "My session").await;
    title_ask(&mut asks)
        .await
        .answer
        .send(Ok("Session Words".into()))
        .unwrap();
    a.event_where::<OnThreadChanged>(|thread| thread.title == "Session Words")
        .await;
    a.sync().await;
    assert_eq!(
        titles(&mut a, &h).await.1,
        "My session",
        "a session named by the owner is never retitled by a later chat"
    );
    h.stop().await;
}

async fn rename_session(client: &mut Client, id: &SessionId, title: &str) {
    client
        .call::<SessionUpdate>(SessionUpdateParams {
            session_id: id.clone(),
            title: Some(title.into()),
            pinned: None,
            archived: None,
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn renaming_a_session_renames_its_first_chat_only() {
    let h = Harness::with(|_| {}).await;
    let (mut a, mut b) = (h.client().await, h.client().await);
    let later = h.new_thread(&mut a, AgentKind::Claude).await;
    rename_session(&mut a, &h.session.id, "Label Filter").await;
    let chat = b
        .event_where::<OnThreadChanged>(|thread| thread.title == "Label Filter")
        .await;
    assert_eq!(chat.id, h.thread.id);
    assert_eq!(
        titles(&mut a, &h).await,
        ("Label Filter".into(), "Label Filter".into())
    );
    let later = a
        .call::<ThreadGet>(ThreadGetParams {
            thread_id: later.id,
        })
        .await
        .unwrap();
    assert_eq!(later.title, "New chat");
    h.stop().await;
}

#[tokio::test]
async fn renaming_the_first_chat_renames_its_session_and_a_later_one_only_itself() {
    let h = Harness::with(|_| {}).await;
    let (mut a, mut b) = (h.client().await, h.client().await);
    let later = h.new_thread(&mut a, AgentKind::Claude).await;
    let rename = |id: &ThreadId, title: &str| ThreadRenameParams {
        thread_id: id.clone(),
        title: title.into(),
    };
    a.call::<ThreadRename>(rename(&h.thread.id, "Label Filter"))
        .await
        .unwrap();
    let session = b
        .event_where::<OnSessionChanged>(|session| session.title == "Label Filter")
        .await;
    assert_eq!(session.id, h.session.id);

    let renamed = a
        .call::<ThreadRename>(rename(&later.id, "Later"))
        .await
        .unwrap();
    assert_eq!(renamed.title, "Later");
    assert_eq!(
        titles(&mut a, &h).await,
        ("Label Filter".into(), "Label Filter".into())
    );
    h.stop().await;
}

fn choices(ids: &[&str]) -> Vec<Choice> {
    ids.iter()
        .map(|id| Choice {
            id: (*id).into(),
            label: id.to_uppercase(),
        })
        .collect()
}

async fn set_model(client: &mut Client, thread: &ThreadId, model: &str, effort: Option<&str>) {
    client
        .call::<ThreadSetModel>(ThreadSetModelParams {
            thread_id: thread.clone(),
            model: model.into(),
            effort: effort.map(Into::into),
        })
        .await
        .unwrap();
}

async fn set_mode(client: &mut Client, thread: &ThreadId, mode: &str) {
    client
        .call::<ThreadSetMode>(ThreadSetModeParams {
            thread_id: thread.clone(),
            mode: mode.into(),
        })
        .await
        .unwrap();
}

fn is_meta(event: &ThreadEvent) -> bool {
    matches!(event, ThreadEvent::Meta { .. })
}

/// The models list is saved off the thread's task, so a test waits for it to land.
async fn catalog_saved(dir: &Path) {
    let db = rusqlite::Connection::open(dir.join("feresa.db")).unwrap();
    tokio::time::timeout(TIMEOUT, async {
        loop {
            let saved: i64 = db
                .query_row(
                    "SELECT COUNT(*) FROM prefs WHERE key = 'claude.catalog'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            if saved > 0 {
                return;
            }
            feresa_testing::look_again().await;
        }
    })
    .await
    .expect("the models list was never saved");
}

/// A chat on a family's model by its full name starts on the family's alias, which Claude Code
/// resolves to the family's newest; the owner's pick goes along, so new chats start there too.
#[tokio::test]
async fn a_chat_starts_on_the_newest_model_of_its_family() {
    let mut h =
        Harness::with(|config| config.policy.idle_timeout = Duration::from_millis(50)).await;
    let mut a = h.client().await;
    let first = h.thread.id.clone();
    a.open(&first).await;
    a.call::<ThreadPrewarm>(ThreadPrewarmParams {
        thread_id: first.clone(),
    })
    .await
    .unwrap();
    let mut listed = h.agent().await;
    listed
        .emit(ThreadEvent::Meta {
            meta: ThreadMeta {
                models: choices(&["default", "opus", "claude-opus-5-5", "claude-sonnet-5"]),
                ..ThreadMeta::default()
            },
        })
        .await;
    listed.dropped().await;

    set_model(&mut a, &first, "claude-opus-5-5", Some("xhigh")).await;
    a.call::<ThreadPrewarm>(ThreadPrewarmParams {
        thread_id: first.clone(),
    })
    .await
    .unwrap();
    let started = h.agent().await;
    assert_eq!(started.spec.model.as_deref(), Some("opus"));
    assert_eq!(started.spec.effort.as_deref(), Some("xhigh"));
    assert_eq!(a.open(&first).await.meta.model.as_deref(), Some("opus"));
    let second = h.new_thread(&mut a, AgentKind::Claude).await;
    assert_eq!(a.open(&second.id).await.meta.model.as_deref(), Some("opus"));

    // With no alias offered for the family, the chat stays on what it has.
    set_model(&mut a, &second.id, "claude-sonnet-5", None).await;
    a.call::<ThreadPrewarm>(ThreadPrewarmParams {
        thread_id: second.id.clone(),
    })
    .await
    .unwrap();
    assert_eq!(
        h.agent().await.spec.model.as_deref(),
        Some("claude-sonnet-5")
    );
    h.stop().await;
}

#[tokio::test]
async fn a_new_chat_starts_on_the_last_picked_model_and_mode() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let first = h.thread.id.clone();
    set_model(&mut a, &first, "sonnet", Some("high")).await;
    a.call::<ThreadPrewarm>(ThreadPrewarmParams {
        thread_id: first.clone(),
    })
    .await
    .unwrap();
    let mut agent = h.agent().await;
    set_mode(&mut a, &first, "acceptEdits").await;
    assert_eq!(
        agent.input().await,
        Input::SetMode {
            mode: "acceptEdits".into()
        }
    );

    let second = h.new_thread(&mut a, AgentKind::Claude).await;
    let meta = a.open(&second.id).await.meta;
    assert_eq!(meta.model.as_deref(), Some("sonnet"));
    assert_eq!(meta.effort.as_deref(), Some("high"));
    assert_eq!(meta.mode.as_deref(), Some("acceptEdits"));
    assert_eq!(meta.modes, feresa_agents::claude::modes());

    a.send(&second.id, "Hello").await;
    let started = h.agent().await;
    assert_eq!(started.spec.model.as_deref(), Some("sonnet"));
    assert_eq!(started.spec.effort.as_deref(), Some("high"));
    assert_eq!(started.spec.mode.as_deref(), Some("acceptEdits"));
    h.stop().await;
}

#[tokio::test]
async fn plan_is_never_carried_into_a_new_chat() {
    let h = harness().await;
    let mut a = h.client().await;
    let first = h.thread.id.clone();
    set_mode(&mut a, &first, "plan").await;
    let second = h.new_thread(&mut a, AgentKind::Claude).await;
    assert_eq!(a.open(&second.id).await.meta.mode.as_deref(), Some("auto"));

    set_mode(&mut a, &first, "acceptEdits").await;
    set_mode(&mut a, &first, "plan").await;
    let third = h.new_thread(&mut a, AgentKind::Claude).await;
    assert_eq!(
        a.open(&third.id).await.meta.mode.as_deref(),
        Some("acceptEdits")
    );
    h.stop().await;
}

#[tokio::test]
async fn a_new_chat_lists_the_models_from_the_last_start_before_its_agent_runs() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let first = h.thread.id.clone();
    a.open(&first).await;
    a.send(&first, "Hello").await;
    let agent = h.agent().await;
    agent
        .emit(ThreadEvent::Meta {
            meta: ThreadMeta {
                model: Some("opus".into()),
                effort: Some("low".into()),
                mode: Some("auto".into()),
                models: choices(&["opus", "sonnet"]),
                efforts: choices(&["low", "high"]),
                modes: feresa_agents::claude::modes(),
                ..ThreadMeta::default()
            },
        })
        .await;
    a.thread_events_until(is_meta).await;
    catalog_saved(h.dir.path()).await;

    let second = h.new_thread(&mut a, AgentKind::Claude).await;
    let meta = a.open(&second.id).await.meta;
    assert_eq!(meta.models, choices(&["opus", "sonnet"]));
    assert_eq!(meta.efforts, choices(&["low", "high"]));
    assert_eq!(meta.model, None, "what the agent reports is not a pick");
    assert_eq!(meta.effort, None);
    h.no_new_agent();
    h.stop().await;
}

#[tokio::test]
async fn an_agent_meta_without_models_keeps_the_known_list() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Hello").await;
    let agent = h.agent().await;
    let listed = ThreadMeta {
        model: Some("opus".into()),
        mode: Some("auto".into()),
        models: choices(&["opus", "sonnet"]),
        efforts: choices(&["low", "high"]),
        modes: feresa_agents::claude::modes(),
        ..ThreadMeta::default()
    };
    agent
        .emit(ThreadEvent::Meta {
            meta: listed.clone(),
        })
        .await;
    a.thread_events_until(is_meta).await;
    agent
        .emit(ThreadEvent::Meta {
            meta: ThreadMeta {
                models: vec![],
                efforts: vec![],
                mode: Some("acceptEdits".into()),
                ..listed.clone()
            },
        })
        .await;
    let events = a.thread_events_until(is_meta).await;
    let Some(ThreadEvent::Meta { meta }) = events.last().map(|data| &data.event) else {
        panic!("no meta arrived");
    };
    assert_eq!(meta.models, listed.models);
    assert_eq!(meta.efforts, listed.efforts);
    assert_eq!(meta.mode.as_deref(), Some("acceptEdits"));
    let snapshot = h.client().await.open(&thread_id).await;
    assert_eq!(snapshot.meta.models, listed.models);
    h.stop().await;
}

fn command(name: &str, description: &str) -> SlashCommand {
    SlashCommand {
        name: name.into(),
        description: description.into(),
    }
}

async fn list_commands(agent: &Agent, commands: &[SlashCommand]) {
    agent
        .output
        .send(Output::Commands(commands.to_vec()))
        .await
        .unwrap();
}

async fn commands_of(client: &mut Client, project: &ProjectId) -> Vec<SlashCommand> {
    client
        .call::<ProjectCommands>(ProjectCommandsParams {
            project_id: project.clone(),
        })
        .await
        .unwrap()
}

/// The core saves a report off the wire, so a test asks until it shows.
async fn commands_become(client: &mut Client, project: &ProjectId, wanted: &[SlashCommand]) {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    loop {
        let now = commands_of(client, project).await;
        if now == wanted {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{now:?} is not {wanted:?}"
        );
        feresa_testing::look_again().await;
    }
}

#[tokio::test]
async fn a_project_has_the_commands_claude_last_listed_in_any_of_its_chats() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let project = h.session.project_id.clone();
    let compact = command("compact", "Free up context (keeps a summary)");
    let mine = command("mine", "A skill of the owner's (user)");
    let ship = command("ship", "Ship a change (project)");
    let local = command("local", "Not shared (project, gitignored)");
    let nested = command("nested", "In a subfolder (project:web)");
    assert_eq!(commands_of(&mut a, &project).await, []);

    // No client has either chat open.
    let first = h.thread.id.clone();
    let second = h.new_thread(&mut a, AgentKind::Claude).await.id;
    a.call::<ThreadPrewarm>(ThreadPrewarmParams { thread_id: first })
        .await
        .unwrap();
    let older = h.agent().await;
    a.call::<ThreadPrewarm>(ThreadPrewarmParams { thread_id: second })
        .await
        .unwrap();
    let newer = h.agent().await;
    let all = [compact.clone(), mine.clone(), ship, local, nested];
    list_commands(&newer, &all).await;
    commands_become(&mut a, &project, &all).await;

    // The older chat's Claude lists them after the project's own were removed.
    let left = [compact.clone(), mine.clone()];
    list_commands(&older, &left).await;
    commands_become(&mut a, &project, &left).await;
    list_commands(&newer, &all).await;
    commands_become(&mut a, &project, &all).await;

    // A project Claude has listed none in gets the ones that belong to no project.
    let folder = feresa_testing::tempdir().unwrap();
    let other = a
        .call::<ProjectAdd>(ProjectAddParams {
            path: folder.path().to_str().unwrap().into(),
        })
        .await
        .unwrap()
        .id;
    assert_eq!(commands_of(&mut a, &other).await, left);

    let long = command("long", &"é".repeat(1_000));
    list_commands(&newer, &[long]).await;
    commands_become(&mut a, &project, &[command("long", &"é".repeat(200))]).await;
    drop((older, newer));

    a.call::<ProjectRemove>(ProjectRemoveParams {
        project_id: project.clone(),
        agreed: None,
    })
    .await
    .unwrap();
    let gone = a
        .call::<ProjectCommands>(ProjectCommandsParams {
            project_id: project.clone(),
        })
        .await;
    assert_code(gone, ErrorCode::NotFound);
    let db = rusqlite::Connection::open(h.dir.path().join("feresa.db")).unwrap();
    let kept: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM prefs WHERE key LIKE ?1",
            [format!("%{}%", project.0)],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kept, 0, "a removed project's commands go with it");
    h.stop().await;
}

fn compacting_meta(started_ms: i64) -> ThreadMeta {
    ThreadMeta {
        compacting: Some(Compacting {
            started_ms,
            from_tokens: Some(500_000),
            last: None,
        }),
        ..ThreadMeta::default()
    }
}

fn compacting_of(event: &ThreadEvent) -> Option<Option<Compacting>> {
    match event {
        ThreadEvent::Meta { meta } => Some(meta.compacting.clone()),
        _ => None,
    }
}

#[tokio::test]
async fn compacting_shows_in_a_reopened_chat_and_the_next_one_knows_the_last() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "/compact").await;
    let mut agent = h.agent().await;
    agent.input().await;
    turn_starts(&agent, "t1").await;
    agent
        .emit(ThreadEvent::Meta {
            meta: compacting_meta(1_000),
        })
        .await;
    let events = a
        .thread_events_until(|e| matches!(compacting_of(e), Some(Some(_))))
        .await;
    let first = compacting_of(&events.last().unwrap().event)
        .unwrap()
        .unwrap();
    assert_eq!(first.last, None, "nothing known before the first one");

    // Another view of the chat, as after a switch or a reload, starts from the same moment.
    let reopened = h.client().await.open(&thread_id).await;
    assert_eq!(reopened.meta.compacting, Some(first));

    agent
        .emit(ThreadEvent::Upsert {
            item: item(
                "n1",
                ItemBody::Notice {
                    kind: NoticeKind::Compaction,
                    text: "The conversation was compacted from 500000 to 40000 tokens.".into(),
                    compacted: Some(Compacted {
                        before: 500_000,
                        after: 40_000,
                        duration_ms: Some(10_000),
                    }),
                },
            ),
        })
        .await;
    agent
        .emit(ThreadEvent::Meta {
            meta: ThreadMeta::default(),
        })
        .await;
    turn_ends(&agent, "t1").await;
    a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    assert_eq!(a.open(&thread_id).await.meta.compacting, None);

    // The last compaction is the install's, so another chat's compaction knows it too.
    let other = h.new_thread(&mut a, AgentKind::Claude).await;
    a.open(&other.id).await;
    a.send(&other.id, "/compact").await;
    let mut agent = h.agent().await;
    agent.input().await;
    turn_starts(&agent, "t1").await;
    agent
        .emit(ThreadEvent::Meta {
            meta: compacting_meta(2_000),
        })
        .await;
    let learnt = Some(Compacted {
        before: 500_000,
        after: 40_000,
        duration_ms: Some(10_000),
    });
    let events = a
        .thread_events_until(|e| matches!(compacting_of(e), Some(Some(_))))
        .await;
    let second = compacting_of(&events.last().unwrap().event)
        .unwrap()
        .unwrap();
    assert_eq!(second.last, learnt);

    // The agent's next word on the chat's meta knows nothing of it; it is kept.
    let mut later = compacting_meta(2_000);
    later.model = Some("opus".into());
    agent.emit(ThreadEvent::Meta { meta: later }).await;
    let events = a
        .thread_events_until(|e| matches!(e, ThreadEvent::Meta { meta } if meta.model.is_some()))
        .await;
    let kept = compacting_of(&events.last().unwrap().event)
        .unwrap()
        .unwrap();
    assert_eq!(kept.last, learnt);
    h.stop().await;
}

#[tokio::test]
async fn compacting_ends_when_its_agent_or_the_core_stops() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "/compact").await;
    let mut agent = h.agent().await;
    agent.input().await;
    turn_starts(&agent, "t1").await;
    agent
        .emit(ThreadEvent::Meta {
            meta: compacting_meta(1_000),
        })
        .await;
    a.thread_events_until(|e| matches!(compacting_of(e), Some(Some(_))))
        .await;
    agent.exit_with(0, "").await;
    a.thread_events_until(|e| compacting_of(e) == Some(None))
        .await;
    drop(a);

    // Stopped while it compacted: the chat that loads again is not left compacting.
    let mut a = h.client().await;
    let other = h.new_thread(&mut a, AgentKind::Claude).await;
    a.open(&other.id).await;
    a.send(&other.id, "/compact").await;
    let mut agent = h.agent().await;
    agent.input().await;
    turn_starts(&agent, "t1").await;
    agent
        .emit(ThreadEvent::Meta {
            meta: compacting_meta(3_000),
        })
        .await;
    a.thread_events_until(|e| matches!(compacting_of(e), Some(Some(_))))
        .await;
    drop(a);
    h.restart().await;
    let snapshot = h.client().await.open(&other.id).await;
    assert_eq!(snapshot.meta.compacting, None);
    h.stop().await;
}

/// The scripted driver as an installed Claude Code of one version, noting each start's version.
struct InstalledDriver {
    scripted: Arc<dyn AgentDriver>,
    install: Install,
    started_on: Arc<Mutex<Vec<String>>>,
}

impl AgentDriver for InstalledDriver {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn start(&self, spec: ThreadStart, thread_id: &str) -> BoxFuture<'static, io::Result<Running>> {
        self.started_on
            .lock()
            .unwrap()
            .push(self.install.version.clone());
        self.scripted.start(spec, thread_id)
    }

    fn install(&self) -> Option<&Install> {
        Some(&self.install)
    }
}

/// Claude Code's releases as the test sets them. Each update hands the test its end, and moves
/// the install to the newest version once the test lets it succeed.
struct FakeReleases {
    exe: PathBuf,
    latest: Mutex<String>,
    installed: Arc<Mutex<String>>,
    started_on: Arc<Mutex<Vec<String>>>,
    updates: mpsc::UnboundedSender<oneshot::Sender<Result<(), String>>>,
}

type Updates = mpsc::UnboundedReceiver<oneshot::Sender<Result<(), String>>>;

impl FakeReleases {
    fn new(installed: &str, latest: &str) -> (Arc<FakeReleases>, Updates) {
        FakeReleases::at(r"C:\Users\me\.local\bin\claude.exe", installed, latest)
    }

    fn at(exe: &str, installed: &str, latest: &str) -> (Arc<FakeReleases>, Updates) {
        let (updates, asked) = mpsc::unbounded_channel();
        let releases = FakeReleases {
            exe: exe.into(),
            latest: Mutex::new(latest.into()),
            installed: Arc::new(Mutex::new(installed.into())),
            started_on: Arc::default(),
            updates,
        };
        (Arc::new(releases), asked)
    }

    /// Puts the scripted driver in as this install, found again at its current version on
    /// each search.
    fn install_in(self: &Arc<Self>, config: &mut CoreConfig) {
        let scripted = config.drivers.get(AgentKind::Claude).unwrap();
        let (installed, started_on) = (self.installed.clone(), self.started_on.clone());
        let exe = self.exe.clone();
        let driver = move || -> Arc<dyn AgentDriver> {
            Arc::new(InstalledDriver {
                scripted: scripted.clone(),
                install: Install {
                    exe: exe.clone(),
                    version: installed.lock().unwrap().clone(),
                },
                started_on: started_on.clone(),
            })
        };
        config.drivers.register(driver());
        config.drivers.find_with(move |_| {
            let found = driver();
            Box::pin(async move { Some(found) })
        });
        config.claude_releases = Some(self.clone());
    }

    fn started_on(&self) -> Vec<String> {
        self.started_on.lock().unwrap().clone()
    }
}

impl ClaudeReleases for FakeReleases {
    fn latest(&self) -> BoxFuture<'static, Result<String, String>> {
        let latest = self.latest.lock().unwrap().clone();
        Box::pin(async move { Ok(latest) })
    }

    fn update(&self, _: Install) -> BoxFuture<'static, Result<(), String>> {
        let (done, finished) = oneshot::channel();
        let _ = self.updates.send(done);
        let installed = self.installed.clone();
        let latest = self.latest.lock().unwrap().clone();
        Box::pin(async move {
            let result = finished.await.unwrap_or(Err("the test went away".into()));
            if result.is_ok() {
                *installed.lock().unwrap() = latest;
            }
            result
        })
    }
}

async fn update_asked(updates: &mut Updates) -> oneshot::Sender<Result<(), String>> {
    tokio::time::timeout(TIMEOUT, updates.recv())
        .await
        .expect("no update was run")
        .unwrap()
}

fn is_notice(event: &ThreadEvent) -> bool {
    matches!(event, ThreadEvent::Upsert { item } if matches!(item.body, ItemBody::Notice { .. }))
}

#[tokio::test]
async fn a_chat_waits_for_claude_code_to_update_and_starts_on_the_new_version() {
    let (releases, mut updates) = FakeReleases::new("2.1.0", "2.1.1");
    let mut h = Harness::with(|config| releases.install_in(config)).await;
    // The core's own check as it started found the newer release.
    let finish = update_asked(&mut updates).await;

    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.fire::<ThreadSend>(ThreadSendParams {
        thread_id: thread_id.clone(),
        text: "Try the new model".into(),
        images: vec![],
        mentions: vec![],
        attachments: vec![],
    })
    .await;
    let events = a.thread_events_until(is_notice).await;
    assert_eq!(statuses(&events), [ThreadStatus::Starting]);
    assert_eq!(
        notices(&events, NoticeKind::Info),
        ["Updating Claude Code to 2.1.1 first, so this chat has the newest models."]
    );
    a.sync().await;
    h.no_new_agent();

    finish.send(Ok(())).unwrap();
    a.results(1).await;
    let mut agent = h.agent().await;
    assert_eq!(agent.message().await.1, "Try the new model");
    assert_eq!(releases.started_on(), ["2.1.1"]);
    h.stop().await;
}

#[tokio::test]
async fn a_chat_starts_on_the_version_it_has_when_the_update_fails() {
    let (releases, mut updates) = FakeReleases::new("2.1.0", "2.1.1");
    let mut h = Harness::with(|config| releases.install_in(config)).await;
    let finish = update_asked(&mut updates).await;

    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.fire::<ThreadPrewarm>(ThreadPrewarmParams {
        thread_id: thread_id.clone(),
    })
    .await;
    a.thread_events_until(is_notice).await;
    finish
        .send(Err("cannot reach downloads.claude.ai".into()))
        .unwrap();
    a.results(1).await;
    h.agent().await;
    let events = a.thread_events_until(is_notice).await;
    assert_eq!(
        notices(&events, NoticeKind::Info),
        [
            "Claude Code did not update, so this chat starts on the version it has. It said: cannot reach downloads.claude.ai."
        ]
    );
    assert_eq!(releases.started_on(), ["2.1.0"]);
    h.stop().await;
}

#[tokio::test]
async fn a_running_chat_moves_to_the_updated_claude_code_once_its_turn_ends() {
    let (releases, mut updates) = FakeReleases::new("2.1.0", "2.1.0");
    let mut h = Harness::with(|config| releases.install_in(config)).await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Refactor the parser").await;
    let mut agent = h.agent().await;
    agent.session("s1").await;
    agent
        .output
        .send(Output::Program("2.1.0".into()))
        .await
        .unwrap();
    agent.takes_next().await;
    turn_starts(&agent, "t1").await;
    a.thread_events_until(is_status(ThreadStatus::Running))
        .await;
    assert!(updates.try_recv().is_err(), "up to date, nothing ran");

    *releases.latest.lock().unwrap() = "2.1.1".into();
    let core = h.running().core.clone();
    let check = tokio::spawn(async move { check_claude_code(&core).await });
    update_asked(&mut updates).await.send(Ok(())).unwrap();
    check.await.unwrap();
    a.sync().await;
    assert!(agent.alive(), "a working agent carries on");
    h.no_new_agent();

    turn_ends(&agent, "t1").await;
    assert_eq!(agent.input().await, Input::Kill);
    agent.exit_with(0, "").await;
    let next = h.agent().await;
    assert_eq!(next.spec.resume.as_deref(), Some("s1"));
    assert_eq!(releases.started_on(), ["2.1.0", "2.1.1"]);
    h.stop().await;
}

/// Claude Code starts the turn that reports a command a moment after it says the command ended.
#[tokio::test]
async fn a_chat_reports_its_command_before_it_moves_to_the_updated_claude_code() {
    let (releases, mut updates) = FakeReleases::new("2.1.0", "2.1.0");
    let mut h = Harness::with(|config| releases.install_in(config)).await;
    let mut a = h.client().await;
    let mut agent = waits_for_a_command(&mut h, &mut a).await;
    let version = Output::Program("2.1.0".into());
    agent.output.send(version).await.unwrap();
    *releases.latest.lock().unwrap() = "2.1.1".into();
    let core = h.running().core.clone();
    let check = tokio::spawn(async move { check_claude_code(&core).await });
    update_asked(&mut updates).await.send(Ok(())).unwrap();
    check.await.unwrap();

    agent.emit(builds(Some(TaskOutcome::Done))).await;
    a.thread_events_until(|e| matches!(e, ThreadEvent::Meta { .. }))
        .await;
    a.sync().await;
    assert!(agent.alive(), "it has not reported the command yet");
    turn_starts(&agent, "t2").await;
    turn_ends(&agent, "t2").await;
    assert_eq!(agent.input().await, Input::Kill);
    agent.exit_with(0, "").await;
    h.agent().await;
    h.stop().await;
}

#[tokio::test]
async fn a_chat_does_not_wait_for_a_winget_update() {
    let (releases, mut updates) = FakeReleases::at(
        r"C:\Users\me\AppData\Local\Microsoft\WinGet\Links\claude.exe",
        "2.1.0",
        "2.1.1",
    );
    let mut h = Harness::with(|config| releases.install_in(config)).await;
    let _finish = update_asked(&mut updates).await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "Hello").await;
    let mut agent = h.agent().await;
    assert_eq!(agent.message().await.1, "Hello");
    assert_eq!(releases.started_on(), ["2.1.0"]);
    h.stop().await;
}

/// Says where the session of the harness's chat runs.
async fn put(h: &Harness, place: SessionPlace) {
    let id = h.session.id.clone();
    let store = &h.running().core.store;
    store
        .call(move |db| {
            let (_, epoch) = sessions::place(db, &id)?.unwrap();
            sessions::set_place(db, &id, &place, epoch)
        })
        .await
        .unwrap()
        .unwrap();
}

fn moving() -> SessionPlace {
    SessionPlace::Moving {
        device: "Laptop".into(),
    }
}

/// Holds every start until the test ends the update.
async fn update_begins(
    h: &Harness,
    releases: &FakeReleases,
    updates: &mut Updates,
    to: &str,
) -> oneshot::Sender<Result<(), String>> {
    *releases.latest.lock().unwrap() = to.into();
    let core = h.running().core.clone();
    tokio::spawn(async move { check_claude_code(&core).await });
    update_asked(updates).await
}

fn text_message(thread_id: &ThreadId, text: &str) -> ThreadSendParams {
    ThreadSendParams {
        thread_id: thread_id.clone(),
        text: text.into(),
        images: vec![],
        mentions: vec![],
        attachments: vec![],
    }
}

fn messages_of(items: &[Item]) -> Vec<(&str, bool)> {
    items
        .iter()
        .filter_map(|item| match &item.body {
            ItemBody::UserMessage { text, queued, .. } => Some((text.as_str(), *queued)),
            _ => None,
        })
        .collect()
}

/// A start can wait minutes for an update, long enough for the session to be locked again.
#[tokio::test]
async fn a_held_message_outlives_a_second_lock_during_its_start() {
    let (releases, mut updates) = FakeReleases::new("2.1.0", "2.1.0");
    let mut h = Harness::with(|config| releases.install_in(config)).await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    let finish = update_begins(&h, &releases, &mut updates, "2.1.1").await;
    a.fire::<ThreadSend>(text_message(&thread_id, "First"))
        .await;
    a.thread_events_until(is_notice).await;
    put(&h, moving()).await;
    finish.send(Ok(())).unwrap();
    a.results(1).await;

    let finish = update_begins(&h, &releases, &mut updates, "2.1.2").await;
    put(&h, SessionPlace::Here).await;
    let mut b = h.client().await;
    let params = text_message(&thread_id, "Second");
    let second = tokio::spawn(async move { b.call::<ThreadSend>(params).await });
    a.thread_events_until(is_notice).await;
    put(&h, moving()).await;
    finish.send(Ok(())).unwrap();
    let second = second.await.unwrap();
    let chat = a.open(&thread_id).await;
    assert_eq!(messages_of(&chat.items), [("First", true)]);
    assert_code(second, ErrorCode::Conflict);

    put(&h, SessionPlace::Here).await;
    a.open(&thread_id).await;
    let mut agent = h.agent().await;
    assert_eq!(agent.message().await.1, "First");
    h.stop().await;
}

#[tokio::test]
async fn a_cut_off_turn_outlives_a_second_lock_during_its_start() {
    let (releases, mut updates) = FakeReleases::new("2.1.0", "2.1.0");
    let mut h = Harness::with(|config| releases.install_in(config)).await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    let mut agent = answered_once(&mut h, &mut a).await;
    let sent = a.send(&thread_id, "Build it").await;
    agent.message().await;
    agent.takes(&sent).await;
    turn_starts(&agent, "t2").await;
    a.thread_events_until(is_status(ThreadStatus::Running))
        .await;
    a.send(&thread_id, "Then test it").await;
    put(&h, moving()).await;
    let ending = tokio::spawn(async move {
        assert_eq!(agent.input().await, Input::Kill);
        agent.exit_with(1, "").await;
    });
    let core = h.running().core.clone();
    let frozen = core.threads.freeze(&core, &h.session.id).await.unwrap();
    assert!(frozen[0].cut_off);
    ending.await.unwrap();

    let finish = update_begins(&h, &releases, &mut updates, "2.1.1").await;
    put(&h, SessionPlace::Here).await;
    let mut b = h.client().await;
    let params = text_message(&thread_id, "Then ship it");
    let refused = tokio::spawn(async move { b.call::<ThreadSend>(params).await });
    a.thread_events_until(|event| {
        matches!(event, ThreadEvent::Upsert { item }
            if notice_text(item, NoticeKind::Info).is_some())
    })
    .await;
    put(&h, moving()).await;
    finish.send(Ok(())).unwrap();
    assert_code(refused.await.unwrap(), ErrorCode::Conflict);

    put(&h, SessionPlace::Here).await;
    a.open(&thread_id).await;
    let mut agent = h.agent().await;
    assert!(agent.spec.continue_interrupted);
    turn_starts(&agent, "t3").await;
    turn_ends(&agent, "t3").await;
    assert_eq!(agent.message().await.1, "Then test it");
    h.stop().await;
}

/// The owner sent something else instead of Retry, which leaves out what had failed.
#[tokio::test]
async fn a_message_left_behind_by_a_new_one_does_not_wait_for_ever() {
    let (releases, mut updates) = FakeReleases::new("2.1.0", "2.1.0");
    let mut h = Harness::with(|config| releases.install_in(config)).await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "First").await;
    let agent = h.agent().await;
    agent.exit_with(3, "Error: boom").await;
    a.thread_events_until(is_status(ThreadStatus::Failed)).await;

    let finish = update_begins(&h, &releases, &mut updates, "2.1.1").await;
    a.fire::<ThreadSend>(text_message(&thread_id, "Second"))
        .await;
    a.thread_events_until(is_notice).await;
    put(&h, moving()).await;
    finish.send(Ok(())).unwrap();
    a.results(1).await;
    let chat = a.open(&thread_id).await;
    assert_eq!(
        messages_of(&chat.items),
        [("First", false), ("Second", true)]
    );
    put(&h, SessionPlace::Here).await;
    a.open(&thread_id).await;
    let mut agent = h.agent().await;
    assert_eq!(agent.message().await.1, "Second");
    h.stop().await;
}

/// Restarting it as the turn ends would end the messages behind that turn with it.
#[tokio::test]
async fn an_agent_on_an_old_claude_code_keeps_going_until_it_has_started_on_every_message() {
    let (releases, mut updates) = FakeReleases::new("2.1.0", "2.1.0");
    let mut h = Harness::with(|config| releases.install_in(config)).await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    let mut agent = answered_once(&mut h, &mut a).await;
    agent
        .output
        .send(Output::Program("2.1.0".into()))
        .await
        .unwrap();
    let sent = a.send(&thread_id, "Build it").await;
    agent.message().await;
    agent.takes(&sent).await;
    turn_starts(&agent, "t2").await;
    let behind = a.send(&thread_id, "Then test it").await;
    let finish = update_begins(&h, &releases, &mut updates, "2.1.1").await;
    finish.send(Ok(())).unwrap();
    let core = h.running().core.clone();
    check_claude_code(&core).await;
    turn_ends(&agent, "t2").await;
    agent.message().await;
    a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    a.sync().await;
    assert!(agent.alive(), "ended with a message in its queue");

    agent.takes(&behind).await;
    answer(&agent, "t3", "Tested").await;
    assert_eq!(agent.input().await, Input::Kill);
    agent.exit_with(0, "").await;
    let mut next = h.agent().await;
    a.sync().await;
    assert!(next.alive(), "a message was given again");
    h.stop().await;
}

/// What the chat's events show of its messages: each one's text and whether it waits.
fn messages_shown(events: &[ThreadEventData]) -> Vec<(&str, bool)> {
    events
        .iter()
        .filter_map(|event| match &event.event {
            ThreadEvent::Upsert { item } => Some(item),
            _ => None,
        })
        .flat_map(|item| messages_of(std::slice::from_ref(item)))
        .collect()
}

#[tokio::test]
async fn a_message_to_an_idle_chat_never_shows_as_queued() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    // The first starts the agent, the second finds it running.
    a.fire::<ThreadSend>(text_message(&thread_id, "First"))
        .await;
    a.results(1).await;
    let mut agent = h.agent().await;
    agent.session("s-1").await;
    for (turn, text) in [("t1", "First"), ("t2", "Second")] {
        if turn == "t2" {
            a.fire::<ThreadSend>(text_message(&thread_id, text)).await;
            a.results(1).await;
        }
        let id = agent.message().await.0;
        turn_starts(&agent, turn).await;
        agent.takes(&id).await;
        turn_ends(&agent, turn).await;
        let events = a.thread_events_until(is_status(ThreadStatus::Idle)).await;
        let mut shown = messages_shown(&events);
        shown.dedup();
        assert_eq!(shown, [(text, false)]);
    }
    h.stop().await;
}

/// Nothing tells it from an agent that is slow, so it gets time; then the message goes to a new
/// agent, and should that one not start on it either, back to the owner.
#[tokio::test]
async fn a_message_no_agent_starts_on_goes_to_one_other_and_then_waits_for_retry() {
    let mut h = Harness::with(|config| {
        config.policy.unread_timeout = Duration::from_millis(300);
    })
    .await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    let mut agent = answered_once(&mut h, &mut a).await;
    let sent = a.send(&thread_id, "Build it").await;
    for again in [false, true] {
        assert_eq!(agent.message().await.0, sent);
        turn_starts(&agent, "t2").await;
        feresa_testing::pause(
            Duration::from_millis(500),
            "the agent may not be let go in this time",
        )
        .await;
        assert!(agent.alive(), "ended in the middle of a turn");
        turn_ends(&agent, "t2").await;
        assert_eq!(agent.input().await, Input::Kill);
        agent.exit_with(1, "").await;
        if !again {
            agent = h.agent().await;
            assert!(!agent.spec.continue_interrupted);
        }
    }
    a.thread_events_until(is_status(ThreadStatus::Failed)).await;
    h.no_new_agent();
    let chat = a.open(&thread_id).await;
    assert_eq!(
        messages_of(&chat.items),
        [("Hello", false), ("Build it", true)]
    );
    a.call::<ThreadRetry>(ThreadRetryParams { thread_id })
        .await
        .unwrap();
    assert_eq!(h.agent().await.message().await.0, sent);
    h.stop().await;
}

/// Its turn is over, but what works in its background would end with it.
#[tokio::test]
async fn an_agent_with_background_work_is_not_ended_for_a_message_it_does_not_start_on() {
    let mut h = Harness::with(|config| {
        config.policy.unread_timeout = Duration::from_millis(100);
    })
    .await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    let mut agent = answered_once(&mut h, &mut a).await;
    agent.emit(background(1)).await;
    a.send(&thread_id, "Build it").await;
    agent.message().await;
    turn_starts(&agent, "t2").await;
    turn_ends(&agent, "t2").await;
    a.thread_events_until(is_status(ThreadStatus::Idle)).await;
    feresa_testing::pause(
        Duration::from_millis(400),
        "the agent may not be let go in this time",
    )
    .await;
    assert!(agent.alive());
    agent.emit(background(0)).await;
    assert_eq!(agent.input().await, Input::Kill);
    h.stop().await;
}

/// An interrupt can empty the agent's queue. The message the owner stopped stays stopped; one
/// behind it is given again.
#[tokio::test]
async fn a_message_the_agent_dropped_is_given_again_unless_the_owner_stopped_it() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    let mut agent = answered_once(&mut h, &mut a).await;
    let stopped = a.send(&thread_id, "Build it").await;
    agent.message().await;
    turn_starts(&agent, "t2").await;
    let behind = a.send(&thread_id, "Then test it").await;
    a.send_now(&thread_id, &behind).await;
    agent.given_now().await;
    for output in [
        Output::Stopped(Some(stopped.clone())),
        Output::Dropped(behind.clone()),
    ] {
        agent.output.send(output).await.unwrap();
    }
    agent
        .emit(ThreadEvent::TurnEnded {
            turn_id: TurnId("t2".into()),
            outcome: TurnOutcome::Stopped,
            usage: Some(usage()),
        })
        .await;
    assert_eq!(agent.message().await.0, behind);
    a.sync().await;
    assert!(agent.alive(), "the stopped one was given again");
    let chat = a.open(&thread_id).await;
    assert_eq!(
        messages_of(&chat.items),
        [
            ("Hello", false),
            ("Build it", false),
            ("Then test it", false)
        ]
    );
    h.stop().await;
}

/// Given again it could be dropped again, and so on without end.
#[tokio::test]
async fn a_message_dropped_for_no_reason_waits_for_retry() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    let mut agent = answered_once(&mut h, &mut a).await;
    let sent = a.send(&thread_id, "Build it").await;
    agent.message().await;
    turn_starts(&agent, "t2").await;
    agent
        .output
        .send(Output::Dropped(sent.clone()))
        .await
        .unwrap();
    turn_ends(&agent, "t2").await;
    a.thread_events_until(is_status(ThreadStatus::Failed)).await;
    agent.exit_with(0, "").await;
    a.call::<ThreadRetry>(ThreadRetryParams { thread_id })
        .await
        .unwrap();
    assert_eq!(h.agent().await.message().await.0, sent);
    h.stop().await;
}

/// From the phone, as a message typed here would.
#[tokio::test]
async fn a_turn_started_elsewhere_leaves_out_what_waits_for_retry() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    a.send(&thread_id, "First").await;
    h.agent().await.exit_with(3, "Error: boom").await;
    a.thread_events_until(is_status(ThreadStatus::Failed)).await;
    a.call::<ThreadRemoteControl>(ThreadRemoteControlParams {
        thread_id: thread_id.clone(),
        enabled: true,
    })
    .await
    .unwrap();
    let mut agent = h.agent().await;
    assert_eq!(agent.input().await, Input::RemoteControl { enabled: true });
    turn_starts(&agent, "t1").await;
    a.thread_events_until(is_status(ThreadStatus::Running))
        .await;
    a.sync().await;
    assert!(agent.alive(), "it was given the message");
    let chat = a.open(&thread_id).await;
    assert_eq!(messages_of(&chat.items), [("First", false)]);
    h.stop().await;
}

/// Each was behind a turn that ended, and shows as sent: the turn that runs is the first's.
#[tokio::test]
async fn a_turn_of_a_message_that_waited_is_carried_on_with_the_next_one_behind_it() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    let mut agent = answered_once(&mut h, &mut a).await;
    a.send(&thread_id, "Build it").await;
    agent.takes_next().await;
    turn_starts(&agent, "t2").await;
    let second = a.send(&thread_id, "Then test it").await;
    let third = a.send(&thread_id, "Then ship it").await;
    turn_ends(&agent, "t2").await;
    agent.takes(&second).await;
    turn_starts(&agent, "t3").await;
    agent.die_closing("t3").await;
    let mut resumed = h.agent().await;
    assert!(resumed.spec.continue_interrupted, "a turn was cut off");
    turn_starts(&resumed, "t4").await;
    turn_ends(&resumed, "t4").await;
    assert_eq!(resumed.message().await.0, third);
    h.stop().await;
}

/// The Claude driver's mapper between the chat and a Claude Code the test plays line by line.
struct MappedDriver(mpsc::UnboundedSender<Cli>);

struct Cli {
    spec: ThreadStart,
    written: mpsc::UnboundedReceiver<Value>,
    lines: mpsc::UnboundedSender<Value>,
}

impl AgentDriver for MappedDriver {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn start(&self, spec: ThreadStart, _: &str) -> BoxFuture<'static, io::Result<Running>> {
        let (input_tx, mut input) = mpsc::channel(64);
        let (output, output_rx) = mpsc::channel(256);
        let (write, written) = mpsc::unbounded_channel();
        let (lines, mut line) = mpsc::unbounded_channel::<Value>();
        let mut mapper = Mapper::new(&spec, &uuid::Uuid::now_v7().to_string());
        let _ = self.0.send(Cli {
            spec,
            written,
            lines,
        });
        tokio::spawn(async move {
            let _ = write.send(serde_json::from_str(&mapper.initialize()).unwrap());
            loop {
                let (effects, over) = tokio::select! {
                    biased;
                    input = input.recv() => match input {
                        None | Some(Input::Kill) => (mapper.exited(0), true),
                        Some(input) => (mapper.input(input), false),
                    },
                    line = line.recv() => match line {
                        None => (mapper.exited(0), true),
                        Some(line) => (mapper.line(&line.to_string(), 0), false),
                    },
                };
                for effect in effects {
                    if let Effect::Write(line) = &effect {
                        let _ = write.send(serde_json::from_str(line).unwrap());
                    }
                    if let Some(said) = said(effect) {
                        let _ = output.send(said).await;
                    }
                }
                if over {
                    let exit = Exit {
                        code: Some(1),
                        stderr_tail: "it crashed".into(),
                    };
                    let _ = output.send(Output::Exited(exit)).await;
                    return;
                }
            }
        });
        Box::pin(async move {
            Ok(Running {
                input: input_tx,
                output: output_rx,
                link: None,
            })
        })
    }
}

impl Cli {
    /// The next message or request of this kind it is sent; the ones before it are passed over.
    async fn next(&mut self, is: impl Fn(&Value) -> bool) -> Value {
        tokio::time::timeout(TIMEOUT, async {
            loop {
                let line = self.written.recv().await.expect("its input was closed");
                if is(&line) {
                    return line;
                }
            }
        })
        .await
        .expect("nothing like that was written")
    }

    /// The text and the uuid of the next message.
    async fn message(&mut self) -> (String, String) {
        let line = self.next(|line| line["type"] == "user").await;
        let text = line["message"]["content"][0]["text"].as_str().unwrap();
        (text.into(), line["uuid"].as_str().unwrap().into())
    }

    /// Answers the next request of this subtype.
    async fn replies(&mut self, subtype: &str, response: Value) {
        let line = self
            .next(|line| line["request"]["subtype"] == subtype)
            .await;
        self.says(json!({"type": "control_response", "response": {
            "subtype": "success",
            "request_id": line["request_id"],
            "response": response,
        }}));
    }

    fn says(&self, line: Value) {
        self.lines.send(line).unwrap();
    }

    fn starts_on(&self, uuid: &str) {
        self.says(json!({"type": "command_lifecycle", "command_uuid": uuid, "state": "started"}));
    }

    fn answers(&self, text: &str) {
        self.says(
            json!({"type": "assistant", "session_id": "s-1", "parent_tool_use_id": null,
            "message": {"id": text, "type": "message", "role": "assistant", "model": "m",
                "content": [{"type": "text", "text": text}]}}),
        );
    }

    fn ends_turn(&self) {
        self.says(
            json!({"type": "result", "subtype": "success", "is_error": false,
            "session_id": "s-1", "usage": {"input_tokens": 1, "output_tokens": 1}}),
        );
    }

    /// A whole turn on this message.
    fn does(&self, uuid: &str, answer: &str) {
        self.starts_on(uuid);
        self.answers(answer);
        self.ends_turn();
    }

    /// Nothing more was written to it that counts as a message.
    fn no_message(&mut self) {
        while let Ok(line) = self.written.try_recv() {
            assert_ne!(line["type"], "user", "{line}");
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum End {
    Death,
    Quit,
    Freeze,
}

const ENDS: [End; 3] = [End::Death, End::Quit, End::Freeze];

/// A chat with one answered turn, whose Claude Code the test plays.
struct Mapped {
    h: Harness,
    a: Client,
    clis: mpsc::UnboundedReceiver<Cli>,
    thread_id: ThreadId,
}

impl Mapped {
    async fn new() -> (Mapped, Cli) {
        let (starts, clis) = mpsc::unbounded_channel();
        let driver: Arc<dyn AgentDriver> = Arc::new(MappedDriver(starts));
        let mut h = Harness::with(|config| config.drivers.register(driver.clone())).await;
        h.driver = driver;
        let a = h.client().await;
        let thread_id = h.thread.id.clone();
        let mut lab = Mapped {
            h,
            a,
            clis,
            thread_id,
        };
        lab.a.open(&lab.thread_id).await;
        lab.send("Hello").await;
        let mut cli = lab.cli().await;
        let (_, uuid) = cli.message().await;
        cli.starts_on(&uuid);
        cli.answers("Hi");
        cli.ends_turn();
        lab.a
            .thread_events_until(is_status(ThreadStatus::Idle))
            .await;
        (lab, cli)
    }

    async fn cli(&mut self) -> Cli {
        tokio::time::timeout(TIMEOUT, self.clis.recv())
            .await
            .expect("no agent was started")
            .unwrap()
    }

    async fn send(&mut self, text: &str) -> ItemId {
        self.a.send(&self.thread_id, text).await
    }

    async fn send_now(&mut self, item_id: &ItemId) {
        let params = ThreadSendNowParams {
            thread_id: self.thread_id.clone(),
            item_id: item_id.clone(),
        };
        self.a.call::<ThreadSendNow>(params).await.unwrap();
    }

    async fn stop_turn(&mut self) {
        let params = ThreadStopParams {
            thread_id: self.thread_id.clone(),
        };
        self.a.call::<ThreadStop>(params).await.unwrap();
    }

    async fn status(&mut self) -> ThreadStatus {
        self.a.open(&self.thread_id).await.thread.status
    }

    /// The chat is over with what the owner stopped: it is idle, no agent was started for it, and
    /// the next message goes to a new one alone.
    async fn is_done(&mut self, case: &str) {
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        while self.status().await != ThreadStatus::Idle {
            assert!(tokio::time::Instant::now() < deadline, "not idle: {case}");
            feresa_testing::look_again().await;
        }
        assert!(self.clis.try_recv().is_err(), "an agent started: {case}");
        let chat = self.a.open(&self.thread_id).await;
        assert_eq!(
            messages_of(&chat.items),
            [("Hello", false), ("Build it", false)],
            "{case}"
        );
        let mut next = {
            self.send("Go on").await;
            self.cli().await
        };
        assert!(!next.spec.continue_interrupted, "{case}");
        assert_eq!(next.message().await.0, "Go on", "{case}");
        self.a.sync().await;
        next.no_message();
    }

    /// Has the next agent carry on a turn that answers "Build it".
    async fn resuming(&mut self, mut cli: Cli) -> Cli {
        self.send("Build it").await;
        let (_, uuid) = cli.message().await;
        cli.starts_on(&uuid);
        cli.answers("Building");
        self.a.thread_events_until(is_answer).await;
        drop(cli);
        let next = self.cli().await;
        assert!(next.spec.continue_interrupted);
        next
    }

    /// Ends the agent, and opens the chat again where that takes the owner to look at it.
    async fn ends(&mut self, end: End, cli: Cli) {
        match end {
            End::Death => drop(cli),
            End::Quit => {
                self.h.restart().await;
                self.a = self.h.client().await;
            }
            End::Freeze => {
                put(&self.h, moving()).await;
                let core = self.h.running().core.clone();
                core.threads
                    .freeze(&core, &self.h.session.id)
                    .await
                    .unwrap();
                put(&self.h, SessionPlace::Here).await;
            }
        }
        self.a.open(&self.thread_id).await;
    }

    async fn stop(self) {
        self.h.stop().await;
    }
}

fn is_answer(event: &ThreadEvent) -> bool {
    matches!(event, ThreadEvent::Upsert { item }
        if matches!(item.body, ItemBody::AssistantText { .. }))
}

/// The queued messages that show as the agent's.
fn given(items: &[Item]) -> Vec<ItemId> {
    let items = items.iter().filter(|item| {
        matches!(
            item.body,
            ItemBody::UserMessage {
                queued: true,
                given: true,
                ..
            }
        )
    });
    items.map(|item| item.id.clone()).collect()
}

#[tokio::test]
async fn a_message_sent_now_waits_like_the_others_once_its_agent_failed() {
    let mut q = Queue::behind(&["Then test it"]).await;
    let thread_id = q.thread();
    let id = q.ids[0].clone();
    q.a.send_now(&thread_id, &id).await;
    assert_eq!(q.agent.given_now().await, id);
    let mut again = q.h.client().await;
    assert_eq!(
        given(&again.open(&thread_id).await.items),
        std::slice::from_ref(&id)
    );
    q.a.events.clear();
    q.agent.exit_with(3, "Error: boom").await;
    let events = q.a.thread_events_until(is_upsert_of(&id)).await;
    assert!(matches!(
        &events.last().unwrap().event,
        ThreadEvent::Upsert { item } if matches!(
            item.body,
            ItemBody::UserMessage { queued: true, given: false, .. }
        )
    ));
    q.h.stop().await;
}

/// Send now gives the second to the agent too, and the first stays before it.
#[tokio::test]
async fn both_messages_go_to_the_next_agent_when_it_ends_after_send_now() {
    for end in ENDS {
        let (mut lab, mut cli) = Mapped::new().await;
        lab.send("Build it").await;
        let second = lab.send("Then test it").await;
        assert_eq!(cli.message().await.0, "Build it");
        lab.send_now(&second).await;
        assert_eq!(cli.message().await.0, "Then test it");
        lab.ends(end, cli).await;

        let mut next = lab.cli().await;
        assert!(!next.spec.continue_interrupted, "{end:?}");
        let (text, uuid) = next.message().await;
        assert_eq!(text, "Build it", "{end:?}");
        next.does(&uuid, "Built");
        assert_eq!(next.message().await.0, "Then test it", "{end:?}");
        lab.a.sync().await;
        next.no_message();
        lab.stop().await;
    }
}

#[tokio::test]
async fn a_turn_that_started_after_send_now_is_carried_on() {
    for end in ENDS {
        let (mut lab, mut cli) = Mapped::new().await;
        lab.send("Build it").await;
        let second = lab.send("Then test it").await;
        let (_, first_uuid) = cli.message().await;
        lab.send_now(&second).await;
        cli.message().await;
        cli.starts_on(&first_uuid);
        cli.answers("Building");
        lab.a
            .thread_events_until(|event| {
                matches!(event, ThreadEvent::Upsert { item }
                    if matches!(item.body, ItemBody::AssistantText { .. }))
            })
            .await;
        lab.ends(end, cli).await;

        let mut next = lab.cli().await;
        assert!(next.spec.continue_interrupted, "{end:?}");
        next.does("its own", "Built");
        assert_eq!(next.message().await.0, "Then test it", "{end:?}");
        lab.a.sync().await;
        next.no_message();
        lab.stop().await;
    }
}

/// Not even by the next agent, whichever way this one ends.
#[tokio::test]
async fn a_message_stopped_before_claude_started_on_it_is_never_given_again() {
    for end in ENDS {
        let (mut lab, mut cli) = Mapped::new().await;
        lab.send("Build it").await;
        lab.send("Then test it").await;
        lab.stop_turn().await;
        cli.next(|line| line["request"]["subtype"] == "interrupt")
            .await;
        lab.ends(end, cli).await;

        let mut next = lab.cli().await;
        assert!(!next.spec.continue_interrupted, "{end:?}");
        assert_eq!(next.message().await.0, "Then test it", "{end:?}");
        lab.a.sync().await;
        next.no_message();
        let chat = lab.a.open(&lab.thread_id).await;
        let shown = messages_of(&chat.items);
        assert_eq!(shown[1], ("Build it", false), "{end:?}");
        lab.stop().await;
    }
}

/// The stop was for the message the turn was opened for, which Claude Code let go of.
#[tokio::test]
async fn a_turn_of_the_message_behind_a_stopped_one_is_carried_on() {
    for end in ENDS {
        let (mut lab, mut cli) = Mapped::new().await;
        lab.send("Build it").await;
        let second = lab.send("Then test it").await;
        cli.message().await;
        lab.send_now(&second).await;
        let (_, second_uuid) = cli.message().await;
        lab.stop_turn().await;
        cli.replies("interrupt", json!({"still_queued": [second_uuid]}))
            .await;
        cli.starts_on(&second_uuid);
        cli.answers("Testing");
        lab.a
            .thread_events_until(|event| {
                matches!(event, ThreadEvent::Upsert { item }
                    if matches!(item.body, ItemBody::AssistantText { .. }))
            })
            .await;
        lab.ends(end, cli).await;

        let mut next = lab.cli().await;
        assert!(next.spec.continue_interrupted, "{end:?}");
        lab.a.sync().await;
        next.no_message();
        lab.stop().await;
    }
}

/// A turn Claude Code runs by itself shows no start until its end.
#[tokio::test]
async fn an_agent_at_work_keeps_the_messages_it_has_not_started_on() {
    let mut h = Harness::with(|config| {
        config.policy.unread_timeout = Duration::from_secs(4);
    })
    .await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    let mut agent = answered_once(&mut h, &mut a).await;
    a.send(&thread_id, "Build it").await;
    agent.takes_next().await;
    turn_starts(&agent, "t2").await;
    let behind = a.send(&thread_id, "Then test it").await;
    a.send_now(&thread_id, &behind).await;
    assert_eq!(agent.given_now().await, behind);
    turn_ends(&agent, "t2").await;
    for at in 0..10 {
        feresa_testing::pause(
            Duration::from_millis(500),
            "between reports; together longer than the limit, and each far shorter",
        )
        .await;
        agent
            .emit(ThreadEvent::Upsert {
                item: text(&format!("report-{at}"), "Still at it", false),
            })
            .await;
    }
    a.sync().await;
    assert!(agent.alive(), "ended while it worked");
    assert_eq!(agent.input().await, Input::Kill);
    agent.exit_with(1, "").await;
    assert_eq!(h.agent().await.message().await.0, behind);
    h.stop().await;
}

/// The agent may have done part of it, so it is not given again without the owner's word.
#[tokio::test]
async fn a_message_no_agent_answered_waits_for_retry() {
    for end in ENDS {
        let (mut lab, mut cli) = Mapped::new().await;
        lab.send("Build it").await;
        lab.send("Then test it").await;
        let (_, uuid) = cli.message().await;
        cli.starts_on(&uuid);
        lab.a.sync().await;
        lab.ends(end, cli).await;

        let mut next = lab.cli().await;
        assert!(next.spec.continue_interrupted, "{end:?}");
        next.replies("initialize", json!({"commands": []})).await;
        lab.a
            .thread_events_until(is_status(ThreadStatus::Failed))
            .await;
        next.no_message();
        let chat = lab.a.open(&lab.thread_id).await;
        let said = chat
            .items
            .iter()
            .filter_map(|item| notice_text(item, NoticeKind::Error))
            .next_back();
        assert_eq!(
            said.as_deref(),
            Some(
                "Claude Code stopped before it answered your message, and may have done part of it. Retry sends your message again."
            ),
            "{end:?}"
        );

        let params = ThreadRetryParams {
            thread_id: lab.thread_id.clone(),
        };
        lab.a.call::<ThreadRetry>(params).await.unwrap();
        let mut last = lab.cli().await;
        assert!(!last.spec.continue_interrupted, "{end:?}");
        let (text, uuid) = last.message().await;
        assert_eq!(text, "Build it", "{end:?}");
        last.does(&uuid, "Built");
        assert_eq!(last.message().await.0, "Then test it", "{end:?}");
        lab.stop().await;
    }
}

/// Claude Code lets go of the first and starts on the second in the turn opened for the first.
#[tokio::test]
async fn a_message_dropped_for_the_one_behind_it_is_given_again() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    let mut agent = answered_once(&mut h, &mut a).await;
    let first = a.send(&thread_id, "Build it").await;
    agent.message().await;
    turn_starts(&agent, "t2").await;
    let second = a.send(&thread_id, "Then test it").await;
    a.send_now(&thread_id, &second).await;
    agent.given_now().await;
    let dropped = Output::Dropped(first.clone());
    agent.output.send(dropped).await.unwrap();
    agent.takes(&second).await;
    turn_ends(&agent, "t2").await;
    assert_eq!(agent.message().await.0, first);
    h.stop().await;
}

#[tokio::test]
async fn a_stopped_turn_with_nothing_behind_it_is_over_however_its_agent_ends() {
    for end in ENDS {
        for (begun, answered) in [(false, false), (true, false), (true, true)] {
            let case = format!("{end:?}, begun: {begun}, answered: {answered}");
            let (mut lab, mut cli) = Mapped::new().await;
            lab.send("Build it").await;
            let (_, uuid) = cli.message().await;
            if begun {
                cli.starts_on(&uuid);
            }
            if answered {
                cli.answers("Building");
                lab.a.thread_events_until(is_answer).await;
            }
            lab.stop_turn().await;
            cli.next(|line| line["request"]["subtype"] == "interrupt")
                .await;
            lab.ends(end, cli).await;
            lab.is_done(&case).await;
            lab.stop().await;
        }
    }
}

/// Also when Claude Code starts on the turn all the same.
#[tokio::test]
async fn a_turn_stopped_as_it_is_carried_on_is_over_however_its_agent_ends() {
    for end in ENDS {
        for starts in [false, true] {
            let case = format!("{end:?}, starts: {starts}");
            let (mut lab, cli) = Mapped::new().await;
            let mut resumed = lab.resuming(cli).await;
            lab.stop_turn().await;
            resumed
                .next(|line| line["request"]["subtype"] == "interrupt")
                .await;
            if starts {
                resumed.starts_on("its own");
                resumed.answers("Building on");
                lab.a
                    .thread_events_until(|event| {
                        matches!(event, ThreadEvent::Upsert { item }
                            if matches!(&item.body, ItemBody::AssistantText { text, .. }
                                if text == "Building on"))
                    })
                    .await;
            }
            lab.ends(end, resumed).await;
            lab.is_done(&case).await;
            lab.stop().await;
        }
    }
}

#[tokio::test]
async fn one_stop_ends_an_agent_that_crashes_each_time_it_is_resumed() {
    let (mut lab, cli) = Mapped::new().await;
    drop(lab.resuming(cli).await);
    let again = lab.cli().await;
    assert!(again.spec.continue_interrupted);
    lab.stop_turn().await;
    drop(again);
    lab.is_done("crashing").await;
    lab.stop().await;
}

/// The stop is for the turn: the messages behind it go out next, as after any stopped turn.
#[tokio::test]
async fn a_stop_as_a_turn_is_carried_on_leaves_the_messages_behind_it_queued() {
    let (mut lab, mut cli) = Mapped::new().await;
    lab.send("Build it").await;
    let (_, uuid) = cli.message().await;
    cli.starts_on(&uuid);
    cli.answers("Building");
    lab.a.thread_events_until(is_answer).await;
    lab.send("Then test it").await;
    lab.send("Then ship it").await;
    drop(cli);
    let mut resumed = lab.cli().await;
    assert!(resumed.spec.continue_interrupted);
    lab.stop_turn().await;
    let chat = lab.a.open(&lab.thread_id).await;
    assert_eq!(
        messages_of(&chat.items)[2..],
        [("Then test it", true), ("Then ship it", true)]
    );
    resumed
        .replies("interrupt", json!({"still_queued": []}))
        .await;
    resumed.starts_on("its own");
    resumed.says(
        json!({"type": "result", "subtype": "error_during_execution", "is_error": true,
        "terminal_reason": "aborted_streaming", "session_id": "s-1", "errors": []}),
    );
    for text in ["Then test it", "Then ship it"] {
        let (given, uuid) = resumed.message().await;
        assert_eq!(given, text);
        resumed.does(&uuid, "Done");
    }
    lab.stop().await;
}

/// The owner wants the message, only not the turn before it.
#[tokio::test]
async fn a_message_sent_after_the_stop_of_a_resumed_turn_goes_to_the_next_agent() {
    for end in ENDS {
        let (mut lab, cli) = Mapped::new().await;
        let resumed = lab.resuming(cli).await;
        lab.stop_turn().await;
        lab.send("Go on").await;
        lab.ends(end, resumed).await;
        let mut next = lab.cli().await;
        assert!(!next.spec.continue_interrupted, "{end:?}");
        assert_eq!(next.message().await.0, "Go on", "{end:?}");
        lab.a.sync().await;
        next.no_message();
        lab.stop().await;
    }
}

fn worked_on(events: &[ThreadEventData], id: &ItemId) -> Vec<Worked> {
    let found = events.iter().filter_map(|event| match &event.event {
        ThreadEvent::Upsert { item } if item.id == *id => match &item.body {
            ItemBody::UserMessage { worked, .. } => *worked,
            _ => None,
        },
        _ => None,
    });
    found.collect()
}

#[tokio::test]
async fn a_message_keeps_how_long_the_agent_worked_on_it() {
    let mut h = harness().await;
    let mut a = h.client().await;
    let thread_id = h.thread.id.clone();
    a.open(&thread_id).await;
    let first = a.send(&thread_id, "Look around").await;
    let mut agent = h.agent().await;
    agent.takes_next().await;
    let begun = |event: &ThreadEvent| matches!(event, ThreadEvent::Upsert { item } if matches!(&item.body, ItemBody::UserMessage { worked: Some(worked), .. } if worked.since_ms.is_some()));
    let counts = |event: &ThreadEvent| matches!(event, ThreadEvent::Upsert { item } if matches!(&item.body, ItemBody::UserMessage { worked: Some(worked), .. } if worked.since_ms.is_none()));

    turn_starts(&agent, "t1").await;
    let mut events = a.thread_events_until(begun).await;
    feresa_testing::pause(Duration::from_millis(30), "the time itself is counted").await;
    turn_ends(&agent, "t1").await;
    events.extend(a.thread_events_until(counts).await);
    let [started, ended] = worked_on(&events, &first)[..] else {
        panic!("{events:?}");
    };
    assert!(started.since_ms.is_some() && started.ms == 0);
    assert!(ended.ms >= 30, "{ended:?}");
    assert_eq!(ended.outcome, Some(TurnOutcome::Completed));

    // A turn a background agent wakes it for adds to the same message.
    turn_starts(&agent, "t2").await;
    let mut events = a.thread_events_until(begun).await;
    feresa_testing::pause(Duration::from_millis(30), "the time itself is counted").await;
    turn_ends(&agent, "t2").await;
    events.extend(a.thread_events_until(counts).await);
    let [woken, again] = worked_on(&events, &first)[..] else {
        panic!("{events:?}");
    };
    assert_eq!((woken.ms, woken.outcome), (ended.ms, ended.outcome));
    assert!(again.ms >= ended.ms + 30, "{again:?}");

    // The next message has its own, and the core going down in the middle ends it.
    let second = a.send(&thread_id, "Go on").await;
    agent.takes_next().await;
    turn_starts(&agent, "t3").await;
    a.thread_events_until(|event| matches!(event, ThreadEvent::Upsert { item } if item.id == second && matches!(&item.body, ItemBody::UserMessage { worked: Some(_), .. }))).await;
    a.sync().await;
    drop(a);
    h.restart().await;
    let mut a = h.client().await;
    let snapshot = a.open(&thread_id).await;
    let kept: Vec<Worked> = (snapshot.items.iter())
        .filter_map(|item| match &item.body {
            ItemBody::UserMessage { worked, .. } => *worked,
            _ => None,
        })
        .collect();
    assert_eq!(kept[0], again);
    assert_eq!(kept[1].since_ms, None, "nothing works on it");
    h.stop().await;
}
