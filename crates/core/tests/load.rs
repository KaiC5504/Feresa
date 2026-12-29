//! How busy the PC is, over a real core and socket: a scripted source plays the PC, and the test
//! plays the agent.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use feresa_agents::driver::{HookAnswer, HookAsk, HookPoint, Output};
use feresa_agents::{AgentDriver, Input, Running, ThreadStart};
use feresa_core::load::{LoadSource, Sample, Space, Use, Working};
use feresa_core::store::{sessions, threads};
use feresa_core::{CoreConfig, RunningCore, Stop, base_router, made, start};
use feresa_protocol::*;
use futures_util::future::BoxFuture;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

const TIMEOUT: Duration = Duration::from_secs(60);
const EVERY: Duration = Duration::from_millis(20);
const GB: u64 = 1 << 30;

/// Plays the PC: every reading is the one last set, and a chat uses nothing unless set.
struct Pc {
    now: Mutex<Option<Sample>>,
    uses: Mutex<HashMap<ThreadId, Use>>,
    reads: AtomicUsize,
}

impl LoadSource for Pc {
    fn read(&self, _: bool) -> io::Result<Sample> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        self.now
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| io::Error::other("no counters"))
    }

    fn uses(&self, chats: &[Working]) -> io::Result<HashMap<ThreadId, Use>> {
        let uses = self.uses.lock().unwrap();
        let of = |chat: &ThreadId| uses.get(chat).copied().unwrap_or_default();
        Ok(chats
            .iter()
            .map(|(chat, _)| (chat.clone(), of(chat)))
            .collect())
    }
}

impl Pc {
    fn set(&self, sample: Option<Sample>) {
        *self.now.lock().unwrap() = sample;
    }

    fn uses(&self, chat: &ThreadId, cpu: f32, ram: f32) {
        let mut uses = self.uses.lock().unwrap();
        uses.insert(chat.clone(), Use { cpu, ram });
    }

    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }

    /// Returns once a reading that began after the call has been used.
    async fn settle(&self) {
        let from = self.reads();
        tokio::time::timeout(TIMEOUT, async {
            while self.reads() < from + 3 {
                feresa_testing::look_again().await;
            }
        })
        .await
        .expect("the PC is read");
    }
}

fn busy(cpu: u8) -> Sample {
    Sample {
        cpu,
        threads: 24,
        ram_used: 10 * GB,
        ram_total: 32 * GB,
        drives: Some(vec![space("C", 100)]),
    }
}

fn new_name() -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    NEXT.fetch_add(1, Ordering::SeqCst).to_string()
}

fn space(letter: &str, free: u64) -> Space {
    Space {
        letter: letter.into(),
        free: free * GB,
        total: 500 * GB,
    }
}

struct ScriptedDriver(mpsc::UnboundedSender<Agent>);

struct Agent {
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
    async fn emit(&self, event: ThreadEvent) {
        self.output.send(Output::Event(event)).await.unwrap();
    }

    async fn turn(&self, id: &str) {
        self.emit(ThreadEvent::TurnStarted {
            turn_id: TurnId(id.into()),
        })
        .await;
    }

    async fn end_turn(&self, id: &str) {
        self.emit(ThreadEvent::TurnEnded {
            turn_id: TurnId(id.into()),
            outcome: TurnOutcome::Completed,
            usage: None,
        })
        .await;
        self.emit(ThreadEvent::Status {
            status: ThreadStatus::Idle,
        })
        .await;
    }

    /// The core's answer to a hook after a tool.
    async fn after_tool(&mut self, point: HookPoint, agent_id: Option<&str>) -> HookAnswer {
        self.output
            .send(Output::Hook(HookAsk {
                id: "h".into(),
                point,
                tool: "Bash".into(),
                call: None,
                input: json!({"command": "cargo build"}),
                output: Value::Null,
                cwd: "C:\\".into(),
                agent_id: agent_id.map(String::from),
            }))
            .await
            .unwrap();
        loop {
            let input = tokio::time::timeout(TIMEOUT, self.input.recv())
                .await
                .expect("an answer to the hook")
                .expect("the agent is kept");
            if let Input::Hook { id, answer } = input {
                assert_eq!(id, "h");
                return answer;
            }
        }
    }

    async fn told(&mut self, agent_id: Option<&str>) -> Option<String> {
        self.told_after(HookPoint::AfterTool, agent_id).await
    }

    async fn told_after(&mut self, point: HookPoint, agent_id: Option<&str>) -> Option<String> {
        match self.after_tool(point, agent_id).await {
            HookAnswer::Tell(text) => Some(text),
            HookAnswer::Nothing => None,
            HookAnswer::Refuse(reason) | HookAnswer::Ask(reason) => panic!("refused: {reason}"),
        }
    }
}

/// What the cores of all these tests log.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Log {
    /// One for the whole program: a log call first reached on a thread without a subscriber may
    /// stay off for the others.
    fn get() -> &'static Log {
        static LOG: LazyLock<Log> = LazyLock::new(|| {
            let log = Log::default();
            let writer = log.clone();
            tracing_subscriber::fmt()
                .with_ansi(false)
                .with_writer(move || writer.clone())
                .init();
            log
        });
        &LOG
    }

    /// The warnings logged for a chat.
    fn warnings(&self, chat: &ThreadId) -> Vec<String> {
        let text = String::from_utf8(self.0.lock().unwrap().clone()).unwrap();
        text.lines()
            .filter(|line| line.contains("told that the PC is overloaded"))
            .filter(|line| line.contains(&chat.0))
            .map(String::from)
            .collect()
    }
}

struct Lab {
    dir: feresa_testing::TempDir,
    folder: feresa_testing::TempDir,
    pc: Arc<Pc>,
    starts: mpsc::UnboundedReceiver<Agent>,
    running: RunningCore,
}

fn config(
    dir: &feresa_testing::TempDir,
    pc: &Arc<Pc>,
) -> (CoreConfig, mpsc::UnboundedReceiver<Agent>) {
    let (starts_tx, starts) = mpsc::unbounded_channel();
    let mut config = CoreConfig::new(dir.path().to_path_buf(), true);
    config.drivers.register(Arc::new(ScriptedDriver(starts_tx)));
    config.load_source = Some(pc.clone());
    config.policy.load_every = EVERY;
    config.policy.load_hold = Duration::ZERO;
    (config, starts)
}

impl Lab {
    async fn new(sample: Option<Sample>) -> Lab {
        Log::get();
        let dir = feresa_testing::tempdir().unwrap();
        let pc = Arc::new(Pc {
            now: Mutex::new(sample),
            uses: Mutex::default(),
            reads: AtomicUsize::new(0),
        });
        let (config, starts) = config(&dir, &pc);
        Lab {
            running: start(config, base_router()).await.unwrap(),
            folder: feresa_testing::tempdir().unwrap(),
            dir,
            pc,
            starts,
        }
    }

    async fn restart(self) -> Lab {
        let (config, starts) = config(&self.dir, &self.pc);
        self.running.stop(Stop::Quit).await;
        Lab {
            running: start(config, base_router()).await.unwrap(),
            starts,
            ..self
        }
    }

    async fn client(&self) -> Client {
        Client::connect(&self.running).await
    }

    /// Puts files in the temp folder of the chat's session.
    async fn fill(&self, thread: &ThreadId, bytes: u64) {
        let id = thread.clone();
        let chat = self
            .running
            .core
            .store
            .call(move |db| threads::get(db, &id));
        let session = chat.await.unwrap().unwrap().session_id;
        let folder = made::temp_dir(&self.running.core, &session);
        std::fs::create_dir_all(&folder).unwrap();
        let file = std::fs::File::create(folder.join("big")).unwrap();
        file.set_len(bytes).unwrap();
    }

    async fn chat(&self, client: &mut Client) -> ThreadId {
        let folder = self.folder.path().join(new_name());
        std::fs::create_dir(&folder).unwrap();
        let project = client
            .call::<ProjectAdd>(ProjectAddParams {
                path: folder.to_str().unwrap().into(),
            })
            .await;
        let session = client
            .call::<SessionCreate>(SessionCreateParams {
                project_id: project.id,
                title: None,
                worktree: false,
                from: None,
                more_issues: Vec::new(),
            })
            .await;
        let thread = client
            .call::<ThreadCreate>(ThreadCreateParams {
                session_id: session.id,
                agent: AgentKind::Claude,
            })
            .await;
        thread.id
    }

    /// Sends a message and gives the agent, with its turn `id` running.
    async fn work(&mut self, client: &mut Client, thread: &ThreadId, id: &str) -> Agent {
        client.send(thread).await;
        let agent = tokio::time::timeout(TIMEOUT, self.starts.recv())
            .await
            .expect("an agent starts")
            .unwrap();
        agent.turn(id).await;
        self.pc.settle().await;
        agent
    }
}

struct Client {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
    events: VecDeque<(String, Value)>,
}

impl Client {
    async fn connect(core: &RunningCore) -> Client {
        let mut request = format!("ws://127.0.0.1:{}/", core.port)
            .into_client_request()
            .unwrap();
        request.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_str(&format!("feresa.v1, feresa.token.{}", core.token)).unwrap(),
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
                client: "load tests".into(),
            })
            .await;
        client
    }

    async fn call<M: Method>(&mut self, params: M::Params) -> M::Result {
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
                ServerFrame::Result { result, .. } => {
                    return serde_json::from_value(result).unwrap();
                }
                ServerFrame::Error { error, .. } => panic!("{}: {error:?}", M::NAME),
                ServerFrame::Event { event, data } => self.events.push_back((event, data)),
            }
        }
    }

    async fn frame(&mut self) -> ServerFrame {
        loop {
            let message = tokio::time::timeout(TIMEOUT, self.ws.next())
                .await
                .expect("a frame in time")
                .expect("the connection stays open")
                .unwrap();
            if let Message::Text(text) = message {
                return serde_json::from_str(&text).unwrap();
            }
        }
    }

    async fn watch(&mut self, on: bool) -> Option<Load> {
        self.call::<LoadWatch>(LoadWatchParams { on }).await
    }

    async fn load(&mut self) -> Load {
        loop {
            while let Some((name, data)) = self.events.pop_front() {
                if name == OnLoad::NAME {
                    return serde_json::from_value(data).unwrap();
                }
            }
            if let ServerFrame::Event { event, data } = self.frame().await {
                self.events.push_back((event, data));
            }
        }
    }

    /// The readings that have come, after a round trip.
    async fn loads(&mut self) -> usize {
        self.call::<ProjectList>(ProjectListParams {}).await;
        let count = |(name, _): &&(String, Value)| name == OnLoad::NAME;
        self.events.iter().filter(count).count()
    }

    async fn send(&mut self, thread: &ThreadId) {
        self.call::<ThreadSend>(ThreadSendParams {
            thread_id: thread.clone(),
            text: "go".into(),
            images: Vec::new(),
            mentions: Vec::new(),
            attachments: Vec::new(),
        })
        .await;
    }
}

#[tokio::test]
async fn a_reading_goes_only_to_connections_that_asked() {
    let lab = Lab::new(Some(busy(40))).await;
    let (mut asked, mut other) = (lab.client().await, lab.client().await);
    assert_eq!(asked.watch(true).await, None, "nothing was read before");
    let load = asked.load().await;
    assert_eq!((load.cpu, load.threads, load.cpu_high), (40, 24, false));
    assert_eq!((load.ram_used, load.ram_total), (10 * GB, 32 * GB));
    assert_eq!(load.drives[0].letter, "C");
    lab.pc.set(Some(busy(97)));
    let load = asked.load().await;
    assert_eq!((load.cpu, load.cpu_high), (97, true));
    assert_eq!(other.loads().await, 0);
    assert_eq!(other.watch(true).await.map(|load| load.cpu), Some(97));
    lab.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn an_unchanged_reading_is_not_sent_again() {
    let lab = Lab::new(Some(busy(40))).await;
    let mut client = lab.client().await;
    client.watch(true).await;
    client.load().await;
    lab.pc.settle().await;
    let mut nearly = busy(40);
    nearly.ram_used += 1000;
    lab.pc.set(Some(nearly));
    lab.pc.settle().await;
    assert_eq!(client.loads().await, 0);
    lab.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn nothing_is_read_without_a_watcher_or_a_working_chat() {
    let mut lab = Lab::new(Some(busy(40))).await;
    let mut client = lab.client().await;
    let thread = lab.chat(&mut client).await;
    feresa_testing::pause(EVERY * 5, "nothing may be read in this time").await;
    assert_eq!(lab.pc.reads(), 0);

    let agent = lab.work(&mut client, &thread, "t1").await;
    agent.end_turn("t1").await;
    let mut watcher = lab.client().await;
    watcher.watch(true).await;
    lab.pc.settle().await;
    // Closing without a word counts as no longer watching.
    drop(watcher);
    tokio::time::timeout(TIMEOUT, async {
        loop {
            let reads = lab.pc.reads();
            feresa_testing::pause(
                EVERY * 10,
                "no read in this time means they stopped; it looks again otherwise",
            )
            .await;
            if lab.pc.reads() == reads {
                break;
            }
        }
    })
    .await
    .expect("the reading stops");
    lab.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_pc_that_cannot_be_read_gives_no_reading_and_no_warning() {
    let mut lab = Lab::new(None).await;
    let mut client = lab.client().await;
    client.watch(true).await;
    let thread = lab.chat(&mut client).await;
    let mut agent = lab.work(&mut client, &thread, "t1").await;
    assert_eq!(agent.told(None).await, None);
    assert_eq!(client.loads().await, 0);
    // One that worked and stops working takes its warning with it.
    lab.pc.set(Some(busy(99)));
    assert!(client.load().await.cpu_high);
    lab.pc.set(None);
    lab.pc.settle().await;
    assert_eq!(agent.told(None).await, None);
    lab.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn the_chat_causing_the_load_is_told_once_and_nothing_else_happens() {
    let mut lab = Lab::new(Some(busy(98))).await;
    let mut client = lab.client().await;
    let thread = lab.chat(&mut client).await;
    lab.pc.uses(&thread, 60.76, 1.0);
    let mut agent = lab.work(&mut client, &thread, "t1").await;

    let text = agent.told(None).await.expect("a warning");
    let begins = "Feresa: the PC is overloaded: CPU 98%, 62% of it from this chat's commands. ";
    assert!(text.starts_with(begins), "{text}");
    for _ in 0..100 {
        assert_eq!(agent.told(None).await, None);
    }
    for _ in 0..5 {
        lab.pc.set(Some(busy(50)));
        lab.pc.settle().await;
        assert_eq!(agent.told(None).await, None);
        lab.pc.set(Some(busy(99)));
        lab.pc.settle().await;
        assert_eq!(agent.told(None).await, None);
    }
    assert!(agent.input.try_recv().is_err(), "nothing else is sent");

    assert_eq!(Log::get().warnings(&thread).len(), 1);
    lab.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_chat_is_told_once_what_was_closed_on_the_mac_under_its_command() {
    let mut lab = Lab::new(Some(busy(98))).await;
    let mut client = lab.client().await;
    let (opened, other) = (lab.chat(&mut client).await, lab.chat(&mut client).await);
    lab.pc.uses(&opened, 60.76, 1.0);
    let mut agent = lab.work(&mut client, &opened, "t1").await;
    let mut bystander = lab.work(&mut client, &other, "t2").await;
    for _ in 0..2 {
        let what = MacProgram::Simulator;
        let thread_id = opened.clone();
        let closed = MacClosed { thread_id, what };
        client.call::<MacClosedTell>(closed).await;
    }
    assert_eq!(bystander.told(None).await, None);
    let text = agent.told_after(HookPoint::AfterFailure, None).await;
    let text = text.expect("a word on it");
    assert_eq!(text.matches("Feresa closed Simulator.app").count(), 1);
    assert!(
        text.contains("the PC is overloaded"),
        "both are told: {text}"
    );
    assert_eq!(agent.told(None).await, None);
    lab.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn chats_that_do_not_cause_the_load_hear_nothing() {
    let mut lab = Lab::new(Some(busy(98))).await;
    let mut client = lab.client().await;
    let (heavy, light) = (lab.chat(&mut client).await, lab.chat(&mut client).await);
    // At first a game takes it all.
    lab.pc.uses(&heavy, 3.0, 1.0);
    lab.pc.uses(&light, 1.0, 1.0);
    let mut first = lab.work(&mut client, &heavy, "t1").await;
    let mut second = lab.work(&mut client, &light, "t2").await;
    assert_eq!(first.told(None).await, None);
    assert_eq!(second.told(None).await, None);

    lab.pc.uses(&heavy, 80.0, 1.0);
    lab.pc.uses(&light, 10.0, 1.0);
    lab.pc.settle().await;
    assert_eq!(second.told(None).await, None);
    assert!(first.told(None).await.is_some());
    lab.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn cpu_and_ram_together_are_one_warning() {
    let mut both = busy(98);
    both.ram_used = 31 * GB;
    let mut lab = Lab::new(Some(both)).await;
    let mut client = lab.client().await;
    let thread = lab.chat(&mut client).await;
    lab.pc.uses(&thread, 49.0, 48.5);
    let mut agent = lab.work(&mut client, &thread, "t1").await;
    let text = agent.told(None).await.expect("a warning");
    assert!(text.contains("CPU 98%, 50% of it"), "{text}");
    assert!(text.contains("RAM 97%, 50% of it"), "{text}");
    assert!(text.len() <= 400);
    assert_eq!(agent.told(None).await, None);
    lab.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_subagent_hears_it_once_for_itself() {
    let mut lab = Lab::new(Some(busy(98))).await;
    let mut client = lab.client().await;
    let thread = lab.chat(&mut client).await;
    lab.pc.uses(&thread, 60.0, 1.0);
    let mut agent = lab.work(&mut client, &thread, "t1").await;
    assert!(agent.told(Some("a")).await.is_some());
    assert!(agent.told(None).await.is_some());
    assert!(agent.told(Some("b")).await.is_some());
    assert_eq!(agent.told(Some("a")).await, None);
    lab.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_restart_of_the_core_brings_no_other_warning() {
    let mut lab = Lab::new(Some(busy(98))).await;
    let mut client = lab.client().await;
    let thread = lab.chat(&mut client).await;
    lab.pc.uses(&thread, 60.0, 1.0);
    let mut agent = lab.work(&mut client, &thread, "t1").await;
    assert!(agent.told(None).await.is_some());
    assert!(agent.told(Some("a")).await.is_some());

    let mut lab = lab.restart().await;
    let mut client = lab.client().await;
    let mut agent = lab.work(&mut client, &thread, "t2").await;
    assert_eq!(agent.told(None).await, None);
    assert_eq!(agent.told(Some("a")).await, None);
    assert!(agent.told(Some("b")).await.is_some(), "still overloaded");
    lab.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_chat_without_a_turn_running_hears_nothing() {
    let mut lab = Lab::new(Some(busy(98))).await;
    let mut client = lab.client().await;
    let thread = lab.chat(&mut client).await;
    lab.pc.uses(&thread, 60.0, 1.0);
    let mut agent = lab.work(&mut client, &thread, "t1").await;
    agent.end_turn("t1").await;
    assert_eq!(agent.told(None).await, None);
    lab.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_chat_whose_session_is_moving_hears_nothing() {
    let mut lab = Lab::new(Some(busy(98))).await;
    let mut client = lab.client().await;
    let thread = lab.chat(&mut client).await;
    lab.pc.uses(&thread, 60.0, 1.0);
    let mut agent = lab.work(&mut client, &thread, "t1").await;
    let put = async |place: SessionPlace| {
        let id = thread.clone();
        let put = lab.running.core.store.call(move |db| {
            let session = threads::get(db, &id)?.unwrap().session_id;
            sessions::set_place(db, &session, &place, 0)
        });
        put.await.unwrap().unwrap();
    };

    put(SessionPlace::Moving {
        device: "Laptop".into(),
    })
    .await;
    assert_eq!(agent.told(None).await, None);
    put(SessionPlace::Here).await;
    assert!(agent.told(None).await.is_some(), "it is told once it stays");
    lab.running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_command_that_failed_brings_the_warning_too() {
    let mut lab = Lab::new(Some(busy(98))).await;
    let mut client = lab.client().await;
    let thread = lab.chat(&mut client).await;
    lab.pc.uses(&thread, 60.0, 1.0);
    let mut agent = lab.work(&mut client, &thread, "t1").await;
    let failed = HookPoint::AfterFailure;
    assert!(agent.told_after(failed, None).await.is_some());
    assert_eq!(agent.told_after(failed, None).await, None);
    assert_eq!(agent.told(None).await, None);
    lab.running.stop(Stop::Quit).await;
}

/// Until the folders of every session at work are counted.
async fn told_in_time(agent: &mut Agent) -> String {
    let told = async {
        loop {
            if let Some(text) = agent.told(None).await {
                return text;
            }
            feresa_testing::look_again().await;
        }
    };
    tokio::time::timeout(TIMEOUT, told)
        .await
        .expect("a warning")
}

#[tokio::test]
async fn a_nearly_full_drive_is_told_to_the_sessions_that_fill_it() {
    let nearly_full = |free: u64| Sample {
        drives: Some(vec![Space {
            letter: temp_drive(),
            free: free << 20,
            total: 1000 << 20,
        }]),
        ..busy(40)
    };
    let mut lab = Lab::new(Some(nearly_full(500))).await;
    let mut client = lab.client().await;
    let (large, small) = (lab.chat(&mut client).await, lab.chat(&mut client).await);
    lab.fill(&large, 200 << 20).await;
    lab.fill(&small, 20 << 20).await;
    let mut first = lab.work(&mut client, &large, "t1").await;
    let mut second = lab.work(&mut client, &small, "t2").await;
    assert_eq!(first.told(None).await, None, "there is space");

    lab.pc.set(Some(nearly_full(40)));
    let text = told_in_time(&mut first).await;
    let begins = format!("Feresa: drive {} has 0 GB left", temp_drive());
    assert!(text.starts_with(&begins), "{text}");
    assert_eq!(second.told(None).await, None);
    assert_eq!(first.told(None).await, None, "once in half an hour");
    lab.running.stop(Stop::Quit).await;
}

fn temp_drive() -> String {
    std::env::temp_dir().to_str().unwrap()[..1].to_uppercase()
}
