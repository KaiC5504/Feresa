//! Feresa's MCP server, which each Claude chat starts as `feresa-core mcp --data-dir <dir>
//! --thread <id>`: MCP's stdio transport (one JSON-RPC 2.0 message per line) spoken by hand, with
//! three tools for draft issues, one that proposes issues to work on together and one that finishes
//! the session. Each call but the proposal reads `core.json` and opens a connection of its own, so the server outlives a core
//! restart. Stdout carries nothing but JSON-RPC.

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use feresa_protocol::{
    ClientFrame, DraftCreate, DraftCreateParams, DraftGet, DraftIdParams, DraftPost, DraftUpdate,
    DraftUpdateParams, Hello, HelloParams, MCP_SERVER, Method, PROTOCOL_VERSION, ServerFrame,
    SessionFinish, SessionFinishParams, ThreadId, draft_result_text,
};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

use crate::instance::{INSTANCE_FILE, InstanceFile};

/// How this server names itself to the core.
pub(crate) const HELLO_CLIENT: &str = "feresa-mcp";
const INSTRUCTIONS: &str = "When the owner asks for GitHub issues to be written, draft each one with draft_issue; it shows as a card they can edit. Post with post_issue only when they ask. Never use gh to create issues. When the owner asks which issues can be worked on together, call propose_issue_batch once per batch; each shows as a card they start one session and worktree from. When the work a session was started for is finished, or the owner asks whether it can be removed, call finish_session.";
const BATCH_SHOWN: &str = "Shown to the owner as a card in this chat. They can untick issues and start one session and worktree for the rest, or a session each. Nothing has started yet.";
/// Answered when a client's `initialize` names no version of its own.
const LATEST_VERSION: &str = "2025-06-18";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Posting waits on `gh`, which gives up after 30 s.
const CALL_TIMEOUT: Duration = Duration::from_secs(60);
/// Git reads every worktree of the session, which can be big.
const FINISH_TIMEOUT: Duration = Duration::from_secs(10 * 60);

const PARSE_ERROR: i64 = -32700;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// Answers stdin's requests until it closes.
pub fn serve(data_dir: PathBuf, thread_id: ThreadId) -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let server = Server {
        data_dir,
        thread_id,
        runtime,
    };
    let mut stdout = io::stdout().lock();
    for line in io::stdin().lock().split(b'\n') {
        let line = line?;
        let line = String::from_utf8_lossy(&line);
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(reply) = server.handle(line) {
            writeln!(stdout, "{reply}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}

struct Server {
    data_dir: PathBuf,
    thread_id: ThreadId,
    runtime: tokio::runtime::Runtime,
}

/// A JSON-RPC error: its code and message.
type Failure = (i64, String);

impl Server {
    /// The reply to one message; notifications and the client's own replies get none.
    fn handle(&self, line: &str) -> Option<Value> {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            return Some(error_reply(
                Value::Null,
                (PARSE_ERROR, "That line is not JSON.".into()),
            ));
        };
        let id = message.get("id")?.clone();
        let method = message.get("method")?.as_str()?;
        let params = &message["params"];
        let result = match method {
            "initialize" => Ok(initialized(params)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": tools() })),
            "tools/call" => self.call_tool(params),
            _ => Err((METHOD_NOT_FOUND, format!("Unknown method {method}."))),
        };
        Some(match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(failure) => error_reply(id, failure),
        })
    }

    /// A tool's own failure is its answer with `isError`, which Claude reads and can act on.
    fn call_tool(&self, params: &Value) -> Result<Value, Failure> {
        let name = params["name"].as_str().unwrap_or_default();
        let arguments = match &params["arguments"] {
            Value::Null => json!({}),
            arguments => arguments.clone(),
        };
        let answer = match name {
            "draft_issue" => self.draft(arguments),
            "update_draft_issue" => self.update(arguments),
            "post_issue" => self.post(arguments),
            "propose_issue_batch" => propose_batch(arguments),
            "finish_session" => self.finish(arguments),
            _ => return Err((INVALID_PARAMS, format!("Unknown tool {name}."))),
        };
        let (text, is_error) = match answer {
            Ok(text) => (text, false),
            Err(text) => (text, true),
        };
        Ok(json!({"content": [{"type": "text", "text": text}], "isError": is_error}))
    }

    fn draft(&self, arguments: Value) -> Result<String, String> {
        let args: DraftArgs = parse("draft_issue", arguments)?;
        let params = DraftCreateParams {
            thread_id: self.thread_id.clone(),
            title: args.title,
            body: args.body,
            labels: args.labels,
            assignees: args.assignees,
        };
        let draft = self.call::<DraftCreate>(params)?;
        Ok(draft_result_text(&draft.id))
    }

    fn update(&self, arguments: Value) -> Result<String, String> {
        let args: UpdateArgs = parse("update_draft_issue", arguments)?;
        self.ensure_ours(&args.draft)?;
        let params = DraftUpdateParams {
            draft_id: args.draft,
            title: args.title,
            body: args.body,
            labels: args.labels,
            assignees: args.assignees,
        };
        let draft = self.call::<DraftUpdate>(params)?;
        Ok(format!("Changed {}.", draft.id))
    }

    fn post(&self, arguments: Value) -> Result<String, String> {
        let args: PostArgs = parse("post_issue", arguments)?;
        self.ensure_ours(&args.draft)?;
        let draft = self.call::<DraftPost>(DraftIdParams {
            draft_id: args.draft,
        })?;
        Ok(match &draft.posted {
            Some(issue) => format!("Posted {} as #{}: {}", draft.id, issue.number, issue.url),
            None => format!("Posted {}.", draft.id),
        })
    }

    /// The summary goes to the card from the call itself, so the core is not sent it.
    fn finish(&self, arguments: Value) -> Result<String, String> {
        let args: FinishArgs = parse("finish_session", arguments)?;
        if args.summary.trim().is_empty() {
            return Err("Say in one line what the session did.".into());
        }
        let params = SessionFinishParams {
            thread_id: self.thread_id.clone(),
        };
        let report = self.call_within::<SessionFinish>(params, FINISH_TIMEOUT)?;
        Ok(report.text())
    }

    /// The core takes any chat's draft id, so this keeps Claude to its own chat's drafts.
    fn ensure_ours(&self, draft_id: &str) -> Result<(), String> {
        let draft = self.call::<DraftGet>(DraftIdParams {
            draft_id: draft_id.to_owned(),
        })?;
        if draft.thread_id.as_ref() != Some(&self.thread_id) {
            return Err("That draft belongs to another chat.".into());
        }
        Ok(())
    }

    /// One call on a connection of its own; the error is the message to give Claude.
    fn call<M: Method>(&self, params: M::Params) -> Result<M::Result, String> {
        self.call_within::<M>(params, CALL_TIMEOUT)
    }

    fn call_within<M: Method>(
        &self,
        params: M::Params,
        limit: Duration,
    ) -> Result<M::Result, String> {
        let call = call_core::<M>(&self.data_dir, params);
        self.runtime.block_on(async {
            tokio::time::timeout(limit, call)
                .await
                .unwrap_or_else(|_| Err("Feresa did not answer in time.".into()))
        })
    }
}

#[derive(Deserialize)]
struct DraftArgs {
    title: String,
    body: String,
    #[serde(default)]
    labels: Vec<String>,
    #[serde(default)]
    assignees: Vec<String>,
}

#[derive(Deserialize)]
struct UpdateArgs {
    draft: String,
    title: Option<String>,
    body: Option<String>,
    labels: Option<Vec<String>>,
    assignees: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct PostArgs {
    draft: String,
}

#[derive(Deserialize)]
struct BatchArgs {
    issues: Vec<u64>,
    reason: String,
}

#[derive(Deserialize)]
struct FinishArgs {
    summary: String,
}

/// The card is the chat's own item, made from the call itself, so the core keeps nothing.
fn propose_batch(arguments: Value) -> Result<String, String> {
    let args: BatchArgs = parse("propose_issue_batch", arguments)?;
    if args.issues.is_empty() || args.issues.contains(&0) {
        return Err("Name at least one issue, by its number.".into());
    }
    if args.reason.trim().is_empty() {
        return Err("Say in one line why these issues go together.".into());
    }
    Ok(BATCH_SHOWN.into())
}

fn parse<T: DeserializeOwned>(tool: &str, arguments: Value) -> Result<T, String> {
    serde_json::from_value(arguments).map_err(|err| format!("Wrong arguments for {tool}: {err}."))
}

fn error_reply(id: Value, (code, message): Failure) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn initialized(params: &Value) -> Value {
    let version = params["protocolVersion"].as_str().unwrap_or(LATEST_VERSION);
    json!({
        "protocolVersion": version,
        "capabilities": {"tools": {}},
        "serverInfo": {"name": MCP_SERVER, "version": env!("CARGO_PKG_VERSION")},
        "instructions": INSTRUCTIONS,
    })
}

fn tools() -> Value {
    let strings = |description: &str| json!({"type": "array", "items": {"type": "string"}, "description": description});
    let labels = strings("Label names that exist in the repository.");
    let assignees = strings("GitHub logins.");
    let draft = json!({
        "type": "string",
        "description": "The draft's id, as draft_issue answered it (d-…).",
    });
    json!([
        {
            "name": "draft_issue",
            "description": "Draft a GitHub issue for this chat's project. It shows in the chat as a card the owner can edit, post or discard. Nothing reaches GitHub.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": {"type": "string", "description": "The issue's title."},
                    "body": {"type": "string", "description": "The issue's description, in Markdown."},
                    "labels": labels,
                    "assignees": assignees,
                },
                "required": ["title", "body"],
                "additionalProperties": false,
            },
        },
        {
            "name": "update_draft_issue",
            "description": "Change a draft made with draft_issue. Only the fields given change.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "draft": draft,
                    "title": {"type": "string"},
                    "body": {"type": "string", "description": "Markdown."},
                    "labels": labels,
                    "assignees": assignees,
                },
                "required": ["draft"],
                "additionalProperties": false,
            },
        },
        {
            "name": "post_issue",
            "description": "Post a draft to GitHub as an issue, as it is now, with the owner's edits. Only when the owner asks.",
            "inputSchema": {
                "type": "object",
                "properties": {"draft": draft},
                "required": ["draft"],
                "additionalProperties": false,
            },
        },
        {
            "name": "propose_issue_batch",
            "description": "Propose open issues of this chat's project that one session can work on together, in one worktree. It shows in the chat as a card the owner starts the session from; nothing starts until they press it. Call it once per batch.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "issues": {
                        "type": "array",
                        "items": {"type": "integer", "minimum": 1},
                        "minItems": 1,
                        "description": "The issues' numbers.",
                    },
                    "reason": {"type": "string", "description": "One line on why they go together."},
                },
                "required": ["issues", "reason"],
                "additionalProperties": false,
            },
        },
        {
            "name": "finish_session",
            "description": "When the work this session was started for is finished, or the owner asks whether the session can be removed: check that everything is saved, then call this. Feresa checks it with git, removes the extra worktrees and temp files this session made, and shows the owner that the session is safe to remove, or tells you what is left. Never delete other sessions' worktrees, branches or files; ask the owner about anything you are not sure is yours.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "summary": {"type": "string", "description": "One line on what the session did."},
                },
                "required": ["summary"],
                "additionalProperties": false,
            },
        },
    ])
}

/// Reads `core.json`, connects with its token, says hello and makes the one call.
async fn call_core<M: Method>(data_dir: &Path, params: M::Params) -> Result<M::Result, String> {
    const NOT_RUNNING: &str = "Feresa is not running. Open Feresa and try again.";
    let instance = std::fs::read(data_dir.join(INSTANCE_FILE)).map_err(|_| NOT_RUNNING)?;
    let instance: InstanceFile =
        serde_json::from_slice(&instance).map_err(|_| "Feresa's core.json cannot be read.")?;
    let mut request = format!("ws://127.0.0.1:{}/", instance.port)
        .into_client_request()
        .map_err(|err| err.to_string())?;
    let protocols = format!("feresa.v1, feresa.token.{}", instance.token);
    let protocols = HeaderValue::from_str(&protocols).map_err(|err| err.to_string())?;
    request
        .headers_mut()
        .insert("Sec-WebSocket-Protocol", protocols);
    let (mut ws, _) = tokio::time::timeout(CONNECT_TIMEOUT, connect_async(request))
        .await
        .map_err(|_| NOT_RUNNING)?
        .map_err(|_| NOT_RUNNING)?;

    let hello = HelloParams {
        protocol_version: PROTOCOL_VERSION,
        client: HELLO_CLIENT.into(),
    };
    let calls = [
        (1, Hello::NAME, serde_json::to_value(hello)),
        (2, M::NAME, serde_json::to_value(params)),
    ];
    let mut result = Value::Null;
    for (id, method, params) in calls {
        let frame = ClientFrame::Request {
            id,
            method: method.into(),
            params: params.map_err(|err| err.to_string())?,
        };
        let text = serde_json::to_string(&frame).map_err(|err| err.to_string())?;
        ws.send(Message::text(text))
            .await
            .map_err(|err| err.to_string())?;
        result = loop {
            let message = ws
                .next()
                .await
                .ok_or("Feresa closed the connection.")?
                .map_err(|err| err.to_string())?;
            let Message::Text(text) = message else {
                continue;
            };
            // Broadcasts arrive once hello is through; only the reply matters here.
            match serde_json::from_str::<ServerFrame>(&text) {
                Ok(ServerFrame::Result { id: got, result }) if got == id => break result,
                Ok(ServerFrame::Error { id: got, error }) if got == id => {
                    return Err(error.message);
                }
                _ => {}
            }
        };
    }
    let _ = ws.close(None).await;
    serde_json::from_value(result).map_err(|err| err.to_string())
}
