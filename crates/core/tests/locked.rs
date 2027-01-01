//! A session that is moving, has moved or is arriving runs nothing on this device: over a real
//! core and socket, with the fake claude or an agent the test plays by hand.

#![expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]

mod common;

use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feresa_agents::claude::SpawnTag;
use feresa_agents::driver::Output;
use feresa_agents::host::{
    Child, ChildInfo, ChildKey, HostKind, LocalHost, ProcessHost, SpawnSpec,
};
use feresa_agents::{
    AgentDriver, ClaudeDriver, Exit, Input, Install, Running, ThreadStart, find_claude,
};
use feresa_core::github::FakeGh;
use feresa_core::store::sessions;
use feresa_core::threads::Frozen;
use feresa_core::titles::Titler;
use feresa_core::{CoreConfig, Policy, RunningCore, Stop, TAPES_DIR, base_router, start};
use feresa_protocol::*;
use feresa_testing::until;
use futures_util::future::BoxFuture;
use futures_util::{SinkExt, StreamExt};
use rusqlite::Connection;
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::sync::{Semaphore, mpsc, oneshot};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

use common::fake_claude;

/// A shell loads the owner's profile, which can take a few seconds.
const TIMEOUT: Duration = Duration::from_secs(60);

fn moving() -> SessionPlace {
    SessionPlace::Moving {
        device: "Laptop".into(),
    }
}

fn moved() -> SessionPlace {
    SessionPlace::Moved {
        device_id: DeviceId("ab12".into()),
        device: "Laptop".into(),
    }
}

fn arriving() -> SessionPlace {
    SessionPlace::Arriving {
        device_id: DeviceId("ab12".into()),
        device: "Laptop".into(),
    }
}

/// An agent the test plays by hand.
struct Agent {
    spec: ThreadStart,
    input: mpsc::Receiver<Input>,
    output: mpsc::Sender<Output>,
}

impl Agent {
    async fn say(&self, output: Output) {
        self.output.send(output).await.unwrap();
    }

    /// Starts on the first message it was given, or on a turn it carries on.
    async fn turn_starts(&mut self) {
        self.say(Output::AgentSession("conversation".into())).await;
        while let Ok(input) = self.input.try_recv() {
            if let Input::Send { item_id, .. } = input {
                self.say(Output::Taken(item_id)).await;
                break;
            }
        }
        self.say(Output::Event(ThreadEvent::TurnStarted {
            turn_id: TurnId("t1".into()),
        }))
        .await;
        self.say(Output::Event(ThreadEvent::Status {
            status: ThreadStatus::Running,
        }))
        .await;
    }

    async fn turn_ends_as(&self, outcome: TurnOutcome) {
        self.say(Output::Event(ThreadEvent::TurnEnded {
            turn_id: TurnId("t1".into()),
            outcome,
            usage: None,
        }))
        .await;
    }

    async fn turn_ends(&self) {
        self.turn_ends_as(TurnOutcome::Completed).await;
        self.say(Output::Event(ThreadEvent::Status {
            status: ThreadStatus::Idle,
        }))
        .await;
    }

    async fn until_input(&mut self, mut wanted: impl FnMut(&Input) -> bool) {
        tokio::time::timeout(TIMEOUT, async {
            loop {
                let input = self.input.recv().await.expect("the agent was let go");
                if wanted(&input) {
                    return;
                }
            }
        })
        .await
        .expect("the agent was not told");
    }

    /// The messages it is given until none comes for a while.
    async fn messages(&mut self) -> Vec<ItemId> {
        let mut messages = Vec::new();
        while let Ok(input) =
            tokio::time::timeout(Duration::from_millis(400), self.input.recv()).await
        {
            if let Input::Send { item_id, .. } = input.expect("the agent was let go") {
                messages.push(item_id);
            }
        }
        messages
    }

    async fn is_given_only(&mut self, wanted: &ItemId) {
        let mut given = None;
        self.until_input(|input| {
            if let Input::Send { item_id, .. } = input {
                given = Some(item_id.clone());
            }
            given.is_some()
        })
        .await;
        assert_eq!(given.as_ref(), Some(wanted));
        assert_eq!(self.messages().await, [], "behind it");
    }

    /// These messages alone, each once the turn of the one before it is over.
    async fn is_given_in_turn(&mut self, wanted: &[ItemId]) {
        for id in wanted {
            self.is_given_only(id).await;
            self.say(Output::Taken(id.clone())).await;
            self.turn_ends().await;
        }
    }

    async fn until_let_go(&mut self) {
        tokio::time::timeout(TIMEOUT, async {
            while self.input.recv().await.is_some() {}
        })
        .await
        .expect("the agent was never let go");
    }

    async fn exits(&self) {
        self.say(Output::Exited(Exit {
            code: Some(1),
            stderr_tail: String::new(),
        }))
        .await;
    }

    /// Ends when it is killed, as a real one does.
    fn obey(mut self) {
        tokio::spawn(async move {
            while let Some(input) = self.input.recv().await {
                if input == Input::Kill {
                    break;
                }
            }
            self.exits().await;
        });
    }
}

struct ScriptedDriver {
    starts: mpsc::UnboundedSender<Agent>,
    /// Each start takes a permit before the agent runs.
    gate: Arc<Semaphore>,
    /// Told as each start is asked for.
    asked: Arc<Semaphore>,
}

impl AgentDriver for ScriptedDriver {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn start(&self, spec: ThreadStart, _: &str) -> BoxFuture<'static, io::Result<Running>> {
        let (starts, gate) = (self.starts.clone(), self.gate.clone());
        self.asked.add_permits(1);
        Box::pin(async move {
            gate.acquire().await.unwrap().forget();
            let (input_tx, input) = mpsc::channel(256);
            let (output, output_rx) = mpsc::channel(256);
            let _ = starts.send(Agent {
                spec,
                input,
                output,
            });
            Ok(Running {
                input: input_tx,
                output: output_rx,
                link: None,
            })
        })
    }
}

/// The host that outlives each core, as the helper does, and can be made to fail as it can.
struct BreakableHost {
    inner: Arc<LocalHost>,
    /// To hand over a child that still runs.
    refuses_attach: AtomicBool,
    unreachable: AtomicBool,
}

fn unreachable_host() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "the test broke the host")
}

impl ProcessHost for BreakableHost {
    fn kind(&self) -> HostKind {
        self.inner.kind()
    }

    fn spawn(&self, spec: SpawnSpec) -> BoxFuture<'_, io::Result<Child>> {
        self.inner.spawn(spec)
    }

    fn attach(&self, key: &ChildKey, from_seq: u64) -> BoxFuture<'_, io::Result<Child>> {
        let mut children = self.inner.children().into_iter();
        if self.refuses_attach.load(Ordering::SeqCst)
            && children.any(|info| info.alive && info.key == key.0)
        {
            return Box::pin(async { Err(unreachable_host()) });
        }
        self.inner.attach(key, from_seq)
    }

    fn children(&self) -> Vec<ChildInfo> {
        self.inner.children()
    }

    fn lost_children_ended(&self) -> BoxFuture<'_, io::Result<()>> {
        Box::pin(async {
            if self.unreachable.load(Ordering::SeqCst) {
                return Err(unreachable_host());
            }
            Ok(())
        })
    }

    fn detach(&self) -> BoxFuture<'_, ()> {
        self.inner.detach()
    }

    fn leave(&self) -> BoxFuture<'_, ()> {
        self.inner.leave()
    }

    fn shutdown(&self) -> BoxFuture<'_, ()> {
        self.inner.shutdown()
    }
}

/// The real driver on the fake claude, for a chat whose task breaks: once `panics` is set, the
/// next look at the program is a panic, which the agent, held on to here, outlives.
struct BreakingDriver {
    claude: ClaudeDriver,
    panics: Arc<AtomicBool>,
}

/// Passes the agent's outputs on, and keeps it going when nobody takes them any more.
fn hold(running: Running) -> Running {
    let (outputs, output) = mpsc::channel(256);
    let (kept, mut said) = (running.input.clone(), running.output);
    tokio::spawn(async move {
        let mut taken = true;
        while let Some(output) = said.recv().await {
            taken = taken && outputs.send(output).await.is_ok();
        }
        drop(kept);
    });
    Running {
        input: running.input,
        output,
        link: running.link,
    }
}

impl AgentDriver for BreakingDriver {
    fn kind(&self) -> AgentKind {
        self.claude.kind()
    }

    fn start(&self, spec: ThreadStart, id: &str) -> BoxFuture<'static, io::Result<Running>> {
        let started = self.claude.start(spec, id);
        Box::pin(async move { started.await.map(hold) })
    }

    fn install(&self) -> Option<&Install> {
        assert!(
            !self.panics.swap(false, Ordering::SeqCst),
            "the test breaks this chat's task"
        );
        self.claude.install()
    }
}

/// Answers each request for a title once the test does.
struct SlowTitler(mpsc::UnboundedSender<oneshot::Sender<String>>);

impl Titler for SlowTitler {
    fn title(&self, _: String) -> BoxFuture<'static, io::Result<String>> {
        let (answer, answered) = oneshot::channel();
        let _ = self.0.send(answer);
        Box::pin(async move { answered.await.map_err(io::Error::other) })
    }
}

#[derive(Clone)]
enum Claude {
    Scripted(Arc<ScriptedDriver>),
    Fake(Install),
    Breaking(Install, Arc<AtomicBool>),
    /// Looked for as a chat needs it, and found once `found` gives a permit.
    Sought {
        driver: Arc<ScriptedDriver>,
        looking: Arc<Semaphore>,
        found: Arc<Semaphore>,
    },
}

/// A data folder with one session in a project on GitHub.
struct Lab {
    dir: feresa_testing::TempDir,
    host: Arc<BreakableHost>,
    titles: Mutex<mpsc::UnboundedReceiver<oneshot::Sender<String>>>,
    titler: Arc<SlowTitler>,
    claude: Claude,
    gh: Arc<FakeGh>,
    policy: Policy,
    folder: PathBuf,
    project: ProjectId,
    session: SessionId,
    thread: ThreadId,
}

struct Script {
    agents: mpsc::UnboundedReceiver<Agent>,
    gate: Arc<Semaphore>,
    asked: Arc<Semaphore>,
}

impl Script {
    fn new() -> (Arc<ScriptedDriver>, Script) {
        let (starts, agents) = mpsc::unbounded_channel();
        let gate = Arc::new(Semaphore::new(1000));
        let asked = Arc::new(Semaphore::new(0));
        let driver = Arc::new(ScriptedDriver {
            starts,
            gate: gate.clone(),
            asked: asked.clone(),
        });
        let script = Script {
            agents,
            gate,
            asked,
        };
        (driver, script)
    }

    async fn agent(&mut self) -> Agent {
        tokio::time::timeout(TIMEOUT, self.agents.recv())
            .await
            .expect("no agent was started")
            .unwrap()
    }

    fn no_new_agent(&mut self) {
        assert!(self.agents.try_recv().is_err(), "an agent was started");
    }
}

/// Lets an agent go once it has had nothing to do for this long.
fn idle_for(ms: u64) -> Policy {
    Policy {
        idle_timeout: Duration::from_millis(ms),
        ..Policy::default()
    }
}

impl Lab {
    async fn scripted() -> (Lab, Script, RunningCore, Client) {
        Lab::scripted_with(Policy::default()).await
    }

    async fn scripted_with(policy: Policy) -> (Lab, Script, RunningCore, Client) {
        let (driver, script) = Script::new();
        let (lab, running, client) = Lab::with(Claude::Scripted(driver), policy).await;
        (lab, script, running, client)
    }

    async fn fake() -> (Lab, RunningCore, Client) {
        let install = find_claude(Some(fake_claude())).await.unwrap();
        Lab::with(Claude::Fake(install), Policy::default()).await
    }

    async fn with(claude: Claude, policy: Policy) -> (Lab, RunningCore, Client) {
        let dir = feresa_testing::tempdir().unwrap();
        let folder = dir.path().join("app");
        std::fs::create_dir_all(&folder).unwrap();
        git(&folder, &["-c", "init.defaultBranch=main", "init", "-q"]);
        let host = Arc::new(BreakableHost {
            inner: LocalHost::new(Some(dir.path().join("data").join(TAPES_DIR))),
            refuses_attach: AtomicBool::new(false),
            unreachable: AtomicBool::new(false),
        });
        let (titler, titles) = mpsc::unbounded_channel();
        let mut lab = Lab {
            dir,
            host,
            titles: Mutex::new(titles),
            titler: Arc::new(SlowTitler(titler)),
            claude,
            gh: FakeGh::new(),
            policy,
            folder,
            project: ProjectId(String::new()),
            session: SessionId(String::new()),
            thread: ThreadId(String::new()),
        };
        let running = lab.start().await;
        let mut client = Client::connect(&running).await;
        let project = client
            .call::<ProjectAdd>(ProjectAddParams {
                path: lab.folder.to_str().unwrap().into(),
            })
            .await
            .unwrap();
        let id = project.id.0.clone();
        running
            .core
            .store
            .call(move |db| {
                db.execute(
                    "UPDATE projects SET github_owner = 'owner', github_repo = 'app' WHERE id = ?1",
                    [id],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        lab.project = project.id;
        lab.session = lab.new_session(&mut client).await;
        lab.thread = lab.new_thread(&mut client).await;
        (lab, running, client)
    }

    async fn new_session(&self, client: &mut Client) -> SessionId {
        client
            .call::<SessionCreate>(SessionCreateParams {
                project_id: self.project.clone(),
                title: None,
                worktree: false,
                from: None,
                more_issues: Vec::new(),
            })
            .await
            .unwrap()
            .id
    }

    async fn new_thread(&self, client: &mut Client) -> ThreadId {
        client
            .call::<ThreadCreate>(ThreadCreateParams {
                session_id: self.session.clone(),
                agent: AgentKind::Claude,
            })
            .await
            .unwrap()
            .id
    }

    async fn start(&self) -> RunningCore {
        let mut config = CoreConfig::new(self.dir.path().join("data"), true);
        config.host = Some(self.host.clone());
        config.gh = self.gh.clone();
        config.titler = self.titler.clone();
        config.policy = self.policy.clone();
        match &self.claude {
            Claude::Scripted(driver) => config.drivers.register(driver.clone()),
            Claude::Fake(install) => config.drivers.register(Arc::new(ClaudeDriver {
                install: install.clone(),
                host: self.host.clone(),
            })),
            Claude::Breaking(install, panics) => {
                config.drivers.register(Arc::new(BreakingDriver {
                    claude: ClaudeDriver {
                        install: install.clone(),
                        host: self.host.clone(),
                    },
                    panics: panics.clone(),
                }));
            }
            Claude::Sought {
                driver,
                looking,
                found,
            } => {
                let (driver, looking, found) = (driver.clone(), looking.clone(), found.clone());
                config.drivers.find_with(move |_| {
                    let (driver, found) = (driver.clone(), found.clone());
                    looking.add_permits(1);
                    Box::pin(async move {
                        found.acquire().await.unwrap().forget();
                        Some(driver as Arc<dyn AgentDriver>)
                    })
                });
            }
        }
        start(config, base_router()).await.unwrap()
    }

    async fn put(&self, running: &RunningCore, place: SessionPlace) {
        let id = self.session.clone();
        running
            .core
            .store
            .call(move |db| {
                let (_, epoch) = sessions::place(db, &id)?.unwrap();
                sessions::set_place(db, &id, &place, epoch)
            })
            .await
            .unwrap()
            .unwrap();
    }

    async fn freeze(&self, running: &RunningCore) -> Result<Vec<Frozen>, String> {
        let core = &running.core;
        core.threads
            .freeze(core, &self.session)
            .await
            .map_err(|still| still.why)
    }

    /// The freeze under way in the background.
    fn freezing(
        &self,
        running: &RunningCore,
    ) -> tokio::task::JoinHandle<Result<Vec<Frozen>, String>> {
        let (core, id) = (running.core.clone(), self.session.clone());
        tokio::spawn(async move {
            core.threads
                .freeze(&core, &id)
                .await
                .map_err(|still| still.why)
        })
    }

    /// Agents the host runs for this session's first chat.
    fn agents_alive(&self) -> usize {
        self.host
            .children()
            .iter()
            .filter(|info| info.alive)
            .filter(|info| {
                SpawnTag::decode(&info.tag).is_some_and(|tag| tag.thread_id == self.thread.0)
            })
            .count()
    }

    fn children_alive(&self) -> usize {
        self.host
            .children()
            .iter()
            .filter(|info| info.alive)
            .count()
    }

    /// Runs SQL the core never would, to break or mend what it reads.
    async fn sql(&self, running: &RunningCore, sql: &'static str) {
        let ran = running
            .core
            .store
            .call(move |db| Ok(db.execute_batch(sql)?));
        ran.await.unwrap();
    }

    async fn stored(&self, running: &RunningCore) -> (ThreadStatus, Vec<Item>) {
        let id = self.thread.clone();
        running
            .core
            .store
            .call(move |db| {
                let thread = feresa_core::store::threads::get(db, &id)?.unwrap();
                Ok((
                    thread.status,
                    feresa_core::store::items::load(db, &id)?.items,
                ))
            })
            .await
            .unwrap()
    }
}

fn git(folder: &Path, args: &[&str]) {
    let done = Command::new("git")
        .args(["-c", "user.name=Test", "-c", "user.email=test@localhost"])
        .args(args)
        .current_dir(folder)
        .output()
        .unwrap();
    assert!(
        done.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&done.stderr)
    );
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
        let (ws, _) = connect_async(request).await.unwrap();
        let mut client = Client {
            ws,
            next_id: 1,
            events: VecDeque::new(),
        };
        client
            .call::<Hello>(HelloParams {
                protocol_version: PROTOCOL_VERSION,
                client: "locked tests".into(),
            })
            .await
            .unwrap();
        client
    }

    async fn call<M: Method>(&mut self, params: M::Params) -> Result<M::Result, RpcError> {
        self.raw(M::NAME, serde_json::to_value(params).unwrap())
            .await
            .map(|result| serde_json::from_value(result).unwrap())
    }

    async fn raw(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
        let id = self.next_id;
        self.next_id += 1;
        let frame = ClientFrame::Request {
            id,
            once: None,
            method: method.into(),
            params,
        };
        self.ws
            .send(Message::text(serde_json::to_string(&frame).unwrap()))
            .await
            .unwrap();
        loop {
            match self.read_frame().await {
                ServerFrame::Result { id: got, result } if got == id => return Ok(result),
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
                .unwrap();
            if let Message::Text(text) = message {
                return serde_json::from_str(&text).unwrap();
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

    async fn send(&mut self, thread: &ThreadId, text: &str) -> ItemId {
        self.call::<ThreadSend>(message(thread, text))
            .await
            .unwrap()
            .item_id
    }

    /// Opens the chat again and again until it looks as wanted.
    async fn chat_until(
        &mut self,
        thread: &ThreadId,
        what: &str,
        done: impl Fn(&ThreadSnapshot) -> bool,
    ) -> ThreadSnapshot {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let snapshot = self.open(thread).await;
            if done(&snapshot) {
                return snapshot;
            }
            assert!(Instant::now() < deadline, "{what}: {snapshot:#?}");
            feresa_testing::look_again().await;
        }
    }

    async fn terminal(&mut self, session: &SessionId) -> TerminalId {
        self.call::<TerminalCreate>(TerminalCreateParams {
            session_id: session.clone(),
            host: None,
            run: None,
        })
        .await
        .unwrap()
        .id
    }

    async fn type_line(&mut self, id: &TerminalId, line: &str) {
        self.call::<TerminalInput>(TerminalInputParams {
            terminal_id: id.clone(),
            data: format!("{line}\r"),
        })
        .await
        .unwrap();
    }

    async fn scrollback(&mut self, id: &TerminalId) -> String {
        self.call::<AttachTerminal>(TerminalAttachParams {
            terminal_id: id.clone(),
        })
        .await
        .unwrap()
        .scrollback
    }

    async fn scrollback_until(&mut self, id: &TerminalId, wanted: &str) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let text = self.scrollback(id).await;
            if text.contains(wanted) {
                return;
            }
            assert!(Instant::now() < deadline, "no {wanted:?} in {text}");
            feresa_testing::look_again().await;
        }
    }

    async fn draft(&mut self, thread: &ThreadId) -> IssueDraft {
        self.call::<DraftCreate>(DraftCreateParams {
            thread_id: thread.clone(),
            title: "[BUG] Crash on save".into(),
            body: "It crashes.".into(),
            labels: vec!["bug".into(), "priority: high".into()],
            assignees: vec![],
        })
        .await
        .unwrap()
    }
}

fn message(thread: &ThreadId, text: &str) -> ThreadSendParams {
    ThreadSendParams {
        thread_id: thread.clone(),
        text: text.into(),
        images: vec![],
        mentions: vec![],
        attachments: vec![],
    }
}

fn queued(items: &[Item], id: &ItemId) -> Option<bool> {
    items.iter().find_map(|item| match &item.body {
        ItemBody::UserMessage { queued, .. } if item.id == *id => Some(*queued),
        _ => None,
    })
}

fn none_queued(items: &[Item]) -> bool {
    !items
        .iter()
        .any(|item| matches!(item.body, ItemBody::UserMessage { queued: true, .. }))
}

fn notices(items: &[Item]) -> Vec<&str> {
    items
        .iter()
        .filter_map(|item| match &item.body {
            ItemBody::Notice { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn assert_refused(what: &str, answer: Result<Value, RpcError>, message: &str) {
    let err = answer.expect_err(what);
    assert_eq!(err.code, ErrorCode::Conflict, "{what}: {err:?}");
    assert_eq!(err.message, message, "{what}");
}

#[tokio::test]
async fn a_moved_session_refuses_every_method_that_works() {
    let (lab, mut script, running, mut client) = Lab::scripted().await;
    let terminal = client.terminal(&lab.session).await;
    client.type_line(&terminal, "exit").await;
    let deadline = Instant::now() + TIMEOUT;
    while running.core.terminals.list(&lab.session)[0].status == TerminalStatus::Running {
        assert!(Instant::now() < deadline, "the shell did not leave");
        feresa_testing::look_again().await;
    }

    let (session, thread, item) = (&lab.session.0, &lab.thread.0, "nothing");
    let refused = [
        (
            ThreadCreate::NAME,
            json!({"session_id": session, "agent": "claude"}),
        ),
        (
            ThreadSend::NAME,
            json!({"thread_id": thread, "text": "hi", "images": [], "mentions": [], "attachments": []}),
        ),
        (
            ThreadSendNow::NAME,
            json!({"thread_id": thread, "item_id": item}),
        ),
        (
            QueueHold::NAME,
            json!({"thread_id": thread, "item_id": item, "hold": true}),
        ),
        (
            QueueRemove::NAME,
            json!({"thread_id": thread, "item_id": item}),
        ),
        (
            QueueMove::NAME,
            json!({"thread_id": thread, "item_id": item}),
        ),
        (
            QueueEdit::NAME,
            json!({"thread_id": thread, "item_id": item, "text": "hi", "images": [], "mentions": []}),
        ),
        (ThreadStop::NAME, json!({"thread_id": thread})),
        (
            ThreadStopTask::NAME,
            json!({"thread_id": thread, "task_id": item}),
        ),
        (ThreadPrewarm::NAME, json!({"thread_id": thread})),
        (ThreadRetry::NAME, json!({"thread_id": thread})),
        (
            ThreadRewind::NAME,
            json!({"thread_id": thread, "item_id": item, "files": false, "losing": []}),
        ),
        (ThreadRewindUndo::NAME, json!({"thread_id": thread})),
        (
            ThreadFork::NAME,
            json!({"thread_id": thread, "item_id": item, "new_session": false}),
        ),
        (SessionFinish::NAME, json!({"thread_id": thread})),
        (
            ThreadSetModel::NAME,
            json!({"thread_id": thread, "model": "opus"}),
        ),
        (
            ThreadSetMode::NAME,
            json!({"thread_id": thread, "mode": "plan"}),
        ),
        (
            ThreadRemoteControl::NAME,
            json!({"thread_id": thread, "enabled": true}),
        ),
        (
            ApprovalAnswer::NAME,
            json!({"thread_id": thread, "item_id": item, "decision": "allowed"}),
        ),
        (
            QuestionAnswer::NAME,
            json!({"thread_id": thread, "item_id": item, "answers": [["yes"]]}),
        ),
        (
            PlanAnswer::NAME,
            json!({"thread_id": thread, "item_id": item, "approve": true}),
        ),
        (TerminalCreate::NAME, json!({"session_id": session})),
        (AttachTerminal::NAME, json!({"terminal_id": terminal.0})),
        (
            TerminalInput::NAME,
            json!({"terminal_id": terminal.0, "data": "dir\r"}),
        ),
        (TerminalClose::NAME, json!({"terminal_id": terminal.0})),
        (
            ChangesDiscard::NAME,
            json!({"session_id": session, "path": "a.txt"}),
        ),
        (GithubPrPreview::NAME, json!({"session_id": session})),
        (
            GithubCreatePr::NAME,
            json!({"session_id": session, "base": "main", "title": "t", "body": "", "draft": false}),
        ),
    ];
    for (place, message) in [
        (moving(), "This session is moving to Laptop."),
        (moved(), "This session runs on Laptop now."),
        (arriving(), "This session is still arriving from Laptop."),
    ] {
        lab.put(&running, place).await;
        for (method, params) in &refused {
            let answer = client.raw(method, params.clone()).await;
            assert_refused(method, answer, message);
        }

        let allowed = [
            (SessionList::NAME, json!({})),
            (ThreadList::NAME, json!({"session_id": session})),
            (
                ThreadRename::NAME,
                json!({"thread_id": thread, "title": "Renamed"}),
            ),
            (ThreadMarkRead::NAME, json!({"thread_id": thread})),
            (
                ThreadRead::NAME,
                json!({"thread_id": thread, "read": {"to_ms": 1}}),
            ),
            (ThreadContext::NAME, json!({"thread_id": thread})),
            (
                SessionUpdate::NAME,
                json!({"session_id": session, "title": "Renamed", "pinned": true, "archived": true}),
            ),
            (TerminalList::NAME, json!({"session_id": session})),
            (ChangesList::NAME, json!({"session_id": session})),
            (
                FilesExist::NAME,
                json!({"session_id": session, "paths": ["a.txt"]}),
            ),
        ];
        for (method, params) in allowed {
            client
                .raw(method, params)
                .await
                .unwrap_or_else(|err| panic!("{method} was refused: {err:?}"));
        }
    }
    script.no_new_agent();
    assert_eq!(lab.children_alive(), 0, "a shell was started");
    assert_eq!(running.core.terminals.list(&lab.session).len(), 1);
    assert!(
        lab.gh
            .calls()
            .iter()
            .all(|call| call.stdin.is_none() || !call.line().contains("POST"))
    );

    // What was typed meanwhile is not kept for the shell it gets once it is here again.
    lab.put(&running, SessionPlace::Here).await;
    client.type_line(&terminal, "echo back-again").await;
    client.scrollback_until(&terminal, "back-again").await;
    assert!(!client.scrollback(&terminal).await.contains("dir"));
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn its_chats_still_open_and_page() {
    let (lab, mut script, running, mut client) = Lab::scripted().await;
    let sent = client.send(&lab.thread, "Fix the crash").await;
    let mut agent = script.agent().await;
    agent.turn_starts().await;
    agent.turn_ends().await;
    agent.obey();
    client
        .chat_until(&lab.thread, "the turn ends", |chat| {
            chat.thread.status == ThreadStatus::Idle && chat.thread.agent_session_id.is_some()
        })
        .await;
    lab.put(&running, moved()).await;
    lab.freeze(&running).await.unwrap();

    // Both in the task that is loaded, and in one that loads after a restart.
    let mut running = running;
    for _ in 0..2 {
        let mut client = Client::connect(&running).await;
        let chat = client.open(&lab.thread).await;
        assert_eq!(queued(&chat.items, &sent), Some(false));
        let page = client
            .call::<ThreadItems>(ThreadItemsParams {
                thread_id: lab.thread.clone(),
                start: 0,
                limit: 10,
            })
            .await
            .unwrap();
        assert_eq!(page, chat.items);
        running.stop(Stop::Quit).await;
        running = lab.start().await;
    }
    script.no_new_agent();
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_core_restart_resumes_no_turn_of_a_moving_moved_or_arriving_session() {
    let (lab, mut script, running, mut client) = Lab::scripted().await;
    client.send(&lab.thread, "Take your time").await;
    let mut agent = script.agent().await;
    agent.turn_starts().await;
    client
        .chat_until(&lab.thread, "the turn starts", |chat| {
            chat.thread.status == ThreadStatus::Running && chat.thread.agent_session_id.is_some()
        })
        .await;
    let mut running = running;
    for place in [moving(), moved(), arriving()] {
        lab.put(&running, place).await;
        running.stop(Stop::Quit).await;
        running = lab.start().await;
        let mut client = Client::connect(&running).await;
        let chat = client.open(&lab.thread).await;
        assert_eq!(chat.thread.status, ThreadStatus::Running);
        feresa_testing::pause(
            Duration::from_millis(200),
            "no agent may start in this time",
        )
        .await;
        script.no_new_agent();
    }

    // Here again, it carries on without a restart.
    lab.put(&running, SessionPlace::Here).await;
    let mut client = Client::connect(&running).await;
    client.open(&lab.thread).await;
    let agent = script.agent().await;
    assert!(agent.spec.continue_interrupted);
    assert_eq!(agent.spec.resume.as_deref(), Some("conversation"));
    running.stop(Stop::Quit).await;
}

/// An update can come while a session is locked and its agent has not ended yet.
#[tokio::test]
async fn an_agent_and_a_shell_left_running_in_a_locked_session_are_ended_by_the_next_core() {
    let (lab, running, mut client) = Lab::fake().await;
    client.send(&lab.thread, "count to 500 slowly").await;
    client
        .chat_until(&lab.thread, "the count asks", |chat| {
            chat.thread.status == ThreadStatus::NeedsApproval
        })
        .await;
    client.terminal(&lab.session).await;
    assert_eq!(lab.children_alive(), 2);
    lab.put(&running, moving()).await;
    running.stop(Stop::Handover).await;
    assert_eq!(lab.children_alive(), 2);

    let running = lab.start().await;
    until("the agent and the shell end", || lab.children_alive() == 0).await;
    let (status, _) = lab.stored(&running).await;
    assert_eq!(
        status,
        ThreadStatus::NeedsApproval,
        "the turn is left to carry on"
    );
    running.stop(Stop::Quit).await;
}

/// The core has only just started and has not loaded the chat, which holds its agent.
#[tokio::test]
async fn freeze_ends_an_agent_the_core_has_not_taken_back_yet() {
    let (lab, running, mut client) = Lab::fake().await;
    client.send(&lab.thread, "Say ok").await;
    client
        .chat_until(&lab.thread, "the turn ends", |chat| {
            chat.thread.status == ThreadStatus::Idle && chat.thread.agent_session_id.is_some()
        })
        .await;
    lab.put(&running, moving()).await;
    running.stop(Stop::Handover).await;
    assert_eq!(lab.agents_alive(), 1);

    let running = lab.start().await;
    let live = |put: Option<_>| {
        let mut live = running.core.live.lock().unwrap();
        std::mem::replace(&mut live.as_mut().unwrap().chats, put.unwrap_or_default())
    };
    // Hidden while the core looks for the chats to load.
    let left = live(None);
    assert_eq!(left.len(), 1);
    feresa_testing::pause(
        Duration::from_millis(300),
        "the chats stay hidden while the core looks; the agent lives on either way",
    )
    .await;
    live(Some(left));
    assert_eq!(lab.agents_alive(), 1);
    assert!(!lab.freeze(&running).await.unwrap()[0].cut_off);
    assert_eq!(lab.agents_alive(), 0);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn freeze_saves_a_cut_off_turn_and_ends_the_agent() {
    let (lab, running, mut client) = Lab::fake().await;
    client.send(&lab.thread, "count to 500 slowly").await;
    let seen = client
        .chat_until(&lab.thread, "the count shows", |chat| {
            chat.items
                .iter()
                .any(|item| matches!(&item.body, ItemBody::AssistantText { text, .. } if text.contains('3')))
        })
        .await;
    let quiet = lab.new_thread(&mut client).await;
    // Another session's agent carries on.
    let other = lab.new_session(&mut client).await;
    let beside = client
        .call::<ThreadCreate>(ThreadCreateParams {
            session_id: other,
            agent: AgentKind::Claude,
        })
        .await
        .unwrap()
        .id;
    client.send(&beside, "count to 500 slowly").await;
    assert_eq!((lab.agents_alive(), lab.children_alive()), (1, 2));

    assert_eq!(
        lab.freeze(&running).await,
        Err("This session still runs here.".into())
    );
    lab.put(&running, moving()).await;
    let frozen = lab.freeze(&running).await.unwrap();
    assert_eq!((lab.agents_alive(), lab.children_alive()), (0, 1));
    assert_eq!(
        frozen,
        [
            Frozen {
                thread_id: lab.thread.clone(),
                cut_off: true
            },
            Frozen {
                thread_id: quiet,
                cut_off: false
            },
        ]
    );
    let (status, items) = lab.stored(&running).await;
    assert_eq!(status, ThreadStatus::Running);
    assert!(items.len() >= seen.items.len());
    // Again, as after a freeze that gave up: the same answer.
    assert_eq!(lab.freeze(&running).await.unwrap(), frozen);

    // It stays here after all: the turn carries on.
    lab.put(&running, SessionPlace::Here).await;
    client
        .chat_until(&lab.thread, "the turn carries on", |chat| {
            chat.items.iter().any(|item| {
                matches!(&item.body, ItemBody::Notice { kind: NoticeKind::Resumed, text, .. }
                    if text.starts_with("This chat was stopped in the middle of an answer."))
            }) && chat.thread.status == ThreadStatus::Idle
        })
        .await;
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn freeze_reports_an_agent_that_does_not_exit() {
    let policy = Policy {
        earlier_timeout: Duration::from_millis(500),
        ..Policy::default()
    };
    let (lab, mut script, running, mut client) = Lab::scripted_with(policy).await;
    client.send(&lab.thread, "Take your time").await;
    let mut agent = script.agent().await;
    agent.turn_starts().await;
    lab.put(&running, moving()).await;
    let freezing = lab.freezing(&running);
    agent.until_input(|input| *input == Input::Kill).await;
    let why = freezing.await.unwrap().unwrap_err();
    assert_eq!(
        why,
        "The agent of the chat \"Take your time\" did not end in time."
    );

    // It stays here after all: no second agent starts beside the first.
    lab.put(&running, SessionPlace::Here).await;
    let chat = client
        .chat_until(&lab.thread, "the chat says why it waits", |chat| {
            chat.thread.status == ThreadStatus::Failed
        })
        .await;
    script.no_new_agent();
    assert!(
        notices(&chat.items).contains(&"The agent this chat had before has not ended yet, so a new one was not started. Try again in a moment."),
        "{:#?}",
        chat.items
    );

    agent.exits().await;
    client
        .call::<ThreadRetry>(ThreadRetryParams {
            thread_id: lab.thread.clone(),
        })
        .await
        .unwrap();
    let next = script.agent().await;
    assert!(next.spec.continue_interrupted);
    next.obey();
    lab.put(&running, moving()).await;
    lab.freeze(&running).await.unwrap();
    running.stop(Stop::Quit).await;
}

/// On a busy PC a killed process can take many seconds to end.
#[tokio::test]
async fn a_chat_carries_on_once_an_agent_that_ends_late_is_gone() {
    let (lab, mut script, running, mut client) = Lab::scripted().await;
    client.send(&lab.thread, "Take your time").await;
    let mut agent = script.agent().await;
    agent.turn_starts().await;
    lab.put(&running, moving()).await;
    let freezing = lab.freezing(&running);
    agent.until_input(|input| *input == Input::Kill).await;
    freezing.await.unwrap().unwrap_err();

    lab.put(&running, SessionPlace::Here).await;
    // Opening the chat starts it again.
    tokio::join!(client.open(&lab.thread), async {
        // Longer than a chat waits for the agent it kills itself.
        feresa_testing::pause(
            Duration::from_secs(6),
            "longer than a chat waits for the agent it kills itself",
        )
        .await;
        script.no_new_agent();
        agent.exits().await;
    });
    let next = script.agent().await;
    assert!(next.spec.continue_interrupted);
    next.obey();
    lab.put(&running, moving()).await;
    lab.freeze(&running).await.unwrap();
    running.stop(Stop::Quit).await;
}

/// The next core makes the start, and the chat does not end as failed.
#[tokio::test]
async fn a_chat_waiting_for_its_earlier_agent_as_the_core_stops_carries_on_after_it() {
    let (lab, mut script, running, mut client) = Lab::scripted().await;
    client.send(&lab.thread, "Take your time").await;
    let mut agent = script.agent().await;
    agent.turn_starts().await;
    lab.put(&running, moving()).await;
    let freezing = lab.freezing(&running);
    agent.until_input(|input| *input == Input::Kill).await;
    freezing.await.unwrap().unwrap_err();

    lab.put(&running, SessionPlace::Here).await;
    let thread = lab.thread.clone();
    let opening = tokio::spawn(async move { client.open(&thread).await });
    feresa_testing::pause(
        Duration::from_millis(500),
        "the chat is being opened, which cannot end yet",
    )
    .await;
    running.stop(Stop::Quit).await;
    opening.abort();
    script.no_new_agent();
    drop(agent);

    let running = lab.start().await;
    let next = script.agent().await;
    assert!(next.spec.continue_interrupted);
    next.obey();
    running.stop(Stop::Quit).await;
}

/// The start saw the session unlocked, and its agent runs only after the freeze began.
#[tokio::test]
async fn an_agent_starting_as_the_session_is_locked_is_ended() {
    let (lab, mut script, running, mut client) = Lab::scripted().await;
    script.gate.forget_permits(1000);
    let thread = lab.thread.clone();
    let sending = tokio::spawn(async move {
        client.send(&thread, "Fix the crash").await;
    });
    let asked = script.asked.clone();
    asked.acquire().await.unwrap().forget();
    lab.put(&running, moving()).await;
    let freezing = lab.freezing(&running);
    feresa_testing::pause(
        Duration::from_millis(200),
        "the freeze may not end in this time",
    )
    .await;
    assert!(!freezing.is_finished(), "a start is still under way");

    script.gate.add_permits(1);
    let mut agent = script.agent().await;
    agent.until_input(|input| *input == Input::Kill).await;
    feresa_testing::pause(
        Duration::from_millis(200),
        "the freeze may not end in this time",
    )
    .await;
    assert!(!freezing.is_finished(), "the agent has not exited");
    agent.exits().await;
    let frozen = freezing.await.unwrap().unwrap();
    assert!(!frozen[0].cut_off, "it had no conversation to carry on");
    sending.await.unwrap();
    script.gate.add_permits(1000);
    script.no_new_agent();
    running.stop(Stop::Quit).await;
}

/// Looking for the program, or waiting for its update, can take long enough for a lock.
#[tokio::test]
async fn a_session_locked_while_a_start_is_prepared_starts_no_agent() {
    let (driver, mut script) = Script::new();
    let (looking, found) = (Arc::new(Semaphore::new(0)), Arc::new(Semaphore::new(0)));
    let claude = Claude::Sought {
        driver,
        looking: looking.clone(),
        found: found.clone(),
    };
    let (lab, running, mut client) = Lab::with(claude, Policy::default()).await;
    let thread = lab.thread.clone();
    let warming = tokio::spawn(async move {
        client
            .call::<ThreadPrewarm>(ThreadPrewarmParams { thread_id: thread })
            .await
    });
    looking.acquire().await.unwrap().forget();
    lab.put(&running, moving()).await;
    let freezing = lab.freezing(&running);
    found.add_permits(1);
    assert!(!freezing.await.unwrap().unwrap()[0].cut_off);
    let err = warming.await.unwrap().unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert_eq!(err.message, "This session is moving to Laptop.");
    script.no_new_agent();
    running.stop(Stop::Quit).await;
}

/// An idle agent that was let go has a few seconds to leave, with no chat holding it.
#[tokio::test]
async fn freeze_waits_for_an_agent_let_go_before_it() {
    let (lab, mut script, running, mut client) = Lab::scripted_with(idle_for(50)).await;
    client
        .call::<ThreadPrewarm>(ThreadPrewarmParams {
            thread_id: lab.thread.clone(),
        })
        .await
        .unwrap();
    let mut agent = script.agent().await;
    agent.until_let_go().await;
    lab.put(&running, moving()).await;
    let freezing = lab.freezing(&running);
    feresa_testing::pause(
        Duration::from_millis(300),
        "the freeze may not end in this time",
    )
    .await;
    assert!(!freezing.is_finished(), "the agent has not exited");
    agent.exits().await;
    assert!(!freezing.await.unwrap().unwrap()[0].cut_off);
    running.stop(Stop::Quit).await;
}

/// Its agent dies between the lock and the freeze: nothing starts it again, and nothing fails.
#[tokio::test]
async fn an_agent_that_dies_in_a_locked_session_is_not_started_again() {
    let (lab, mut script, running, mut client) = Lab::scripted().await;
    client.send(&lab.thread, "Take your time").await;
    let mut agent = script.agent().await;
    agent.turn_starts().await;
    let behind = client.send(&lab.thread, "And then this").await;
    lab.put(&running, moving()).await;
    agent.exits().await;
    let frozen = lab.freeze(&running).await.unwrap();
    assert!(frozen[0].cut_off);
    script.no_new_agent();
    let (status, items) = lab.stored(&running).await;
    assert_eq!(status, ThreadStatus::Running);
    assert_eq!(queued(&items, &behind), Some(true));
    assert!(
        !items
            .iter()
            .any(|item| matches!(item.body, ItemBody::Notice { .. })),
        "{items:#?}"
    );
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn queued_messages_stay_queued_through_a_freeze() {
    let (lab, mut script, running, mut client) = Lab::scripted().await;
    let first = client.send(&lab.thread, "Take your time").await;
    let mut agent = script.agent().await;
    agent.turn_starts().await;
    let taken = client.send(&lab.thread, "This too").await;
    let waiting = client.send(&lab.thread, "And then this").await;
    // Said before the freeze, so it counts.
    agent.say(Output::Taken(taken.clone())).await;
    agent.obey();
    lab.put(&running, moving()).await;
    assert!(lab.freeze(&running).await.unwrap()[0].cut_off);

    let (_, items) = lab.stored(&running).await;
    assert_eq!(queued(&items, &first), Some(false));
    assert_eq!(queued(&items, &taken), Some(false));
    assert_eq!(queued(&items, &waiting), Some(true));
    let chat = client.open(&lab.thread).await;
    assert_eq!(chat.items, items);

    lab.put(&running, SessionPlace::Here).await;
    let chat = client.open(&lab.thread).await;
    assert_eq!(queued(&chat.items, &waiting), Some(true));
    let mut agent = script.agent().await;
    assert!(agent.spec.continue_interrupted);
    agent.turn_starts().await;
    agent.turn_ends().await;
    agent.is_given_only(&waiting).await;
    agent.say(Output::Taken(waiting.clone())).await;
    agent.turn_ends().await;
    let chat = client
        .chat_until(&lab.thread, "the turn ends", |chat| {
            chat.thread.status == ThreadStatus::Idle
        })
        .await;
    assert_eq!(queued(&chat.items, &waiting), Some(false));
    agent.obey();
    running.stop(Stop::Quit).await;
}

/// Claude Code forgets them when it is killed, so they are given to the next one, behind the turn
/// it carries on.
#[tokio::test]
async fn messages_behind_a_cut_off_turn_are_sent_once_and_in_order_after_the_unlock() {
    for restarted in [false, true] {
        let (lab, mut script, mut running, mut client) = Lab::scripted().await;
        client.send(&lab.thread, "Take your time").await;
        let mut agent = script.agent().await;
        agent.turn_starts().await;
        let first = client.send(&lab.thread, "And then this").await;
        let second = client.send(&lab.thread, "And this").await;
        agent.obey();
        lab.put(&running, moving()).await;
        assert!(lab.freeze(&running).await.unwrap()[0].cut_off);
        if restarted {
            running.stop(Stop::Quit).await;
            running = lab.start().await;
            client = Client::connect(&running).await;
        }
        lab.put(&running, SessionPlace::Here).await;
        client.open(&lab.thread).await;
        let mut agent = script.agent().await;
        assert!(agent.spec.continue_interrupted);
        assert_eq!(agent.messages().await, [], "before the turn");
        agent.turn_starts().await;
        assert_eq!(agent.messages().await, [], "in the turn");
        agent.turn_ends().await;
        agent.is_given_in_turn(&[first, second]).await;
        agent.obey();
        running.stop(Stop::Quit).await;
    }
}

/// As above, through the real driver.
#[tokio::test]
async fn a_resumed_claude_answers_the_messages_behind_its_turn() {
    let (lab, running, mut client) = Lab::fake().await;
    client.send(&lab.thread, "count to 500 slowly").await;
    client
        .chat_until(&lab.thread, "the turn runs", counting)
        .await;
    client.send(&lab.thread, "And then this").await;
    client.send(&lab.thread, "And this").await;
    lab.put(&running, moving()).await;
    assert!(lab.freeze(&running).await.unwrap()[0].cut_off);
    lab.put(&running, SessionPlace::Here).await;
    let oks = |chat: &ThreadSnapshot| {
        let texts = chat.items.iter().filter(
            |item| matches!(&item.body, ItemBody::AssistantText { text, .. } if text == "ok"),
        );
        texts.count()
    };
    // The turn carried on, then one answer to each.
    client
        .chat_until(&lab.thread, "all are answered", |chat| oks(chat) >= 3)
        .await;
    feresa_testing::pause(
        Duration::from_millis(300),
        "a fourth answer would come in this time",
    )
    .await;
    let chat = client.open(&lab.thread).await;
    assert_eq!(oks(&chat), 3);
    assert_eq!(chat.thread.status, ThreadStatus::Idle);
    assert!(none_queued(&chat.items));
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_stop_leaves_the_messages_behind_a_resumed_turn_queued() {
    let (lab, mut script, running, mut client) = Lab::scripted().await;
    client.send(&lab.thread, "Take your time").await;
    let mut agent = script.agent().await;
    agent.turn_starts().await;
    let behind = client.send(&lab.thread, "And then this").await;
    agent.obey();
    lab.put(&running, moving()).await;
    lab.freeze(&running).await.unwrap();
    lab.put(&running, SessionPlace::Here).await;
    client
        .call::<ThreadStop>(ThreadStopParams {
            thread_id: lab.thread.clone(),
        })
        .await
        .unwrap();
    let chat = client.open(&lab.thread).await;
    assert_eq!(queued(&chat.items, &behind), Some(true));
    let mut agent = script.agent().await;
    agent.turn_starts().await;
    assert_eq!(agent.messages().await, []);
    agent.obey();
    running.stop(Stop::Quit).await;
}

/// The turn it was sent behind went on after it, so it is not the last thing in the chat.
#[tokio::test]
async fn retry_sends_a_held_message_whose_start_failed() {
    let (lab, mut script, running, mut client) = Lab::scripted().await;
    client.send(&lab.thread, "Take your time").await;
    let mut agent = script.agent().await;
    agent.turn_starts().await;
    let behind = client.send(&lab.thread, "And then this").await;
    agent
        .say(Output::Event(ThreadEvent::Upsert {
            item: Item {
                id: ItemId("a1".into()),
                turn_id: None,
                parent_id: None,
                at_ms: 1,
                body: ItemBody::AssistantText {
                    text: "Done".into(),
                    streaming: false,
                },
            },
        }))
        .await;
    lab.put(&running, moving()).await;
    let freezing = lab.freezing(&running);
    agent.until_input(|input| *input == Input::Kill).await;
    agent.turn_ends().await;
    agent.exits().await;
    freezing.await.unwrap().unwrap();

    let away = lab.dir.path().join("away");
    // Windows refuses while the git that copies the files of a turn is still in it.
    until("the folder can be renamed", || {
        std::fs::rename(&lab.folder, &away).is_ok()
    })
    .await;
    lab.put(&running, SessionPlace::Here).await;
    let chat = client.open(&lab.thread).await;
    assert_eq!(chat.thread.status, ThreadStatus::Failed);
    assert_eq!(queued(&chat.items, &behind), Some(true));
    std::fs::rename(&away, &lab.folder).unwrap();
    client
        .call::<ThreadRetry>(ThreadRetryParams {
            thread_id: lab.thread.clone(),
        })
        .await
        .unwrap();
    agent_is_sent(&mut script, &behind).await;
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn what_a_freeze_could_not_save_is_kept_once_the_session_is_unlocked() {
    let (lab, mut script, running, mut client) = Lab::scripted().await;
    client.send(&lab.thread, "Take your time").await;
    let mut agent = script.agent().await;
    agent.turn_starts().await;
    client
        .chat_until(&lab.thread, "the turn starts", |chat| {
            chat.thread.status == ThreadStatus::Running
        })
        .await;
    lab.put(&running, moving()).await;
    lab.sql(
        &running,
        "CREATE TRIGGER no_saves BEFORE UPDATE ON thread_state
         BEGIN SELECT RAISE(ABORT, 'saves are off'); END;",
    )
    .await;
    let freezing = lab.freezing(&running);
    agent.until_input(|input| *input == Input::Kill).await;
    let item = Item {
        id: ItemId("a1".into()),
        turn_id: None,
        parent_id: None,
        at_ms: 1,
        body: ItemBody::AssistantText {
            text: "Done".into(),
            streaming: false,
        },
    };
    let said = ThreadEvent::Upsert { item: item.clone() };
    agent.say(Output::Event(said)).await;
    agent.turn_ends().await;
    agent.exits().await;
    freezing.await.unwrap().unwrap_err();
    lab.sql(&running, "DROP TRIGGER no_saves").await;
    let (_, stored) = lab.stored(&running).await;
    assert!(!stored.contains(&item), "{stored:#?}");

    lab.put(&running, SessionPlace::Here).await;
    let chat = client.open(&lab.thread).await;
    assert!(chat.items.contains(&item), "{:#?}", chat.items);
    let (_, stored) = lab.stored(&running).await;
    assert!(stored.contains(&item), "{stored:#?}");
    running.stop(Stop::Quit).await;
}

/// What an agent does up to its end belongs to the work that is packed.
#[tokio::test]
async fn freeze_takes_in_what_the_agent_says_until_it_has_ended() {
    let (lab, mut script, running, mut client) = Lab::scripted().await;
    client.send(&lab.thread, "Take your time").await;
    let mut agent = script.agent().await;
    agent.turn_starts().await;
    let behind = client.send(&lab.thread, "And then this").await;
    lab.put(&running, moving()).await;
    let freezing = lab.freezing(&running);
    agent.until_input(|input| *input == Input::Kill).await;
    agent.say(Output::Taken(behind.clone())).await;
    agent.exits().await;
    assert!(freezing.await.unwrap().unwrap()[0].cut_off);
    let (_, items) = lab.stored(&running).await;
    assert_eq!(queued(&items, &behind), Some(false));
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_shell_running_ping_is_busy_and_an_idle_one_is_not() {
    let (lab, _script, running, mut client) = Lab::scripted().await;
    let idle = client.terminal(&lab.session).await;
    let pinging = client.terminal(&lab.session).await;
    let other = lab.new_session(&mut client).await;
    let elsewhere = client.terminal(&other).await;
    for (id, line) in [
        (&idle, "echo still-$(40+2)"),
        (&pinging, "ping -n 600 127.0.0.1"),
        (&elsewhere, "ping -n 600 127.0.0.1"),
    ] {
        client.type_line(id, line).await;
    }
    client.scrollback_until(&idle, "still-42").await;
    let terminals = &running.core.terminals;
    until("ping makes its shell busy", || {
        !terminals.busy(&lab.session).is_empty()
    })
    .await;
    // A profile may start programs of its own while it loads.
    until("only the pinging shell is busy", || {
        let busy = terminals.busy(&lab.session);
        busy.iter().map(|t| &t.id).eq([&pinging])
    })
    .await;
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn freeze_ends_the_sessions_shells_and_keeps_their_history() {
    let (lab, _script, running, mut client) = Lab::scripted().await;
    let terminal = client.terminal(&lab.session).await;
    let other = lab.new_session(&mut client).await;
    client.terminal(&other).await;
    client.type_line(&terminal, "echo kept-$(40+2)").await;
    client.scrollback_until(&terminal, "kept-42").await;
    client.type_line(&terminal, "ping -n 600 127.0.0.1").await;
    assert_eq!(lab.children_alive(), 2);

    lab.put(&running, moving()).await;
    lab.freeze(&running).await.unwrap();
    assert_eq!(lab.children_alive(), 1, "the other session's shell runs on");
    let kept = running.core.terminals.list(&lab.session);
    assert_eq!(kept.len(), 1);
    let log = lab
        .dir
        .path()
        .join("data/terminals")
        .join(format!("{}.log", terminal.0));
    assert!(
        std::fs::read_to_string(log).unwrap().contains("kept-42"),
        "the history is written"
    );
    let typed = client
        .call::<TerminalInput>(TerminalInputParams {
            terminal_id: terminal,
            data: "dir\r".into(),
        })
        .await;
    assert_eq!(typed.unwrap_err().code, ErrorCode::Conflict);
    assert_eq!(lab.children_alive(), 1);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn drafts_of_a_session_that_is_not_here_are_refused() {
    let (lab, mut script, running, mut client) = Lab::scripted().await;
    let draft = client.draft(&lab.thread).await;
    let id = json!({"draft_id": draft.id});
    let calls = [
        (
            DraftCreate::NAME,
            json!({"thread_id": lab.thread.0, "title": "[BUG] Another", "body": "", "labels": ["bug", "priority: high"], "assignees": []}),
        ),
        (
            DraftUpdate::NAME,
            json!({"draft_id": draft.id, "title": "Changed"}),
        ),
        (DraftDiscard::NAME, id.clone()),
        (DraftPost::NAME, id.clone()),
        (DraftPostFound::NAME, id.clone()),
    ];
    for place in [moving(), moved(), arriving()] {
        lab.put(&running, place).await;
        for (method, params) in &calls {
            let err = client.raw(method, params.clone()).await.unwrap_err();
            assert_eq!(err.code, ErrorCode::Conflict, "{method}: {err:?}");
        }
    }
    assert!(lab.gh.calls().is_empty(), "nothing reached GitHub");
    lab.put(&running, SessionPlace::Here).await;
    let kept = client.raw(DraftGet::NAME, id).await.unwrap();
    assert_eq!(kept, serde_json::to_value(&draft).unwrap());
    script.no_new_agent();
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn freeze_waits_for_a_post_in_flight() {
    let (lab, _script, running, mut client) = Lab::scripted().await;
    let draft = client.draft(&lab.thread).await;
    let gate = Arc::new(Semaphore::new(0));
    lab.gh.reply_after(
        "repos/owner/app/issues",
        gate.clone(),
        r#"{"number": 7, "title": "Crash on save", "html_url": "https://github.com/owner/app/issues/7"}"#,
    );
    let id = draft.id.clone();
    let posting = tokio::spawn(async move {
        client
            .call::<DraftPost>(DraftIdParams { draft_id: id })
            .await
    });
    until("the post is out", || !lab.gh.calls().is_empty()).await;

    lab.put(&running, moving()).await;
    let freezing = lab.freezing(&running);
    feresa_testing::pause(
        Duration::from_millis(300),
        "the freeze may not end in this time",
    )
    .await;
    assert!(!freezing.is_finished(), "the post is still out");
    gate.add_permits(1);
    freezing.await.unwrap().unwrap();
    // It is on the record by then, so it goes along as posted.
    let stored = running
        .core
        .store
        .call(move |db| feresa_core::store::drafts::get(db, &draft.id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.state, DraftState::Posted);
    assert_eq!(posting.await.unwrap().unwrap(), stored);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn freeze_waits_for_a_pull_request_in_flight() {
    let (lab, _script, running, mut client) = Lab::scripted().await;
    let origin = lab.dir.path().join("origin.git");
    std::fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "-q", "--bare"]);
    git(
        &lab.folder,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(&lab.folder, &["commit", "-q", "--allow-empty", "-m", "a"]);
    git(&lab.folder, &["checkout", "-q", "-b", "fix"]);
    git(&lab.folder, &["commit", "-q", "--allow-empty", "-m", "b"]);
    let gate = Arc::new(Semaphore::new(0));
    lab.gh.reply_after(
        "repos/owner/app/pulls",
        gate.clone(),
        r#"{"number": 8, "title": "Fix", "html_url": "https://github.com/owner/app/pull/8"}"#,
    );
    let session = lab.session.clone();
    let creating = tokio::spawn(async move {
        client
            .call::<GithubCreatePr>(GithubCreatePrParams {
                session_id: session,
                base: "main".into(),
                title: "Fix".into(),
                body: String::new(),
                draft: false,
            })
            .await
    });
    until("the pull request is out", || {
        lab.gh
            .calls()
            .iter()
            .any(|call| call.line().contains("POST"))
    })
    .await;

    lab.put(&running, moving()).await;
    let freezing = lab.freezing(&running);
    feresa_testing::pause(
        Duration::from_millis(300),
        "the freeze may not end in this time",
    )
    .await;
    assert!(!freezing.is_finished(), "the pull request is still out");
    gate.add_permits(1);
    freezing.await.unwrap().unwrap();
    assert_eq!(creating.await.unwrap().unwrap().number, 8);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn freeze_waits_for_a_finish_that_may_remove_folders() {
    let (mut lab, _script, running, mut client) = Lab::scripted().await;
    std::fs::write(lab.folder.join("a.txt"), "a").unwrap();
    git(&lab.folder, &["add", "a.txt"]);
    git(&lab.folder, &["commit", "-q", "-m", "a"]);
    let made = client.call::<SessionCreate>(SessionCreateParams {
        project_id: lab.project.clone(),
        title: None,
        worktree: true,
        from: None,
        more_issues: Vec::new(),
    });
    let made = made.await.unwrap();
    lab.session = made.id;
    let chat = lab.new_thread(&mut client).await;
    // Git passes a file through this to see whether it changed, so the check lasts until it ends.
    let filter = lab.dir.path().join("filter");
    let (asked, answer) = (lab.dir.path().join("asked"), lab.dir.path().join("answer"));
    let plain = |path: &Path| path.to_str().unwrap().replace('\\', "/");
    std::fs::write(
        &filter,
        format!(
            "#!/bin/sh\n: > '{}'\nwhile [ ! -f '{}' ]; do sleep 0.1; done\ncat\n",
            plain(&asked),
            plain(&answer)
        ),
    )
    .unwrap();
    let filter = format!("sh '{}'", plain(&filter));
    git(&lab.folder, &["config", "filter.slow.clean", &filter]);
    std::fs::create_dir_all(lab.folder.join(".git/info")).unwrap();
    std::fs::write(lab.folder.join(".git/info/attributes"), "*.txt filter=slow").unwrap();
    let file = Path::new(&made.workdir).join("a.txt");
    let file = std::fs::File::options().write(true).open(file).unwrap();
    let earlier = std::time::SystemTime::now() - Duration::from_secs(3600);
    file.set_modified(earlier).unwrap();
    drop(file);
    let finishing = tokio::spawn(async move {
        let params = SessionFinishParams {
            thread_id: chat,
            scratch_repositories: None,
            card: None,
        };
        client.call::<SessionFinish>(params).await
    });
    until("git is asked", || asked.exists()).await;

    lab.put(&running, moving()).await;
    let freezing = lab.freezing(&running);
    feresa_testing::pause(
        Duration::from_millis(300),
        "the freeze may not end in this time",
    )
    .await;
    assert!(!freezing.is_finished(), "the session is still checked");
    std::fs::write(&answer, "").unwrap();
    freezing.await.unwrap().unwrap();
    let report = finishing.await.unwrap().unwrap();
    assert!(report.safe, "{report:?}");
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_session_on_the_move_cannot_be_deleted() {
    let (lab, _script, running, mut client) = Lab::scripted().await;
    let delete = json!({"session_id": lab.session.0, "delete_branch": false, "force": true});
    let remove = json!({"project_id": lab.project.0});
    for (place, message) in [
        (moving(), "This session is moving to Laptop."),
        (arriving(), "This session is still arriving from Laptop."),
    ] {
        lab.put(&running, place).await;
        let answer = client.raw(SessionDelete::NAME, delete.clone()).await;
        assert_refused("session.delete", answer, message);
        let answer = client.raw(ProjectRemove::NAME, remove.clone()).await;
        assert_refused(
            "project.remove",
            answer,
            "The session \"New session\" is moving between your devices. Remove the project once it has moved.",
        );
    }
    client.open(&lab.thread).await;

    lab.put(&running, moved()).await;
    client.raw(SessionDelete::NAME, delete).await.unwrap();
    client.raw(ProjectRemove::NAME, remove).await.unwrap();
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn running_lists_turns_questions_and_background_work() {
    let (lab, mut script, running, mut client) = Lab::scripted().await;
    client.send(&lab.thread, "Take your time").await;
    let mut asking = script.agent().await;
    asking.turn_starts().await;
    let task = |id: &str, kind, started_ms, ended| BackgroundTask {
        id: id.into(),
        kind,
        name: id.into(),
        detail: None,
        by_subagent: false,
        for_good: false,
        item_id: None,
        started_ms,
        ended,
    };
    let done = TaskEnd {
        outcome: TaskOutcome::Done,
        at_ms: 2_000,
    };
    asking
        .say(Output::Event(ThreadEvent::Meta {
            meta: ThreadMeta {
                background_agents: 1,
                background_tasks: vec![
                    task("Look around", TaskKind::Agent, 1_000, None),
                    task("npm run dev", TaskKind::Command, 3_000, None),
                    task("Finished", TaskKind::Agent, 1_000, Some(done)),
                ],
                ..ThreadMeta::default()
            },
        }))
        .await;
    let second = lab.new_thread(&mut client).await;
    client.send(&second, "Ask me").await;
    let mut question = script.agent().await;
    question.turn_starts().await;
    question
        .say(Output::Event(ThreadEvent::Upsert {
            item: Item {
                id: ItemId("plan".into()),
                turn_id: None,
                parent_id: None,
                at_ms: 1,
                body: ItemBody::PlanProposal {
                    markdown: "Do it".into(),
                    state: Decision::Pending,
                },
            },
        }))
        .await;
    lab.new_thread(&mut client).await;
    client
        .chat_until(&second, "the plan shows", |chat| chat.items.len() == 2)
        .await;
    client
        .chat_until(&lab.thread, "the tasks show", |chat| {
            chat.meta.background_tasks.len() == 3
        })
        .await;

    let core = &running.core;
    let thing = |kind, name: &str, can_wait, started_ms| RunningThing {
        kind,
        name: name.into(),
        can_wait,
        can_stop: true,
        started_ms,
    };
    let own = thing(RunningKind::Chat, "Take your time", true, None);
    let rest = [
        thing(
            RunningKind::BackgroundAgent,
            "Look around",
            true,
            Some(1_000),
        ),
        thing(
            RunningKind::BackgroundCommand,
            "npm run dev",
            true,
            Some(3_000),
        ),
        thing(RunningKind::Question, "Ask me", false, None),
    ];
    let all = core
        .threads
        .running(core, &lab.session, None)
        .await
        .unwrap();
    assert_eq!(all[0], own);
    assert_eq!(all[1..], rest);
    let others = core
        .threads
        .running(core, &lab.session, Some(&lab.thread))
        .await
        .unwrap();
    assert_eq!(others, rest);

    asking.obey();
    question.obey();
    lab.put(&running, moving()).await;
    lab.freeze(&running).await.unwrap();
    assert!(
        core.threads
            .running(core, &lab.session, None)
            .await
            .unwrap()
            .is_empty()
    );
    running.stop(Stop::Quit).await;
}

const BREAK_CHATS: &str = "UPDATE thread_state SET meta_json = 'x' || meta_json";
const MEND_CHATS: &str = "UPDATE thread_state SET meta_json = substr(meta_json, 2)";

/// The fake's slow count is under way. It asks to run a command within a second, which a slow
/// machine may only see once it has.
fn counting(chat: &ThreadSnapshot) -> bool {
    matches!(
        chat.thread.status,
        ThreadStatus::Running | ThreadStatus::NeedsApproval
    ) && chat.thread.agent_session_id.is_some()
}

/// A session with an agent at work and a shell, locked, whose core has handed both over.
async fn left_running() -> Lab {
    let (lab, running, mut client) = Lab::fake().await;
    client.send(&lab.thread, "count to 500 slowly").await;
    client
        .chat_until(&lab.thread, "the count starts", counting)
        .await;
    client.terminal(&lab.session).await;
    lab.put(&running, moving()).await;
    running.stop(Stop::Handover).await;
    assert_eq!(lab.children_alive(), 2);
    lab
}

#[tokio::test]
async fn freeze_gives_up_on_a_chat_that_does_not_load() {
    let (lab, running, mut client) = Lab::fake().await;
    client.send(&lab.thread, "count to 500 slowly").await;
    client
        .chat_until(&lab.thread, "the count starts", counting)
        .await;
    lab.put(&running, moving()).await;
    running.stop(Stop::Handover).await;
    // Between the two cores, as a chat that is loaded does not read what is stored again.
    Connection::open(lab.dir.path().join("data").join("feresa.db"))
        .unwrap()
        .execute_batch(BREAK_CHATS)
        .unwrap();
    let running = lab.start().await;
    for _ in 0..2 {
        assert_eq!(
            lab.freeze(&running).await,
            Err("The chat \"count to 500 slowly\" could not be opened.".into())
        );
        assert_eq!(lab.agents_alive(), 1);
    }
    let core = &running.core;
    let doing = core.threads.running(core, &lab.session, None).await;
    assert_eq!(doing.unwrap().len(), 1, "its agent still runs");

    lab.sql(&running, MEND_CHATS).await;
    assert!(lab.freeze(&running).await.unwrap()[0].cut_off);
    assert_eq!(lab.agents_alive(), 0);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn freeze_gives_up_when_the_host_does_not_hand_over_what_it_runs() {
    let lab = left_running().await;
    lab.host.refuses_attach.store(true, Ordering::SeqCst);
    let running = lab.start().await;
    for _ in 0..2 {
        lab.freeze(&running).await.unwrap_err();
        assert_eq!(lab.children_alive(), 2);
    }
    // One at a time: with the agent gone, the shell alone keeps the session from being frozen.
    let agent = lab
        .host
        .children()
        .into_iter()
        .find(|info| info.alive && SpawnTag::decode(&info.tag).is_some());
    let agent = ChildKey(agent.unwrap().key);
    let child = lab.host.inner.attach(&agent, 1).await.unwrap();
    child.control.kill();
    until("the agent ends", || lab.children_alive() == 1).await;
    drop(child);
    assert_eq!(
        lab.freeze(&running).await,
        Err("A terminal in this session did not close in time.".into())
    );

    lab.host.refuses_attach.store(false, Ordering::SeqCst);
    lab.freeze(&running).await.unwrap();
    assert_eq!(lab.children_alive(), 0);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn freeze_waits_for_the_agent_of_a_chat_whose_task_broke() {
    let install = find_claude(Some(fake_claude())).await.unwrap();
    let panics = Arc::new(AtomicBool::new(false));
    let claude = Claude::Breaking(install, panics.clone());
    let (lab, running, mut client) = Lab::with(claude, Policy::default()).await;
    client.send(&lab.thread, "count to 500 slowly").await;
    client
        .chat_until(&lab.thread, "the count shows", |chat| {
            chat.thread.agent_session_id.is_some() && chat.items.len() > 1
        })
        .await;
    panics.store(true, Ordering::SeqCst);
    until("the chat's task breaks", || !panics.load(Ordering::SeqCst)).await;
    assert_eq!(lab.agents_alive(), 1);
    lab.put(&running, moving()).await;
    lab.freeze(&running).await.unwrap();
    assert_eq!(lab.agents_alive(), 0);
    running.stop(Stop::Quit).await;
}

/// The host was lost, and said to have ended children that may run on.
#[tokio::test]
async fn freeze_gives_up_while_the_host_cannot_be_reached_again() {
    let (lab, _script, running, _client) = Lab::scripted().await;
    lab.put(&running, moving()).await;
    lab.host.unreachable.store(true, Ordering::SeqCst);
    lab.freeze(&running).await.unwrap_err();
    lab.host.unreachable.store(false, Ordering::SeqCst);
    lab.freeze(&running).await.unwrap();
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_chat_starts_no_agent_beside_one_it_let_go_of() {
    let (lab, mut script, running, mut client) = Lab::scripted_with(idle_for(50)).await;
    client
        .call::<ThreadPrewarm>(ThreadPrewarmParams {
            thread_id: lab.thread.clone(),
        })
        .await
        .unwrap();
    let mut agent = script.agent().await;
    agent.until_let_go().await;
    let thread = lab.thread.clone();
    let sending = tokio::spawn(async move { client.send(&thread, "Fix the crash").await });
    feresa_testing::pause(
        Duration::from_millis(300),
        "no agent may start in this time",
    )
    .await;
    script.no_new_agent();
    agent.exits().await;
    let next = script.agent().await;
    sending.await.unwrap();
    next.obey();
    running.stop(Stop::Quit).await;
}

/// A session frozen while its chat looked for the agent's program to send this message.
async fn caught_by_the_lock() -> (Lab, Script, RunningCore, ItemId) {
    let (driver, mut script) = Script::new();
    let (looking, found) = (Arc::new(Semaphore::new(0)), Arc::new(Semaphore::new(0)));
    let claude = Claude::Sought {
        driver,
        looking: looking.clone(),
        found: found.clone(),
    };
    let (lab, running, mut client) = Lab::with(claude, Policy::default()).await;
    let thread = lab.thread.clone();
    let sending = tokio::spawn(async move { client.send(&thread, "Fix the crash").await });
    looking.acquire().await.unwrap().forget();
    lab.put(&running, moving()).await;
    let freezing = lab.freezing(&running);
    found.add_permits(1);
    let sent = sending.await.unwrap();
    assert!(!freezing.await.unwrap().unwrap()[0].cut_off);
    script.no_new_agent();
    let (status, items) = lab.stored(&running).await;
    assert_eq!(status, ThreadStatus::Idle);
    assert_eq!(queued(&items, &sent), Some(true));
    assert_eq!(items.len(), 1, "{items:#?}");
    // For the cores after this one, which look for the program again.
    found.add_permits(100);
    (lab, script, running, sent)
}

/// The next agent starts on this message rather than on a turn cut off.
async fn agent_is_sent(script: &mut Script, message: &ItemId) {
    let mut agent = script.agent().await;
    assert!(!agent.spec.continue_interrupted);
    agent
        .until_input(|input| matches!(input, Input::Send { item_id, .. } if item_id == message))
        .await;
    agent.obey();
}

/// The message was accepted, so it is neither lost nor shown as a failure: it is sent once the
/// session may work again.
#[tokio::test]
async fn a_message_caught_by_the_lock_waits_for_the_session() {
    let (lab, mut script, running, sent) = caught_by_the_lock().await;
    lab.put(&running, SessionPlace::Here).await;
    let mut client = Client::connect(&running).await;
    client.open(&lab.thread).await;
    agent_is_sent(&mut script, &sent).await;
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_message_caught_by_the_lock_is_still_sent_by_a_later_core() {
    let (lab, mut script, running, sent) = caught_by_the_lock().await;
    running.stop(Stop::Quit).await;
    let running = lab.start().await;
    let mut client = Client::connect(&running).await;
    let chat = client.open(&lab.thread).await;
    assert_eq!(queued(&chat.items, &sent), Some(true));
    script.no_new_agent();
    lab.put(&running, SessionPlace::Here).await;
    client.open(&lab.thread).await;
    agent_is_sent(&mut script, &sent).await;
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_stop_takes_back_a_message_a_lock_held() {
    // With the chat open since before the unlock, and with it loaded by the stop.
    for watched in [true, false] {
        let (lab, mut script, running, sent) = caught_by_the_lock().await;
        let mut client = Client::connect(&running).await;
        if watched {
            client.open(&lab.thread).await;
        }
        feresa_testing::pause(
            Duration::from_millis(200),
            "whatever the start does by itself is over",
        )
        .await;
        lab.put(&running, SessionPlace::Here).await;
        client
            .call::<ThreadStop>(ThreadStopParams {
                thread_id: lab.thread.clone(),
            })
            .await
            .unwrap();
        let chat = client.open(&lab.thread).await;
        assert_eq!(queued(&chat.items, &sent), Some(false), "{watched}");
        assert_eq!(chat.thread.status, ThreadStatus::Idle);
        feresa_testing::pause(
            Duration::from_millis(200),
            "no agent may start in this time",
        )
        .await;
        script.no_new_agent();
        running.stop(Stop::Quit).await;
    }
}

#[tokio::test]
async fn a_message_sent_as_the_agent_dies_is_sent_once_to_the_next() {
    let (lab, mut script, running, mut client) = Lab::scripted().await;
    client.send(&lab.thread, "Take your time").await;
    let Agent { input, output, .. } = {
        let mut agent = script.agent().await;
        agent.turn_starts().await;
        agent.turn_ends().await;
        agent
    };
    client
        .chat_until(&lab.thread, "the turn ends", |chat| {
            chat.thread.status == ThreadStatus::Idle && chat.thread.agent_session_id.is_some()
        })
        .await;
    drop(input);
    let sent = client.send(&lab.thread, "And then this").await;
    let _ = output
        .send(Output::Exited(Exit {
            code: Some(1),
            stderr_tail: String::new(),
        }))
        .await;
    drop(output);
    let mut next = script.agent().await;
    next.is_given_only(&sent).await;
    let chat = client.open(&lab.thread).await;
    assert!(none_queued(&chat.items), "{:#?}", chat.items);
    next.obey();
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_chat_stored_idle_with_a_queued_message_sends_it_only_when_told() {
    let (lab, mut script, running, mut client) = Lab::scripted().await;
    client.send(&lab.thread, "Take your time").await;
    let mut agent = script.agent().await;
    agent.turn_starts().await;
    let behind = client.send(&lab.thread, "And then this").await;
    agent.obey();
    lab.put(&running, moving()).await;
    lab.freeze(&running).await.unwrap();
    running.stop(Stop::Quit).await;

    let running = lab.start().await;
    lab.sql(&running, "UPDATE threads SET status = 'idle'")
        .await;
    lab.put(&running, SessionPlace::Here).await;
    let mut client = Client::connect(&running).await;
    let chat = client.open(&lab.thread).await;
    assert_eq!(chat.thread.status, ThreadStatus::Idle);
    assert_eq!(queued(&chat.items, &behind), Some(true));
    feresa_testing::pause(
        Duration::from_millis(200),
        "no agent may start in this time",
    )
    .await;
    script.no_new_agent();
    client
        .call::<ThreadSendNow>(ThreadSendNowParams {
            thread_id: lab.thread.clone(),
            item_id: behind.clone(),
        })
        .await
        .unwrap();
    agent_is_sent(&mut script, &behind).await;
    running.stop(Stop::Quit).await;
}

/// Stop or the turn's own end: the message behind the turn would go out next, but the agent is
/// ended first.
#[tokio::test]
async fn a_message_behind_a_turn_that_ends_as_the_agent_is_ended_is_held_back() {
    for outcome in [TurnOutcome::Stopped, TurnOutcome::Completed] {
        let (lab, mut script, running, mut client) = Lab::scripted().await;
        client.send(&lab.thread, "Take your time").await;
        let mut agent = script.agent().await;
        agent.turn_starts().await;
        let behind = client.send(&lab.thread, "And then this").await;
        lab.put(&running, moving()).await;
        let freezing = lab.freezing(&running);
        agent.until_input(|input| *input == Input::Kill).await;
        agent.turn_ends_as(outcome).await;
        agent.exits().await;
        assert!(!freezing.await.unwrap().unwrap()[0].cut_off);
        let (status, items) = lab.stored(&running).await;
        assert_eq!(status, ThreadStatus::Idle);
        assert_eq!(queued(&items, &behind), Some(true), "{outcome:?}");

        lab.put(&running, SessionPlace::Here).await;
        client.open(&lab.thread).await;
        agent_is_sent(&mut script, &behind).await;
        running.stop(Stop::Quit).await;
    }
}

#[tokio::test]
async fn a_turn_a_freeze_ends_starts_no_lookup_of_the_branch() {
    let (lab, mut script, running, mut client) = Lab::scripted().await;
    client.send(&lab.thread, "Take your time").await;
    let mut agent = script.agent().await;
    agent.turn_starts().await;
    git(&lab.folder, &["checkout", "-q", "-b", "other"]);
    lab.put(&running, moving()).await;
    let freezing = lab.freezing(&running);
    agent.until_input(|input| *input == Input::Kill).await;
    agent.turn_ends_as(TurnOutcome::Stopped).await;
    agent.exits().await;
    freezing.await.unwrap().unwrap();
    feresa_testing::pause(
        Duration::from_millis(500),
        "the branch may not be read in this time",
    )
    .await;
    // Not from a list of the sessions, which reads the branch itself.
    let id = lab.session.clone();
    let session = running
        .core
        .store
        .call(move |db| sessions::get(db, &id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(session.branch.as_deref(), Some("main"));
    running.stop(Stop::Quit).await;
}

const HIDE_PLACES: &str = "ALTER TABLE sessions RENAME COLUMN place_json TO hidden_json";
const SHOW_PLACES: &str = "ALTER TABLE sessions RENAME COLUMN hidden_json TO place_json";

#[tokio::test]
async fn a_failed_read_of_the_place_neither_refuses_a_stop_nor_parks_a_turn() {
    let (lab, mut script, running, mut client) = Lab::scripted().await;
    client.send(&lab.thread, "Take your time").await;
    let mut agent = script.agent().await;
    agent.turn_starts().await;
    client
        .chat_until(&lab.thread, "the turn starts", |chat| {
            chat.thread.agent_session_id.is_some()
        })
        .await;
    lab.sql(&running, HIDE_PLACES).await;
    agent.exits().await;
    // Not the notice before it, that the agent is started again; and the status itself cannot be
    // stored while the places are hidden.
    let failed = |item: &Item| {
        let error = NoticeKind::Error;
        matches!(&item.body, ItemBody::Notice { kind, .. } if *kind == error)
    };
    client
        .chat_until(&lab.thread, "the turn was parked", |chat| {
            chat.items.iter().any(failed)
        })
        .await;
    lab.sql(&running, SHOW_PLACES).await;
    client
        .call::<ThreadRetry>(ThreadRetryParams {
            thread_id: lab.thread.clone(),
        })
        .await
        .unwrap();
    let mut next = script.agent().await;
    assert!(next.spec.continue_interrupted);

    lab.sql(&running, HIDE_PLACES).await;
    client
        .call::<ThreadStop>(ThreadStopParams {
            thread_id: lab.thread.clone(),
        })
        .await
        .unwrap();
    next.until_input(|input| *input == Input::Stop).await;
    lab.sql(&running, SHOW_PLACES).await;
    next.obey();
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn what_runs_is_not_guessed_when_it_cannot_be_read() {
    let (lab, _script, running, _client) = Lab::scripted().await;
    lab.sql(&running, HIDE_PLACES).await;
    let core = &running.core;
    let doing = core.threads.running(core, &lab.session, None).await;
    assert!(doing.is_err());
    lab.sql(&running, SHOW_PLACES).await;
    running.stop(Stop::Quit).await;
}

/// Refused or not, a project never loses its terminals and stays.
#[tokio::test]
async fn a_session_that_sets_off_while_its_project_is_removed_costs_no_terminals() {
    let (lab, _script, running, mut client) = Lab::scripted().await;
    let other = lab.new_session(&mut client).await;
    client.terminal(&other).await;
    client.terminal(&lab.session).await;
    let project_id = lab.project.clone();
    let removing = tokio::spawn(async move {
        client
            .call::<ProjectRemove>(ProjectRemoveParams {
                project_id,
                agreed: None,
            })
            .await
    });
    let terminals = &running.core.terminals;
    until("the first shell is closed", || {
        terminals.list(&other).is_empty() || terminals.list(&lab.session).is_empty()
    })
    .await;
    let id = lab.session.clone();
    let place = moving();
    let set_off = running
        .core
        .store
        .call(move |db| sessions::set_place(db, &id, &place, 1))
        .await
        .unwrap();
    let removed = removing.await.unwrap();
    assert!(set_off.is_none(), "the session set off");
    removed.unwrap();
    until("both shells end", || lab.children_alive() == 0).await;
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_title_that_comes_after_the_lock_is_not_written() {
    let (lab, mut script, running, mut client) = Lab::scripted().await;
    client.send(&lab.thread, "Fix the crash on save").await;
    let answer = lab.titles.lock().unwrap().try_recv().unwrap();
    script.agent().await.obey();
    lab.put(&running, moving()).await;
    lab.freeze(&running).await.unwrap();
    answer.send("Save crash".into()).unwrap();
    feresa_testing::pause(
        Duration::from_millis(300),
        "the title may not change in this time",
    )
    .await;
    let chat = client.open(&lab.thread).await;
    assert_eq!(chat.thread.title, "Fix the crash on save");
    let sessions = client
        .call::<SessionList>(SessionListParams { project_id: None })
        .await
        .unwrap();
    assert_eq!(sessions[0].title, "Fix the crash on save");
    running.stop(Stop::Quit).await;
}

/// With no window on it a frozen chat is unloaded, and what stopped it is still known.
#[tokio::test]
async fn an_unlocked_chat_nobody_had_open_says_what_stopped_it() {
    let (lab, mut script, running, mut client) = Lab::scripted().await;
    client.send(&lab.thread, "Take your time").await;
    let mut agent = script.agent().await;
    agent.turn_starts().await;
    agent.obey();
    lab.put(&running, moving()).await;
    lab.freeze(&running).await.unwrap();
    feresa_testing::pause(
        Duration::from_millis(200),
        "nothing may be sent in this time",
    )
    .await;
    lab.put(&running, SessionPlace::Here).await;
    let chat = client.open(&lab.thread).await;
    script.agent().await.obey();
    assert_eq!(
        notices(&chat.items),
        [
            "This chat was stopped in the middle of an answer. Starting Claude Code again to carry on."
        ]
    );
    running.stop(Stop::Quit).await;
}

/// Neither was started on, so no turn is carried on: both are sent as they were.
#[tokio::test]
async fn messages_an_agent_had_not_started_on_are_held_through_a_freeze() {
    // In the first's own turn, and between two turns with the chat idle.
    for idle in [false, true] {
        let (lab, mut script, running, mut client) = Lab::scripted().await;
        client.send(&lab.thread, "Take your time").await;
        let mut agent = script.agent().await;
        agent.turn_starts().await;
        if !idle {
            agent.turn_ends().await;
            client
                .chat_until(&lab.thread, "the turn ends", |chat| {
                    chat.thread.status == ThreadStatus::Idle
                        && chat.thread.agent_session_id.is_some()
                })
                .await;
        }
        let first = client.send(&lab.thread, "And then this").await;
        let second = client.send(&lab.thread, "And this").await;
        if idle {
            agent.turn_ends().await;
            client
                .chat_until(&lab.thread, "the turn ends", |chat| {
                    chat.thread.status == ThreadStatus::Idle
                })
                .await;
        }
        agent.obey();
        lab.put(&running, moving()).await;
        assert!(!lab.freeze(&running).await.unwrap()[0].cut_off);
        let (status, items) = lab.stored(&running).await;
        assert_eq!(status, ThreadStatus::Idle);
        assert_eq!(queued(&items, &first), Some(true), "{idle}");
        assert_eq!(queued(&items, &second), Some(true));

        lab.put(&running, SessionPlace::Here).await;
        client.open(&lab.thread).await;
        let mut next = script.agent().await;
        assert!(!next.spec.continue_interrupted);
        next.is_given_in_turn(&[first, second]).await;
        next.obey();
        running.stop(Stop::Quit).await;
    }
}
