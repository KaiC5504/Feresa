//! The save point against an agent the test plays by hand, marks included, on a `LocalHost`
//! with tapes: a save never holds more than its position says, and what a reattach hands back
//! as already shown stays off the live path.

use std::collections::VecDeque;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feresa_agents::claude::{Position, ReplayFailure, SpawnTag};
use feresa_agents::driver::Output;
use feresa_agents::host::{Child, ChildKey, LocalHost, Mode, ProcessHost, SpawnSpec};
use feresa_agents::{
    AgentDriver, ChildLink, Exit, Input, Reattach, Reattached, Running, ThreadStart,
};
use feresa_core::store::sessions;
use feresa_core::{CoreConfig, DB_FILE, RunningCore, Stop, TAPES_DIR, base_router};
use feresa_protocol::*;
use futures_util::future::BoxFuture;
use futures_util::{SinkExt, StreamExt};
use rusqlite::Connection;
use serde_json::Value;
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

const TIMEOUT: Duration = Duration::from_secs(60);

/// Runs each agent as a real host child, so the core marks and saves as it does for Claude,
/// while the test plays every output and mark itself.
struct MarkedDriver {
    host: Arc<LocalHost>,
    agents: mpsc::UnboundedSender<Agent>,
    /// What the next reattach hands back as already shown.
    silent: Mutex<Vec<Output>>,
    given: Mutex<Vec<ItemId>>,
}

struct Agent {
    input: mpsc::Receiver<Input>,
    output: mpsc::Sender<Output>,
    /// For a reattached agent, the position the chat's save gave it.
    saved: Option<Position>,
    _child: Child,
}

/// `sort` waits for the end of its input before it writes anything, so the child stays
/// silent and alive until it is ended.
fn quiet_program() -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    PathBuf::from(root).join("System32").join("sort.exe")
}

impl AgentDriver for MarkedDriver {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn start(&self, spec: ThreadStart, thread_id: &str) -> BoxFuture<'static, io::Result<Running>> {
        let host = self.host.clone();
        let agents = self.agents.clone();
        let tag = SpawnTag::new(thread_id, "marked", spec.clone())
            .encode()
            .unwrap();
        Box::pin(async move {
            let child = host
                .spawn(SpawnSpec {
                    key: ChildKey(uuid::Uuid::now_v7().to_string()),
                    mode: Mode::Piped,
                    exe: quiet_program(),
                    args: Vec::new(),
                    cwd: spec.cwd,
                    env: std::env::vars_os().collect(),
                    initial_input: Vec::new(),
                    tag,
                    tape: true,
                })
                .await?;
            Ok(play(&agents, child, None))
        })
    }

    fn reattach(&self, r: Reattach) -> BoxFuture<'static, Result<Reattached, ReplayFailure>> {
        let silent = std::mem::take(&mut *self.silent.lock().unwrap());
        let given = std::mem::take(&mut *self.given.lock().unwrap());
        let running = play(&self.agents, r.child, Some(r.saved));
        Box::pin(async move {
            Ok(Reattached {
                running,
                silent,
                given,
            })
        })
    }
}

fn play(agents: &mpsc::UnboundedSender<Agent>, child: Child, saved: Option<Position>) -> Running {
    let (input_tx, input) = mpsc::channel(64);
    let (output, output_rx) = mpsc::channel(64);
    let link = ChildLink {
        key: child.key.clone(),
        pid: child.pid,
        control: child.control.clone(),
    };
    let _ = agents.send(Agent {
        input,
        output,
        saved,
        _child: child,
    });
    Running {
        input: input_tx,
        output: output_rx,
        link: Some(link),
    }
}

impl Agent {
    async fn send(&self, output: Output) {
        self.output.send(output).await.unwrap();
    }

    async fn emit(&self, event: ThreadEvent) {
        self.send(Output::Event(event)).await;
    }

    async fn mark(&self, position: Position) {
        self.send(Output::Mark(position)).await;
    }

    async fn input(&mut self) -> Input {
        tokio::time::timeout(TIMEOUT, self.input.recv())
            .await
            .expect("the agent got no input")
            .expect("the agent was dropped")
    }

    /// The text of the next input, which must be a message.
    async fn message(&mut self) -> String {
        match self.input().await {
            Input::Send { text, .. } => text,
            other => panic!("expected a message, got {other:?}"),
        }
    }

    async fn exits(&self) {
        self.send(Output::Exited(Exit {
            code: Some(1),
            stderr_tail: String::new(),
        }))
        .await;
    }
}

fn turn_started(turn: &str) -> ThreadEvent {
    ThreadEvent::TurnStarted {
        turn_id: TurnId(turn.into()),
    }
}

fn at(seq: u64) -> Position {
    Position {
        seq,
        out_bytes: seq * 100,
        writes: 1,
    }
}

fn text(id: &str, text: &str) -> Item {
    Item {
        id: ItemId(id.into()),
        turn_id: Some(TurnId("t1".into())),
        parent_id: None,
        at_ms: 1_766_200_000_000,
        body: ItemBody::AssistantText {
            text: text.into(),
            streaming: false,
        },
    }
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

/// A whole turn as the agent reports it: started, answered `one`, ended, idle.
fn answered_turn() -> Vec<Output> {
    vec![
        Output::AgentSession("session-1".into()),
        Output::Event(ThreadEvent::TurnStarted {
            turn_id: TurnId("t1".into()),
        }),
        Output::Event(ThreadEvent::Upsert {
            item: text("a1", "one"),
        }),
        Output::Event(ThreadEvent::TurnEnded {
            turn_id: TurnId("t1".into()),
            outcome: TurnOutcome::Completed,
            usage: Some(usage()),
        }),
        Output::Event(ThreadEvent::Status {
            status: ThreadStatus::Idle,
        }),
    ]
}

/// A data folder with one chat, and the host and driver both cores share.
struct Lab {
    dir: feresa_testing::TempDir,
    folder: feresa_testing::TempDir,
    host: Arc<LocalHost>,
    driver: Arc<MarkedDriver>,
    agents: mpsc::UnboundedReceiver<Agent>,
    session: SessionId,
    thread: ThreadId,
}

/// What the database holds for the chat.
#[derive(Debug, PartialEq)]
struct Saved {
    key: Option<String>,
    position: Position,
    seq: u64,
    items: usize,
}

impl Lab {
    async fn new() -> (Lab, RunningCore, Client) {
        let dir = feresa_testing::tempdir().unwrap();
        let host = LocalHost::new(Some(dir.path().join(TAPES_DIR)));
        let (agents_tx, agents) = mpsc::unbounded_channel();
        let mut lab = Lab {
            dir,
            folder: feresa_testing::tempdir().unwrap(),
            driver: Arc::new(MarkedDriver {
                host: host.clone(),
                agents: agents_tx,
                silent: Mutex::new(Vec::new()),
                given: Mutex::new(Vec::new()),
            }),
            host,
            agents,
            session: SessionId(String::new()),
            thread: ThreadId(String::new()),
        };
        let running = lab.start().await;
        let mut client = Client::connect(&running).await;
        let project = client
            .call::<ProjectAdd>(ProjectAddParams {
                path: lab.folder.path().to_str().unwrap().into(),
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
        lab.session = session.id;
        lab.thread = thread.id;
        (lab, running, client)
    }

    async fn start(&self) -> RunningCore {
        let mut config = CoreConfig::new(self.dir.path().to_path_buf(), true);
        config.host = Some(self.host.clone());
        config.drivers.register(self.driver.clone());
        feresa_core::start(config, base_router())
            .await
            .unwrap_or_else(|_| panic!("the core failed to start"))
    }

    async fn agent(&mut self) -> Agent {
        tokio::time::timeout(TIMEOUT, self.agents.recv())
            .await
            .expect("no agent was started")
            .unwrap()
    }

    async fn put(&self, running: &RunningCore, place: SessionPlace) {
        let id = self.session.clone();
        let store = &running.core.store;
        store
            .call(move |db| {
                let (_, epoch) = sessions::place(db, &id)?.unwrap();
                sessions::set_place(db, &id, &place, epoch)
            })
            .await
            .unwrap()
            .unwrap();
    }

    /// Stops a core the way an update does; `agent` answers the Detach as a driver does.
    async fn hand_over(&self, running: RunningCore, agent: Agent) {
        let core = running.core.clone();
        let handing = tokio::spawn(async move { core.threads.handover().await });
        expect_detach(agent).await;
        handing.await.unwrap();
        self.host.detach().await;
        running.stop(Stop::Handover).await;
    }

    async fn finish(self, running: RunningCore) {
        running.stop(Stop::Quit).await;
        self.host.shutdown().await;
    }

    fn db(&self) -> Connection {
        Connection::open(self.dir.path().join(DB_FILE)).unwrap()
    }

    fn saved(&self) -> Saved {
        let db = self.db();
        let (key, seq, tape_seq, out_bytes, writes): (Option<String>, i64, i64, i64, i64) = db
            .query_row(
                "SELECT agent_key, seq, tape_seq, tape_out, tape_writes FROM thread_state
                 WHERE thread_id = ?1",
                [&self.thread.0],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .unwrap();
        let items: i64 = db
            .query_row(
                "SELECT count(*) FROM items WHERE thread_id = ?1",
                [&self.thread.0],
                |row| row.get(0),
            )
            .unwrap();
        Saved {
            key,
            position: Position {
                seq: tape_seq as u64,
                out_bytes: out_bytes as u64,
                writes: writes as u64,
            },
            seq: seq as u64,
            items: items as usize,
        }
    }

    fn unread(&self) -> bool {
        self.db()
            .query_row(
                "SELECT unread FROM threads WHERE id = ?1",
                [&self.thread.0],
                |row| row.get(0),
            )
            .unwrap()
    }

    /// Waits for the save at `position`.
    async fn saved_at(&self, position: Position) -> Saved {
        let deadline = tokio::time::Instant::now() + TIMEOUT;
        loop {
            let saved = self.saved();
            if saved.position == position {
                return saved;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "never saved at {position:?}; the save holds {saved:?}"
            );
            feresa_testing::look_again().await;
        }
    }
}

/// Answers the Detach a handover ends with: the driver stops, leaving the child running.
async fn expect_detach(mut agent: Agent) {
    assert_eq!(agent.input().await, Input::Detach);
    drop(agent);
}

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Client {
    ws: Ws,
    next_id: u64,
    events: VecDeque<(String, Value)>,
}

impl Client {
    async fn connect(running: &RunningCore) -> Client {
        let mut request = format!("ws://127.0.0.1:{}/", running.port)
            .into_client_request()
            .unwrap();
        request.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_str(&format!("feresa.v1, feresa.token.{}", running.token)).unwrap(),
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
                client: "save point tests".into(),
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

    /// Reads the chat's events until one matches.
    async fn until_event(&mut self, wanted: impl Fn(&ThreadEvent) -> bool) -> ThreadEventData {
        loop {
            while let Some((name, data)) = self.events.pop_front() {
                if name != OnThreadEvent::NAME {
                    continue;
                }
                let data: ThreadEventData = serde_json::from_value(data).unwrap();
                if wanted(&data.event) {
                    return data;
                }
            }
            match self.read_frame().await {
                ServerFrame::Event { event, data } => self.events.push_back((event, data)),
                other => panic!("unexpected frame {other:?}"),
            }
        }
    }

    async fn open(&mut self, thread: &ThreadId) -> ThreadSnapshot {
        self.call::<ThreadOpen>(ThreadOpenParams {
            thread_id: thread.clone(),
            tail: None,
        })
        .await
        .unwrap()
    }

    /// Answered by the chat's task once it has finished whatever it was doing.
    async fn items(&mut self, thread: &ThreadId) -> Vec<Item> {
        self.call::<ThreadItems>(ThreadItemsParams {
            thread_id: thread.clone(),
            start: 0,
            limit: 1000,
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
}

fn is_status(status: ThreadStatus) -> impl Fn(&ThreadEvent) -> bool {
    move |event| matches!(event, ThreadEvent::Status { status: s } if *s == status)
}

fn upserts(id: &'static str) -> impl Fn(&ThreadEvent) -> bool {
    move |event| matches!(event, ThreadEvent::Upsert { item } if item.id.0 == id)
}

/// A chat that has sent `hello`, with the agent that took it and the save at its first mark.
async fn marked_turn() -> (Lab, RunningCore, Client, Agent, Saved) {
    let (mut lab, running, mut client) = Lab::new().await;
    client.open(&lab.thread).await;
    client.send(&lab.thread, "hello").await;
    let mut agent = lab.agent().await;
    assert!(matches!(agent.input().await, Input::Send { .. }));
    for output in answered_turn() {
        agent.send(output).await;
    }
    agent.mark(at(1)).await;
    let saved = lab.saved_at(at(1)).await;
    assert_eq!(saved.items, 2, "the message and the answer are saved");
    (lab, running, client, agent, saved)
}

#[tokio::test]
async fn a_save_waits_for_the_mark_after_applied_outputs() {
    let (lab, running, mut client, agent, at_first) = marked_turn().await;

    // A second turn whose end asks for a save at once, with no mark after it yet.
    agent
        .emit(ThreadEvent::TurnStarted {
            turn_id: TurnId("t2".into()),
        })
        .await;
    agent
        .emit(ThreadEvent::Upsert {
            item: text("a2", "two"),
        })
        .await;
    agent
        .emit(ThreadEvent::TurnEnded {
            turn_id: TurnId("t2".into()),
            outcome: TurnOutcome::Completed,
            usage: Some(usage()),
        })
        .await;
    agent
        .emit(ThreadEvent::Status {
            status: ThreadStatus::Idle,
        })
        .await;
    client.until_event(upserts("a2")).await;
    client.until_event(is_status(ThreadStatus::Idle)).await;
    let shown = client.items(&lab.thread).await;
    assert_eq!(shown.len(), 3, "the second answer is applied");
    assert_eq!(
        lab.saved(),
        at_first,
        "a save went ahead of its position while outputs past the mark were applied"
    );

    agent.mark(at(2)).await;
    let saved = lab.saved_at(at(2)).await;
    assert_eq!(saved.items, 3, "the mark lets the waiting save through");
    drop(agent);
    lab.finish(running).await;
}

#[tokio::test]
async fn a_handover_saves_through_the_next_mark() {
    let (lab, running, mut client, mut agent, _) = marked_turn().await;
    agent
        .emit(ThreadEvent::Upsert {
            item: text("a2", "two"),
        })
        .await;
    client.until_event(upserts("a2")).await;
    // Answered only once the upsert has been applied, with no mark after it.
    client.items(&lab.thread).await;

    let core = running.core.clone();
    let handing = tokio::spawn(async move { core.threads.handover().await });
    // The handover has to wait for the mark: a Detach before it means it saved without one.
    let early = tokio::time::timeout(Duration::from_millis(300), agent.input.recv()).await;
    assert!(
        early.is_err(),
        "the handover went on before the outputs were marked: {early:?}"
    );
    agent.mark(at(2)).await;
    expect_detach(agent).await;
    handing.await.unwrap();

    let saved = lab.saved();
    assert_eq!(saved.position, at(2));
    assert_eq!(saved.items, 3, "the handover saved the marked answer");
    lab.host.detach().await;
    running.stop(Stop::Handover).await;
    lab.host.shutdown().await;
}

#[tokio::test]
async fn outputs_a_reattach_replays_silently_stay_off_the_live_path() {
    let (mut lab, first, mut client, agent, saved) = marked_turn().await;
    // The turn's Finished alert left the chat unread; the window has seen it.
    client.open(&lab.thread).await;
    assert!(!lab.unread());
    drop(client);
    lab.hand_over(first, agent).await;

    // Everything the saved chat shows comes back as already shown.
    *lab.driver.silent.lock().unwrap() = answered_turn();
    let second = lab.start().await;
    let mut client = Client::connect(&second).await;
    // Answered once the chat has taken its agent back.
    let items = client.items(&lab.thread).await;
    let mut agent = lab.agent().await;
    assert_eq!(agent.saved, Some(at(1)), "rebuilt from the save point");
    assert_eq!(items.len(), saved.items);
    assert!(
        !lab.unread(),
        "no alert went out for what was already shown"
    );
    let chat = client.open(&lab.thread).await;
    assert_eq!(chat.seq, saved.seq, "no event was applied for it");
    assert_eq!(chat.thread.status, ThreadStatus::Idle);
    assert_eq!(lab.saved(), saved, "nothing new was saved");

    // The agent is the one taken back, and carries on from the saved seq.
    client.send(&lab.thread, "again").await;
    assert!(matches!(agent.input().await, Input::Send { .. }));
    let message = client
        .until_event(|event| {
            matches!(event, ThreadEvent::Upsert { item }
                if matches!(&item.body, ItemBody::UserMessage { text, .. } if text == "again"))
        })
        .await;
    assert_eq!(message.seq, saved.seq + 1);
    drop(agent);
    lab.finish(second).await;
}

/// An update between the start of a resumed agent and the turn it carries on: the next core gives
/// it the messages behind that turn, unless the last one did and could not save that.
#[tokio::test]
async fn a_resumed_agent_taken_over_before_its_turn_gets_the_queued_message_once() {
    for given in [false, true] {
        let (mut lab, first, mut a) = Lab::new().await;
        a.open(&lab.thread).await;
        a.send(&lab.thread, "Build it").await;
        let mut agent = lab.agent().await;
        let Input::Send { item_id, .. } = agent.input().await else {
            panic!("the message comes first");
        };
        agent.send(Output::AgentSession("session-1".into())).await;
        agent.emit(turn_started("t1")).await;
        agent.send(Output::Taken(item_id)).await;
        agent.mark(at(1)).await;
        lab.saved_at(at(1)).await;
        let behind = a.send(&lab.thread, "Then test it").await;
        a.send_now(&lab.thread, &behind).await;
        assert_eq!(agent.message().await, "Then test it");
        agent.exits().await;
        let resumed = lab.agent().await;
        lab.hand_over(first, resumed).await;

        if given {
            lab.driver.given.lock().unwrap().push(behind);
        }
        let second = lab.start().await;
        let mut taken_over = lab.agent().await;
        assert!(taken_over.saved.is_some(), "a new agent was started");
        taken_over.emit(turn_started("t2")).await;
        taken_over.send(turn_ended("t2")).await;
        let input = tokio::time::timeout(Duration::from_millis(500), taken_over.input.recv()).await;
        match input {
            Ok(Some(Input::Send { text, .. })) if !given => assert_eq!(text, "Then test it"),
            Err(_) if given => {}
            other => panic!("given: {given}, got {other:?}"),
        }
        drop(taken_over);
        lab.finish(second).await;
    }
}

/// What the owner sent behind a turn that was cut off, and the agent that is to carry that turn on,
/// taken over by a second core before it has started it.
async fn taken_over_before_its_turn() -> (Lab, RunningCore, Client, Agent) {
    let (mut lab, first, mut a) = Lab::new().await;
    a.open(&lab.thread).await;
    a.send(&lab.thread, "Build it").await;
    let mut agent = lab.agent().await;
    let Input::Send { item_id, .. } = agent.input().await else {
        panic!("the message comes first");
    };
    agent.send(Output::AgentSession("session-1".into())).await;
    agent.emit(turn_started("t1")).await;
    agent.send(Output::Taken(item_id)).await;
    agent.mark(at(1)).await;
    lab.saved_at(at(1)).await;
    a.send(&lab.thread, "Then test it").await;
    agent.exits().await;
    let resumed = lab.agent().await;
    lab.hand_over(first, resumed).await;

    let second = lab.start().await;
    let taken_over = lab.agent().await;
    assert!(taken_over.saved.is_some(), "a new agent was started");
    let mut client = Client::connect(&second).await;
    let chat = client.open(&lab.thread).await;
    assert_eq!(chat.thread.status, ThreadStatus::Resuming);
    (lab, second, client, taken_over)
}

#[tokio::test]
async fn a_message_sent_before_the_turn_of_a_resumed_agent_taken_over_is_given_to_it() {
    let (lab, core, mut client, mut agent) = taken_over_before_its_turn().await;
    client.send(&lab.thread, "Then ship it").await;
    agent.emit(turn_started("t2")).await;
    agent.send(turn_ended("t2")).await;
    let Input::Send { item_id, text, .. } = agent.input().await else {
        panic!("only messages come");
    };
    assert_eq!(text, "Then test it");
    agent.emit(turn_started("t3")).await;
    agent.send(Output::Taken(item_id)).await;
    agent.send(turn_ended("t3")).await;
    assert_eq!(agent.message().await, "Then ship it");
    drop(agent);
    lab.finish(core).await;
}

#[tokio::test]
async fn a_resumed_agent_taken_over_that_exits_before_its_turn_is_started_again() {
    let (mut lab, core, _client, agent) = taken_over_before_its_turn().await;
    agent.exits().await;
    let mut next = lab.agent().await;
    assert!(next.saved.is_none());
    next.emit(turn_started("t2")).await;
    next.send(turn_ended("t2")).await;
    assert_eq!(next.message().await, "Then test it");
    drop(next);
    lab.finish(core).await;
}

#[tokio::test]
async fn a_resumed_agent_taken_over_and_frozen_before_its_turn_leaves_it_cut_off() {
    let (mut lab, running, mut client, mut agent) = taken_over_before_its_turn().await;
    let core = running.core.clone();
    lab.put(
        &running,
        SessionPlace::Moving {
            device: "Laptop".into(),
        },
    )
    .await;
    let ending = tokio::spawn(async move {
        assert_eq!(agent.input().await, Input::Kill);
        agent.exits().await;
    });
    let frozen = core.threads.freeze(&core, &lab.session).await.unwrap();
    assert!(frozen[0].cut_off);
    ending.await.unwrap();
    lab.put(&running, SessionPlace::Here).await;
    client.open(&lab.thread).await;
    let mut next = lab.agent().await;
    next.emit(turn_started("t2")).await;
    next.send(turn_ended("t2")).await;
    assert_eq!(next.message().await, "Then test it");
    drop(next);
    lab.finish(running).await;
}

fn turn_ended(turn: &str) -> Output {
    Output::Event(ThreadEvent::TurnEnded {
        turn_id: TurnId(turn.into()),
        outcome: TurnOutcome::Completed,
        usage: None,
    })
}

/// The chat shows it as sent, so only the agent's records tell that it was never started on.
#[tokio::test]
async fn a_message_an_agent_taken_over_had_not_started_on_goes_to_the_next_one() {
    let (mut lab, first, mut a) = Lab::new().await;
    a.open(&lab.thread).await;
    a.send(&lab.thread, "Build it").await;
    let mut agent = lab.agent().await;
    let Input::Send { item_id: sent, .. } = agent.input().await else {
        panic!("the message comes first");
    };
    agent.send(Output::AgentSession("session-1".into())).await;
    agent.emit(turn_started("t1")).await;
    agent.mark(at(1)).await;
    lab.saved_at(at(1)).await;
    lab.hand_over(first, agent).await;

    lab.driver.given.lock().unwrap().push(sent.clone());
    *lab.driver.silent.lock().unwrap() = vec![Output::Event(turn_started("t1"))];
    let second = lab.start().await;
    let agent = lab.agent().await;
    assert!(agent.saved.is_some(), "a new agent was started");
    agent.exits().await;
    let mut next = lab.agent().await;
    assert!(next.saved.is_none());
    let Input::Send { item_id, .. } = next.input().await else {
        panic!("the message comes first");
    };
    assert_eq!(item_id, sent);
    drop(next);
    lab.finish(second).await;
}

/// The saved chat has it as queued, and what came after the save says it was started on.
#[tokio::test]
async fn a_message_started_on_between_two_cores_is_not_given_again() {
    let (mut lab, first, mut a) = Lab::new().await;
    a.open(&lab.thread).await;
    a.send(&lab.thread, "Build it").await;
    let mut agent = lab.agent().await;
    let Input::Send { item_id, .. } = agent.input().await else {
        panic!("the message comes first");
    };
    agent.send(Output::AgentSession("session-1".into())).await;
    agent.emit(turn_started("t1")).await;
    agent.send(Output::Taken(item_id)).await;
    agent.mark(at(1)).await;
    lab.saved_at(at(1)).await;
    let behind = a.send(&lab.thread, "Then test it").await;
    a.send_now(&lab.thread, &behind).await;
    assert_eq!(agent.message().await, "Then test it");
    assert!(matches!(agent.input().await, Input::SendNow { .. }));
    lab.hand_over(first, agent).await;

    lab.driver.given.lock().unwrap().push(behind.clone());
    *lab.driver.silent.lock().unwrap() = vec![Output::Event(turn_started("t1"))];
    let second = lab.start().await;
    let mut agent = lab.agent().await;
    let chat = Client::connect(&second).await.open(&lab.thread).await;
    let shown = chat.items.iter().find(|item| item.id == behind);
    assert!(matches!(
        shown.unwrap().body,
        ItemBody::UserMessage {
            queued: true,
            given: true,
            ..
        }
    ));
    agent.send(turn_ended("t1")).await;
    agent.send(Output::Taken(behind)).await;
    agent.emit(turn_started("t2")).await;
    let mut client = Client::connect(&second).await;
    client.send(&lab.thread, "Then ship it").await;
    agent.send(turn_ended("t2")).await;
    assert_eq!(agent.message().await, "Then ship it");
    drop(agent);
    lab.finish(second).await;
}

/// Both messages behind the first turn show as sent once it is over, and only the second has a turn.
#[tokio::test]
async fn a_taken_over_turn_of_a_message_that_waited_is_carried_on() {
    let (mut lab, first, mut a) = Lab::new().await;
    a.open(&lab.thread).await;
    a.send(&lab.thread, "Build it").await;
    let mut agent = lab.agent().await;
    let Input::Send { item_id, .. } = agent.input().await else {
        panic!("the message comes first");
    };
    let mut ids = vec![item_id];
    for text in ["Then test it", "Then ship it"] {
        let id = a.send(&lab.thread, text).await;
        a.send_now(&lab.thread, &id).await;
        assert_eq!(agent.message().await, text);
        assert!(matches!(agent.input().await, Input::SendNow { .. }));
        ids.push(id);
    }
    let turns = |ids: &[ItemId]| {
        vec![
            Output::Event(turn_started("t1")),
            Output::Taken(ids[0].clone()),
            turn_ended("t1"),
            Output::Event(turn_started("t2")),
            Output::Taken(ids[1].clone()),
            Output::Event(ThreadEvent::Upsert {
                item: text("a1", "Tested"),
            }),
        ]
    };
    agent.send(Output::AgentSession("session-1".into())).await;
    for output in turns(&ids) {
        agent.send(output).await;
    }
    agent.mark(at(1)).await;
    lab.saved_at(at(1)).await;
    lab.hand_over(first, agent).await;

    lab.driver.given.lock().unwrap().push(ids[2].clone());
    *lab.driver.silent.lock().unwrap() = turns(&ids);
    let second = lab.start().await;
    lab.agent().await.exits().await;
    let mut next = lab.agent().await;
    next.emit(turn_started("t3")).await;
    next.send(turn_ended("t3")).await;
    assert_eq!(next.message().await, "Then ship it");
    let mut client = Client::connect(&second).await;
    let chat = client.open(&lab.thread).await;
    let carried_on = chat.items.iter().any(|item| {
        matches!(&item.body, ItemBody::Notice { text, .. } if text.contains("in the middle"))
    });
    assert!(carried_on, "{:#?}", chat.items);
    drop(next);
    lab.finish(second).await;
}

/// The next core hears of the answer only as something the saved chat already shows.
#[tokio::test]
async fn a_message_answered_before_a_core_change_does_not_count_as_unanswered() {
    let (mut lab, first, mut a) = Lab::new().await;
    a.open(&lab.thread).await;
    a.send(&lab.thread, "Build it").await;
    let mut agent = lab.agent().await;
    let Input::Send { item_id, .. } = agent.input().await else {
        panic!("only messages come");
    };
    let turn = [
        Output::Event(turn_started("t1")),
        Output::Taken(item_id),
        Output::Event(ThreadEvent::Upsert {
            item: text("a1", "Building"),
        }),
    ];
    agent.send(Output::AgentSession("session-1".into())).await;
    for output in turn.clone() {
        agent.send(output).await;
    }
    agent.mark(at(1)).await;
    lab.saved_at(at(1)).await;
    lab.hand_over(first, agent).await;

    *lab.driver.silent.lock().unwrap() = turn.to_vec();
    let second = lab.start().await;
    let mut client = Client::connect(&second).await;
    client.open(&lab.thread).await;
    lab.agent().await.exits().await;
    let mut next = lab.agent().await;
    next.send(Output::Commands(Vec::new())).await;
    client.send(&lab.thread, "Then test it").await;
    assert_eq!(next.message().await, "Then test it");
    let chat = client.open(&lab.thread).await;
    let refused = chat.items.iter().any(|item| {
        matches!(&item.body, ItemBody::Notice { text, .. } if text.contains("before it answered"))
    });
    assert!(!refused, "{:#?}", chat.items);
    drop(next);
    lab.finish(second).await;
}

#[derive(Debug, Clone, Copy)]
enum End {
    Death,
    Freeze,
}

/// The next core hears of the stop from the agent's records alone, before or after its save.
#[tokio::test]
async fn a_turn_stopped_before_a_core_change_is_not_carried_on_after_it() {
    for end in [End::Death, End::Freeze] {
        for (resuming, saved) in [(false, false), (false, true), (true, false), (true, true)] {
            let case = format!("{end:?}, resuming: {resuming}, saved: {saved}");
            let (mut lab, first, mut a) = Lab::new().await;
            a.open(&lab.thread).await;
            a.send(&lab.thread, "Build it").await;
            let mut agent = lab.agent().await;
            let Input::Send { item_id, .. } = agent.input().await else {
                panic!("the message comes first");
            };
            let mut said = vec![
                Output::AgentSession("session-1".into()),
                Output::Event(turn_started("t1")),
                Output::Taken(item_id),
            ];
            for output in said.clone() {
                agent.send(output).await;
            }
            agent.mark(at(1)).await;
            lab.saved_at(at(1)).await;
            if resuming {
                agent.exits().await;
                agent = lab.agent().await;
                said.clear();
            }
            a.call::<ThreadStop>(ThreadStopParams {
                thread_id: lab.thread.clone(),
            })
            .await
            .unwrap();
            assert_eq!(agent.input().await, Input::Stop);
            lab.hand_over(first, agent).await;

            if saved {
                said.push(Output::Stopped(None));
            }
            *lab.driver.silent.lock().unwrap() = said;
            let second = lab.start().await;
            let mut agent = lab.agent().await;
            assert!(agent.saved.is_some(), "a new agent was started: {case}");
            if !saved {
                agent.send(Output::Stopped(None)).await;
                agent.mark(at(2)).await;
                lab.saved_at(at(2)).await;
            }
            match end {
                End::Death => agent.exits().await,
                End::Freeze => {
                    let moving = SessionPlace::Moving {
                        device: "Laptop".into(),
                    };
                    lab.put(&second, moving).await;
                    let ending = tokio::spawn(async move {
                        assert_eq!(agent.input().await, Input::Kill);
                        agent.exits().await;
                    });
                    let core = second.core.clone();
                    let frozen = core.threads.freeze(&core, &lab.session).await.unwrap();
                    assert!(!frozen[0].cut_off, "{case}");
                    ending.await.unwrap();
                    lab.put(&second, SessionPlace::Here).await;
                }
            }
            let mut client = Client::connect(&second).await;
            let deadline = tokio::time::Instant::now() + TIMEOUT;
            while client.open(&lab.thread).await.thread.status != ThreadStatus::Idle {
                assert!(tokio::time::Instant::now() < deadline, "not idle: {case}");
                feresa_testing::look_again().await;
            }
            assert!(lab.agents.try_recv().is_err(), "carried on: {case}");
            client.send(&lab.thread, "Go on").await;
            let mut next = lab.agent().await;
            assert_eq!(next.message().await, "Go on", "{case}");
            drop(next);
            lab.finish(second).await;
        }
    }
}
