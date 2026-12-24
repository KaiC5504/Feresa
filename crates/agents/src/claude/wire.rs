//! The lines Claude Code writes in `stream-json` mode, read leniently: unknown fields are
//! ignored, and a message type or block type this driver does not know is kept as raw JSON.
#![deny(clippy::iter_over_hash_type)]

use std::path::PathBuf;

use serde::{Deserialize, Deserializer};
use serde_json::Value;

/// A field the CLI may send as `null` reads as its default rather than spoiling the line.
fn lenient<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug)]
pub enum Line {
    StreamEvent(StreamEventLine),
    Assistant(MessageLine),
    User(MessageLine),
    Result(ResultLine),
    System(System),
    ControlRequest(ControlRequestLine),
    ControlResponse(ControlResponseLine),
    ControlCancel(ControlCancelLine),
    CommandLifecycle(LifecycleLine),
    RateLimit(RateLimitLine),
    ConversationReset(Value),
    /// A long tool call's heartbeat.
    ToolProgress(ToolProgressLine),
    Unknown {
        kind: String,
        raw: Value,
    },
}

#[derive(Debug)]
pub enum ParseError {
    NotJson(serde_json::Error),
    NoType,
    Fields {
        kind: String,
        error: serde_json::Error,
    },
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::NotJson(e) => write!(f, "not JSON: {e}"),
            ParseError::NoType => write!(f, "a JSON line without a type"),
            ParseError::Fields { kind, error } => {
                write!(f, "a {kind} line without the expected fields: {error}")
            }
        }
    }
}

pub fn parse(line: &str) -> Result<Line, ParseError> {
    let raw: Value = serde_json::from_str(line).map_err(ParseError::NotJson)?;
    let kind = raw
        .get("type")
        .and_then(Value::as_str)
        .ok_or(ParseError::NoType)?
        .to_string();
    let line = match kind.as_str() {
        "stream_event" => Line::StreamEvent(fields(&kind, raw)?),
        "assistant" => Line::Assistant(fields(&kind, raw)?),
        "user" => Line::User(fields(&kind, raw)?),
        "result" => Line::Result(fields(&kind, raw)?),
        "system" => Line::System(system(raw)?),
        "control_request" => Line::ControlRequest(fields(&kind, raw)?),
        "control_response" => Line::ControlResponse(fields(&kind, raw)?),
        "control_cancel_request" => Line::ControlCancel(fields(&kind, raw)?),
        "command_lifecycle" => Line::CommandLifecycle(fields(&kind, raw)?),
        "rate_limit_event" => Line::RateLimit(fields(&kind, raw)?),
        "conversation_reset" => Line::ConversationReset(raw),
        "tool_progress" => Line::ToolProgress(fields(&kind, raw)?),
        _ => Line::Unknown { kind, raw },
    };
    Ok(line)
}

fn fields<T: for<'de> Deserialize<'de>>(kind: &str, raw: Value) -> Result<T, ParseError> {
    serde_json::from_value(raw).map_err(|error| ParseError::Fields {
        kind: kind.to_string(),
        error,
    })
}

#[derive(Debug, Deserialize)]
pub struct StreamEventLine {
    pub event: StreamEvent,
    #[serde(default)]
    pub parent_tool_use_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamEvent {
    MessageStart {
        message: StreamMessage,
    },
    ContentBlockStart {
        index: usize,
        content_block: Block,
    },
    ContentBlockDelta {
        index: usize,
        delta: Delta,
    },
    ContentBlockStop {
        index: usize,
    },
    MessageDelta {
        #[serde(default)]
        usage: Option<ApiUsage>,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Deserialize)]
pub struct StreamMessage {
    pub id: String,
    #[serde(default)]
    pub usage: Option<ApiUsage>,
}

#[derive(Debug, Default, Clone, Copy, Deserialize)]
pub struct ApiUsage {
    #[serde(default, deserialize_with = "lenient")]
    pub input_tokens: u64,
    #[serde(default, deserialize_with = "lenient")]
    pub output_tokens: u64,
    #[serde(default, deserialize_with = "lenient")]
    pub cache_read_input_tokens: u64,
    #[serde(default, deserialize_with = "lenient")]
    pub cache_creation_input_tokens: u64,
}

impl ApiUsage {
    /// Tokens the request put in the context window, the answer included.
    pub fn in_context(&self) -> u64 {
        self.input_tokens
            + self.cache_read_input_tokens
            + self.cache_creation_input_tokens
            + self.output_tokens
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Delta {
    TextDelta {
        text: String,
    },
    ThinkingDelta {
        thinking: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone)]
pub enum Block {
    Text {
        text: String,
    },
    Thinking {
        thinking: String,
    },
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    ToolResult {
        tool_use_id: String,
        content: Value,
        is_error: bool,
    },
    Other {
        kind: String,
        raw: Value,
    },
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum KnownBlock {
    Text {
        #[serde(default)]
        text: String,
    },
    Thinking {
        #[serde(default)]
        thinking: String,
    },
    ToolUse {
        id: String,
        name: String,
        #[serde(default)]
        input: Value,
    },
    ToolResult {
        tool_use_id: String,
        #[serde(default)]
        content: Value,
        #[serde(default, deserialize_with = "lenient")]
        is_error: bool,
    },
}

impl<'de> Deserialize<'de> for Block {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Block, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        let kind = raw.get("type").and_then(Value::as_str).unwrap_or_default();
        if !matches!(kind, "text" | "thinking" | "tool_use" | "tool_result") {
            return Ok(Block::Other {
                kind: kind.to_string(),
                raw,
            });
        }
        let block = KnownBlock::deserialize(raw).map_err(serde::de::Error::custom)?;
        Ok(match block {
            KnownBlock::Text { text } => Block::Text { text },
            KnownBlock::Thinking { thinking } => Block::Thinking { thinking },
            KnownBlock::ToolUse { id, name, input } => Block::ToolUse { id, name, input },
            KnownBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => Block::ToolResult {
                tool_use_id,
                content,
                is_error,
            },
        })
    }
}

#[derive(Debug, Deserialize)]
pub struct MessageLine {
    pub message: Message,
    #[serde(default)]
    pub parent_tool_use_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub is_api_error_message: bool,
    #[serde(default)]
    pub tool_use_result: Option<Value>,
}

#[derive(Debug, Deserialize)]
pub struct Message {
    #[serde(default)]
    pub id: Option<String>,
    pub content: Content,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum Content {
    Text(String),
    Blocks(Vec<Block>),
}

#[derive(Debug, Deserialize)]
pub struct ResultLine {
    #[serde(default, deserialize_with = "lenient")]
    pub subtype: String,
    #[serde(default, deserialize_with = "boolean")]
    pub is_error: Option<bool>,
    #[serde(default)]
    pub result: Option<Value>,
    #[serde(default)]
    pub errors: Option<Value>,
    #[serde(default)]
    pub terminal_reason: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub duration_ms: u64,
    #[serde(default)]
    pub total_cost_usd: Option<f64>,
    #[serde(default)]
    pub usage: Option<ApiUsage>,
    #[serde(default, rename = "modelUsage", deserialize_with = "lenient")]
    pub model_usage: serde_json::Map<String, Value>,
    #[serde(default)]
    pub session_id: Option<String>,
}

impl ResultLine {
    /// Whether the turn failed; without a boolean `is_error`, anything but `success` did.
    pub fn failed(&self) -> bool {
        self.is_error.unwrap_or(self.subtype != "success")
    }
}

fn boolean<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<bool>, D::Error> {
    Ok(Value::deserialize(deserializer)?.as_bool())
}

#[derive(Debug)]
pub enum System {
    Init(InitLine),
    Status(StatusLine),
    TaskStarted(TaskLine),
    TaskProgress(TaskLine),
    TaskNotification(TaskLine),
    TaskUpdated(TaskUpdatedLine),
    /// The whole set of tasks running in the background, sent whenever it changes.
    BackgroundTasks(BackgroundTasksLine),
    /// The whole list of slash commands, sent when one is added, changed or removed.
    CommandsChanged(Value),
    CompactBoundary(Value),
    ApiRetry(Value),
    /// Hooks, plugin interface traffic, progress counters, auto mode's check on each tool call
    /// and Claude Code's own notes on the project: nothing for the thread.
    Noise,
    Unknown {
        subtype: String,
        raw: Value,
    },
}

fn system(raw: Value) -> Result<System, ParseError> {
    let subtype = raw
        .get("subtype")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let kind = format!("system/{subtype}");
    Ok(match subtype.as_str() {
        "init" => System::Init(fields(&kind, raw)?),
        "status" => System::Status(fields(&kind, raw)?),
        "task_started" => System::TaskStarted(fields(&kind, raw)?),
        "task_progress" => System::TaskProgress(fields(&kind, raw)?),
        "task_notification" => System::TaskNotification(fields(&kind, raw)?),
        "task_updated" => System::TaskUpdated(fields(&kind, raw)?),
        "background_tasks_changed" => System::BackgroundTasks(fields(&kind, raw)?),
        "commands_changed" => System::CommandsChanged(raw),
        "compact_boundary" => System::CompactBoundary(raw),
        "api_retry" => System::ApiRetry(raw),
        "hook_started"
        | "hook_progress"
        | "hook_response"
        | "ui_status"
        | "ui_invalidate"
        | "thinking_tokens"
        | "files_persisted"
        | "bridge_state"
        | "permission_check_status"
        | "vcs_state_changed"
        | "dev_intent" => System::Noise,
        _ => System::Unknown { subtype, raw },
    })
}

#[derive(Debug, Deserialize)]
pub struct InitLine {
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default, rename = "permissionMode")]
    pub permission_mode: Option<String>,
    #[serde(default, rename = "apiKeySource")]
    pub api_key_source: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub mcp_servers: Vec<McpServerLine>,
}

#[derive(Debug, Default, Deserialize)]
pub struct McpServerLine {
    #[serde(default, deserialize_with = "lenient")]
    pub name: String,
    #[serde(default, deserialize_with = "lenient")]
    pub status: String,
}

#[derive(Debug, Deserialize)]
pub struct StatusLine {
    #[serde(default, rename = "permissionMode")]
    pub permission_mode: Option<String>,
    /// `compacting` while it compacts; `null` once it is done, beside `compact_result`.
    #[serde(default)]
    pub status: Option<String>,
    /// `success`, or how a compaction failed.
    #[serde(default)]
    pub compact_result: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TaskLine {
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub tool_use_id: Option<String>,
    #[serde(default)]
    pub task_type: Option<String>,
    #[serde(default)]
    pub subagent_type: Option<String>,
    #[serde(default)]
    pub workflow_name: Option<String>,
    #[serde(default)]
    pub parent_task_id: Option<String>,
    /// Set on `task_started` for a task a sub-agent started, also when it names no parent.
    #[serde(default, deserialize_with = "lenient")]
    pub owned_by_subagent: bool,
    /// Said on `task_started`.
    #[serde(default, deserialize_with = "lenient")]
    pub is_backgrounded: Option<bool>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TaskUpdatedLine {
    #[serde(default, deserialize_with = "lenient")]
    pub task_id: String,
    #[serde(default, deserialize_with = "lenient")]
    pub patch: TaskPatch,
}

#[derive(Debug, Default, Deserialize)]
pub struct TaskPatch {
    #[serde(default)]
    pub status: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct BackgroundTasksLine {
    #[serde(default, deserialize_with = "lenient")]
    pub tasks: Vec<LiveTask>,
    /// Sub-agents not in `tasks` that start again once a background command of their own ends.
    #[serde(default, deserialize_with = "lenient")]
    pub waiting_task_ids: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct LiveTask {
    #[serde(default, deserialize_with = "lenient")]
    pub task_id: String,
    #[serde(default, deserialize_with = "lenient")]
    pub task_type: String,
    #[serde(default)]
    pub subagent_type: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub description: String,
    #[serde(default)]
    pub parent_task_id: Option<String>,
    /// Housekeeping, not activity: hosts are asked to leave it out of what they show as working.
    #[serde(default, deserialize_with = "lenient")]
    pub ambient: bool,
}

#[derive(Debug, Deserialize)]
pub struct ToolProgressLine {
    /// The running tool call's id; the line's own `tool_use_id` is that id plus a suffix.
    #[serde(default)]
    pub parent_tool_use_id: Option<String>,
    #[serde(default)]
    pub elapsed_time_seconds: Option<f64>,
}

#[derive(Debug, Deserialize)]
pub struct ControlRequestLine {
    pub request_id: String,
    pub request: Value,
}

#[derive(Debug, Deserialize)]
pub struct HookInput {
    pub tool_name: String,
    pub tool_input: Value,
    #[serde(default)]
    pub tool_response: Value,
    #[serde(default)]
    pub error: Value,
    pub cwd: PathBuf,
    #[serde(default)]
    pub tool_use_id: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
}

/// The input of a `SubagentStart` hook.
#[derive(Debug, Deserialize)]
pub struct SubagentStart {
    pub cwd: PathBuf,
    pub agent_id: String,
}

#[derive(Debug, Deserialize)]
pub struct CanUseTool {
    pub tool_name: String,
    #[serde(default)]
    pub input: Value,
    #[serde(default)]
    pub tool_use_id: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub permission_suggestions: Vec<Value>,
    #[serde(default, deserialize_with = "lenient")]
    pub suppress_always_allow_rule: bool,
}

#[derive(Debug, Deserialize)]
pub struct ControlResponseLine {
    pub response: ControlResponse,
}

#[derive(Debug, Deserialize)]
pub struct ControlResponse {
    pub subtype: String,
    pub request_id: String,
    #[serde(default)]
    pub response: Option<Value>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ControlCancelLine {
    pub request_id: String,
}

#[derive(Debug, Deserialize)]
pub struct LifecycleLine {
    pub command_uuid: String,
    pub state: String,
}

#[derive(Debug, Deserialize)]
pub struct RateLimitLine {
    pub rate_limit_info: Value,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_types_are_kept_and_bad_lines_are_errors() {
        assert!(matches!(
            parse(r#"{"type":"new_thing","a":1}"#),
            Ok(Line::Unknown { kind, .. }) if kind == "new_thing"
        ));
        assert!(matches!(parse("nope"), Err(ParseError::NotJson(_))));
        assert!(matches!(parse("{}"), Err(ParseError::NoType)));
        assert!(matches!(
            parse(r#"{"type":"assistant"}"#),
            Err(ParseError::Fields { .. })
        ));
        assert!(matches!(
            parse(r#"{"type":"system","subtype":"ui_invalidate"}"#),
            Ok(Line::System(System::Noise))
        ));
    }

    #[test]
    fn unknown_blocks_and_deltas_do_not_spoil_a_line() {
        let line = r#"{"type":"assistant","message":{"id":"m","content":[{"type":"server_tool_use","id":"x"},{"type":"text","text":"hi"}]},"extra":true}"#;
        let Ok(Line::Assistant(m)) = parse(line) else {
            panic!()
        };
        let Content::Blocks(blocks) = m.message.content else {
            panic!()
        };
        assert!(
            matches!(&blocks[0], Block::Other { kind, raw } if kind == "server_tool_use" && raw["id"] == "x")
        );
        assert!(matches!(&blocks[1], Block::Text { text } if text == "hi"));
        let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"citations_delta"}}}"#;
        assert!(matches!(
            parse(delta),
            Ok(Line::StreamEvent(StreamEventLine {
                event: StreamEvent::ContentBlockDelta {
                    delta: Delta::Other,
                    ..
                },
                ..
            }))
        ));
    }
}
