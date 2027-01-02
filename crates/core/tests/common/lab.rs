//! A core whose Claudes the test plays, with a real git repository as its project.

#![allow(dead_code, reason = "each test file uses a part of it")]
#![expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use feresa_agents::driver::{HookAnswer, HookAsk, HookPoint, Output};
use feresa_agents::{AgentDriver, Input, Running, ThreadStart};
use feresa_core::{Core, CoreConfig, RunningCore, Stop, base_router, start};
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

/// Longer than the core takes at most over a command, so that it can say what was slow.
const TIMEOUT: Duration = Duration::from_secs(180);

struct ScriptedDriver(mpsc::UnboundedSender<Agent>);

/// The test's end of a chat's Claude.
pub struct Agent {
    pub spec: ThreadStart,
    pub input: mpsc::Receiver<Input>,
    pub output: mpsc::Sender<Output>,
    calls: u32,
}

impl AgentDriver for ScriptedDriver {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn start(&self, spec: ThreadStart, _: &str) -> BoxFuture<'static, io::Result<Running>> {
        let (input_tx, input) = mpsc::channel(256);
        let (output, output_rx) = mpsc::channel(256);
        let _ = self.0.send(Agent {
            spec,
            input,
            output,
            calls: 0,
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

impl Agent {
    pub async fn emit(&self, event: ThreadEvent) {
        self.output.send(Output::Event(event)).await.unwrap();
    }

    pub async fn takes(&self, message: ItemId) {
        self.output.send(Output::Taken(message)).await.unwrap();
    }

    pub async fn has_conversation(&self, id: &str) {
        let said = Output::AgentSession(id.into());
        self.output.send(said).await.unwrap();
    }

    async fn ask(
        &mut self,
        point: HookPoint,
        call: &str,
        input: Value,
        output: Value,
    ) -> HookAnswer {
        self.ask_as(None, point, call, input, output).await
    }

    async fn ask_as(
        &mut self,
        agent_id: Option<&str>,
        point: HookPoint,
        call: &str,
        input: Value,
        output: Value,
    ) -> HookAnswer {
        self.ask_for("Bash", agent_id, point, call, input, output)
            .await
    }

    async fn ask_for(
        &mut self,
        tool: &str,
        agent_id: Option<&str>,
        point: HookPoint,
        call: &str,
        input: Value,
        output: Value,
    ) -> HookAnswer {
        let id = format!("{point:?} {call}");
        self.output
            .send(Output::Hook(HookAsk {
                id: id.clone(),
                point,
                tool: tool.into(),
                call: Some(call.into()),
                input,
                output,
                cwd: self.spec.cwd.clone(),
                agent_id: agent_id.map(str::to_owned),
            }))
            .await
            .unwrap();
        loop {
            let input = tokio::time::timeout(TIMEOUT, self.input.recv())
                .await
                .expect("an answer to the hook")
                .expect("the agent is kept");
            if let Input::Hook {
                id: answered,
                answer,
            } = input
            {
                assert_eq!(answered, id);
                return answer;
            }
        }
    }

    /// Asks for a command as Claude Code does before it runs; `ran` ends it.
    pub async fn begin(&mut self, command: &str) -> (String, HookAnswer) {
        self.begin_as(json!({ "command": command })).await
    }

    pub async fn begin_as(&mut self, input: Value) -> (String, HookAnswer) {
        self.begin_in("Bash", None, input).await
    }

    pub async fn begin_in(
        &mut self,
        tool: &str,
        subagent: Option<&str>,
        input: Value,
    ) -> (String, HookAnswer) {
        self.calls += 1;
        let call = format!("call-{}", self.calls);
        let before = HookPoint::BeforeShell;
        let answer = self
            .ask_for(tool, subagent, before, &call, input, Value::Null)
            .await;
        (call, answer)
    }

    /// A subagent of it starts.
    pub async fn starts_agent(&mut self, agent: &str) -> HookAnswer {
        self.ask_as(
            Some(agent),
            HookPoint::AgentStart,
            agent,
            Value::Null,
            Value::Null,
        )
        .await
    }

    /// Its tool that starts a subagent in the background has answered.
    pub async fn launched_agent(&mut self, agent: &str) {
        let output = json!({ "isAsync": true, "status": "async_launched", "agentId": agent });
        let after = HookPoint::AfterTool;
        self.ask_for("Agent", None, after, agent, json!({}), output)
            .await;
    }

    /// Asks for a page as Claude Code's own `WebFetch` does.
    pub async fn fetches(&mut self, url: &str) -> HookAnswer {
        self.calls += 1;
        let call = format!("call-{}", self.calls);
        let input = json!({ "url": url, "prompt": "What does it say?" });
        let before = HookPoint::BeforeWeb;
        self.ask_for("WebFetch", None, before, &call, input, Value::Null)
            .await
    }

    /// Asks for a tool of another server.
    pub async fn calls_other(&mut self, tool: &str, input: Value) -> HookAnswer {
        let before = HookPoint::BeforeOther;
        self.ask_for(tool, None, before, "other", input, Value::Null)
            .await
    }

    /// Asks for an edit, as a subagent when it is one's.
    pub async fn edits(&mut self, subagent: Option<&str>) -> HookAnswer {
        self.edits_file(subagent, Path::new("a.txt")).await
    }

    pub async fn edits_file(&mut self, subagent: Option<&str>, file: &Path) -> HookAnswer {
        self.calls += 1;
        let call = format!("call-{}", self.calls);
        let input = json!({ "file_path": file });
        self.ask_for(
            "Edit",
            subagent,
            HookPoint::BeforeWork,
            &call,
            input,
            Value::Null,
        )
        .await
    }

    /// Claude Code's own tool makes a worktree, with `work` in its place, and the chat goes on in
    /// `folder`.
    pub async fn enters_worktree(&mut self, folder: &Path, work: impl FnOnce()) {
        self.calls += 1;
        let call = format!("call-{}", self.calls);
        let tool = "EnterWorktree";
        let input = json!({ "name": "own" });
        let (before, after) = (HookPoint::BeforeWork, HookPoint::AfterTool);
        self.ask_for(tool, None, before, &call, input.clone(), Value::Null)
            .await;
        work();
        let output = json!({ "worktreePath": folder, "message": "Created worktree" });
        self.ask_for(tool, None, after, &call, input, output).await;
    }

    pub async fn exits_worktree(&mut self) {
        self.calls += 1;
        let call = format!("call-{}", self.calls);
        let input = json!({ "action": "keep" });
        let output = json!({ "action": "keep" });
        let after = HookPoint::AfterTool;
        self.ask_for("ExitWorktree", None, after, &call, input, output)
            .await;
    }

    pub async fn ran(&mut self, call: &str, command: &str) -> HookAnswer {
        self.ran_saying(call, command, "").await
    }

    pub async fn ran_saying(&mut self, call: &str, command: &str, stdout: &str) -> HookAnswer {
        let input = json!({ "command": command });
        let output = json!({ "stdout": stdout, "stderr": "" });
        self.ask(HookPoint::AfterTool, call, input, output).await
    }

    /// The command goes on in the background.
    pub async fn left_running(&mut self, call: &str, command: &str) {
        let input = json!({ "command": command, "run_in_background": true });
        let output = json!({ "stdout": "", "stderr": "", "backgroundTaskId": "b1" });
        self.ask(HookPoint::AfterTool, call, input, output).await;
    }

    /// The command goes on in the background and prints into `file`.
    pub async fn left_printing(&mut self, call: &str, command: &str, file: &Path) {
        let input = json!({ "command": command, "run_in_background": true });
        let output = json!({
            "stdout": "", "stderr": "", "backgroundTaskId": "b3", "backgroundOutputPath": file,
        });
        self.ask(HookPoint::AfterTool, call, input, output).await;
    }

    /// The same for one that began in the foreground.
    pub async fn moved_to_background(&mut self, call: &str, command: &str) {
        let input = json!({ "command": command });
        let output = json!({ "stdout": "", "stderr": "", "backgroundTaskId": "b2" });
        self.ask(HookPoint::AfterTool, call, input, output).await;
    }

    pub async fn failed(&mut self, call: &str, command: &str, error: &str) {
        let input = json!({ "command": command });
        self.ask(HookPoint::AfterFailure, call, input, json!(error))
            .await;
    }

    /// The same for one that the owner is asked about first; returns why.
    pub async fn shell_held(&mut self, command: &str, work: impl FnOnce()) -> String {
        let (call, answer) = self.begin(command).await;
        let HookAnswer::Ask(why) = answer else {
            panic!("{command}: {answer:?}");
        };
        work();
        self.ran(&call, command).await;
        why
    }

    /// Runs a command, with `work` in its place.
    pub async fn shell(&mut self, command: &str, work: impl FnOnce()) {
        let (call, answer) = self.begin(command).await;
        assert_eq!(answer, HookAnswer::Nothing);
        work();
        self.ran(&call, command).await;
    }
}

pub struct Lab {
    pub dir: feresa_testing::TempDir,
    /// Holds the repository `app`.
    pub folders: feresa_testing::TempDir,
    pub running: RunningCore,
    starts: mpsc::UnboundedReceiver<Agent>,
    set_up: fn(&mut CoreConfig),
}

async fn run(
    dir: &Path,
    set_up: fn(&mut CoreConfig),
) -> (RunningCore, mpsc::UnboundedReceiver<Agent>) {
    let (starts_tx, starts) = mpsc::unbounded_channel();
    let mut config = CoreConfig::new(dir.to_path_buf(), true);
    config
        .drivers
        .register(std::sync::Arc::new(ScriptedDriver(starts_tx)));
    // A runner's disk can stand still for longer than the owner would wait.
    config.size_timeout = TIMEOUT;
    set_up(&mut config);
    (start(config, base_router()).await.unwrap(), starts)
}

impl Lab {
    pub async fn new() -> Lab {
        Lab::with(|_| {}).await
    }

    pub async fn with(set_up: fn(&mut CoreConfig)) -> Lab {
        let (dir, folders) = (
            feresa_testing::tempdir().unwrap(),
            feresa_testing::tempdir().unwrap(),
        );
        let repo = folders.path().join("app");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
        let (running, starts) = run(dir.path(), set_up).await;
        Lab {
            dir,
            folders,
            running,
            starts,
            set_up,
        }
    }

    pub async fn restart(self) -> Lab {
        self.running.stop(Stop::Quit).await;
        let (running, starts) = run(self.dir.path(), self.set_up).await;
        Lab {
            running,
            starts,
            ..self
        }
    }

    pub async fn stop(self) {
        self.running.stop(Stop::Quit).await;
    }

    pub fn core(&self) -> &Core {
        &self.running.core
    }

    pub fn repo(&self) -> PathBuf {
        self.folders.path().join("app")
    }

    /// Runs git in the repository, as the owner or as the command a chat asked for.
    pub fn git(&self, args: &[&str]) {
        git(&self.repo(), args);
    }

    pub fn git_says(&self, args: &[&str]) -> String {
        git(&self.repo(), args)
    }

    pub async fn client(&self) -> Client {
        Client::connect(&self.running).await
    }

    /// A new chat of the session at work on turn `t1`.
    pub async fn chat(&mut self, client: &mut Client, session: &Session) -> (ThreadId, Agent) {
        let thread = client
            .call::<ThreadCreate>(ThreadCreateParams {
                session_id: session.id.clone(),
                agent: AgentKind::Claude,
            })
            .await
            .unwrap();
        let agent = self.wake(client, &thread.id).await;
        (thread.id, agent)
    }

    /// What git reaches in place of GitHub from now on, which nobody has made yet, so that no test
    /// asks the network.
    pub fn github(&self) -> String {
        let github = self.folders.path().join("github.git");
        let github = github.to_str().unwrap().replace('\\', "/");
        let instead = format!("url.{github}.insteadOf");
        self.git(&["config", &instead, "https://github.com/o/app.git"]);
        github
    }

    /// The next Claude the core starts.
    pub async fn started(&mut self) -> Agent {
        tokio::time::timeout(TIMEOUT, self.starts.recv())
            .await
            .expect("an agent starts")
            .unwrap()
    }

    /// Sends a message to a chat with no Claude running.
    pub async fn wake(&mut self, client: &mut Client, thread: &ThreadId) -> Agent {
        let message = client.send(thread).await;
        let agent = self.started().await;
        agent.takes(message).await;
        agent
            .emit(ThreadEvent::TurnStarted {
                turn_id: TurnId("t1".into()),
            })
            .await;
        agent
    }
}

/// What git printed.
pub fn git(folder: &Path, args: &[&str]) -> String {
    // Two commits somebody wrote in the same second count as one that was rebased.
    static WRITTEN: AtomicU32 = AtomicU32::new(1_790_000_000);
    let written = format!("@{} +0000", WRITTEN.fetch_add(1, Ordering::Relaxed));
    let output = Command::new("git")
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_DATE", written)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub struct Client {
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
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
        let mut client = Client { ws, next_id: 1 };
        client
            .call::<Hello>(HelloParams {
                protocol_version: PROTOCOL_VERSION,
                client: "tests".into(),
            })
            .await
            .unwrap();
        client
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
            let message = tokio::time::timeout(TIMEOUT, self.ws.next())
                .await
                .expect("a frame in time")
                .expect("the connection stays open")
                .unwrap();
            let Message::Text(text) = message else {
                continue;
            };
            match serde_json::from_str(&text).unwrap() {
                ServerFrame::Result { result, .. } => {
                    return Ok(serde_json::from_value(result).unwrap());
                }
                ServerFrame::Error { error, .. } => return Err(error),
                ServerFrame::Event { .. } => {}
            }
        }
    }

    /// The next event of its kind; those of other kinds before it are dropped.
    pub async fn event<E: EventKind>(&mut self) -> E::Data {
        loop {
            let message = tokio::time::timeout(TIMEOUT, self.ws.next())
                .await
                .expect("a frame in time")
                .expect("the connection stays open")
                .unwrap();
            let Message::Text(text) = message else {
                continue;
            };
            if let ServerFrame::Event { event, data } = serde_json::from_str(&text).unwrap()
                && event == E::NAME
            {
                return serde_json::from_value(data).unwrap();
            }
        }
    }

    pub async fn project(&mut self, folder: &Path) -> Project {
        self.call::<ProjectAdd>(ProjectAddParams {
            path: folder.to_str().unwrap().into(),
        })
        .await
        .unwrap()
    }

    pub async fn session(&mut self, project: &Project, worktree: bool) -> Session {
        self.call::<SessionCreate>(SessionCreateParams {
            project_id: project.id.clone(),
            title: None,
            worktree,
            from: None,
            more_issues: Vec::new(),
        })
        .await
        .unwrap()
    }

    pub async fn send(&mut self, thread: &ThreadId) -> ItemId {
        self.call::<ThreadSend>(ThreadSendParams {
            thread_id: thread.clone(),
            text: "go".into(),
            images: Vec::new(),
            mentions: Vec::new(),
            attachments: Vec::new(),
        })
        .await
        .unwrap()
        .item_id
    }
}
