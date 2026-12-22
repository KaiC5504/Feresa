//! Feresa's MCP server as Claude Code runs it: `feresa-core mcp` over stdio, against a real core
//! it finds through `core.json`. And the chats that start it.

#![expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]

use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feresa_agents::driver::Output;
use feresa_agents::{AgentDriver, Input, McpLaunch, Running, ThreadStart};
use feresa_core::store::projects::{self, NewProject};
use feresa_core::store::sessions::{self, Place};
use feresa_core::store::threads;
use feresa_core::{Core, CoreConfig, RunningCore, Stop, base_router, drafts, start};
use feresa_protocol::*;
use futures_util::SinkExt;
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

const TIMEOUT: Duration = Duration::from_secs(20);
const INSTRUCTIONS: &str = "When the owner asks for GitHub issues to be written, draft each one with draft_issue; it shows as a card they can edit. Post with post_issue only when they ask. Never use gh to create issues. When the owner asks which issues can be worked on together, call propose_issue_batch once per batch; each shows as a card they start one session and worktree from. When the work a session was started for is finished, or the owner asks whether it can be removed, call finish_session.";

async fn start_in(dir: &Path, config: impl FnOnce(&mut CoreConfig)) -> RunningCore {
    let mut core_config = CoreConfig::new(dir.to_path_buf(), true);
    config(&mut core_config);
    start(core_config, base_router()).await.unwrap()
}

/// A Claude chat in a session of a project whose folder is `folder`.
async fn seed(core: &Core, folder: &Path) -> (ProjectId, ThreadId) {
    let path = folder.to_string_lossy().into_owned();
    core.store
        .call(move |db| {
            let project = projects::insert(
                db,
                NewProject {
                    name: "app".into(),
                    path_key: path.to_lowercase(),
                    path,
                    is_git: false,
                    github: Some(GithubRepo {
                        owner: "owner".into(),
                        repo: "app".into(),
                    }),
                },
            )?
            .unwrap();
            let session =
                sessions::create(db, &project.id, None, Place::Folder { branch: None })?.unwrap();
            let thread = threads::create(db, &session.id, AgentKind::Claude)?
                .unwrap()
                .thread;
            Ok((project.id, thread.id))
        })
        .await
        .unwrap()
}

/// `feresa-core mcp`, killed when dropped.
struct Server {
    child: Child,
    io: Arc<Mutex<(ChildStdin, BufReader<ChildStdout>)>>,
    next_id: u64,
}

impl Server {
    fn start(data_dir: &Path, thread: &ThreadId) -> Server {
        let mut child = Command::new(env!("CARGO_BIN_EXE_feresa-core"))
            .arg("mcp")
            .arg("--data-dir")
            .arg(data_dir)
            .args(["--thread", &thread.0])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Server {
            child,
            io: Arc::new(Mutex::new((stdin, stdout))),
            next_id: 0,
        }
    }

    /// Writes `line`, then reads one line back when `answered`. Blocking, so off the runtime the
    /// core under test runs on.
    async fn exchange(&self, line: String, answered: bool) -> Option<Value> {
        let io = self.io.clone();
        let read = tokio::task::spawn_blocking(move || -> io::Result<Option<String>> {
            let mut io = io.lock().unwrap();
            writeln!(io.0, "{line}")?;
            io.0.flush()?;
            if !answered {
                return Ok(None);
            }
            let mut reply = String::new();
            io.1.read_line(&mut reply)?;
            Ok(Some(reply))
        });
        let reply = tokio::time::timeout(TIMEOUT, read)
            .await
            .expect("the server did not answer in time")
            .unwrap()
            .unwrap()?;
        let value: Value = serde_json::from_str(&reply)
            .unwrap_or_else(|err| panic!("not JSON-RPC on stdout ({err}): {reply:?}"));
        assert_eq!(value["jsonrpc"], "2.0", "{value}");
        Some(value)
    }

    async fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let reply = self.exchange(line.to_string(), true).await.unwrap();
        assert_eq!(reply["id"], id, "{reply}");
        reply
    }

    async fn initialize(&mut self) -> Value {
        let reply = self
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": {"name": "claude-code", "version": "2.1.999"},
                }),
            )
            .await;
        let notice = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        self.exchange(notice.to_string(), false).await;
        reply
    }

    /// The tool's text and whether it is an error.
    async fn call_tool(&mut self, name: &str, arguments: Value) -> (String, bool) {
        let reply = self
            .request("tools/call", json!({"name": name, "arguments": arguments}))
            .await;
        let result = &reply["result"];
        assert_eq!(result["content"][0]["type"], "text", "{reply}");
        (
            result["content"][0]["text"].as_str().unwrap().to_owned(),
            result["isError"].as_bool().unwrap_or(false),
        )
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[tokio::test]
async fn initialize_lists_four_tools_with_instructions() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = Server::start(dir.path(), &ThreadId("t-1".into()));
    let reply = server.initialize().await;
    let result = &reply["result"];
    assert_eq!(result["protocolVersion"], "2025-06-18");
    assert_eq!(result["serverInfo"]["name"], "feresa");
    assert_eq!(result["instructions"], INSTRUCTIONS);
    assert!(result["capabilities"]["tools"].is_object(), "{reply}");

    let reply = server.request("tools/list", json!({})).await;
    let tools = reply["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "draft_issue",
            "update_draft_issue",
            "post_issue",
            "propose_issue_batch",
            "finish_session"
        ]
    );
    let required = |tool: &Value| -> Vec<String> {
        serde_json::from_value(tool["inputSchema"]["required"].clone()).unwrap()
    };
    assert_eq!(required(&tools[0]), ["title", "body"]);
    assert_eq!(required(&tools[1]), ["draft"]);
    assert_eq!(required(&tools[2]), ["draft"]);
    assert_eq!(required(&tools[3]), ["issues", "reason"]);
    assert_eq!(required(&tools[4]), ["summary"]);
    let finish = tools[4]["inputSchema"]["properties"].as_object().unwrap();
    assert_eq!(finish.len(), 1, "Claude names no folder");
    for tool in tools {
        assert!(!tool["description"].as_str().unwrap().is_empty());
        assert_eq!(tool["inputSchema"]["type"], "object");
    }
    let draft = &tools[0]["inputSchema"]["properties"];
    assert_eq!(draft["labels"]["type"], "array");
    assert_eq!(draft["assignees"]["items"]["type"], "string");
    let update = &tools[1]["inputSchema"]["properties"];
    for field in ["draft", "title", "body", "labels", "assignees"] {
        assert!(
            update[field].is_object(),
            "update_draft_issue lacks {field}"
        );
    }

    let ping = server.request("ping", json!({})).await;
    assert_eq!(ping["result"], json!({}));
    let unknown = server.request("resources/list", json!({})).await;
    assert_eq!(unknown["error"]["code"], -32601);
    let garbled = server
        .exchange("this is not json".into(), true)
        .await
        .unwrap();
    assert_eq!(garbled["error"]["code"], -32700);
    assert_eq!(garbled["id"], Value::Null);
    // Still answering after the bad line.
    let again = server.request("tools/list", json!({})).await;
    assert_eq!(again["result"]["tools"].as_array().unwrap().len(), 5);
}

#[tokio::test]
async fn propose_issue_batch_answers_without_the_core() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = Server::start(dir.path(), &ThreadId("t-1".into()));
    server.initialize().await;

    let (text, is_error) = server
        .call_tool(
            "propose_issue_batch",
            json!({"issues": [14, 15], "reason": "Both in the chat start."}),
        )
        .await;
    assert!(!is_error, "{text}");
    assert!(text.starts_with("Shown to the owner as a card"), "{text}");

    for (arguments, says) in [
        (json!({"issues": [], "reason": "x"}), "at least one issue"),
        (json!({"issues": [0], "reason": "x"}), "at least one issue"),
        (json!({"issues": [3], "reason": " "}), "why"),
        (json!({"issues": [3]}), "reason"),
    ] {
        let (text, is_error) = server.call_tool("propose_issue_batch", arguments).await;
        assert!(is_error, "{text}");
        assert!(text.contains(says), "{text}");
    }
}

#[tokio::test]
async fn draft_issue_creates_and_answers_drafted_id() {
    let dir = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let running = start_in(dir.path(), |_| {}).await;
    let (project, thread) = seed(&running.core, folder.path()).await;
    let mut server = Server::start(dir.path(), &thread);
    server.initialize().await;

    let (text, is_error) = server
        .call_tool(
            "draft_issue",
            json!({"title": "Crash on save", "body": "Steps to reproduce.", "labels": ["bug"]}),
        )
        .await;
    assert!(!is_error, "{text}");
    let listed = drafts::list(&running.core, project.clone()).await.unwrap();
    assert_eq!(listed.len(), 1);
    let draft = &listed[0];
    assert_eq!(text, draft_result_text(&draft.id));
    assert_eq!(draft_id_in(&text), Some(draft.id.as_str()));
    assert_eq!(
        (draft.title.as_str(), draft.body.as_str()),
        ("Crash on save", "Steps to reproduce.")
    );
    assert_eq!(draft.labels, ["bug"]);
    assert!(draft.assignees.is_empty());
    assert_eq!(draft.thread_id, Some(thread.clone()));

    let (text, is_error) = server
        .call_tool(
            "update_draft_issue",
            json!({"draft": draft.id, "body": "Better steps."}),
        )
        .await;
    assert!(!is_error, "{text}");
    assert_eq!(text, format!("Changed {}.", draft.id));
    let changed = drafts::get(&running.core, draft.id.clone()).await.unwrap();
    assert_eq!(changed.title, "Crash on save");
    assert_eq!(changed.body, "Better steps.");

    // The core's own words come back as the tool's error, so Claude can say what went wrong.
    drafts::discard(&running.core, draft.id.clone())
        .await
        .unwrap();
    let (text, is_error) = server
        .call_tool("post_issue", json!({"draft": draft.id}))
        .await;
    assert!(is_error);
    assert_eq!(text, "That draft was discarded.");
    let (text, is_error) = server
        .call_tool(
            "update_draft_issue",
            json!({"draft": "d-nosuch", "title": "x"}),
        )
        .await;
    assert!(is_error);
    assert_eq!(text, "That draft is gone.");
    let (text, is_error) = server
        .call_tool("draft_issue", json!({"title": "No body"}))
        .await;
    assert!(is_error);
    assert!(text.contains("body"), "{text}");
    let unknown = server
        .request(
            "tools/call",
            json!({"name": "delete_repo", "arguments": {}}),
        )
        .await;
    assert_eq!(unknown["error"]["code"], -32602);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn mcp_reconnects_after_core_restart() {
    let dir = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let running = start_in(dir.path(), |_| {}).await;
    let (project, thread) = seed(&running.core, folder.path()).await;
    let first_port = running.port;
    let mut server = Server::start(dir.path(), &thread);
    server.initialize().await;
    let draft = json!({"title": "Before", "body": "One."});
    let (text, is_error) = server.call_tool("draft_issue", draft).await;
    assert!(!is_error, "{text}");
    running.stop(Stop::Quit).await;

    let (text, is_error) = server
        .call_tool(
            "draft_issue",
            json!({"title": "While away", "body": "Two."}),
        )
        .await;
    assert!(is_error);
    assert!(text.contains("Feresa is not running"), "{text}");

    let running = start_in(dir.path(), |_| {}).await;
    assert_ne!(running.port, first_port);
    let (text, is_error) = server
        .call_tool("draft_issue", json!({"title": "After", "body": "Three."}))
        .await;
    assert!(!is_error, "{text}");
    let titles: Vec<String> = drafts::list(&running.core, project)
        .await
        .unwrap()
        .into_iter()
        .map(|draft| draft.title)
        .collect();
    assert_eq!(titles, ["Before", "After"]);
    running.stop(Stop::Quit).await;
}

/// A chat's Claude reaches only its own drafts, never another chat's or another project's.
#[tokio::test]
async fn drafts_of_another_chat_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let gh = feresa_core::github::FakeGh::new();
    let fake = gh.clone();
    let running = start_in(dir.path(), move |config| config.gh = fake).await;
    let (_, thread) = seed(&running.core, folder.path()).await;
    let (_, other_project) = seed(&running.core, elsewhere.path()).await;
    let mine = thread.clone();
    let same_session = running
        .core
        .store
        .call(move |db| {
            let session = threads::get(db, &mine)?.unwrap().session_id;
            Ok(threads::create(db, &session, AgentKind::Claude)?
                .unwrap()
                .thread
                .id)
        })
        .await
        .unwrap();
    let mut server = Server::start(dir.path(), &thread);
    server.initialize().await;

    for owner in [same_session, other_project] {
        let theirs = drafts::create(
            &running.core,
            DraftCreateParams {
                thread_id: owner,
                title: "Theirs".into(),
                body: "Not yours.".into(),
                labels: vec![],
                assignees: vec![],
            },
        )
        .await
        .unwrap();
        let (text, is_error) = server
            .call_tool(
                "update_draft_issue",
                json!({"draft": theirs.id, "title": "Mine now"}),
            )
            .await;
        assert!(is_error, "{text}");
        assert_eq!(text, "That draft belongs to another chat.");
        let (text, is_error) = server
            .call_tool("post_issue", json!({"draft": theirs.id}))
            .await;
        assert!(is_error, "{text}");
        assert_eq!(text, "That draft belongs to another chat.");
        let unchanged = drafts::get(&running.core, theirs.id.clone()).await.unwrap();
        assert_eq!(unchanged.title, "Theirs");
        assert_eq!(unchanged.state, DraftState::Draft);
    }
    assert!(gh.calls().is_empty());
    running.stop(Stop::Quit).await;
}

/// Hands the test each spec it is started with; its agents never answer.
struct RecordingDriver {
    specs: mpsc::UnboundedSender<ThreadStart>,
    agents: Mutex<Vec<(mpsc::Receiver<Input>, mpsc::Sender<Output>)>>,
}

impl AgentDriver for RecordingDriver {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn start(&self, spec: ThreadStart, _: &str) -> BoxFuture<'static, io::Result<Running>> {
        let (input, inputs) = mpsc::channel(16);
        let (outputs, output) = mpsc::channel(16);
        self.agents.lock().unwrap().push((inputs, outputs));
        let _ = self.specs.send(spec);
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
async fn claude_chats_start_with_feresas_mcp_server() {
    let dir = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let (specs, mut started) = mpsc::unbounded_channel();
    let driver = Arc::new(RecordingDriver {
        specs,
        agents: Mutex::new(Vec::new()),
    });
    let running = start_in(dir.path(), |config| config.drivers.register(driver)).await;
    let (_, thread) = seed(&running.core, folder.path()).await;

    let mut request = format!("ws://127.0.0.1:{}/", running.port)
        .into_client_request()
        .unwrap();
    let protocols = format!("feresa.v1, feresa.token.{}", running.token);
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_str(&protocols).unwrap(),
    );
    let (mut ws, _) = connect_async(request).await.unwrap();
    let frames = [
        json!({"id": 1, "method": Hello::NAME, "params": HelloParams {
            protocol_version: PROTOCOL_VERSION,
            client: "mcp tests".into(),
        }}),
        json!({"id": 2, "method": ThreadSend::NAME, "params": ThreadSendParams {
            thread_id: thread.clone(),
            text: "Write up the crash as an issue.".into(),
            images: vec![],
            mentions: vec![],
            attachments: vec![],
        }}),
    ];
    for frame in frames {
        ws.send(Message::text(frame.to_string())).await.unwrap();
    }
    let spec = tokio::time::timeout(TIMEOUT, started.recv())
        .await
        .expect("the agent was never started")
        .unwrap();

    let exe = std::env::current_exe().unwrap();
    let data_dir = std::path::absolute(dir.path()).unwrap();
    assert_eq!(
        spec.mcp,
        Some(McpLaunch {
            command: dunce::simplified(&exe).to_path_buf(),
            args: vec![
                "mcp".into(),
                "--data-dir".into(),
                data_dir.to_string_lossy().into_owned(),
                "--thread".into(),
                thread.0.clone(),
            ],
        })
    );
    drop(ws);
    running.stop(Stop::Quit).await;
}
