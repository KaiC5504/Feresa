//! Feresa's MCP server as Claude Code runs it.

#![allow(dead_code, reason = "each test binary uses a part of it")]

use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feresa_protocol::ThreadId;
use serde_json::{Value, json};

/// A move is looked at on both devices first, which takes git and Claude Code on each.
const TIMEOUT: Duration = Duration::from_secs(120);

/// `feresa-core mcp`, killed when dropped.
pub struct Server {
    child: Child,
    io: Arc<Mutex<(ChildStdin, BufReader<ChildStdout>)>>,
    next_id: u64,
}

impl Server {
    pub fn start(data_dir: &Path, thread: &ThreadId) -> Server {
        Self::start_with(data_dir, thread, &[])
    }

    pub fn start_with(data_dir: &Path, thread: &ThreadId, more: &[&str]) -> Server {
        Self::start_as(data_dir, thread, Path::new(""), more)
    }

    /// On a PC whose skill lock is in the folder `lock`.
    pub fn start_with_lock(data_dir: &Path, thread: &ThreadId, lock: &Path) -> Server {
        Self::start_as(data_dir, thread, lock, &[])
    }

    fn start_as(data_dir: &Path, thread: &ThreadId, lock: &Path, more: &[&str]) -> Server {
        let mut child = Command::new(env!("CARGO_BIN_EXE_feresa-core"))
            .arg("mcp")
            .arg("--data-dir")
            .arg(data_dir)
            .args(["--thread", &thread.0])
            .args(more)
            .env("FERESA_SKILL_LOCK", lock)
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
    pub async fn exchange(&self, line: String, answered: bool) -> Option<Value> {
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

    pub async fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        let line = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let reply = self.exchange(line.to_string(), true).await.unwrap();
        assert_eq!(reply["id"], id, "{reply}");
        reply
    }

    pub async fn initialize(&mut self) -> Value {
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
    pub async fn call_tool(&mut self, name: &str, arguments: Value) -> (String, bool) {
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
