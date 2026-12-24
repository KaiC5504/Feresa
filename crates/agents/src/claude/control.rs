//! What the host writes to Claude Code: its own control requests and user messages, and the
//! answers to the CLI's permission requests.
#![deny(clippy::iter_over_hash_type)]

use feresa_protocol::{
    ContextCategory, ContextReport, Decision, ImageInput, ItemBody, ItemId, StepStatus,
};
use serde_json::{Map, Value, json};

use super::map::{Effect, HostRequest, Mapper, PendingKind, Waiting};
use crate::driver::{HookAnswer, HookPoint, Input};

/// A deny's message reaches the model as the tool's result, so without the user's own words it
/// states only the fact.
pub const DENIED: &str = "The user denied this.";

pub fn request(request_id: &str, request: Value) -> String {
    json!({"type": "control_request", "request_id": request_id, "request": request}).to_string()
}

pub fn reply(request_id: &str, response: Value) -> String {
    json!({
        "type": "control_response",
        "response": {"subtype": "success", "request_id": request_id, "response": response},
    })
    .to_string()
}

pub fn reply_error(request_id: &str, error: &str) -> String {
    json!({
        "type": "control_response",
        "response": {"subtype": "error", "request_id": request_id, "error": error},
    })
    .to_string()
}

const BEFORE_SHELL: &str = "before-shell";
const BEFORE_WORK: &str = "before-work";
const AFTER_TOOL: &str = "after-tool";
const AFTER_FAILURE: &str = "after-failure";
const AGENT_START: &str = "agent-start";
/// The tools that can start something heavy, and those that move the chat to another folder.
const AFTER_TOOLS: &str = "Bash|PowerShell|Agent|Task|EnterWorktree|ExitWorktree";
const WORK_TOOLS: &str = "Edit|MultiEdit|Write|NotebookEdit|Agent|Task|EnterWorktree";

pub fn hook_point(callback_id: &str) -> Option<HookPoint> {
    match callback_id {
        BEFORE_SHELL => Some(HookPoint::BeforeShell),
        BEFORE_WORK => Some(HookPoint::BeforeWork),
        AFTER_TOOL => Some(HookPoint::AfterTool),
        AFTER_FAILURE => Some(HookPoint::AfterFailure),
        AGENT_START => Some(HookPoint::AgentStart),
        _ => None,
    }
}

/// The response to a hook request. A call that has run can no longer be refused.
pub fn hook_output(point: HookPoint, answer: &HookAnswer) -> Value {
    let event = match point {
        HookPoint::BeforeShell | HookPoint::BeforeWork => "PreToolUse",
        HookPoint::AfterTool => "PostToolUse",
        HookPoint::AfterFailure => "PostToolUseFailure",
        HookPoint::AgentStart => "SubagentStart",
    };
    match (answer, point) {
        (HookAnswer::Tell(text), _) => json!({"hookSpecificOutput": {
            "hookEventName": event,
            "additionalContext": text,
        }}),
        (HookAnswer::Refuse(reason), HookPoint::BeforeShell | HookPoint::BeforeWork) => {
            json!({"hookSpecificOutput": {
                "hookEventName": event,
                "permissionDecision": "deny",
                "permissionDecisionReason": reason,
            }})
        }
        (HookAnswer::Nothing | HookAnswer::Refuse(_), _) => json!({}),
    }
}

/// The answer `hook_output` made a response from.
pub fn hook_answer(output: &Value) -> HookAnswer {
    let text = |name: &str| {
        let text = output.get("hookSpecificOutput")?.get(name)?.as_str()?;
        Some(text.to_string())
    };
    text("permissionDecisionReason")
        .map(HookAnswer::Refuse)
        .or_else(|| text("additionalContext").map(HookAnswer::Tell))
        .unwrap_or(HookAnswer::Nothing)
}

/// Whether two Writes hold the same lines but for their contents: the same requests under the
/// same ids, and answers to the same ones. Builds may differ in the rest, such as which hooks
/// `initialize` asks for.
pub fn says_the_same(a: &[u8], b: &[u8]) -> bool {
    let lines = |bytes: &[u8]| -> Option<Vec<[Value; 6]>> {
        let lines = bytes.split(|&b| b == b'\n').filter(|line| !line.is_empty());
        lines
            .map(|line| {
                let line: Value = serde_json::from_slice(line).ok()?;
                let part = |path: &str| line.pointer(path).cloned().unwrap_or_default();
                Some([
                    part("/type"),
                    part("/uuid"),
                    part("/request_id"),
                    part("/request/subtype"),
                    part("/response/request_id"),
                    part("/response/subtype"),
                ])
            })
            .collect()
    };
    lines(a).is_some_and(|a| lines(b) == Some(a))
}

pub(super) fn is_interrupt(written: &[u8]) -> bool {
    serde_json::from_slice::<Value>(written)
        .is_ok_and(|line| line.pointer("/request/subtype") == Some(&json!("interrupt")))
}

pub fn initialize() -> Value {
    // Without forwardSubagentText a subagent's own messages never reach the host, only its
    // prompt. Without perTaskStopAffordance an interrupt also kills every background agent,
    // since the CLI then assumes the host has no other way to stop one; Feresa has `stop_task`.
    json!({
        "subtype": "initialize",
        "forwardSubagentText": true,
        "perTaskStopAffordance": true,
        "hooks": {
            "PreToolUse": [{
                "matcher": "Bash|PowerShell",
                "hookCallbackIds": [BEFORE_SHELL],
                "timeout": 30,
            }, {
                "matcher": WORK_TOOLS,
                "hookCallbackIds": [BEFORE_WORK],
                "timeout": 30,
            }],
            "PostToolUse": [{
                "matcher": AFTER_TOOLS,
                "hookCallbackIds": [AFTER_TOOL],
                "timeout": 2,
            }],
            // `PostToolUse` leaves out a command that failed, such as a red test run.
            "PostToolUseFailure": [{
                "matcher": AFTER_TOOLS,
                "hookCallbackIds": [AFTER_FAILURE],
                "timeout": 2,
            }],
            "SubagentStart": [{
                "hookCallbackIds": [AGENT_START],
                "timeout": 10,
            }],
        },
    })
}

pub fn user_message(uuid: &str, text: &str, images: &[ImageInput]) -> String {
    let mut content: Vec<Value> = images
        .iter()
        .map(|image| {
            json!({
                "type": "image",
                "source": {"type": "base64", "media_type": image.media_type, "data": image.data_base64},
            })
        })
        .collect();
    if !text.is_empty() || content.is_empty() {
        content.push(json!({"type": "text", "text": text}));
    }
    json!({
        "type": "user",
        "session_id": "",
        "message": {"role": "user", "content": content},
        "parent_tool_use_id": null,
        "uuid": uuid,
    })
    .to_string()
}

/// The uuid, text and images of a line `user_message` wrote.
pub fn parse_user_message(line: &[u8]) -> Option<(String, String, Vec<ImageInput>)> {
    let line: Value = serde_json::from_slice(line).ok()?;
    if line.get("type")?.as_str()? != "user" {
        return None;
    }
    let uuid = line.get("uuid")?.as_str()?.to_string();
    let mut text = String::new();
    let mut images = Vec::new();
    for block in line.pointer("/message/content")?.as_array()? {
        match block.get("type")?.as_str()? {
            "text" => text.push_str(block.get("text")?.as_str()?),
            "image" => {
                let source = block.get("source")?;
                images.push(ImageInput {
                    media_type: source.get("media_type")?.as_str()?.to_string(),
                    data_base64: source.get("data")?.as_str()?.to_string(),
                });
            }
            _ => return None,
        }
    }
    Some((uuid, text, images))
}

/// Always the summary: the full report makes token-count calls of its own (design 4).
pub fn context_usage() -> Value {
    json!({"subtype": "get_context_usage", "detail": "summary"})
}

/// Reads Claude Code's context report. Only categories that sit in the context count: deferred
/// tools, the autocompact buffer and free space do not.
pub fn context_report(payload: &Value) -> ContextReport {
    let number = |value: &Value, name: &str| value.get(name).and_then(Value::as_u64);
    let mut categories: Vec<ContextCategory> = payload
        .get("categories")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|c| c.get("kind").and_then(Value::as_str) == Some("used"))
        .filter_map(|c| {
            Some(ContextCategory {
                name: c.get("name")?.as_str()?.to_string(),
                tokens: number(c, "tokens")?,
            })
        })
        .collect();
    categories.sort_by_key(|c| std::cmp::Reverse(c.tokens));
    let messages = payload.get("messageBreakdown").unwrap_or(&Value::Null);
    let breakdown = [
        ("Tool calls", "toolCallTokens"),
        ("Tool results", "toolResultTokens"),
        ("Attachments", "attachmentTokens"),
        ("Assistant", "assistantMessageTokens"),
        ("User", "userMessageTokens"),
    ]
    .into_iter()
    .filter_map(|(name, field)| {
        Some(ContextCategory {
            name: name.to_string(),
            tokens: number(messages, field)?,
        })
    })
    .collect();
    let auto_compact = payload.get("isAutoCompactEnabled").and_then(Value::as_bool) != Some(false);
    ContextReport {
        used: number(payload, "totalTokens")
            .unwrap_or_else(|| categories.iter().map(|c| c.tokens).sum()),
        // The window `/context` shows; Claude Code compacts a fixed buffer short of it.
        compact_at: number(payload, "maxTokens").filter(|_| auto_compact),
        window: number(payload, "maxTokens"),
        categories,
        breakdown,
    }
}

pub fn allow(input: &Value, permissions: Option<Vec<Value>>) -> Value {
    let mut answer = json!({"behavior": "allow", "updatedInput": input});
    if let Some(permissions) = permissions {
        answer["updatedPermissions"] = Value::Array(permissions);
    }
    answer
}

pub fn deny(message: &str) -> Value {
    json!({"behavior": "deny", "message": message})
}

/// The CLI suggests rules saved to the project's local settings file; "allow for this session"
/// must not write into the user's project, so every suggestion is kept in memory instead.
pub fn session_rules(suggestions: &[Value]) -> Vec<Value> {
    suggestions
        .iter()
        .map(|suggestion| {
            let mut suggestion = suggestion.clone();
            if let Some(map) = suggestion.as_object_mut() {
                map.insert("destination".into(), "session".into());
            }
            suggestion
        })
        .collect()
}

/// The question's input with the answers added, as the CLI takes them: question text to the
/// chosen labels, several labels joined by ", ".
pub fn with_answers(input: &Value, answers: &[Vec<String>]) -> Value {
    let mut by_question = Map::new();
    let questions = input
        .get("questions")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    for (question, chosen) in questions.iter().zip(answers) {
        if let Some(text) = question.get("question").and_then(Value::as_str) {
            by_question.insert(text.to_string(), chosen.join(", ").into());
        }
    }
    let mut input = input.clone();
    match input.as_object_mut() {
        Some(map) => {
            map.insert("answers".into(), Value::Object(by_question));
        }
        None => input = json!({"answers": by_question}),
    }
    input
}

impl Mapper {
    /// The first line to write, before anything else.
    pub fn initialize(&mut self) -> String {
        let id = self.host_request(HostRequest::Initialize);
        request(&id, initialize())
    }

    pub(super) fn interrupt(&mut self, out: &mut Vec<Effect>) {
        let waiting = self.waiting.iter().map(|m| m.uuid.clone()).collect();
        let id = self.host_request(HostRequest::Interrupt { waiting });
        out.push(Effect::Write(request(&id, json!({"subtype": "interrupt"}))));
    }

    /// The CLI reads a message once the tool calls under way have their results, and a call moved to
    /// the background has its result at once while its work goes on.
    pub(super) fn make_way(&mut self, out: &mut Vec<Effect>) {
        if !self.waiting.iter().any(|m| m.urgent && !m.command) {
            return;
        }
        // One with others of its batch behind it stays: they may count on what it does, and would
        // start the moment it moved.
        let last_of_batch = |at: usize| {
            let batch = &self.open_calls[at].message;
            !self.open_calls[at + 1..]
                .iter()
                .any(|call| call.message == *batch)
        };
        let ready: Vec<usize> = (0..self.open_calls.len())
            .filter(|at| self.open_calls[*at].movable && last_of_batch(*at))
            .collect();
        for at in ready {
            self.open_calls[at].movable = false;
            let tool_use_id = self.open_calls[at].id.clone();
            let id = self.host_request(HostRequest::Background);
            out.push(Effect::Write(request(
                &id,
                json!({"subtype": "background_tasks", "tool_use_id": tool_use_id}),
            )));
        }
    }

    /// Turns what the user did into lines for the CLI, and the thread events that go with them.
    pub fn input(&mut self, input: Input) -> Vec<Effect> {
        let mut out = Vec::new();
        match input {
            Input::Send {
                item_id,
                text,
                images,
                uuid,
            } => {
                out.push(Effect::Write(user_message(&uuid, &text, &images)));
                self.waiting.push(Waiting {
                    uuid,
                    item_id,
                    command: text.starts_with('/'),
                    urgent: false,
                });
                // Sent during a turn, the CLI folds it into that turn.
                if self.turn.is_none() {
                    let first = self.waiting.first().map(|m| m.uuid.clone());
                    self.start_turn(first, &mut out);
                }
            }
            Input::Stop => {
                self.stop_turn(&mut out);
                self.interrupt(&mut out);
            }
            // One the CLI has already taken in needs nothing.
            Input::SendNow { item_id } => {
                if let Some(message) = self.waiting.iter_mut().find(|m| m.item_id == item_id) {
                    message.urgent = true;
                    self.make_way(&mut out);
                }
            }
            Input::StopTask { task_id } => {
                let id = self.host_request(HostRequest::StopTask {
                    task_id: task_id.clone(),
                });
                out.push(Effect::Write(request(
                    &id,
                    json!({"subtype": "stop_task", "task_id": task_id}),
                )));
            }
            Input::SetModel { model, effort } => {
                let id = self.host_request(HostRequest::SetModel {
                    model: model.clone(),
                });
                out.push(Effect::Write(request(
                    &id,
                    json!({"subtype": "set_model", "model": model}),
                )));
                if let Some(effort) = effort {
                    let id = self.host_request(HostRequest::SetEffort {
                        effort: effort.clone(),
                    });
                    out.push(Effect::Write(request(
                        &id,
                        json!({"subtype": "apply_flag_settings", "settings": {"effortLevel": effort}}),
                    )));
                }
            }
            Input::SetMode { mode } => {
                let id = self.host_request(HostRequest::SetMode { mode: mode.clone() });
                out.push(Effect::Write(request(
                    &id,
                    json!({"subtype": "set_permission_mode", "mode": mode}),
                )));
            }
            Input::RemoteControl { enabled } => {
                let id = self.host_request(HostRequest::RemoteControl { enabled });
                out.push(Effect::Write(request(
                    &id,
                    json!({"subtype": "remote_control", "enabled": enabled}),
                )));
            }
            Input::ContextUsage => self.ask_context_usage(&mut out),
            Input::Hook { id, answer } => {
                if let Some(ask) = self.take_hook(&id) {
                    let output = hook_output(ask.point, &answer);
                    out.push(Effect::Write(reply(&id, output)));
                }
            }
            Input::Approval { item_id, decision } => {
                self.answer_approval(&item_id, decision, &mut out)
            }
            Input::Question { item_id, answers } => {
                self.answer_question(&item_id, answers, &mut out)
            }
            Input::Plan {
                item_id,
                approve,
                feedback,
            } => self.answer_plan(&item_id, approve, feedback, &mut out),
            // The driver carries these out itself; nothing goes to the CLI.
            Input::Kill | Input::Detach => {}
        }
        out
    }

    /// A newer request stands in for one still unanswered, which its answer serves too, so a
    /// CLI that never answers leaves at most one behind.
    pub(super) fn ask_context_usage(&mut self, out: &mut Vec<Effect>) {
        self.forget_requests(|asked| matches!(asked, HostRequest::ContextUsage));
        let id = self.host_request(HostRequest::ContextUsage);
        out.push(Effect::Write(request(&id, context_usage())));
    }

    fn answer_approval(&mut self, item_id: &ItemId, decision: Decision, out: &mut Vec<Effect>) {
        let Some(kind) = self.pending_kind(item_id) else {
            tracing::warn!(item = %item_id.0, "an approval answer matches no open request");
            return;
        };
        let allowed = matches!(decision, Decision::Allowed | Decision::AllowedForSession);
        match kind {
            PendingKind::Tool => {}
            PendingKind::Plan => return self.answer_plan(item_id, allowed, None, out),
            PendingKind::Question if !allowed => {
                return self.answer_question(item_id, Vec::new(), out);
            }
            PendingKind::Question => {
                tracing::warn!(item = %item_id.0, "a question needs answers, not an approval");
                return;
            }
        }
        let Some(pending) = self.take_pending(item_id) else {
            return;
        };
        let (answer, state) = match decision {
            Decision::AllowedForSession if pending.can_allow_for_session => (
                allow(&pending.input, Some(session_rules(&pending.suggestions))),
                Decision::AllowedForSession,
            ),
            Decision::Allowed | Decision::AllowedForSession => {
                (allow(&pending.input, None), Decision::Allowed)
            }
            Decision::Denied | Decision::Pending | Decision::Expired => {
                (deny(DENIED), Decision::Denied)
            }
        };
        out.push(Effect::Write(reply(&pending.request_id, answer)));
        self.update(item_id, out, |body| {
            if let ItemBody::Approval(approval) = body {
                approval.state = state;
            }
        });
        if let Some(step) = pending.tool_use_id {
            let status = if state == Decision::Denied {
                StepStatus::Denied
            } else {
                StepStatus::Running
            };
            self.set_step_status(&step, status, out);
        }
        self.sync_status(out);
    }

    fn answer_question(
        &mut self,
        item_id: &ItemId,
        answers: Vec<Vec<String>>,
        out: &mut Vec<Effect>,
    ) {
        if self.pending_kind(item_id) != Some(PendingKind::Question) {
            tracing::warn!(item = %item_id.0, "an answer matches no open question");
            return;
        }
        let Some(pending) = self.take_pending(item_id) else {
            return;
        };
        let answered = answers.iter().any(|a| !a.is_empty());
        let (answer, state) = if answered {
            (
                allow(&with_answers(&pending.input, &answers), None),
                Decision::Allowed,
            )
        } else {
            (deny(DENIED), Decision::Denied)
        };
        out.push(Effect::Write(reply(&pending.request_id, answer)));
        self.update(item_id, out, |body| {
            if let ItemBody::Question(question) = body {
                question.state = state;
                if answered {
                    question.answers = Some(answers);
                }
            }
        });
        self.sync_status(out);
    }

    fn answer_plan(
        &mut self,
        item_id: &ItemId,
        approve: bool,
        feedback: Option<String>,
        out: &mut Vec<Effect>,
    ) {
        if self.pending_kind(item_id) != Some(PendingKind::Plan) {
            tracing::warn!(item = %item_id.0, "a plan answer matches no open plan");
            return;
        }
        let Some(pending) = self.take_pending(item_id) else {
            return;
        };
        let (answer, state) = if approve {
            // Leaving plan mode the way the CLI's own plan dialog does, into the mode the chat
            // was in before it.
            let leave_plan = json!({"type": "setMode", "mode": self.mode_before_plan(), "destination": "session"});
            (
                allow(&pending.input, Some(vec![leave_plan])),
                Decision::Allowed,
            )
        } else {
            let message = feedback
                .filter(|f| !f.trim().is_empty())
                .unwrap_or_else(|| DENIED.to_string());
            (deny(&message), Decision::Denied)
        };
        out.push(Effect::Write(reply(&pending.request_id, answer)));
        self.update(item_id, out, |body| {
            if let ItemBody::PlanProposal { state: s, .. } = body {
                *s = state;
            }
        });
        self.sync_status(out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_rules_never_point_at_a_settings_file() {
        let suggestions = vec![
            json!({"type": "addRules", "rules": [{"toolName": "Bash"}], "behavior": "allow", "destination": "localSettings"}),
            json!({"type": "addDirectories", "directories": ["D:\\x"], "destination": "projectSettings"}),
        ];
        let rules = session_rules(&suggestions);
        assert!(rules.iter().all(|r| r["destination"] == "session"));
        assert_eq!(rules[0]["rules"], suggestions[0]["rules"]);
    }

    #[test]
    fn answers_join_several_labels() {
        let input = json!({"questions": [{"question": "Which?"}, {"question": "And?"}]});
        let answered = with_answers(&input, &[vec!["A".into(), "B".into()], vec!["C".into()]]);
        assert_eq!(answered["answers"], json!({"Which?": "A, B", "And?": "C"}));
        assert_eq!(answered["questions"], input["questions"]);
    }

    #[test]
    fn a_user_message_puts_images_before_the_text() {
        let image = ImageInput {
            media_type: "image/png".into(),
            data_base64: "iVBOR".into(),
        };
        let line: Value =
            serde_json::from_str(&user_message("u", "what colour?", &[image])).unwrap();
        let content = line["message"]["content"].as_array().unwrap();
        assert_eq!(content[0]["type"], "image");
        assert_eq!(content[1]["text"], "what colour?");
    }
}
