//! Replays the recordings of real Claude Code sessions through the driver's mapper, without a
//! process: the CLI's lines go in as they were recorded, and the host's recorded lines become the
//! inputs a user would have given, so what the driver writes back can be checked against them.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::PathBuf;

use feresa_agents::claude::args::{args, env};
use feresa_agents::claude::control::{parse_user_message, user_message};
use feresa_agents::claude::map::{Effect, Mapper, account_kind};
use feresa_agents::{HookPoint, Input, ThreadStart};
use feresa_protocol::{
    AccountKind, BackgroundTask, Compacted, Compacting, ContextCategory, ContextReport, Decision,
    DeltaField, FileChange, ImageInput, Item, ItemBody, ItemId, LineKind, NoticeKind, StepStatus,
    TaskEnd, TaskKind, TaskOutcome, ThreadEvent, ThreadState, ThreadStatus, TodoStatus, ToolKind,
    ToolResult, TurnOutcome,
};
use serde_json::{Value, json};

mod common;
use common::{Record, all_fixtures, host_input, learn_ids, records, spec_from_args, with_our_ids};

#[derive(Default)]
struct Replay {
    /// Everything the mapper gave, in order.
    effects: Vec<Effect>,
    state: ThreadState,
    events: Vec<ThreadEvent>,
    sessions: Vec<String>,
    /// Each recorded host line the driver had an answer for, beside what it wrote.
    writes: Vec<(Value, Value)>,
    /// Lines the driver wrote by itself, in answer to the CLI.
    auto_writes: Vec<Value>,
    apply_errors: Vec<String>,
    ui_lines: usize,
    contexts: Vec<Option<ContextReport>>,
}

impl Replay {
    fn take(&mut self, effects: Vec<Effect>) -> Vec<Value> {
        self.effects.extend(effects.iter().cloned());
        let mut written = Vec::new();
        for effect in effects {
            match effect {
                Effect::Event(event) => {
                    let seq = self.state.seq + 1;
                    if let Err(e) = self.state.apply(seq, &event) {
                        self.apply_errors.push(format!("{e}: {event:?}"));
                    }
                    self.events.push(event);
                }
                Effect::Session(id) => self.sessions.push(id),
                Effect::Taken(_)
                | Effect::Dropped(_)
                | Effect::Stopped(_)
                | Effect::Program(_)
                | Effect::Commands(_)
                | Effect::Hook(_) => {}
                Effect::Context(report) => self.contexts.push(report),
                Effect::Write(line) => written.push(serde_json::from_str(&line).unwrap()),
            }
        }
        written
    }

    fn items(&self) -> &[Item] {
        &self.state.items
    }

    fn statuses(&self) -> Vec<ThreadStatus> {
        self.events
            .iter()
            .filter_map(|e| match e {
                ThreadEvent::Status { status } => Some(*status),
                _ => None,
            })
            .collect()
    }

    fn turn_ends(&self) -> Vec<TurnOutcome> {
        self.events
            .iter()
            .filter_map(|e| match e {
                ThreadEvent::TurnEnded { outcome, .. } => Some(*outcome),
                _ => None,
            })
            .collect()
    }
}

fn replay_fixture(name: &str) -> Replay {
    replay_records(name, records(name))
}

fn replay_records(name: &str, records: Vec<Record>) -> Replay {
    let mut replay = Replay::default();
    let mut mapper: Option<Mapper> = None;
    // The recordings were made by another host with its own request ids; the CLI's replies are
    // given the ids this mapper used for the same requests.
    let mut our_ids: HashMap<String, String> = HashMap::new();
    for (n, record) in records.into_iter().enumerate() {
        match record.dir.as_str() {
            "meta" => {
                let meta: Value = serde_json::from_str(&record.line).unwrap();
                match meta["event"].as_str() {
                    Some("spawn") => {
                        let args: Vec<String> =
                            serde_json::from_value(meta["args"].clone()).unwrap();
                        let prefix = format!("{name}-{}", record.proc_id);
                        mapper = Some(Mapper::new(&spec_from_args(&args), &prefix));
                        our_ids.clear();
                    }
                    Some("exit" | "killed") => {
                        if let Some(m) = mapper.as_mut() {
                            let effects = m.exited(record.ts);
                            replay.take(effects);
                        }
                    }
                    _ => {}
                }
            }
            "out" => {
                if record.line.contains("\"ui_invalidate\"")
                    || record.line.contains("\"ui_status\"")
                {
                    replay.ui_lines += 1;
                }
                let line = with_our_ids(&record.line, &our_ids);
                let m = mapper.as_mut().unwrap();
                let effects = m.line(&line, record.ts);
                let written = replay.take(effects);
                replay.auto_writes.extend(written);
            }
            "in" => {
                let recorded: Value = serde_json::from_str(&record.line).unwrap();
                let m = mapper.as_mut().unwrap();
                let written = if recorded["request"]["subtype"] == "initialize" {
                    vec![serde_json::from_str(&m.initialize()).unwrap()]
                } else if let Some(input) = host_input(&recorded, &replay.state, n) {
                    let effects = m.input(input);
                    replay.take(effects)
                } else {
                    Vec::new()
                };
                learn_ids(&recorded, &written, &mut our_ids);
                for w in written {
                    replay.writes.push((recorded.clone(), w));
                }
            }
            _ => {}
        }
    }
    replay
}

fn steps(replay: &Replay) -> Vec<(&Item, &feresa_protocol::ToolStep)> {
    replay
        .items()
        .iter()
        .filter_map(|i| match &i.body {
            ItemBody::ToolStep(s) => Some((i, s)),
            _ => None,
        })
        .collect()
}

fn texts(replay: &Replay) -> Vec<String> {
    replay
        .items()
        .iter()
        .filter_map(|i| match &i.body {
            ItemBody::AssistantText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// Ids differ between runs and are not what is being compared.
fn without_ids(mut v: Value) -> Value {
    fn strip(v: &mut Value) {
        match v {
            Value::Object(map) => {
                map.remove("request_id");
                map.remove("uuid");
                map.remove("decisionClassification");
                map.values_mut().for_each(strip);
            }
            Value::Array(list) => list.iter_mut().for_each(strip),
            _ => {}
        }
    }
    strip(&mut v);
    v
}

#[test]
fn replaying_every_fixture_never_panics_and_never_leaves_a_turn_open() {
    for name in all_fixtures() {
        let replay = replay_fixture(&name);
        assert!(
            replay.apply_errors.is_empty(),
            "{name}: {:?}",
            replay.apply_errors
        );
        let mut open: Option<String> = None;
        for event in &replay.events {
            match event {
                ThreadEvent::TurnStarted { turn_id } => {
                    assert!(open.is_none(), "{name}: a turn started inside another");
                    open = Some(turn_id.0.clone());
                }
                ThreadEvent::TurnEnded { turn_id, .. } => {
                    assert_eq!(open.as_deref(), Some(turn_id.0.as_str()), "{name}");
                    open = None;
                }
                ThreadEvent::Status { status } => assert!(
                    !matches!(
                        status,
                        ThreadStatus::Starting | ThreadStatus::Resuming | ThreadStatus::Failed
                    ),
                    "{name}: the driver emitted {status:?}"
                ),
                _ => {}
            }
        }
        assert!(open.is_none(), "{name}: turn {open:?} was left open");
        for item in replay.items() {
            if let ItemBody::AssistantText { streaming, .. }
            | ItemBody::Thinking { streaming, .. } = &item.body
            {
                assert!(!streaming, "{name}: {} is still streaming", item.id.0);
            }
            if let ItemBody::ToolStep(step) = &item.body {
                assert!(
                    !matches!(step.status, StepStatus::Pending | StepStatus::Running),
                    "{name}: {} is still {:?}",
                    item.id.0,
                    step.status
                );
            }
        }
        let ids: HashSet<&str> = replay.items().iter().map(|i| i.id.0.as_str()).collect();
        assert_eq!(ids.len(), replay.items().len(), "{name}: item ids repeat");
    }
}

#[test]
fn streamed_text_becomes_assistant_text_growing_by_text_delta() {
    let replay = replay_fixture("text-turn.jsonl");
    let deltas = replay
        .events
        .iter()
        .filter(|e| {
            matches!(
                e,
                ThreadEvent::TextDelta {
                    field: DeltaField::Text,
                    ..
                }
            )
        })
        .count();
    assert!(deltas >= 20, "only {deltas} text deltas");
    let texts = texts(&replay);
    assert_eq!(texts.len(), 1);
    assert!(texts[0].starts_with("A lighthouse keeper"), "{}", texts[0]);
    let result = records("text-turn.jsonl")
        .into_iter()
        .filter(|r| r.dir == "out" && r.line.contains("\"type\":\"result\""))
        .map(|r| serde_json::from_str::<Value>(&r.line).unwrap())
        .next()
        .unwrap();
    assert_eq!(texts[0], result["result"].as_str().unwrap());
    assert_eq!(replay.turn_ends(), [TurnOutcome::Completed]);
    assert_eq!(
        replay.statuses(),
        [ThreadStatus::Running, ThreadStatus::Idle]
    );
    assert_eq!(replay.sessions.len(), 1);
}

#[test]
fn streamed_thinking_becomes_a_thinking_item() {
    let replay = replay_fixture("thinking-summarized.jsonl");
    let thinking: Vec<&str> = replay
        .items()
        .iter()
        .filter_map(|i| match &i.body {
            ItemBody::Thinking { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(thinking.len(), 1);
    assert!(thinking[0].starts_with("I'm checking whether 97 is prime"));
    let first_text = replay
        .items()
        .iter()
        .position(|i| matches!(i.body, ItemBody::AssistantText { .. }))
        .unwrap();
    let first_thinking = replay
        .items()
        .iter()
        .position(|i| matches!(i.body, ItemBody::Thinking { .. }))
        .unwrap();
    assert!(first_thinking < first_text);
    assert!(texts(&replay)[0].starts_with("Yes."));

    // Without a summary there is no thinking text, and no empty item for it.
    let replay = replay_fixture("thinking.jsonl");
    assert!(
        !replay
            .items()
            .iter()
            .any(|i| matches!(&i.body, ItemBody::Thinking { text, .. } if text.is_empty()))
    );
}

#[test]
fn tool_calls_become_tool_steps_that_follow_the_tool() {
    let replay = replay_fixture("permission.jsonl");
    let tool_steps = steps(&replay);
    let (probe_item, probe) = tool_steps[0];
    assert_eq!(probe_item.id.0, "toolu_01JdHjd51pMLob8cQtfaqvf4");
    assert_eq!(probe.kind, ToolKind::Command);
    assert_eq!(probe.title, "Print the probe string");
    assert_eq!(probe.detail.as_deref(), Some("echo feresa-probe"));
    assert_eq!(probe.status, StepStatus::Done);
    assert_eq!(
        probe.result,
        Some(ToolResult::Command {
            output: "feresa-probe".into(),
            exit_code: None,
            truncated: false
        })
    );
    let (_, denied) = tool_steps[2];
    assert_eq!(denied.status, StepStatus::Denied);
    assert!(matches!(
        &denied.result,
        Some(ToolResult::Error { message }) if message.contains("declined")
    ));

    let replay = replay_fixture("edit-diff.jsonl");
    let tool_steps = steps(&replay);
    let (_, write) = tool_steps[0];
    assert_eq!(write.kind, ToolKind::Write);
    assert_eq!(write.title, "edit-demo.txt");
    assert_eq!(write.status, StepStatus::Done);
    let Some(ToolResult::Diff { files }) = &write.result else {
        panic!("{:?}", write.result)
    };
    assert_eq!(files[0].change, FileChange::Added);
    assert_eq!((files[0].added, files[0].removed), (2, 0));
    assert_eq!(files[0].hunks[0].lines.len(), 2);
    assert!(files[0].path.ends_with("edit-demo.txt"));

    let (_, edit) = tool_steps[1];
    assert_eq!(edit.kind, ToolKind::Edit);
    let Some(ToolResult::Diff { files }) = &edit.result else {
        panic!("{:?}", edit.result)
    };
    assert_eq!(files[0].change, FileChange::Modified);
    assert_eq!((files[0].added, files[0].removed), (1, 1));
    let hunk = &files[0].hunks[0];
    assert_eq!(
        (
            hunk.old_start,
            hunk.old_lines,
            hunk.new_start,
            hunk.new_lines
        ),
        (1, 2, 1, 2)
    );
    let lines: Vec<(LineKind, &str)> = hunk
        .lines
        .iter()
        .map(|l| (l.kind, l.text.as_str()))
        .collect();
    assert_eq!(
        lines,
        [
            (LineKind::Context, "name = feresa"),
            (LineKind::Del, "colour = red"),
            (LineKind::Add, "colour = blue"),
        ]
    );

    let replay = replay_fixture("plan-exit.jsonl");
    let read = steps(&replay)
        .into_iter()
        .find(|(_, s)| s.kind == ToolKind::Read)
        .unwrap()
        .1;
    assert_eq!(
        read.result,
        Some(ToolResult::Text {
            text: "hi".into(),
            truncated: false
        })
    );
}

#[test]
fn a_permission_request_becomes_an_approval_answered_by_input() {
    let replay = replay_fixture("permission.jsonl");
    let approvals: Vec<(&Item, &feresa_protocol::Approval)> = replay
        .items()
        .iter()
        .filter_map(|i| match &i.body {
            ItemBody::Approval(a) => Some((i, a)),
            _ => None,
        })
        .collect();
    let states: Vec<Decision> = approvals.iter().map(|(_, a)| a.state).collect();
    assert_eq!(
        states,
        [
            Decision::Allowed,
            Decision::Denied,
            Decision::AllowedForSession,
            Decision::Denied
        ]
    );
    let (_, first) = approvals[0];
    assert_eq!(first.kind, ToolKind::Command);
    assert_eq!(
        first.tool_item_id,
        Some(ItemId("toolu_01TRNyZTgJPhJSBLuBrj3HkG".into()))
    );
    assert!(first.can_allow_for_session);
    assert_eq!(
        replay
            .statuses()
            .iter()
            .filter(|s| **s == ThreadStatus::NeedsApproval)
            .count(),
        4
    );

    // The session rule goes back with `session` in place of the project's settings file.
    let replay = replay_fixture("always.jsonl");
    let (_, answer) = replay
        .writes
        .iter()
        .find(|(recorded, _)| recorded["type"] == "control_response")
        .unwrap();
    let permissions = answer["response"]["response"]["updatedPermissions"]
        .as_array()
        .unwrap();
    assert!(!permissions.is_empty());
    assert!(permissions.iter().all(|p| p["destination"] == "session"));
}

#[test]
fn an_approval_answer_the_driver_cannot_match_is_never_an_allow() {
    let mut mapper = Mapper::new(&ThreadStart::default(), "t");
    for record in records("permission.jsonl") {
        if record.dir == "out" {
            mapper.line(&record.line, record.ts);
        }
        if record.line.contains("can_use_tool") {
            break;
        }
    }
    let wrote_allow = |effects: Vec<Effect>| {
        effects
            .iter()
            .any(|e| matches!(e, Effect::Write(l) if l.contains("\"allow\"")))
    };
    let unknown = mapper.input(Input::Approval {
        item_id: ItemId("no-such-approval".into()),
        decision: Decision::Allowed,
    });
    assert!(!wrote_allow(unknown));
    // A decision that is no decision denies the request it names.
    let pending = mapper.awaiting_answer();
    assert_eq!(pending.len(), 1);
    let effects = mapper.input(Input::Approval {
        item_id: pending[0].clone(),
        decision: Decision::Pending,
    });
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::Write(l) if l.contains("\"deny\"")))
    );
}

#[test]
fn ask_user_question_becomes_a_question_answered_by_input() {
    let replay = replay_fixture("ask.jsonl");
    let question = replay
        .items()
        .iter()
        .find_map(|i| match &i.body {
            ItemBody::Question(q) => Some(q),
            _ => None,
        })
        .unwrap();
    assert_eq!(question.prompts.len(), 1);
    assert_eq!(question.prompts[0].header, "Colour");
    assert_eq!(question.prompts[0].options.len(), 2);
    assert!(!question.prompts[0].multi_select);
    assert_eq!(question.answers, Some(vec![vec!["Red".to_string()]]));
    assert_eq!(question.state, Decision::Allowed);
    assert!(replay.statuses().contains(&ThreadStatus::NeedsAnswer));
    assert!(steps(&replay).is_empty());
}

#[test]
fn exit_plan_mode_becomes_a_plan_proposal() {
    let replay = replay_fixture("plan-exit.jsonl");
    let plans: Vec<(&String, Decision)> = replay
        .items()
        .iter()
        .filter_map(|i| match &i.body {
            ItemBody::PlanProposal { markdown, state } => Some((markdown, *state)),
            _ => None,
        })
        .collect();
    assert_eq!(plans.len(), 1);
    assert!(plans[0].0.starts_with("# Plan: create plan-demo.txt"));
    assert_eq!(plans[0].1, Decision::Allowed);

    let replay = replay_fixture("modes.jsonl");
    let state = replay
        .items()
        .iter()
        .find_map(|i| match &i.body {
            ItemBody::PlanProposal { state, .. } => Some(*state),
            _ => None,
        })
        .unwrap();
    assert_eq!(state, Decision::Denied);
}

#[test]
fn todo_updates_become_one_upserted_todo_item() {
    let replay = replay_fixture("todo.jsonl");
    let todos: Vec<&Item> = replay
        .items()
        .iter()
        .filter(|i| matches!(i.body, ItemBody::Todo { .. }))
        .collect();
    assert_eq!(todos.len(), 1);
    let ItemBody::Todo { entries } = &todos[0].body else {
        unreachable!()
    };
    let entries: Vec<(&str, TodoStatus)> = entries
        .iter()
        .map(|e| (e.text.as_str(), e.status))
        .collect();
    assert_eq!(
        entries,
        [
            ("alpha", TodoStatus::InProgress),
            ("beta", TodoStatus::Pending)
        ]
    );
    let upserts = replay
        .events
        .iter()
        .filter(|e| matches!(e, ThreadEvent::Upsert { item } if item.id == todos[0].id))
        .count();
    assert_eq!(upserts, 3);
    assert!(
        steps(&replay)
            .iter()
            .all(|(_, s)| !s.title.starts_with("Task"))
    );
}

#[test]
fn a_subagent_run_becomes_a_subagent_item_with_children() {
    let replay = replay_fixture("subagent.jsonl");
    let (agent_item, label, status, summary) = replay
        .items()
        .iter()
        .find_map(|i| match &i.body {
            ItemBody::Subagent {
                label,
                status,
                summary,
                ..
            } => Some((i, label, *status, summary)),
            _ => None,
        })
        .unwrap();
    assert_eq!(agent_item.id.0, "toolu_01B1n43aqouCTszNmbCFXgVo");
    assert_eq!(label, "Haiku ping subagent");
    assert_eq!(status, StepStatus::Done);
    assert_eq!(summary.as_deref(), Some("pong"));
    let children: Vec<&Item> = replay
        .items()
        .iter()
        .filter(|i| i.parent_id.as_ref() == Some(&agent_item.id))
        .collect();
    assert!(children.iter().any(|c| matches!(
        &c.body,
        ItemBody::ToolStep(s) if s.kind == ToolKind::Search && s.status == StepStatus::Done
    )));
    assert!(
        children
            .iter()
            .any(|c| matches!(&c.body, ItemBody::AssistantText { text, .. } if text == "pong"))
    );
    assert_eq!(
        texts(&replay).last().unwrap(),
        "The subagent replied: **pong**"
    );
}

#[test]
fn permission_check_lines_make_no_item() {
    let replay = replay_fixture("auto-check.jsonl");
    assert!(replay.apply_errors.is_empty(), "{:?}", replay.apply_errors);
    let others: Vec<&Item> = replay
        .items()
        .iter()
        .filter(|i| matches!(i.body, ItemBody::Other { .. }))
        .collect();
    assert!(others.is_empty(), "{others:?}");
    let (_, step) = steps(&replay)[0];
    assert_eq!(step.status, StepStatus::Done);
    assert_eq!(texts(&replay), ["There are two files."]);
}

#[test]
fn tool_progress_makes_no_item() {
    let mut mapper = Mapper::new(&ThreadStart::default(), "t");
    let mut replay = Replay::default();
    let call = json!({"type": "assistant", "message": {"id": "m1", "content": [
        {"type": "tool_use", "id": "toolu_1", "name": "Bash", "input": {"command": "cargo build"}},
    ]}});
    let progress = |n: u32, parent: &str, seconds: u32| json!({"type": "tool_progress", "tool_name": "Bash", "tool_use_id": format!("{parent}-heartbeat-{n}"), "parent_tool_use_id": parent, "elapsed_time_seconds": seconds, "heartbeat": true, "session_id": "s", "uuid": "u"});
    let effects = mapper.line(&call.to_string(), 5);
    replay.take(effects);
    let elapsed = |replay: &Replay| steps(replay)[0].1.elapsed_s;
    assert_eq!(elapsed(&replay), None);
    for (line, expected) in [
        (progress(0, "toolu_1", 30), Some(30)),
        (progress(1, "toolu_1", 65), Some(65)),
        (progress(0, "toolu_gone", 90), Some(65)),
    ] {
        let effects = mapper.line(&line.to_string(), 6);
        replay.take(effects);
        assert_eq!(elapsed(&replay), expected);
    }
    assert!(replay.apply_errors.is_empty(), "{:?}", replay.apply_errors);
    assert_eq!(replay.items().len(), 1, "{:?}", replay.items());
}

/// Lines Feresa does not know are not for the chat; the core log names their kind.
#[test]
fn an_unknown_line_makes_no_item() {
    let mut mapper = Mapper::new(&ThreadStart::default(), "t");
    let mut replay = Replay::default();
    let unknown = json!({
        "type": "brand_new_kind",
        "account": {"email": "someone@example.com", "organization": "Someone's Organization"},
    });
    for line in [
        unknown.to_string(),
        r#"{"type":"system","subtype":"brand_new_subtype","detail":{"n":1}}"#.into(),
        r#"{"type":"system","subtype":"dev_intent","kind":"ios_app","trigger":"project_scan","session_id":"s","uuid":"u"}"#.into(),
        r#"{"type":"system","subtype":"vcs_state_changed","branch":"main","cwd":"D:\work","kind":"push"}"#.into(),
    ] {
        let effects = mapper.line(&line, 5);
        replay.take(effects);
    }
    for bad in [
        "not json at all",
        "",
        "[1,2,3]",
        r#"{"no_type":true}"#,
        r#"{"type":"assistant"}"#,
        r#"{"type":"stream_event","event":{"type":"content_block_delta"}}"#,
    ] {
        let effects = mapper.line(bad, 6);
        assert!(effects.is_empty(), "{bad} gave {effects:?}");
    }
    assert!(replay.items().is_empty(), "{:?}", replay.items());
}

#[test]
fn an_unknown_block_makes_no_item_and_keeps_its_place() {
    let mut mapper = Mapper::new(&ThreadStart::default(), "t");
    let mut replay = Replay::default();
    let assistant = r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"server_tool_use","id":"srv_1","name":"web_search"}]}}"#;
    let text = r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"found it"}]}}"#;
    // The user's own image comes back in a user message; that is not news.
    let user = r#"{"type":"user","message":{"content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBOR"}}]}}"#;
    let task = r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"tool_use","id":"toolu_task","name":"Agent","input":{"description":"Look around","prompt":"look"}}]}}"#;
    let inner_unknown = r#"{"type":"assistant","parent_tool_use_id":"toolu_task","message":{"id":"m3","content":[{"type":"server_tool_use","id":"srv_2"}]}}"#;
    let inner = r#"{"type":"assistant","parent_tool_use_id":"toolu_task","message":{"id":"m3","content":[{"type":"text","text":"looking"}]}}"#;
    for line in [assistant, text, user, task, inner_unknown, inner] {
        let effects = mapper.line(line, 5);
        replay.take(effects);
    }
    assert!(replay.apply_errors.is_empty(), "{:?}", replay.apply_errors);
    assert!(
        !replay
            .items()
            .iter()
            .any(|i| matches!(i.body, ItemBody::Other { .. })),
        "{:?}",
        replay.items()
    );
    assert_eq!(texts(&replay), ["found it", "looking"]);
    let ids: Vec<&str> = replay
        .items()
        .iter()
        .filter(|i| matches!(i.body, ItemBody::AssistantText { .. }))
        .map(|i| i.id.0.as_str())
        .collect();
    assert_eq!(ids, ["m1-1", "m3-1"]);
}

fn subagent(replay: &Replay, id: &str) -> (StepStatus, bool, Option<String>, Option<String>) {
    replay
        .items()
        .iter()
        .find_map(|i| match &i.body {
            ItemBody::Subagent {
                status,
                background,
                latest_step,
                summary,
                ..
            } if i.id.0 == id => Some((*status, *background, latest_step.clone(), summary.clone())),
            _ => None,
        })
        .unwrap()
}

const BACKGROUND_AGENT: &str = "toolu_01BackgroundAgent00000018";

#[test]
fn a_background_agent_step_says_in_background_until_its_notice() {
    let name = "background-agent.jsonl";
    let all = records(name);
    let first_turn = all
        .iter()
        .position(|r| r.line.contains("\"state\":\"completed\""))
        .unwrap();
    let until_turn_end = replay_records(name, all.into_iter().take(first_turn + 1).collect());
    assert_eq!(until_turn_end.turn_ends(), [TurnOutcome::Completed]);
    assert_eq!(until_turn_end.state.meta.background_agents, 1);
    assert_eq!(
        subagent(&until_turn_end, BACKGROUND_AGENT),
        (StepStatus::Running, true, None, None)
    );

    let replay = replay_fixture(name);
    assert!(replay.apply_errors.is_empty(), "{:?}", replay.apply_errors);
    let (status, background, latest_step, summary) = subagent(&replay, BACKGROUND_AGENT);
    assert_eq!(status, StepStatus::Done);
    assert_eq!(replay.state.meta.background_agents, 0);
    assert!(background);
    assert_eq!(latest_step.as_deref(), Some("Finding *"));
    assert_eq!(
        summary.as_deref(),
        Some("Agent \"Map the folders\" finished")
    );
    // Its own steps still land under it after the turn that started it ended.
    assert!(replay.items().iter().any(|i| {
        i.parent_id
            .as_ref()
            .is_some_and(|p| p.0 == BACKGROUND_AGENT)
            && matches!(&i.body, ItemBody::ToolStep(s) if s.status == StepStatus::Done)
    }));
}

#[test]
fn the_task_notification_is_not_shown_as_a_message() {
    let replay = replay_fixture("background-agent.jsonl");
    for item in replay.items() {
        assert!(
            !matches!(
                item.body,
                ItemBody::UserMessage { .. } | ItemBody::Other { .. }
            ),
            "{item:?}"
        );
        assert!(
            !serde_json::to_string(&item.body)
                .unwrap()
                .contains("task-notification"),
            "{item:?}"
        );
    }
    assert_eq!(
        texts(&replay).last().unwrap(),
        "The folders are mapped: src holds the code and docs the notes."
    );
}

#[test]
fn a_background_agent_ends_by_its_system_notice_or_with_claude() {
    let start = |mapper: &mut Mapper, replay: &mut Replay, id: &str| {
        let call = json!({"type": "assistant", "message": {"id": format!("m-{id}"), "content": [
            {"type": "tool_use", "id": id, "name": "Agent", "input": {"description": "Look around", "prompt": "look", "run_in_background": true}},
        ]}});
        let launched = json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": id, "content": [{"type": "text", "text": "Async agent launched successfully.\nagentId: a1"}]},
        ]}});
        let ended = json!({"type": "result", "subtype": "success", "is_error": false});
        for line in [call, launched, ended] {
            let effects = mapper.line(&line.to_string(), 5);
            replay.take(effects);
        }
    };
    let mut mapper = Mapper::new(&ThreadStart::default(), "t");
    let mut replay = Replay::default();
    start(&mut mapper, &mut replay, "toolu_bg1");
    start(&mut mapper, &mut replay, "toolu_bg2");
    let failed = json!({"type": "system", "subtype": "task_notification", "task_id": "a1", "tool_use_id": "toolu_bg1", "status": "failed", "summary": "It could not finish"});
    let effects = mapper.line(&failed.to_string(), 6);
    replay.take(effects);
    assert_eq!(
        subagent(&replay, "toolu_bg1"),
        (
            StepStatus::Failed,
            true,
            None,
            Some("It could not finish".into())
        )
    );
    assert_eq!(subagent(&replay, "toolu_bg2").0, StepStatus::Running);
    assert_eq!(replay.state.meta.background_agents, 1);
    // The process going away takes its background agents with it.
    let effects = mapper.exited(7);
    replay.take(effects);
    assert!(replay.apply_errors.is_empty(), "{:?}", replay.apply_errors);
    assert_eq!(subagent(&replay, "toolu_bg1").0, StepStatus::Failed);
    assert_eq!(subagent(&replay, "toolu_bg2").0, StepStatus::Stopped);
}

fn upserted(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Event(ThreadEvent::Upsert { item }) => Some(item.id.0.clone()),
            _ => None,
        })
        .collect()
}

/// A rebuilt chat must close what was carried past its turn in the order the first run did.
#[test]
fn background_items_close_in_a_fixed_order() {
    let mut mapper = Mapper::new(&ThreadStart::default(), "t");
    let agents: Vec<String> = (0..8).map(|n| format!("toolu_bg{n}")).collect();
    let steps: Vec<String> = (0..8).map(|n| format!("toolu_bg0_s{n}")).collect();
    let mut lines = Vec::new();
    for id in &agents {
        lines.push(json!({"type": "assistant", "message": {"id": format!("m-{id}"), "content": [
            {"type": "tool_use", "id": id, "name": "Agent", "input": {"description": "Look", "prompt": "look", "run_in_background": true}},
        ]}}));
        lines.push(json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": id, "content": "Async agent launched successfully."},
        ]}}));
    }
    for id in &steps {
        lines.push(json!({"type": "assistant", "parent_tool_use_id": "toolu_bg0", "message": {"id": format!("m-{id}"), "content": [
            {"type": "tool_use", "id": id, "name": "Bash", "input": {"command": "sleep 60"}},
        ]}}));
    }
    lines.push(json!({"type": "result", "subtype": "success", "is_error": false}));
    for line in lines {
        mapper.line(&line.to_string(), 5);
    }
    let done = json!({"type": "system", "subtype": "task_notification", "task_id": "a0", "tool_use_id": "toolu_bg0", "status": "completed"});
    let closed = upserted(&mapper.line(&done.to_string(), 6));
    assert_eq!(closed[0], "toolu_bg0");
    assert_eq!(closed[1..], steps);
    assert_eq!(upserted(&mapper.exited(7)), agents[1..]);
}

#[test]
fn a_background_agents_running_step_carries_on_past_the_turn() {
    let mut mapper = Mapper::new(&ThreadStart::default(), "t");
    let mut replay = Replay::default();
    let lines = [
        json!({"type": "assistant", "message": {"id": "m1", "content": [
            {"type": "tool_use", "id": "toolu_bg", "name": "Agent", "input": {"description": "Build it", "prompt": "build", "run_in_background": true}},
        ]}}),
        json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "toolu_bg", "content": "Async agent launched successfully.
        agentId: a1"},
        ]}}),
        json!({"type": "assistant", "parent_tool_use_id": "toolu_bg", "message": {"id": "m2", "content": [
            {"type": "tool_use", "id": "toolu_build", "name": "Bash", "input": {"command": "cargo build"}},
        ]}}),
        json!({"type": "assistant", "message": {"id": "m3", "content": [
            {"type": "tool_use", "id": "toolu_ls", "name": "Bash", "input": {"command": "ls"}},
        ]}}),
        json!({"type": "result", "subtype": "success", "is_error": false}),
    ];
    for line in lines {
        let effects = mapper.line(&line.to_string(), 5);
        replay.take(effects);
    }
    let status = |replay: &Replay, id: &str| {
        steps(replay)
            .iter()
            .find(|(item, _)| item.id.0 == id)
            .map(|(_, step)| step.status)
            .unwrap()
    };
    // The main agent's own step stops with its turn; the background agent's goes on.
    assert_eq!(status(&replay, "toolu_ls"), StepStatus::Stopped);
    assert_eq!(status(&replay, "toolu_build"), StepStatus::Running);
    let progress = json!({"type": "tool_progress", "tool_use_id": "toolu_build-heartbeat-0", "parent_tool_use_id": "toolu_build", "elapsed_time_seconds": 30});
    let built = json!({"type": "user", "parent_tool_use_id": "toolu_bg", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "toolu_build", "content": "Finished"},
    ]}});
    for line in [progress, built] {
        let effects = mapper.line(&line.to_string(), 6);
        replay.take(effects);
    }
    assert!(replay.apply_errors.is_empty(), "{:?}", replay.apply_errors);
    assert_eq!(status(&replay, "toolu_build"), StepStatus::Done);
    let (_, build) = steps(&replay)
        .into_iter()
        .find(|(item, _)| item.id.0 == "toolu_build")
        .unwrap();
    assert_eq!(build.elapsed_s, Some(30));
    assert!(
        matches!(build.result, Some(ToolResult::Command { ref output, .. }) if output == "Finished")
    );
}

/// A background agent's call that waits for the owner, `agent` being the agent that made it.
fn asks_in(agent: &str, call: &str) -> [Value; 2] {
    [
        json!({"type": "assistant", "parent_tool_use_id": agent, "message": {"id": format!("m-{call}"), "content": [
            {"type": "tool_use", "id": call, "name": "Bash", "input": {"command": "deploy"}},
        ]}}),
        json!({"type": "control_request", "request_id": format!("req-{call}"), "request": {
            "subtype": "can_use_tool", "tool_name": "Bash", "input": {"command": "deploy"}, "tool_use_id": call,
        }}),
    ]
}

fn agent_started(id: &str, parent: Option<&str>, background: bool) -> Value {
    json!({"type": "assistant", "parent_tool_use_id": parent, "message": {"id": format!("m-{id}"), "content": [
        {"type": "tool_use", "id": id, "name": "Agent", "input": {"description": "Build it", "prompt": "build", "run_in_background": background}},
    ]}})
}

fn card_states(replay: &Replay) -> Vec<Decision> {
    let card = |item: &Item| match &item.body {
        ItemBody::Approval(card) => Some(card.state),
        _ => None,
    };
    replay.items().iter().filter_map(card).collect()
}

#[test]
fn what_a_background_agent_asks_waits_on_past_the_turn() {
    let result = json!({"type": "result", "subtype": "success", "is_error": false});
    let launched = json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "toolu_bg", "content": "Async agent launched successfully."},
    ]}});
    let set_up = |asking: &str| {
        let mut mapper = Mapper::new(&ThreadStart::default(), "t");
        let mut replay = Replay::default();
        let [call, ask] = asks_in(asking, "toolu_deploy");
        // One of the main agent's own goes with its turn.
        let [own_call, own_ask] = asks_in("", "toolu_own");
        let own_call = {
            let mut line = own_call;
            line["parent_tool_use_id"] = Value::Null;
            line
        };
        let lines = [
            agent_started("toolu_bg", None, true),
            launched.clone(),
            agent_started("toolu_inner", Some("toolu_bg"), false),
            call,
            ask,
            own_call,
            own_ask,
            result.clone(),
            // Another turn of the main agent's comes and goes.
            json!({"type": "assistant", "message": {"id": "m9", "content": [{"type": "text", "text": "Hi"}]}}),
            result.clone(),
        ];
        for line in lines {
            feed(&mut mapper, &mut replay, line, 5);
        }
        assert_eq!(card_states(&replay), [Decision::Pending, Decision::Expired]);
        assert_eq!(replay.statuses().last(), Some(&ThreadStatus::NeedsApproval));
        (mapper, replay)
    };
    for asking in ["toolu_bg", "toolu_inner"] {
        let (mut mapper, mut replay) = set_up(asking);
        let item_id = mapper.awaiting_answer().remove(0);
        let decision = Decision::Allowed;
        let effects = mapper.input(Input::Approval { item_id, decision });
        assert!(
            effects.iter().any(
                |e| matches!(e, Effect::Write(l) if l.contains("req-toolu_deploy") && l.contains("\"allow\""))
            )
        );
        replay.take(effects);
        assert_eq!(card_states(&replay)[0], Decision::Allowed);
        assert_eq!(replay.statuses().last(), Some(&ThreadStatus::Idle));

        // With the agent stopped, or Claude Code gone, nobody waits for an answer any more.
        let (mut mapper, mut replay) = set_up(asking);
        let stopped = json!({"type": "system", "subtype": "task_notification", "task_id": "a1", "tool_use_id": "toolu_bg", "status": "stopped", "summary": ""});
        feed(&mut mapper, &mut replay, stopped, 6);
        assert_eq!(card_states(&replay)[0], Decision::Expired);
        assert!(mapper.awaiting_answer().is_empty());
        assert_eq!(replay.statuses().last(), Some(&ThreadStatus::Idle));
        assert!(
            steps(&replay)
                .iter()
                .all(|(_, step)| step.status == StepStatus::Stopped)
        );

        let (mut mapper, mut replay) = set_up(asking);
        replay.take(mapper.exited(6));
        assert_eq!(card_states(&replay)[0], Decision::Expired);
        assert!(mapper.awaiting_answer().is_empty());
    }
}

/// Woken by a message, it works under that call, and only its task says that it runs.
#[test]
fn what_a_woken_agent_asks_waits_on_past_the_turn() {
    let live = |tasks: Value| json!({"type": "system", "subtype": "background_tasks_changed", "tasks": tasks});
    let running = json!([{"task_id": "a1", "task_type": "local_agent", "description": "Build it"}]);
    let sent = json!({"type": "assistant", "message": {"id": "m1", "content": [
        {"type": "tool_use", "id": "toolu_send", "name": "SendMessage", "input": {"to": "a1", "message": "Go on"}},
    ]}});
    let taken = json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "toolu_send", "content": "Resumed."},
    ]}});
    let [call, mut ask] = asks_in("toolu_send", "toolu_deploy");
    ask["request"]["agent_id"] = "a1".into();
    let stopped = json!({"type": "result", "subtype": "error_during_execution", "is_error": true, "terminal_reason": "aborted_streaming"});
    let completed = json!({"type": "result", "subtype": "success", "is_error": false});
    for result in [completed, stopped] {
        let mut mapper = Mapper::new(&ThreadStart::default(), "t");
        let mut replay = Replay::default();
        let lines = [&sent, &live(running.clone()), &taken, &call, &ask, &result];
        for line in lines {
            feed(&mut mapper, &mut replay, line.clone(), 5);
        }
        assert_eq!(card_states(&replay), [Decision::Pending]);
        assert_eq!(replay.statuses().last(), Some(&ThreadStatus::NeedsApproval));
        feed(&mut mapper, &mut replay, live(json!([])), 6);
        assert_eq!(card_states(&replay), [Decision::Expired]);
        assert_eq!(replay.statuses().last(), Some(&ThreadStatus::Idle));
        let (_, deploy) = *steps(&replay).last().unwrap();
        assert_eq!(deploy.status, StepStatus::Stopped);
    }
}

#[test]
fn a_background_agents_question_from_a_later_turn_still_names_its_step() {
    let mut mapper = Mapper::new(&ThreadStart::default(), "t");
    let mut replay = Replay::default();
    let [call, ask] = asks_in("toolu_bg", "toolu_deploy");
    let result = json!({"type": "result", "subtype": "success", "is_error": false});
    let launched = json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "toolu_bg", "content": "Async agent launched successfully."},
    ]}});
    let started = agent_started("toolu_bg", None, true);
    for line in [started, launched, call, result.clone(), ask, result] {
        feed(&mut mapper, &mut replay, line, 5);
    }
    assert_eq!(card_states(&replay), [Decision::Pending]);
    let named = replay.items().iter().find_map(|item| match &item.body {
        ItemBody::Approval(card) => card.tool_item_id.clone(),
        _ => None,
    });
    assert_eq!(named, Some(ItemId("toolu_deploy".into())));
}

fn task<'a>(replay: &'a Replay, name: &str) -> &'a BackgroundTask {
    replay
        .state
        .meta
        .background_tasks
        .iter()
        .find(|t| t.name == name)
        .unwrap_or_else(|| panic!("no task {name}: {:?}", replay.state.meta.background_tasks))
}

fn feed(mapper: &mut Mapper, replay: &mut Replay, line: Value, at_ms: i64) {
    let effects = mapper.line(&line.to_string(), at_ms);
    replay.take(effects);
}

#[test]
fn a_turns_end_tells_which_wake_ups_are_set() {
    let mut mapper = Mapper::new(&ThreadStart::default(), "t");
    let mut replay = Replay::default();
    let stop = |crons: Value| {
        json!({"type": "control_request", "request_id": "r1", "request": {
            "subtype": "hook_callback", "callback_id": "turn-stop",
            "input": {"hook_event_name": "Stop", "background_tasks": [], "session_crons": crons},
        }})
    };
    let hourly = json!({"id": "c1", "schedule": "7 * * * *", "recurring": true,
        "prompt": "say two\nand more", "next_fire_at": 1_798_885_818_776.383_3});
    let once = json!({"id": "a3", "schedule": "48 17 * * *", "recurring": false,
        "prompt": "say three", "loop": true, "next_fire_at": 1_798_883_280_000_i64});
    let effects = mapper.line(&stop(json!([hourly, once])).to_string(), 1);
    let answered = |it: &Effect| matches!(it, Effect::Write(line) if line.contains("\"r1\""));
    assert!(
        effects.iter().any(answered),
        "Claude Code waits for an answer"
    );
    replay.take(effects);
    let set = &replay.state.meta.wake_ups;
    let set: Vec<_> = set
        .iter()
        .map(|it| (it.prompt.as_str(), it.at_ms, it.repeats))
        .collect();
    assert_eq!(
        set,
        [
            ("say three", 1_798_883_280_000, false),
            ("say two", 1_798_885_818_776, true)
        ]
    );

    let deletes = json!({"type": "assistant", "parent_tool_use_id": null, "message": {"id": "m1",
        "role": "assistant", "content": [
            {"type": "tool_use", "id": "d1", "name": "CronDelete", "input": {"id": "c1"}}]}});
    let deleted = json!({"type": "user", "parent_tool_use_id": null, "message": {"role": "user",
        "content": [{"type": "tool_result", "tool_use_id": "d1", "content": "Cancelled"}]}});
    feed(&mut mapper, &mut replay, deletes, 2);
    feed(&mut mapper, &mut replay, deleted, 3);
    let left: Vec<_> = replay.state.meta.wake_ups.iter().map(|it| &it.id).collect();
    assert_eq!(left, ["a3"]);

    let sets = json!({"type": "assistant", "parent_tool_use_id": null, "message": {"id": "m2",
        "role": "assistant", "content": [{"type": "tool_use", "id": "d2", "name": "CronCreate",
            "input": {"cron": "7 * * * *", "prompt": "say two", "recurring": true}}]}});
    let set = json!({"type": "user", "parent_tool_use_id": null, "message": {"role": "user",
        "content": [{"type": "tool_result", "tool_use_id": "d2", "content": "Scheduled"}]},
        "tool_use_result": {"id": "b2", "recurring": true, "durable": false,
            "nextFireAt": 1_798_885_818_776.383_3}});
    feed(&mut mapper, &mut replay, sets, 4);
    feed(&mut mapper, &mut replay, set, 5);
    let left = &replay.state.meta.wake_ups;
    let left: Vec<_> = left.iter().map(|it| (it.id.as_str(), it.repeats)).collect();
    assert_eq!(left, [("a3", false), ("b2", true)]);

    feed(&mut mapper, &mut replay, stop(json!([])), 6);
    assert!(replay.state.meta.wake_ups.is_empty());
}

/// A real run: a background command, a monitor and a background agent that starts a
/// background command of its own and runs one in the foreground.
#[test]
fn background_tasks_follow_claude_codes_live_set() {
    let name = "background-tasks.jsonl";
    let all = records(name);
    let first_turn = all
        .iter()
        .position(|r| r.dir == "out" && r.line.contains("\"type\":\"result\""))
        .unwrap();
    let started = replay_records(name, all.into_iter().take(first_turn + 1).collect());
    assert_eq!(started.state.meta.background_tasks.len(), 4);
    let nap = task(&started, "Nap twenty seconds");
    assert_eq!(
        (nap.kind, nap.detail.as_deref(), nap.by_subagent),
        (TaskKind::Command, Some("sleep 20"), false)
    );
    assert_eq!(nap.started_ms, 1_797_760_190_108);
    let tick = task(&started, "Tick three times");
    // Claude Code runs a monitor as a shell task; the tool call says which it is.
    assert_eq!(
        (tick.kind, tick.detail.as_deref()),
        (
            TaskKind::Monitor,
            Some("for i in 1 2 3; do echo tick $i; sleep 4; done")
        )
    );
    let agent = task(&started, "Nap then report");
    assert_eq!(
        (agent.kind, agent.detail.as_deref(), agent.by_subagent),
        (TaskKind::Agent, Some("general-purpose"), false)
    );
    assert_eq!(
        agent.item_id.as_ref().map(|id| id.0.as_str()),
        Some("toolu_01YHVLSvbpoAqBfMLFJqvSbG")
    );
    let agents_nap = task(&started, "Agent nap");
    assert_eq!(
        (agents_nap.kind, agents_nap.by_subagent),
        (TaskKind::Command, true)
    );
    assert!(
        started
            .state
            .meta
            .background_tasks
            .iter()
            .all(|t| t.ended.is_none())
    );
    assert_eq!(started.state.meta.background_agents, 1);

    let replay = replay_fixture(name);
    assert!(replay.apply_errors.is_empty(), "{:?}", replay.apply_errors);
    let tasks = &replay.state.meta.background_tasks;
    // An ended task stays a few seconds; the first to end, ten seconds before the last, has gone.
    // The sub-agent's foreground command never was in the list.
    let names: Vec<&str> = tasks.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        ["Nap twenty seconds", "Tick three times", "Nap then report"]
    );
    assert!(
        tasks
            .iter()
            .all(|t| t.ended.map(|e| e.outcome) == Some(TaskOutcome::Done)),
        "{tasks:?}"
    );
    assert_eq!(
        task(&replay, "Nap twenty seconds").ended.unwrap().at_ms,
        1_797_760_210_189
    );
    assert_eq!(replay.state.meta.background_agents, 0);
}

#[test]
fn a_command_without_a_name_goes_by_its_code_and_says_so() {
    let mut mapper = Mapper::new(&ThreadStart::default(), "t");
    let mut replay = Replay::default();
    let code = "npm run dev";
    for line in [
        json!({"type": "assistant", "message": {"id": "m1", "content": [
            {"type": "tool_use", "id": "toolu_dev", "name": "Bash", "input": {"command": code, "run_in_background": true}},
        ]}}),
        json!({"type": "system", "subtype": "task_started", "task_id": "b1", "task_type": "local_bash", "tool_use_id": "toolu_dev", "description": code}),
        json!({"type": "system", "subtype": "background_tasks_changed", "tasks": [
            {"task_id": "b1", "task_type": "local_bash", "description": code},
        ]}),
    ] {
        feed(&mut mapper, &mut replay, line, 1_000);
    }
    assert_eq!(task(&replay, code).detail.as_deref(), Some(code));
}

#[test]
fn background_tasks_leave_out_housekeeping_and_say_how_they_ended() {
    let mut mapper = Mapper::new(&ThreadStart::default(), "t");
    let mut replay = Replay::default();
    let live = |tasks: Value| json!({"type": "system", "subtype": "background_tasks_changed", "tasks": tasks});
    let agent = json!({"task_id": "a1", "task_type": "local_agent", "subagent_type": "Explore", "description": "Map the code"});
    let build = json!({"task_id": "b1", "task_type": "local_bash", "description": "cargo build"});
    let watcher = json!({"task_id": "w1", "task_type": "local_bash", "description": "Watch the files", "ambient": true});
    feed(
        &mut mapper,
        &mut replay,
        live(json!([agent, build, watcher])),
        1_000,
    );
    let ids: Vec<&str> = replay
        .state
        .meta
        .background_tasks
        .iter()
        .map(|t| t.id.as_str())
        .collect();
    assert_eq!(ids, ["a1", "b1"]);
    assert_eq!(replay.state.meta.background_agents, 1);

    let failed = json!({"type": "system", "subtype": "task_updated", "task_id": "b1", "patch": {"status": "failed", "end_time": 2_000}});
    feed(&mut mapper, &mut replay, failed, 2_000);
    feed(&mut mapper, &mut replay, live(json!([agent])), 2_000);
    assert_eq!(
        task(&replay, "cargo build").ended,
        Some(TaskEnd {
            outcome: TaskOutcome::Failed,
            at_ms: 2_000
        })
    );

    let stopped = json!({"type": "system", "subtype": "task_notification", "task_id": "a1", "status": "stopped", "summary": "Stopped"});
    feed(&mut mapper, &mut replay, stopped, 3_000);
    feed(&mut mapper, &mut replay, live(json!([])), 3_000);
    assert_eq!(
        task(&replay, "Map the code").ended.map(|e| e.outcome),
        Some(TaskOutcome::Stopped)
    );
    assert_eq!(replay.state.meta.background_agents, 0);

    // An agent picked up again by a message is back, on a new clock, and counts as working.
    feed(&mut mapper, &mut replay, live(json!([agent])), 5_000);
    let resumed = task(&replay, "Map the code");
    assert_eq!((resumed.ended, resumed.started_ms), (None, 5_000));
    assert_eq!(replay.state.meta.background_agents, 1);

    // What the process ended with it is left for the core to see, which ends it in the list.
    let effects = mapper.exited(6_000);
    replay.take(effects);
    assert_eq!(task(&replay, "Map the code").ended, None);

    // A new process starts from nothing: Claude Code sends no live set at start.
    let mut mapper = Mapper::new(&ThreadStart::default(), "t2");
    let init = json!({"type": "system", "subtype": "init", "session_id": "s"});
    feed(&mut mapper, &mut replay, init, 7_000);
    assert!(replay.state.meta.background_tasks.is_empty());
}

/// The lines of a real run, cut to what matters: a sub-agent that starts a command in the
/// background and ends its turn is out of the live set until the command wakes it.
#[test]
fn an_agent_waiting_for_its_own_command_still_counts_as_running() {
    let mut mapper = Mapper::new(&ThreadStart::default(), "t");
    let mut replay = Replay::default();
    let live = |tasks: Value, waiting: Value| json!({"type": "system", "subtype": "background_tasks_changed", "tasks": tasks, "waiting_task_ids": waiting});
    let status = |id: &str, status: &str| json!({"type": "system", "subtype": "task_updated", "task_id": id, "patch": {"status": status}});
    let agent = json!({"task_id": "a1", "task_type": "local_agent", "subagent_type": "general-purpose", "description": "Wait for the nap"});
    let nap = json!({"task_id": "b1", "task_type": "local_bash", "description": "Agent nap", "parent_task_id": "a1"});
    let running = |replay: &Replay| {
        (
            replay.state.meta.background_agents,
            task(replay, "Wait for the nap").ended.map(|e| e.outcome),
        )
    };
    for (line, at_ms) in [
        (live(json!([agent, nap]), json!([])), 1_000),
        (status("a1", "completed"), 2_000),
        (live(json!([nap]), json!(["a1"])), 2_000),
        (status("b1", "completed"), 20_000),
        (live(json!([]), json!(["a1"])), 20_000),
        (live(json!([agent]), json!([])), 20_010),
    ] {
        feed(&mut mapper, &mut replay, line, at_ms);
        assert_eq!(running(&replay), (1, None), "at {at_ms}");
    }
    assert_eq!(task(&replay, "Wait for the nap").started_ms, 1_000);

    feed(&mut mapper, &mut replay, status("a1", "completed"), 21_000);
    feed(&mut mapper, &mut replay, live(json!([]), json!([])), 21_000);
    assert_eq!(running(&replay), (0, Some(TaskOutcome::Done)));
}

/// Claude Code wakes by itself when something in the background reports, and sends no
/// `command_lifecycle` for the turn it then takes.
#[test]
fn a_turn_claude_starts_by_itself_runs_until_its_result() {
    let name = "background-tasks.jsonl";
    let all = records(name);
    let after = |needle: &str, from: usize| {
        from + 1
            + all[from..]
                .iter()
                .position(|r| r.dir == "out" && r.line.contains(needle))
                .unwrap()
    };
    let replay_to =
        |end: usize| replay_records(name, records(name).into_iter().take(end).collect());

    let first_end = after("\"type\":\"result\"", 0);
    assert_eq!(replay_to(first_end).state.status, ThreadStatus::Idle);

    let woken = after("\"subtype\":\"init\"", first_end);
    assert_eq!(replay_to(woken).state.status, ThreadStatus::Running);

    let second_end = after("\"type\":\"result\"", woken);
    let ended = replay_to(second_end);
    assert_eq!(ended.state.status, ThreadStatus::Idle);
    assert_eq!(
        ended.turn_ends(),
        [TurnOutcome::Completed, TurnOutcome::Completed]
    );
    let answer = ended
        .items()
        .iter()
        .rfind(|i| matches!(i.body, ItemBody::AssistantText { .. }))
        .unwrap();
    assert!(answer.turn_id.is_some(), "{answer:?}");
}

/// A real run with the driver's `initialize`: a background agent of a minute and one of twenty
/// seconds, a background command, and a foreground command that Stop ends; then a stop for the
/// long agent alone, then one for the command.
#[test]
fn stop_ends_only_the_running_command_and_stop_task_one_task() {
    let name = "stop-task.jsonl";
    let all = records(name);
    let at = |dir: &str, needle: &str, from: usize| {
        from + all[from..]
            .iter()
            .position(|r| r.dir == dir && r.line.contains(needle))
            .unwrap()
    };
    let replay_to =
        |last: usize| replay_records(name, records(name).into_iter().take(last + 1).collect());
    let step = |replay: &Replay, id: &str| match &replay
        .items()
        .iter()
        .find(|i| i.id.0 == id)
        .unwrap()
        .body
    {
        ItemBody::ToolStep(step) => step.status,
        ItemBody::Subagent { status, .. } => *status,
        other => panic!("{id} is {other:?}"),
    };
    let ended = |replay: &Replay, name: &str| task(replay, name).ended.map(|e| e.outcome);
    let (long, short, foreground) = (
        "toolu_01Ks3mFpYaoYZCcaEcPtCMTQ",
        "toolu_0111hRfMH55TDtkUzwhNWdXK",
        "toolu_0168jRvNpVpukXxX3tYwkW9x",
    );

    let interrupt = at("in", "\"interrupt\"", 0);
    let stopped = replay_to(at("out", "\"type\":\"result\"", interrupt));
    assert_eq!(stopped.turn_ends(), [TurnOutcome::Stopped]);
    // Claude Code answers the stopped call with an error result.
    assert_eq!(step(&stopped, foreground), StepStatus::Failed);
    for name in ["Long nap", "Short nap", "Background nap"] {
        assert_eq!(ended(&stopped, name), None, "{name}");
    }
    assert_eq!(step(&stopped, long), StepStatus::Running);
    assert_eq!(stopped.state.meta.background_agents, 2);

    let stop_long = at("in", "\"stop_task\"", 0);
    let one_stopped = replay_to(at("out", "\"control_response\"", stop_long));
    // The short agent finished by itself after the Stop, and its notice started a turn.
    assert_eq!(ended(&one_stopped, "Short nap"), Some(TaskOutcome::Done));
    assert_eq!(step(&one_stopped, short), StepStatus::Done);
    assert_eq!(
        one_stopped.turn_ends(),
        [TurnOutcome::Stopped, TurnOutcome::Completed]
    );
    assert_eq!(ended(&one_stopped, "Long nap"), Some(TaskOutcome::Stopped));
    assert_eq!(step(&one_stopped, long), StepStatus::Stopped);
    assert_eq!(ended(&one_stopped, "Background nap"), None);
    assert_eq!(one_stopped.state.meta.background_agents, 0);

    let replay = replay_fixture(name);
    assert_eq!(ended(&replay, "Background nap"), Some(TaskOutcome::Stopped));
    // Claude Code answers a stop for a task it does not know as it answers any other.
    assert!(
        replay
            .items()
            .iter()
            .all(|i| !matches!(i.body, ItemBody::Notice { .. }))
    );
}

#[test]
fn send_now_stops_nothing() {
    let mut mapper = Mapper::new(&ThreadStart::default(), "t");
    let mut replay = Replay::default();
    let send = |mapper: &mut Mapper, replay: &mut Replay, id: &str| {
        let effects = mapper.input(Input::Send {
            item_id: ItemId(id.into()),
            text: format!("message {id}"),
            images: vec![],
            uuid: format!("uuid-{id}"),
        });
        let written = replay.take(effects);
        written[0]["uuid"].as_str().unwrap().to_string()
    };
    let lifecycle = |uuid: &str, state: &str| {
        json!({"type": "command_lifecycle", "command_uuid": uuid, "state": state}).to_string()
    };
    let first = send(&mut mapper, &mut replay, "u1");
    let effects = mapper.line(&lifecycle(&first, "queued"), 5);
    assert!(!effects.iter().any(|e| matches!(e, Effect::Taken(_))));
    replay.take(effects);
    let effects = mapper.line(&lifecycle(&first, "started"), 5);
    assert!(
        effects.contains(&Effect::Taken(ItemId("u1".into()))),
        "{effects:?}"
    );
    replay.take(effects);

    let urgent = send(&mut mapper, &mut replay, "u2");
    let effects = mapper.line(&lifecycle(&urgent, "queued"), 6);
    replay.take(effects);
    // Already taken in: nothing to do.
    let effects = mapper.input(Input::SendNow {
        item_id: ItemId("u1".into()),
    });
    assert!(effects.is_empty(), "{effects:?}");
    let effects = mapper.input(Input::SendNow {
        item_id: ItemId("u2".into()),
    });
    let written = replay.take(effects);
    assert!(written.is_empty(), "nothing to make way: {written:?}");

    // No call ended in the rest of the turn, so it starts the next one.
    let done = json!({"type": "result", "subtype": "success", "is_error": false, "terminal_reason": "completed"});
    let effects = mapper.line(&done.to_string(), 7);
    replay.take(effects);
    let effects = mapper.line(&lifecycle(&first, "completed"), 7);
    replay.take(effects);
    let effects = mapper.line(&lifecycle(&urgent, "started"), 7);
    assert!(
        effects.contains(&Effect::Taken(ItemId("u2".into()))),
        "{effects:?}"
    );
    replay.take(effects);
    assert_eq!(replay.turn_ends(), [TurnOutcome::Completed]);
    let starts = replay
        .events
        .iter()
        .filter(|e| matches!(e, ThreadEvent::TurnStarted { .. }))
        .count();
    assert_eq!(starts, 2);
}

#[test]
fn usage_windows_have_plain_names() {
    let mut mapper = Mapper::new(&ThreadStart::default(), "t");
    let mut replay = Replay::default();
    let line = json!({"type": "rate_limit_event", "rate_limit_info": {"unifiedWindows": {
        "five_hour": {"utilization": 0.1}, "seven_day": {"utilization": 0.2},
        "seven_day_opus": {"utilization": 0.3}, "seven_day_sonnet": {"utilization": 0.4},
    }}});
    let effects = mapper.line(&line.to_string(), 5);
    replay.take(effects);
    let mut labels: Vec<&str> = replay
        .state
        .meta
        .rate_limits
        .iter()
        .map(|l| l.label.as_str())
        .collect();
    labels.sort();
    assert_eq!(
        labels,
        [
            "5-hour limit",
            "Weekly limit",
            "Weekly limit, Opus",
            "Weekly limit, Sonnet"
        ]
    );
}

#[test]
fn a_failed_turn_ends_with_a_notice_and_turn_ended() {
    for (name, needle) in [
        ("error-bad-model.jsonl", "claude-nonexistent-9"),
        ("error-auth-expired.jsonl", "Failed to authenticate"),
    ] {
        let replay = replay_fixture(name);
        assert_eq!(replay.turn_ends(), [TurnOutcome::Failed], "{name}");
        let notices: Vec<&str> = replay
            .items()
            .iter()
            .filter_map(|i| match &i.body {
                ItemBody::Notice {
                    kind: NoticeKind::Error,
                    text,
                    ..
                } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(notices.len(), 1, "{name}");
        assert!(notices[0].contains(needle), "{name}: {}", notices[0]);
        // The synthetic assistant message says the same; it is not shown twice.
        assert!(texts(&replay).is_empty(), "{name}");
    }
}

/// The core says in its own words that the conversation is gone, and starts a new one.
#[test]
fn a_gone_conversation_gives_no_raw_error_notice() {
    let replay = replay_fixture("resume-gone.jsonl");
    let notices: Vec<&Item> = replay
        .items()
        .iter()
        .filter(|i| matches!(i.body, ItemBody::Notice { .. }))
        .collect();
    assert!(notices.is_empty(), "{notices:?}");
    // The agent started ahead of a message makes no turn; the one given a message ends it.
    assert_eq!(replay.turn_ends(), [TurnOutcome::Failed]);
    assert!(feresa_agents::claude::is_conversation_gone(
        "No conversation found with session ID: 3f1c2b7e-0000-4000-8000-0123456789ab"
    ));
    assert!(!feresa_agents::claude::is_conversation_gone(
        "Error: the config file is broken"
    ));
}

#[test]
fn a_permission_asked_inside_a_subagent_shows_in_the_main_list() {
    // The order `forwardSubagentText` gives: the subagent's own tool call arrives before the
    // permission request for it. Shapes as in subagent.jsonl and permission.jsonl.
    let mut mapper = Mapper::new(&ThreadStart::default(), "t");
    let mut replay = Replay::default();
    let task = json!({"type": "assistant", "parent_tool_use_id": null, "message": {"id": "msg_main", "role": "assistant", "content": [
        {"type": "tool_use", "id": "toolu_task", "name": "Agent", "input": {"description": "Write the probe", "prompt": "Write feresa-probe to probe.txt", "subagent_type": "general-purpose"}},
    ]}});
    let inner = json!({"type": "assistant", "parent_tool_use_id": "toolu_task", "message": {"id": "msg_sub", "role": "assistant", "content": [
        {"type": "tool_use", "id": "toolu_bash", "name": "Bash", "input": {"command": "echo feresa-probe > probe.txt", "description": "Write probe string to probe.txt"}},
    ]}});
    let ask = json!({"type": "control_request", "request_id": "req-1", "request": {
        "subtype": "can_use_tool", "tool_name": "Bash", "display_name": "Bash",
        "input": {"command": "echo feresa-probe > probe.txt", "description": "Write probe string to probe.txt"},
        "description": "Write probe string to probe.txt",
        "permission_suggestions": [{"type": "addRules", "rules": [{"toolName": "Bash", "ruleContent": "echo feresa-probe *"}], "behavior": "allow", "destination": "localSettings"}],
        "tool_use_id": "toolu_bash",
    }});
    for line in [task, inner, ask] {
        let effects = mapper.line(&line.to_string(), 5);
        replay.take(effects);
    }
    assert!(replay.apply_errors.is_empty(), "{:?}", replay.apply_errors);
    let step = replay
        .items()
        .iter()
        .find(|item| item.id == ItemId("toolu_bash".into()))
        .unwrap();
    assert_eq!(step.parent_id, Some(ItemId("toolu_task".into())));
    let approval = replay
        .items()
        .iter()
        .find(|item| matches!(item.body, ItemBody::Approval(_)))
        .unwrap();
    assert_eq!(approval.parent_id, None);
    let ItemBody::Approval(body) = &approval.body else {
        unreachable!()
    };
    assert_eq!(body.tool_item_id, Some(ItemId("toolu_bash".into())));
    assert_eq!(replay.statuses().last(), Some(&ThreadStatus::NeedsApproval));
}

#[test]
fn a_permission_keeps_what_claudes_own_words_leave_out() {
    let asked = |tool: &str, input: Value, title: &str| {
        let ask = json!({"type": "control_request", "request_id": "req-1", "request": {
            "subtype": "can_use_tool", "tool_name": tool, "input": input, "description": title,
        }});
        let mut replay = Replay::default();
        replay.take(Mapper::new(&ThreadStart::default(), "t").line(&ask.to_string(), 5));
        match &replay.items().last().unwrap().body {
            ItemBody::Approval(body) => (body.title.clone(), body.detail.clone().unwrap()),
            other => panic!("not an approval: {other:?}"),
        }
    };
    let told = |title: &str, detail: &str| (title.to_owned(), detail.to_owned());
    let fetch = json!({"url": "https://a.b/c", "prompt": "Sum it up"});
    assert_eq!(
        asked("WebFetch", fetch, "Fetch a page"),
        told("Fetch a page", "https://a.b/c\nSum it up")
    );
    assert_eq!(
        asked("mcp__files__delete", json!({}), "Removes a file"),
        told("Removes a file", "files: delete")
    );
    let write = json!({"file_path": "D:\\app\\a.rs", "content": "x"});
    assert_eq!(asked("Write", write, "a.rs"), told("a.rs", "D:\\app\\a.rs"));
    let watch = json!({"command": "tail -f log", "description": "Watch the log"});
    assert_eq!(
        asked("Monitor", watch, "Watch the log"),
        told("Watch the log", "Monitor\ntail -f log")
    );
}

#[test]
fn a_long_tool_error_is_cut_like_any_result() {
    let mut mapper = Mapper::new(&ThreadStart::default(), "t");
    let mut replay = Replay::default();
    let call = json!({"type": "assistant", "message": {"id": "m1", "content": [
        {"type": "tool_use", "id": "toolu_1", "name": "Bash", "input": {"command": "build"}},
    ]}});
    let failed = json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "toolu_1", "content": "e".repeat(1 << 20), "is_error": true},
    ]}});
    for line in [call, failed] {
        let effects = mapper.line(&line.to_string(), 5);
        replay.take(effects);
    }
    let (_, step) = steps(&replay)[0];
    let Some(ToolResult::Error { message }) = &step.result else {
        panic!("{step:?}")
    };
    assert!(
        message.len() <= (64 << 10) + 64,
        "an error of {} bytes",
        message.len()
    );
    assert_eq!(step.status, StepStatus::Failed);
}

#[test]
fn a_result_without_a_boolean_is_error_still_ends_the_turn() {
    let mut mapper = Mapper::new(&ThreadStart::default(), "t");
    let mut replay = Replay::default();
    for line in [
        r#"{"type":"result","subtype":"error_during_execution"}"#,
        r#"{"type":"result","subtype":"success","is_error":null}"#,
        r#"{"type":"result","is_error":"yes"}"#,
    ] {
        let effects = mapper.line(line, 5);
        replay.take(effects);
    }
    assert_eq!(
        replay.turn_ends(),
        [
            TurnOutcome::Failed,
            TurnOutcome::Completed,
            TurnOutcome::Failed
        ]
    );
}

#[test]
fn a_reply_to_no_open_request_is_dropped() {
    let mut mapper = Mapper::new(&ThreadStart::default(), "t");
    let mut replay = Replay::default();
    let effects = mapper.input(Input::SetModel {
        model: "opus".into(),
        effort: None,
    });
    let written = replay.take(effects);
    let ours = written[0]["request_id"].as_str().unwrap().to_string();
    let reply = |id: &str| {
        json!({"type": "control_response", "response": {"subtype": "success", "request_id": id, "response": {"model": "from-the-reply"}}}).to_string()
    };
    let effects = mapper.line(&reply("someone-elses"), 5);
    replay.take(effects);
    assert_eq!(replay.state.meta.model, None);
    let effects = mapper.line(&reply(&ours), 6);
    replay.take(effects);
    assert_eq!(replay.state.meta.model.as_deref(), Some("from-the-reply"));
}

#[test]
fn huge_tool_input_and_diff_lines_are_kept_small() {
    let mut mapper = Mapper::new(&ThreadStart::default(), "t");
    let mut replay = Replay::default();
    let many_lines = "let x = 1;\n".repeat(50_000);
    let minified = "y".repeat(3 << 20);
    for (n, content) in [many_lines, minified].into_iter().enumerate() {
        let id = format!("toolu_{n}");
        let path = format!("D:\\work\\big{n}.js");
        let call = json!({"type": "assistant", "message": {"id": format!("m{n}"), "content": [
            {"type": "tool_use", "id": id, "name": "Write", "input": {"file_path": path, "content": content}},
        ]}});
        let result = json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": id, "content": "File created"},
        ]}, "tool_use_result": {"type": "create", "filePath": path, "content": content, "structuredPatch": []}});
        for line in [call, result] {
            let effects = mapper.line(&line.to_string(), 5);
            for effect in &effects {
                if let Effect::Event(ThreadEvent::Upsert { item }) = effect {
                    let size = serde_json::to_string(item).unwrap().len();
                    assert!(size < 512 << 10, "an upsert of {size} bytes");
                }
            }
            replay.take(effects);
        }
    }
    for (_, step) in steps(&replay) {
        assert!(step.input.to_string().len() < 16 << 10);
        let Some(ToolResult::Diff { files }) = &step.result else {
            panic!("{step:?}")
        };
        assert!(files[0].truncated);
        for line in files[0].hunks.iter().flat_map(|h| &h.lines) {
            assert!(
                line.text.len() <= 4 << 10,
                "a diff line of {} bytes",
                line.text.len()
            );
        }
    }
}

#[test]
fn plugin_interface_noise_is_dropped() {
    let replay = replay_fixture("hello.jsonl");
    assert!(replay.ui_lines > 10);
    assert!(
        !replay
            .items()
            .iter()
            .any(|i| matches!(i.body, ItemBody::Other { .. }))
    );
    assert_eq!(texts(&replay), ["hello from feresa"]);
}

#[test]
fn stop_interrupts_and_the_turn_ends_stopped() {
    let replay = replay_fixture("stop.jsonl");
    assert_eq!(
        replay.turn_ends(),
        [TurnOutcome::Stopped, TurnOutcome::Completed]
    );
    let texts = texts(&replay);
    assert!(texts[0].starts_with("Every evening"));
    assert_eq!(texts[1], "still here");
    assert!(
        !replay
            .items()
            .iter()
            .any(|i| matches!(i.body, ItemBody::Notice { .. }))
    );
}

/// The context figure as each turn ended, in tokens.
fn contexts_at_turn_ends(replay: &Replay) -> Vec<Option<u64>> {
    let mut state = ThreadState::default();
    let mut seen = Vec::new();
    for event in &replay.events {
        let _ = state.apply(state.seq + 1, event);
        if let ThreadEvent::TurnEnded { .. } = event {
            seen.push(state.meta.context.as_ref().map(|c| c.used_tokens));
        }
    }
    seen
}

#[test]
fn a_stopped_turn_keeps_the_last_known_context_figure() {
    // As recorded: the stopped request's usage lines are real, its result's usage is all zero.
    let replay = replay_fixture("stop.jsonl");
    assert_eq!(contexts_at_turn_ends(&replay), [None, Some(53_566)]);

    // The same run with the stopped request's own usage zeroed as well, as its result's is.
    let mut records = records("stop.jsonl");
    let interrupted_at = records
        .iter()
        .position(|r| r.dir == "in" && r.line.contains("\"interrupt\""))
        .unwrap();
    let delta = records[interrupted_at..]
        .iter_mut()
        .find(|r| r.line.contains("\"message_delta\""))
        .unwrap();
    let mut line: Value = serde_json::from_str(&delta.line).unwrap();
    for field in [
        "input_tokens",
        "output_tokens",
        "cache_read_input_tokens",
        "cache_creation_input_tokens",
    ] {
        line["event"]["usage"][field] = 0.into();
    }
    delta.line = line.to_string();
    let replay = replay_records("stop.jsonl", records);
    assert_eq!(contexts_at_turn_ends(&replay), [None, Some(53_566)]);
    let zero = replay.events.iter().any(|e| {
        matches!(e, ThreadEvent::Meta { meta } if meta.context.as_ref().is_some_and(|c| c.used_tokens == 0))
    });
    assert!(!zero, "a context of 0 tokens was shown");
}

#[test]
fn a_turn_without_usage_keeps_the_last_known_context_figure() {
    // A local slash command after a real turn: its result's usage is all zero.
    let mut mapper = Mapper::new(&ThreadStart::default(), "t");
    let mut replay = Replay::default();
    let usage = json!({"input_tokens": 2, "cache_read_input_tokens": 40_000, "cache_creation_input_tokens": 4_000, "output_tokens": 10});
    let window = json!({"claude-haiku-5-5": {"contextWindow": 200_000}});
    let zero = json!({"input_tokens": 0, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0, "output_tokens": 0});
    for line in [
        json!({"type": "stream_event", "event": {"type": "message_start", "message": {"id": "m1", "usage": usage}}}),
        json!({"type": "result", "subtype": "success", "is_error": false, "usage": usage, "modelUsage": window}),
        json!({"type": "stream_event", "event": {"type": "message_delta", "usage": zero}}),
        json!({"type": "result", "subtype": "success", "is_error": false, "usage": zero, "modelUsage": window}),
    ] {
        let effects = mapper.line(&line.to_string(), 5);
        replay.take(effects);
    }
    assert_eq!(contexts_at_turn_ends(&replay), [Some(44_012), Some(44_012)]);
}

/// `account.jsonl` has a list in the initialize reply and another in a later `commands_changed`.
#[test]
fn every_list_of_commands_is_reported_even_unchanged() {
    let mut lines = records("account.jsonl");
    let changed = lines
        .iter()
        .rfind(|record| record.line.contains("commands_changed"))
        .unwrap()
        .clone();
    lines.push(changed);
    let replay = replay_records("account.jsonl", lines);
    let listed: Vec<_> = replay
        .effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Commands(commands) => Some(commands),
            _ => None,
        })
        .collect();
    assert_eq!(listed.len(), 3);
    assert!(listed[0] != listed[1], "the recording's lists differ");
    assert!(listed[1] == listed[2]);
    assert!(replay.state.meta.slash_commands == *listed[2]);
}

#[test]
fn set_model_and_set_mode_are_reflected_in_meta() {
    let replay = replay_fixture("modes.jsonl");
    let metas: Vec<&feresa_protocol::ThreadMeta> = replay
        .events
        .iter()
        .filter_map(|e| match e {
            ThreadEvent::Meta { meta } => Some(meta),
            _ => None,
        })
        .collect();
    let modes: Vec<&str> = metas.iter().filter_map(|m| m.mode.as_deref()).collect();
    assert!(modes.contains(&"plan"));
    assert!(modes.contains(&"acceptEdits"));
    assert_eq!(replay.state.meta.mode.as_deref(), Some("default"));
    let meta = &replay.state.meta;
    // The CLI answers with the full model name; the picker keeps the choice that was picked.
    assert_eq!(meta.model.as_deref(), Some("sonnet"));
    assert!(meta.models.iter().any(|m| m.id == "sonnet"));
    // Every model's efforts are listed, so the window can pick a model and its effort together.
    let sonnet = meta
        .model_efforts
        .iter()
        .find(|m| m.model == "sonnet")
        .unwrap();
    assert_eq!(sonnet.efforts, meta.efforts);
    assert!(meta.model_efforts.iter().any(|m| m.model == "opus"));
    assert!(meta.model_efforts.iter().all(|m| !m.efforts.is_empty()
        && meta.models.iter().any(|choice| choice.id == m.model)));
    assert!(meta.modes.iter().any(|m| m.id == "plan"));
    assert!(!meta.slash_commands.is_empty());
    assert!(!meta.rate_limits.is_empty());
    assert!(meta.context.is_some());
}

#[test]
fn the_remote_control_reply_sets_the_link() {
    let records = records("remote-control.jsonl");
    // Up to the reply that turned it on, before it was turned off again.
    let off_at = records
        .iter()
        .position(|r| r.dir == "in" && r.line.contains("\"enabled\":false"))
        .unwrap();
    let on = replay_records(
        "remote-control.jsonl",
        records.into_iter().take(off_at).collect(),
    );
    let link = "https://claude.ai/code/session_REMOVED";
    assert_eq!(
        on.state.meta.remote_control,
        Some(feresa_protocol::RemoteControl {
            url: Some(link.into()),
            name: None,
        })
    );
    // The button by the message box shows the state, so turning it on or off adds nothing to the chat.
    let notices = |replay: &Replay| {
        replay
            .items()
            .iter()
            .filter(|i| matches!(i.body, ItemBody::Notice { .. }))
            .count()
    };
    assert_eq!(notices(&on), 0);
    // The bridge's own state lines are not shown in the chat.
    assert!(
        !on.items()
            .iter()
            .any(|i| matches!(i.body, ItemBody::Other { .. }))
    );

    let off = replay_fixture("remote-control.jsonl");
    assert_eq!(off.state.meta.remote_control, None);
    assert_eq!(notices(&off), 0);
    let sent: Vec<&Value> = off
        .writes
        .iter()
        .map(|(_, w)| w)
        .filter(|w| w["request"]["subtype"] == "remote_control")
        .collect();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0]["request"]["enabled"], true);
}

#[test]
fn a_refused_remote_control_shows_the_cli_s_words() {
    let mut mapper = Mapper::new(&ThreadStart::default(), "rc");
    let effects = mapper.input(Input::RemoteControl { enabled: true });
    let Some(Effect::Write(line)) = effects.first() else {
        panic!("nothing was written: {effects:?}");
    };
    let id = serde_json::from_str::<Value>(line).unwrap()["request_id"].clone();
    let refusal = json!({
        "type": "control_response",
        "response": {"subtype": "error", "request_id": id, "error": "Remote Control cannot be enabled from inside a remote session"},
    });
    let mut replay = Replay::default();
    replay.take(mapper.line(&refusal.to_string(), 1));
    assert_eq!(replay.state.meta.remote_control, None);
    assert!(replay.items().iter().any(|i| matches!(
        &i.body,
        ItemBody::Notice { kind: NoticeKind::Error, text, .. }
            if text == "Remote Control cannot be enabled from inside a remote session"
    )));
}

/// A recorded line from the CLI, given the request id this mapper used.
fn answered_as(line: &str, request_id: &Value) -> String {
    let mut reply: Value = serde_json::from_str(line).unwrap();
    reply["response"]["request_id"] = request_id.clone();
    reply.to_string()
}

fn context_request_id(effects: &[Effect]) -> Value {
    effects
        .iter()
        .find_map(|e| match e {
            Effect::Write(line) if line.contains("get_context_usage") => {
                let line: Value = serde_json::from_str(line).unwrap();
                assert_eq!(line["request"]["detail"], "summary");
                Some(line["request_id"].clone())
            }
            _ => None,
        })
        .expect("no context report was asked for")
}

fn context_replies() -> Vec<String> {
    records("context-usage.jsonl")
        .into_iter()
        .filter(|r| r.dir == "out" && r.line.contains("autoCompactThreshold"))
        .map(|r| r.line)
        .collect()
}

#[test]
fn the_context_report_maps_categories_and_threshold() {
    let mut mapper = Mapper::new(&ThreadStart::default(), "ctx");
    let asked = mapper.input(Input::ContextUsage);
    let id = context_request_id(&asked);
    let mut replay = Replay::default();
    replay.take(mapper.line(&answered_as(&context_replies()[1], &id), 1));

    let report = replay.contexts.pop().flatten().expect("no report");
    let category = |name: &str, tokens: u64| ContextCategory {
        name: name.into(),
        tokens,
    };
    assert_eq!(
        report,
        ContextReport {
            used: 44293,
            compact_at: Some(1000000),
            window: Some(1000000),
            categories: vec![
                category("Messages", 16557),
                category("Skills", 9944),
                category("System tools", 7258),
                category("System prompt", 3645),
                category("Memory files", 2347),
                category("MCP server instructions", 2330),
                category("Custom agents", 2212),
            ],
            breakdown: vec![
                category("Tool calls", 0),
                category("Tool results", 0),
                category("Attachments", 43475),
                category("Assistant", 7),
                category("User", 11),
            ],
        }
    );
    assert_eq!(replay.state.meta.compact_at, Some(1000000));

    // A refusal still answers whoever asked.
    let id = context_request_id(&mapper.input(Input::ContextUsage));
    let refusal = json!({"type": "control_response", "response": {"subtype": "error", "request_id": id, "error": "no"}});
    replay.take(mapper.line(&refusal.to_string(), 2));
    assert_eq!(replay.contexts, [None]);
    assert!(
        !replay
            .items()
            .iter()
            .any(|i| matches!(i.body, ItemBody::Notice { .. }))
    );
}

#[test]
fn compact_at_updates_after_each_turn() {
    let records = records("context-usage.jsonl");
    let mut mapper = Mapper::new(&ThreadStart::default(), "turns");
    let mut replay = Replay::default();
    let user = records
        .iter()
        .find(|r| r.dir == "in" && r.line.starts_with("{\"type\":\"user\""))
        .unwrap();
    let user: Value = serde_json::from_str(&user.line).unwrap();
    let input = host_input(&user, &replay.state, 0).unwrap();
    replay.take(mapper.input(input));
    assert_eq!(replay.state.meta.compact_at, None);

    let result = records
        .iter()
        .find(|r| r.dir == "out" && r.line.contains("\"type\":\"result\""))
        .unwrap();
    let effects = mapper.line(&result.line, 2);
    let id = context_request_id(&effects);
    replay.take(effects);
    assert_eq!(replay.turn_ends(), [TurnOutcome::Completed]);

    let mut reply: Value = serde_json::from_str(&context_replies()[1]).unwrap();
    reply["response"]["response"]["maxTokens"] = 400000.into();
    replay.take(mapper.line(&answered_as(&reply.to_string(), &id), 3));
    assert_eq!(replay.state.meta.compact_at, Some(400000));
    assert_eq!(replay.contexts.len(), 1);
}

fn compacting_changes(replay: &Replay) -> Vec<(usize, Option<Compacting>)> {
    let mut last = None;
    let mut changes = Vec::new();
    for (at, event) in replay.events.iter().enumerate() {
        if let ThreadEvent::Meta { meta } = event
            && meta.compacting != last
        {
            last = meta.compacting.clone();
            changes.push((at, last.clone()));
        }
    }
    changes
}

const COMPACTING_AT: i64 = 1797709882721;

#[test]
fn compacting_goes_live_then_ends_with_the_figures_in_its_notice() {
    let replay = replay_fixture("compact.jsonl");
    let used_before = replay
        .events
        .iter()
        .filter_map(|e| match e {
            ThreadEvent::Meta { meta } if meta.compacting.is_none() => meta.context.clone(),
            _ => None,
        })
        .next()
        .expect("a context figure before compacting")
        .used_tokens;
    let changes = compacting_changes(&replay);
    assert_eq!(
        changes.iter().map(|(_, c)| c.clone()).collect::<Vec<_>>(),
        [
            Some(Compacting {
                started_ms: COMPACTING_AT,
                from_tokens: Some(used_before),
                last: None,
            }),
            None,
        ]
    );
    let notice_at = replay
        .events
        .iter()
        .position(|e| {
            matches!(e, ThreadEvent::Upsert { item } if matches!(item.body, ItemBody::Notice { .. }))
        })
        .expect("a notice");
    let ThreadEvent::Upsert { item } = &replay.events[notice_at] else {
        unreachable!();
    };
    assert_eq!(
        item.body,
        ItemBody::Notice {
            kind: NoticeKind::Compaction,
            text: "The conversation was compacted from 44842 to 15839 tokens.".into(),
            compacted: Some(Compacted {
                before: 44842,
                after: 15839,
                duration_ms: Some(4449),
            }),
        }
    );
    // The live state ends with the event right after the notice, so both land in one frame.
    assert_eq!(changes[1].0, notice_at + 1);
    assert_eq!(
        replay.state.meta.context.as_ref().map(|c| c.used_tokens),
        Some(15839)
    );
    assert_eq!(replay.turn_ends().last(), Some(&TurnOutcome::Completed));
}

fn compact_records(change: impl Fn(&mut Value) -> bool) -> Vec<Record> {
    records("compact.jsonl")
        .into_iter()
        .filter_map(|mut record| {
            let Ok(mut line) = serde_json::from_str::<Value>(&record.line) else {
                return Some(record);
            };
            if !change(&mut line) {
                return None;
            }
            record.line = line.to_string();
            Some(record)
        })
        .collect()
}

#[test]
fn a_failed_compaction_ends_the_live_state_with_an_error_notice() {
    let records = compact_records(|line| {
        if line["subtype"] == "compact_boundary" {
            return false;
        }
        if line["compact_result"] == "success" {
            line["compact_result"] = "failed".into();
        }
        true
    });
    let replay = replay_records("compact-failed", records);
    let changes = compacting_changes(&replay);
    assert_eq!(changes.len(), 2);
    assert!(changes[0].1.is_some() && changes[1].1.is_none());
    // The failure line itself ends the live state, in the same update as its error notice.
    let error_at = replay
        .events
        .iter()
        .position(|e| {
            matches!(e, ThreadEvent::Upsert { item } if matches!(
                item.body,
                ItemBody::Notice { kind: NoticeKind::Error, .. }
            ))
        })
        .expect("an error notice");
    assert_eq!(changes[1].0, error_at + 1);
    let notices: Vec<_> = replay
        .items()
        .iter()
        .filter_map(|i| match &i.body {
            ItemBody::Notice {
                kind,
                text,
                compacted,
            } => Some((*kind, text.as_str(), *compacted)),
            _ => None,
        })
        .collect();
    assert_eq!(
        notices,
        [(
            NoticeKind::Error,
            "Compacting failed. The conversation was not shortened.",
            None
        )]
    );
}

#[test]
fn a_turn_that_ends_mid_compaction_ends_the_live_state() {
    let records = compact_records(|line| {
        line["subtype"] != "compact_boundary" && line.get("compact_result").is_none()
    });
    let replay = replay_records("compact-cut", records);
    let changes = compacting_changes(&replay);
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[1].1, None);
    assert_eq!(replay.state.meta.compacting, None);
}

#[test]
fn control_replies_match_the_recorded_host_lines() {
    let mut seen: HashMap<String, usize> = HashMap::new();
    for name in [
        "permission.jsonl",
        "always.jsonl",
        "stop.jsonl",
        "modes.jsonl",
        "plan-exit.jsonl",
        "ask.jsonl",
        "image.jsonl",
        "subagent.jsonl",
        "hello.jsonl",
        "remote-control.jsonl",
        "stop-task.jsonl",
    ] {
        let replay = replay_fixture(name);
        for (recorded, written) in &replay.writes {
            let mut recorded = without_ids(recorded.clone());
            let mut written = without_ids(written.clone());
            let kind = match recorded["type"].as_str().unwrap() {
                "control_request" => recorded["request"]["subtype"].as_str().unwrap().to_string(),
                "control_response" => {
                    let behavior = recorded["response"]["response"]["behavior"]
                        .as_str()
                        .unwrap()
                        .to_string();
                    // The wording of a denial is the harness's own; what matters is its shape.
                    if behavior == "deny"
                        && let Some(message) = written["response"]["response"].get("message")
                    {
                        recorded["response"]["response"]["message"] = message.clone();
                    }
                    behavior
                }
                other => other.to_string(),
            };
            if kind == "initialize" {
                // Only that recording declared all the driver declares, short of the hooks.
                if name != "stop-task.jsonl" {
                    continue;
                }
                let request = written["request"].as_object_mut().unwrap();
                assert!(request.remove("hooks").is_some());
            }
            assert_eq!(written, recorded, "{name}: {kind}");
            *seen.entry(kind).or_default() += 1;
        }
    }
    for kind in [
        "allow",
        "deny",
        "interrupt",
        "set_model",
        "set_permission_mode",
        "initialize",
        "user",
        "remote_control",
        "stop_task",
    ] {
        assert!(seen.contains_key(kind), "no {kind} was compared: {seen:?}");
    }
}

#[test]
fn every_recording_replays_identically_twice() {
    for name in all_fixtures() {
        let first = replay_fixture(&name);
        let second = replay_fixture(&name);
        for (n, (a, b)) in first.effects.iter().zip(&second.effects).enumerate() {
            assert_eq!(a, b, "{name}: effect {n}");
        }
        assert_eq!(first.effects.len(), second.effects.len(), "{name}");
    }
}

#[test]
fn a_send_writes_the_uuid_it_was_given() {
    let mut mapper = Mapper::new(&ThreadStart::default(), "t");
    let uuid = "0193d6a4-5c1e-7000-8000-00000000c0de";
    let effects = mapper.input(Input::Send {
        item_id: ItemId("u1".into()),
        text: "hello".into(),
        images: vec![],
        uuid: uuid.into(),
    });
    let written: Vec<&String> = effects
        .iter()
        .filter_map(|e| match e {
            Effect::Write(line) => Some(line),
            _ => None,
        })
        .collect();
    assert_eq!(written, [&user_message(uuid, "hello", &[])]);
    let started = json!({"type": "command_lifecycle", "command_uuid": uuid, "state": "started"});
    let effects = mapper.line(&started.to_string(), 5);
    assert!(
        effects.contains(&Effect::Taken(ItemId("u1".into()))),
        "{effects:?}"
    );
}

#[test]
fn user_message_parses_back_to_its_input() {
    let images = vec![
        ImageInput {
            media_type: "image/png".into(),
            data_base64: "iVBORw0KGgo".into(),
        },
        ImageInput {
            media_type: "image/jpeg".into(),
            data_base64: "/9j/4AAQ".into(),
        },
    ];
    for (text, images) in [
        ("What is in these?", images.clone()),
        ("", images.clone()),
        ("Just words", vec![]),
        ("", vec![]),
    ] {
        let line = user_message("u-1", text, &images);
        let parsed = parse_user_message(line.as_bytes());
        assert_eq!(
            parsed,
            Some(("u-1".to_string(), text.to_string(), images.clone())),
            "{line}"
        );
        // As it goes to stdin, with its newline.
        assert_eq!(parse_user_message(format!("{line}\n").as_bytes()), parsed);
    }
    let control = br#"{"type":"control_request","request_id":"r1","request":{}}"#;
    assert_eq!(parse_user_message(control), None);

    let mut read = 0;
    for name in all_fixtures() {
        for record in records(&name).into_iter().filter(|r| r.dir == "in") {
            let recorded: Value = serde_json::from_str(&record.line).unwrap();
            if recorded["type"] != "user" || recorded.get("uuid").is_none() {
                continue;
            }
            let (uuid, text, images) = parse_user_message(record.line.as_bytes()).unwrap();
            let again: Value = serde_json::from_str(&user_message(&uuid, &text, &images)).unwrap();
            assert_eq!(again["message"], recorded["message"], "{name}");
            assert_eq!(again["uuid"], recorded["uuid"], "{name}");
            read += 1;
        }
    }
    assert!(read >= 40, "only {read} recorded messages were read");
}

/// The ids Claude Code gave in a recording: its API messages, its tool calls and its own
/// requests.
fn recorded_ids(name: &str) -> (HashSet<String>, HashSet<String>, HashSet<String>) {
    let mut messages = HashSet::new();
    let mut tool_uses = HashSet::new();
    let mut requests = HashSet::new();
    for record in records(name).into_iter().filter(|r| r.dir == "out") {
        let Ok(line) = serde_json::from_str::<Value>(&record.line) else {
            continue;
        };
        let message = match line["type"].as_str() {
            Some("stream_event") => &line["event"]["message"],
            Some("assistant") => &line["message"],
            Some("control_request") => {
                requests.extend(line["request_id"].as_str().map(String::from));
                continue;
            }
            _ => continue,
        };
        messages.extend(message["id"].as_str().map(String::from));
        for block in message["content"].as_array().into_iter().flatten() {
            if block["type"] == "tool_use" {
                tool_uses.extend(block["id"].as_str().map(String::from));
            }
        }
    }
    (messages, tool_uses, requests)
}

/// A newer mapper rebuilding a chat must name the items in flight as the old one did, which
/// only ids that come from the recording guarantee.
#[test]
fn ids_from_claude_code_do_not_carry_the_prefix() {
    let mut checked = 0;
    for name in all_fixtures() {
        let (messages, tool_uses, requests) = recorded_ids(&name);
        let replay = replay_fixture(&name);
        for event in &replay.events {
            let ThreadEvent::Upsert { item } = event else {
                continue;
            };
            let id = item.id.0.as_str();
            let from_claude = match &item.body {
                ItemBody::ToolStep(_)
                | ItemBody::Subagent { .. }
                | ItemBody::Question(_)
                | ItemBody::PlanProposal { .. } => tool_uses.contains(id),
                ItemBody::AssistantText { .. } | ItemBody::Thinking { .. } => {
                    id.rsplit_once('-').is_some_and(|(message, index)| {
                        messages.contains(message) && index.parse::<usize>().is_ok()
                    })
                }
                ItemBody::Approval(_) => id
                    .strip_prefix("approval-")
                    .is_some_and(|request| requests.contains(request)),
                _ => continue,
            };
            assert!(from_claude, "{name}: {id} is not Claude Code's own id");
            assert!(!id.starts_with(name.as_str()), "{name}: {id}");
            checked += 1;
        }
    }
    assert!(checked > 100, "only {checked} items were checked");
}

#[test]
fn account_kind_is_read_from_init() {
    let initialize_account = |name: &str| {
        records(name)
            .into_iter()
            .filter(|r| r.dir == "out")
            .map(|r| serde_json::from_str::<Value>(&r.line).unwrap())
            .find_map(|v| v.pointer("/response/response/account").cloned())
            .unwrap()
    };
    let subscribed = initialize_account("account.jsonl");
    let signed_out = initialize_account("probe.jsonl");
    assert_eq!(
        account_kind(Some(&subscribed), Some("none")),
        Some(AccountKind::Subscription)
    );
    assert_eq!(
        account_kind(Some(&subscribed), None),
        Some(AccountKind::Subscription)
    );
    assert_eq!(
        account_kind(Some(&signed_out), Some("none")),
        Some(AccountKind::Other)
    );
    assert_eq!(
        account_kind(Some(&subscribed), Some("ANTHROPIC_API_KEY")),
        Some(AccountKind::ApiKey)
    );
    let keyed = json!({"apiKeySource": "apiKeyHelper", "apiProvider": "firstParty"});
    assert_eq!(account_kind(Some(&keyed), None), Some(AccountKind::ApiKey));
    let bedrock = json!({"subscriptionType": "Claude Max", "apiProvider": "bedrock"});
    assert_eq!(account_kind(Some(&bedrock), None), Some(AccountKind::Other));
    assert_eq!(account_kind(None, None), None);

    let replay = replay_fixture("account.jsonl");
    assert_eq!(replay.state.meta.account, Some(AccountKind::Subscription));
    let replay = replay_fixture("probe.jsonl");
    assert_eq!(replay.state.meta.account, Some(AccountKind::Other));

    // Nothing of the account's identity reaches the thread.
    let replay = replay_fixture("account.jsonl");
    let shown = serde_json::to_string(&replay.events).unwrap();
    assert!(
        !shown.contains("[REDACTED]")
            && !shown.contains("'s Organization")
            && !shown.contains("\"email\"")
            && !shown.contains("\"organization\""),
        "{shown}"
    );
}

/// Claude in "Ask before acting", given Feresa's MCP server, drafts without asking and the chat
/// gets the draft's card with the id the server answered.
#[test]
fn draft_issue_fixture_makes_a_draft_card() {
    let spawn = spawn_record("draft-issue.jsonl", 1);
    let args = strings(&spawn["args"]);
    let at = args.iter().position(|a| a == "--mcp-config").unwrap();
    let config: Value = serde_json::from_str(&args[at + 1]).unwrap();
    assert_eq!(config["mcpServers"]["feresa"]["type"], "stdio");
    let at = args.iter().position(|a| a == "--allowedTools").unwrap();
    assert_eq!(
        args[at + 1..],
        [
            "mcp__feresa__draft_issue",
            "mcp__feresa__update_draft_issue"
        ]
    );

    let replay = replay_fixture("draft-issue.jsonl");
    let drafts: Vec<&ItemBody> = replay
        .items()
        .iter()
        .map(|item| &item.body)
        .filter(|body| matches!(body, ItemBody::IssueDraft { .. }))
        .collect();
    assert_eq!(
        drafts,
        [&ItemBody::IssueDraft {
            draft_id: Some("d-lxsm2q".into()),
            title: "Test".into(),
            status: StepStatus::Done,
        }]
    );
    assert!(
        !replay
            .items()
            .iter()
            .any(|item| matches!(item.body, ItemBody::Approval(_))),
        "drafting asked for a permission"
    );
    assert_eq!(replay.turn_ends(), [TurnOutcome::Completed]);
}

fn spawn_record(name: &str, proc_id: u64) -> Value {
    records(name)
        .into_iter()
        .find(|r| r.proc_id == proc_id && r.dir == "meta" && r.line.contains("\"spawn\""))
        .map(|r| serde_json::from_str(&r.line).unwrap())
        .unwrap()
}

fn strings(v: &Value) -> Vec<String> {
    serde_json::from_value(v.clone()).unwrap()
}

fn os(list: Vec<OsString>) -> Vec<String> {
    list.into_iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn command_line_is_the_recorded_one() {
    let fresh = spawn_record("thinking-summarized.jsonl", 1);
    let spec = ThreadStart {
        cwd: PathBuf::from(fresh["cwd"].as_str().unwrap()),
        model: Some("haiku".into()),
        mode: Some("default".into()),
        ..ThreadStart::default()
    };
    assert_eq!(os(args(&spec).unwrap()), strings(&fresh["args"]));

    // The resume recording has no `--thinking-display`; the rest of its command line must match.
    let resumed = spawn_record("resume.jsonl", 2);
    let mut expected = strings(&resumed["args"]);
    expected.extend(["--thinking-display".to_string(), "summarized".to_string()]);
    let session = expected[expected.iter().position(|a| a == "--resume").unwrap() + 1].clone();
    let spec = ThreadStart {
        cwd: PathBuf::from(resumed["cwd"].as_str().unwrap()),
        resume: Some(session),
        model: Some("haiku".into()),
        mode: Some("default".into()),
        continue_interrupted: true,
        ..ThreadStart::default()
    };
    assert_eq!(os(args(&spec).unwrap()), expected);

    // No mode given is still an explicit one.
    let plain = os(args(&ThreadStart::default()).unwrap());
    let at = plain.iter().position(|a| a == "--permission-mode").unwrap();
    assert_eq!(plain[at + 1], "auto");
    assert!(!plain.iter().any(|a| a == "--bare" || a == "-p"));

    let removed = strings(&resumed["env_removed"]);
    let mut parent: Vec<(OsString, OsString)> = removed
        .iter()
        .map(|name| (OsString::from(name), OsString::from("x")))
        .collect();
    parent.push(("PATH".into(), r"C:\Windows".into()));
    let child: Vec<(String, String)> = env(parent, &spec)
        .into_iter()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .collect();
    let names: HashSet<&str> = child.iter().map(|(k, _)| k.as_str()).collect();
    for name in &removed {
        let set_again = [
            "BUN_ENABLE_CRASH_REPORTING",
            "CLAUDE_CODE_RESUME_INTERRUPTED_TURN",
            "CLAUDE_CODE_DISABLE_TERMINAL_TITLE",
            "CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION",
        ];
        if name != "CLAUDE_CONFIG_DIR" && !set_again.contains(&name.as_str()) {
            assert!(!names.contains(name.as_str()), "{name} reached the child");
        }
    }
    for expected in strings(&resumed["env_set"]) {
        let (k, v) = expected.split_once('=').unwrap();
        assert!(child.contains(&(k.into(), v.into())), "{expected} missing");
    }
    for (k, v) in [
        ("CLAUDE_CODE_DISABLE_TERMINAL_TITLE", "1"),
        ("CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION", "false"),
        ("BUN_ENABLE_CRASH_REPORTING", "0"),
        ("PATH", r"C:\Windows"),
    ] {
        assert!(child.contains(&(k.into(), v.into())), "{k} missing");
    }
    assert!(child.iter().all(|(k, _)| {
        let k = k.to_ascii_uppercase();
        !k.contains("API_KEY") && !k.contains("TOKEN") && !k.starts_with("ANTHROPIC")
    }));
    let fresh_env = env(
        vec![("PATH".into(), r"C:\Windows".into())],
        &ThreadStart::default(),
    );
    assert!(
        !fresh_env
            .iter()
            .any(|(k, _)| k == "CLAUDE_CODE_RESUME_INTERRUPTED_TURN")
    );
}

#[test]
fn hook_requests_name_the_subagent_that_made_the_call() {
    let replay = replay_fixture("hooks.jsonl");
    let asks: Vec<(HookPoint, &str, Option<&str>)> = replay
        .effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Hook(ask) => Some((ask.point, ask.tool.as_str(), ask.agent_id.as_deref())),
            _ => None,
        })
        .collect();
    use HookPoint::{AfterTool, BeforeShell};
    assert_eq!(
        asks,
        [
            (BeforeShell, "Bash", None),
            (AfterTool, "Bash", None),
            (BeforeShell, "Bash", Some("agent1")),
            (AfterTool, "Bash", Some("agent1")),
            (AfterTool, "Agent", None),
            (BeforeShell, "Bash", None),
        ]
    );
    for (recorded, written) in replay.writes.iter().skip(1) {
        assert_eq!(written, recorded);
    }
}
