//! Claude Code's hook requests: how they are read, what each answer writes, and that one still
//! waiting when a core hands over is put to the next core.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use feresa_agents::claude::map::{Effect, Mapper};
use feresa_agents::claude::{InTag, Position, SpawnTag, TaggedInput, replay};
use feresa_agents::driver::{HookAnswer, HookAsk, HookPoint, Output};
use feresa_agents::host::{ChildKey, LocalHost, ProcessHost, tape_path};
use feresa_agents::{
    AgentDriver, ClaudeDriver, Input, Reattach, Running, ThreadStart, find_claude,
};
use feresa_helper_protocol::{Record, RecordBody, read_tape};
use feresa_protocol::{
    Approval, Decision, HeldCheck, ItemBody, ItemId, StepStatus, ThreadEvent, ThreadState,
    ThreadStatus, TurnOutcome,
};
use serde_json::{Value, json};
use tokio::sync::mpsc;

const FAKE: &str = env!("CARGO_BIN_EXE_feresa-fake-claude");
const WAIT: Duration = Duration::from_secs(60);

fn mapper() -> Mapper {
    let mut mapper = Mapper::new(&ThreadStart::default(), "p");
    // The first line of any kind also gives the chat's settings.
    mapper.line("{}", 0);
    mapper
}

fn hook_line(id: &str, callback: &str, event: &str) -> String {
    json!({
        "type": "control_request",
        "request_id": id,
        "request": {
            "subtype": "hook_callback",
            "callback_id": callback,
            "tool_use_id": "toolu_1",
            "input": {
                "hook_event_name": event,
                "session_id": "s",
                "cwd": "C:\\work",
                "tool_name": "Bash",
                "tool_input": {"command": "echo hi"},
                "tool_use_id": "toolu_1",
                "agent_id": "agent-7",
            },
        },
    })
    .to_string()
}

fn written(effects: &[Effect]) -> Vec<Value> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Write(line) => Some(serde_json::from_str(line).unwrap()),
            _ => None,
        })
        .collect()
}

fn answer(id: &str, answer: HookAnswer) -> Input {
    Input::Hook {
        id: id.into(),
        answer,
    }
}

fn response(id: &str, response: Value) -> Value {
    json!({
        "type": "control_response",
        "response": {"subtype": "success", "request_id": id, "response": response},
    })
}

#[test]
fn a_hook_request_becomes_an_output_and_its_answer_is_written_once() {
    let mut mapper = mapper();
    let effects = mapper.line(&hook_line("h1", "before-shell", "PreToolUse"), 1);
    assert_eq!(
        effects,
        [Effect::Hook(HookAsk {
            id: "h1".into(),
            point: HookPoint::BeforeShell,
            tool: "Bash".into(),
            call: Some("toolu_1".into()),
            input: json!({"command": "echo hi"}),
            output: Value::Null,
            cwd: PathBuf::from("C:\\work"),
            agent_id: Some("agent-7".into()),
        })]
    );
    let first = mapper.input(answer("h1", HookAnswer::Nothing));
    assert_eq!(written(&first), [response("h1", json!({}))]);
    assert_eq!(mapper.input(answer("h1", HookAnswer::Nothing)), []);
}

#[test]
fn a_hook_after_a_call_brings_what_the_call_gave() {
    for (field, given) in [
        ("tool_response", json!({"stdout": "one", "stderr": ""})),
        ("error", json!("Exit code 128\nfatal: it did not work")),
    ] {
        let mut line: Value =
            serde_json::from_str(&hook_line("h1", "after-tool", "PostToolUse")).unwrap();
        line["request"]["input"][field] = given.clone();
        let effects = mapper().line(&line.to_string(), 1);
        let [Effect::Hook(ask)] = &effects[..] else {
            panic!("{effects:?}");
        };
        assert_eq!(ask.output, given);
    }
}

#[test]
fn a_withdrawn_hook_request_is_no_longer_answered() {
    let mut mapper = mapper();
    mapper.line(&hook_line("h1", "after-tool", "PostToolUse"), 1);
    mapper.line(
        &json!({"type": "control_cancel_request", "request_id": "h1"}).to_string(),
        2,
    );
    assert_eq!(
        mapper.input(answer("h1", HookAnswer::Tell("late".into()))),
        []
    );
}

#[test]
fn tell_writes_additional_context_beside_the_event_name() {
    let mut mapper = mapper();
    mapper.line(&hook_line("h1", "after-tool", "PostToolUse"), 1);
    let effects = mapper.input(answer("h1", HookAnswer::Tell("The PC is full.".into())));
    assert_eq!(
        written(&effects),
        [response(
            "h1",
            json!({"hookSpecificOutput": {
                "hookEventName": "PostToolUse",
                "additionalContext": "The PC is full.",
            }})
        )]
    );
}

#[test]
fn a_subagent_is_told_something_as_it_starts() {
    let start = |id: &str, input: Value| {
        let request =
            json!({"subtype": "hook_callback", "callback_id": "agent-start", "input": input});
        json!({"type": "control_request", "request_id": id, "request": request}).to_string()
    };
    let hooks = &feresa_agents::claude::control::initialize()["hooks"]["SubagentStart"];
    assert_eq!(hooks[0]["hookCallbackIds"], json!(["agent-start"]));
    assert!(hooks[0].get("matcher").is_none(), "every kind of agent");
    let mut mapper = mapper();
    let input = json!({
        "hook_event_name": "SubagentStart",
        "cwd": "C:\\work",
        "agent_id": "agent-7",
        "agent_type": "Explore",
    });
    let effects = mapper.line(&start("h1", input), 1);
    let [Effect::Hook(ask)] = &effects[..] else {
        panic!("{effects:?}");
    };
    assert_eq!(ask.point, HookPoint::AgentStart);
    assert_eq!(ask.agent_id.as_deref(), Some("agent-7"));
    let told = mapper.input(answer("h1", HookAnswer::Tell("Be plain.".into())));
    assert_eq!(
        written(&told),
        [response(
            "h1",
            json!({"hookSpecificOutput": {
                "hookEventName": "SubagentStart",
                "additionalContext": "Be plain.",
            }})
        )]
    );
    let unreadable = mapper.line(&start("h2", json!({})), 2);
    assert_eq!(written(&unreadable), [response("h2", json!({}))]);
}

#[test]
fn refuse_writes_permission_decision_deny_with_the_reason() {
    let mut mapper = mapper();
    mapper.line(&hook_line("h1", "before-shell", "PreToolUse"), 1);
    let effects = mapper.input(answer("h1", HookAnswer::Refuse("Not yours.".into())));
    assert_eq!(
        written(&effects),
        [response(
            "h1",
            json!({"hookSpecificOutput": {
                "hookEventName": "PreToolUse",
                "permissionDecision": "deny",
                "permissionDecisionReason": "Not yours.",
            }})
        )]
    );
}

#[test]
fn an_unreadable_before_shell_request_is_refused_and_an_after_tool_one_gets_nothing() {
    let unreadable = |id: &str, callback: &str| {
        json!({
            "type": "control_request",
            "request_id": id,
            "request": {"subtype": "hook_callback", "callback_id": callback, "input": {"cwd": "C:\\"}},
        })
        .to_string()
    };
    let mut mapper = mapper();
    let effects = mapper.line(&unreadable("h1", "before-shell"), 1);
    let writes = written(&effects);
    assert_eq!((effects.len(), writes.len()), (1, 1), "nobody is asked");
    let output = &writes[0]["response"]["response"]["hookSpecificOutput"];
    assert_eq!(output["permissionDecision"], "deny");
    assert_eq!(writes[0]["response"]["request_id"], "h1");

    let effects = mapper.line(&unreadable("h2", "after-tool"), 2);
    assert_eq!(effects.len(), 1);
    assert_eq!(written(&effects), [response("h2", json!({}))]);
}

#[test]
fn a_hooks_answer_is_read_back_from_what_was_written() {
    for (callback, event, given) in [
        ("after-tool", "PostToolUse", HookAnswer::Nothing),
        (
            "after-tool",
            "PostToolUse",
            HookAnswer::Tell("é ".repeat(4000)),
        ),
        (
            "after-failure",
            "PostToolUseFailure",
            HookAnswer::Tell("busy".into()),
        ),
        (
            "before-shell",
            "PreToolUse",
            HookAnswer::Refuse("no ".repeat(4000)),
        ),
        (
            "before-shell",
            "PreToolUse",
            HookAnswer::Ask("Look first.".into()),
        ),
    ] {
        let mut mapper = mapper();
        mapper.line(&hook_line("h1", callback, event), 1);
        let input = answer("h1", given);
        let tag = InTag::Input {
            n: 3,
            input: TaggedInput::of(&input).unwrap(),
        }
        .encode();
        assert!(tag.len() < 200, "the text stays out of the tag");
        let effects = mapper.input(input.clone());
        let Some(Effect::Write(line)) = effects.first() else {
            panic!("an answer is written");
        };
        let Some(InTag::Input { input: back, .. }) = InTag::decode(&tag) else {
            panic!("the tag reads back");
        };
        assert_eq!(back.into_input(line.as_bytes()), Some(input));
    }
}

#[test]
fn edits_and_subagents_are_asked_about_before_they_start() {
    let hooks = &feresa_agents::claude::control::initialize()["hooks"]["PreToolUse"];
    let asks = |tool: &str| {
        let hooks = hooks.as_array().unwrap().iter();
        let mut of_tool = hooks.filter(|hook| {
            let matcher = hook["matcher"].as_str().unwrap();
            matcher.split('|').any(|it| it == tool)
        });
        of_tool
            .next()
            .map(|hook| hook["hookCallbackIds"][0].clone())
    };
    for tool in ["Edit", "Write", "NotebookEdit", "Agent", "EnterWorktree"] {
        assert_eq!(asks(tool), Some(json!("before-work")), "{tool}");
    }
    assert_eq!(asks("Bash"), Some(json!("before-shell")));
    assert_eq!(asks("WebFetch"), Some(json!("before-web")));
    let other = hooks.as_array().unwrap().iter();
    let mut other = other.filter(|hook| hook["hookCallbackIds"][0] == "before-other");
    let matcher = other.next().unwrap()["matcher"].as_str().unwrap();
    assert!(matcher.starts_with("mcp__(?!feresa__)"), "{matcher}");
    assert_eq!(asks("Read"), None);
}

/// A chat started before hooks were registered runs on through the update that brings them.
#[test]
fn an_initialize_written_before_hooks_still_replays() {
    let init = concat!(
        r#"{"request":{"forwardSubagentText":true,"perTaskStopAffordance":true,"subtype":"initialize"},"#,
        r#""request_id":"p-r1","type":"control_request"}"#,
        "\n"
    );
    let records = [Record {
        seq: 1,
        at_ms: 1,
        body: RecordBody::In {
            after: 0,
            tag: InTag::Init { n: 1 }.encode(),
            last: true,
            bytes: init.as_bytes().to_vec(),
        },
    }];
    let tag = SpawnTag::new("thread-1", "p", ThreadStart::default());
    let replayed = replay(&tag, &records, Position::default()).unwrap();
    assert!(replayed.unsent.is_empty());
}

struct Setup {
    host: Arc<LocalHost>,
    tapes: tempfile::TempDir,
    folder: tempfile::TempDir,
    driver: ClaudeDriver,
}

/// What the runs below have seen of the chat.
#[derive(Default)]
struct Seen {
    mark: Position,
    hooks: Vec<HookAsk>,
    text: String,
    steps: Vec<(StepStatus, String)>,
    outcome: Option<TurnOutcome>,
}

impl Setup {
    async fn new() -> Setup {
        let tapes = tempfile::tempdir().unwrap();
        let host = LocalHost::new(Some(tapes.path().to_path_buf()));
        Setup {
            driver: ClaudeDriver {
                install: find_claude(Some(Path::new(FAKE))).await.unwrap(),
                host: host.clone(),
            },
            host,
            tapes,
            folder: tempfile::tempdir().unwrap(),
        }
    }

    async fn counting(&self) -> (Running, ChildKey) {
        self.told("count to 11 slowly").await
    }

    async fn told(&self, text: &str) -> (Running, ChildKey) {
        let spec = ThreadStart {
            cwd: self.folder.path().to_path_buf(),
            ..ThreadStart::default()
        };
        let running = self.driver.start(spec, "thread-1").await.unwrap();
        running
            .input
            .send(Input::Send {
                item_id: ItemId("user-1".into()),
                uuid: "00000000-0000-7000-8000-000000000001".into(),
                text: text.into(),
                images: Vec::new(),
            })
            .await
            .unwrap();
        let key = running.link.as_ref().unwrap().key.clone();
        (running, key)
    }

    /// The first core lets go and a second takes the chat over from `saved`.
    async fn hand_over(
        &self,
        mut running: Running,
        key: &ChildKey,
        saved: Option<Position>,
    ) -> Running {
        running.input.send(Input::Detach).await.unwrap();
        let mut last = Position::default();
        while let Some(output) = next(&mut running.output).await {
            if let Output::Mark(position) = output {
                last = position;
            }
        }
        self.host.detach().await;
        let tape = read_tape(&tape_path(self.tapes.path(), key)).unwrap();
        let info = self
            .host
            .children()
            .into_iter()
            .find(|info| info.key == key.0)
            .unwrap();
        let taped = tape.records.last().unwrap().seq;
        let reattached = self
            .driver
            .reattach(Reattach {
                child: self.host.attach(key, taped + 1).await.unwrap(),
                tag: SpawnTag::decode(&tape.tag).unwrap(),
                tape: tape.records,
                saved: saved.unwrap_or(last),
                last_seq: info.last_seq,
            })
            .await
            .unwrap();
        assert!(
            !reattached
                .silent
                .iter()
                .any(|output| matches!(output, Output::Hook(_))),
            "a hook of the saved chat is asked live or not at all"
        );
        reattached.running
    }
}

async fn next(output: &mut mpsc::Receiver<Output>) -> Option<Output> {
    tokio::time::timeout(WAIT, output.recv())
        .await
        .expect("an output within the wait")
}

/// Allows the command when asked, and reads on until `done`.
async fn run_until(running: &mut Running, seen: &mut Seen, done: impl Fn(&Seen) -> bool) {
    while !done(seen) {
        let output = next(&mut running.output).await.expect("claude runs on");
        match output {
            Output::Mark(position) => seen.mark = position,
            Output::Hook(ask) => seen.hooks.push(ask),
            Output::Event(ThreadEvent::TextDelta { text, .. }) => seen.text.push_str(&text),
            Output::Event(ThreadEvent::TurnEnded { outcome, .. }) => seen.outcome = Some(outcome),
            Output::Event(ThreadEvent::Upsert { item }) => match item.body {
                ItemBody::Approval(a) if a.state == Decision::Pending => running
                    .input
                    .send(Input::Approval {
                        item_id: item.id,
                        decision: Decision::Allowed,
                    })
                    .await
                    .unwrap(),
                ItemBody::ToolStep(step) => {
                    let output = step.result.map(|r| format!("{r:?}")).unwrap_or_default();
                    seen.steps.push((step.status, output));
                }
                _ => {}
            },
            _ => {}
        }
    }
}

async fn reply(running: &Running, ask: &HookAsk, answer: HookAnswer) {
    running
        .input
        .send(Input::Hook {
            id: ask.id.clone(),
            answer,
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn the_fake_runs_its_command_between_two_hooks_and_shows_what_it_was_told() {
    let s = Setup::new().await;
    let (mut running, _) = s.counting().await;
    let mut seen = Seen::default();
    run_until(&mut running, &mut seen, |seen| seen.hooks.len() == 1).await;
    assert_eq!(seen.hooks[0].point, HookPoint::BeforeShell);
    assert_eq!(seen.hooks[0].input["command"], "echo hi");
    reply(&running, &seen.hooks[0], HookAnswer::Nothing).await;
    run_until(&mut running, &mut seen, |seen| seen.hooks.len() == 2).await;
    assert_eq!(seen.hooks[1].point, HookPoint::AfterTool);
    let told = HookAnswer::Tell("Go easy.".into());
    reply(&running, &seen.hooks[1], told).await;
    run_until(&mut running, &mut seen, |seen| seen.outcome.is_some()).await;
    assert!(seen.text.contains("told: Go easy.\n"), "{}", seen.text);
    assert_eq!(seen.outcome, Some(TurnOutcome::Completed));
}

#[tokio::test]
async fn a_refused_command_fails_with_the_reason() {
    let s = Setup::new().await;
    let (mut running, _) = s.counting().await;
    let mut seen = Seen::default();
    run_until(&mut running, &mut seen, |seen| seen.hooks.len() == 1).await;
    let refused = HookAnswer::Refuse("Not yours.".into());
    reply(&running, &seen.hooks[0], refused).await;
    run_until(&mut running, &mut seen, |seen| seen.outcome.is_some()).await;
    assert_eq!(seen.hooks.len(), 1, "nothing ran, so nothing follows it");
    let (status, output) = seen.steps.last().unwrap();
    assert_eq!(*status, StepStatus::Failed);
    assert!(output.contains("Not yours."), "{output}");
}

#[tokio::test]
async fn a_held_command_waits_for_the_owner_who_sees_why() {
    for decision in [Decision::Denied, Decision::Allowed] {
        let s = Setup::new().await;
        let made = s.folder.path().join("made.txt");
        let (mut running, _) = s.told("start echo held>made.txt").await;
        loop {
            match next(&mut running.output).await.expect("claude runs on") {
                Output::Hook(ask) if ask.point == HookPoint::BeforeShell => {
                    reply(&running, &ask, HookAnswer::Ask("Look first.".into())).await;
                }
                Output::Event(ThreadEvent::Upsert { item }) => {
                    let ItemBody::Approval(approval) = item.body else {
                        continue;
                    };
                    if approval.state != Decision::Pending {
                        continue;
                    }
                    assert_eq!(approval.title, "Feresa held this command. Run it?");
                    let detail = approval.detail.unwrap();
                    assert_eq!(detail, "Look first.\n\necho held>made.txt");
                    let held = approval.held.expect("the card knows it is held");
                    assert_eq!(held.why, "Look first.");
                    assert_eq!(held.check, HeldCheck::Reading);
                    assert!(!approval.can_allow_for_session);
                    assert!(!made.exists(), "it ran before the answer");
                    let input = Input::Approval {
                        item_id: item.id,
                        decision,
                    };
                    running.input.send(input).await.unwrap();
                }
                Output::Event(ThreadEvent::TurnEnded { .. }) => break,
                _ => {}
            }
        }
        if decision == Decision::Allowed {
            feresa_testing::until("the command ran", || made.exists()).await;
        } else {
            assert!(!made.exists());
        }
    }
}

#[tokio::test]
async fn an_agents_held_command_can_be_answered_after_the_turn_that_started_the_agent() {
    for (decision, ended) in [
        (Decision::Allowed, StepStatus::Done),
        (Decision::Denied, StepStatus::Denied),
    ] {
        let s = Setup::new().await;
        let (mut running, _) = s.told("let an agent run deploy").await;
        let mut thread = ThreadState::default();
        let mut turn_over = false;
        let mut answered = false;
        loop {
            match next(&mut running.output).await.expect("claude runs on") {
                Output::Hook(ask) if ask.point == HookPoint::BeforeShell => {
                    reply(&running, &ask, HookAnswer::Ask("Look first.".into())).await;
                }
                Output::Event(event) => {
                    turn_over |= matches!(event, ThreadEvent::TurnEnded { .. });
                    thread.apply(thread.seq + 1, &event).unwrap();
                }
                _ => {}
            }
            let cards: Vec<(ItemId, Approval)> = thread
                .items
                .iter()
                .filter_map(|item| match &item.body {
                    ItemBody::Approval(card) => Some((item.id.clone(), card.clone())),
                    _ => None,
                })
                .collect();
            if turn_over && !answered {
                let [(_, cut_off), (item_id, open)] = &cards[..] else {
                    panic!("{cards:?}");
                };
                assert_eq!(cut_off.state, Decision::Expired);
                assert_eq!(open.state, Decision::Pending);
                assert_eq!(open.detail.as_deref(), Some("Look first.\n\ndeploy"));
                let input = Input::Approval {
                    item_id: item_id.clone(),
                    decision,
                };
                running.input.send(input).await.unwrap();
                answered = true;
            }
            let step = thread.items.iter().rev().find_map(|item| match &item.body {
                ItemBody::ToolStep(step) => Some(step),
                _ => None,
            });
            if answered && step.is_some_and(|step| step.result.is_some()) {
                assert_eq!(step.unwrap().status, ended);
                assert_eq!(cards[1].1.state, decision);
                assert_eq!(thread.status, ThreadStatus::Idle);
                break;
            }
        }
    }
}

/// Saved with the request already seen, and saved before it came.
#[tokio::test]
async fn a_request_unanswered_at_a_handover_is_asked_again_by_the_next_core() {
    for saved_before in [false, true] {
        let s = Setup::new().await;
        let (mut running, key) = s.counting().await;
        let mut seen = Seen::default();
        run_until(&mut running, &mut seen, |seen| !seen.hooks.is_empty()).await;
        let saved = saved_before.then_some(seen.mark);
        let ask = seen.hooks[0].clone();

        let mut running = s.hand_over(running, &key, saved).await;
        let mut again = Seen::default();
        run_until(&mut running, &mut again, |seen| !seen.hooks.is_empty()).await;
        assert_eq!(again.hooks, std::slice::from_ref(&ask));
        reply(&running, &ask, HookAnswer::Nothing).await;
        run_until(&mut running, &mut again, |seen| seen.hooks.len() == 2).await;
        assert_eq!(again.hooks[1].point, HookPoint::AfterTool, "asked once");
        reply(&running, &again.hooks[1], HookAnswer::Nothing).await;
        run_until(&mut running, &mut again, |seen| seen.outcome.is_some()).await;
        assert_eq!(again.outcome, Some(TurnOutcome::Completed));
    }
}

#[tokio::test]
async fn an_answered_request_is_not_asked_again_on_replay() {
    let s = Setup::new().await;
    let (mut running, key) = s.counting().await;
    let mut seen = Seen::default();
    run_until(&mut running, &mut seen, |seen| !seen.hooks.is_empty()).await;
    let before_answer = seen.mark;
    reply(&running, &seen.hooks[0], HookAnswer::Nothing).await;
    run_until(&mut running, &mut seen, |seen| seen.hooks.len() == 2).await;

    let mut running = s.hand_over(running, &key, Some(before_answer)).await;
    let mut again = Seen::default();
    run_until(&mut running, &mut again, |seen| !seen.hooks.is_empty()).await;
    assert_eq!(again.hooks, [seen.hooks[1].clone()], "only the open one");
    reply(&running, &again.hooks[0], HookAnswer::Nothing).await;
    run_until(&mut running, &mut again, |seen| seen.outcome.is_some()).await;
}
