//! The fake `claude` the end-to-end checks run in place of Claude Code, driven by today's driver.

use std::path::Path;
use std::time::{Duration, Instant};

use feresa_agents::driver::Output;
use feresa_agents::host::LocalHost;
use feresa_agents::{
    AgentDriver, ClaudeDriver, HookAnswer, Input, Running, ThreadStart, find_claude,
};
use feresa_protocol::{
    Approval, Decision, ItemBody, ItemId, TaskKind, TaskOutcome, ThreadEvent, ThreadState,
    TurnOutcome,
};

const FAKE: &str = env!("CARGO_BIN_EXE_feresa-fake-claude");
const TASK: &str = "Nap then report";

#[tokio::test]
async fn the_fake_goes_through_the_real_driver() {
    // SAFETY: the only test in this binary, and nothing else runs yet to read the environment.
    unsafe {
        std::env::set_var("FAKE_CLAUDE_INTERVAL_MS", "5");
        std::env::set_var("FAKE_CLAUDE_TASK_MS", "300");
    }
    let install = find_claude(Some(Path::new(FAKE))).await.unwrap();
    assert_eq!(install.version, "2.1.999");
    let folder = tempfile::tempdir().unwrap();
    let Running {
        input, mut output, ..
    } = ClaudeDriver {
        install,
        host: LocalHost::new(None),
    }
    .start(
        ThreadStart {
            cwd: folder.path().to_path_buf(),
            ..ThreadStart::default()
        },
        "thread-1",
    )
    .await
    .unwrap();
    input
        .send(Input::Send {
            item_id: ItemId("user-1".into()),
            uuid: "00000000-0000-7000-8000-000000000001".into(),
            text: "count to 30 slowly".into(),
            images: Vec::new(),
        })
        .await
        .unwrap();

    let mut state = ThreadState::new();
    let mut streamed = String::new();
    let mut approvals: Vec<ItemId> = Vec::new();
    let mut outcome = None;
    let mut task_ran = false;
    let mut task_done = false;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !(outcome.is_some() && task_done) {
        let next = tokio::time::timeout_at(deadline.into(), output.recv())
            .await
            .expect("the turn and the task end within 10 s")
            .expect("output stays open while claude runs");
        let event = match next {
            Output::Event(event) => event,
            Output::Exited(exit) => panic!("the fake exited early: {exit:?}"),
            Output::Hook(ask) => {
                let answer = HookAnswer::Nothing;
                input
                    .send(Input::Hook { id: ask.id, answer })
                    .await
                    .unwrap();
                continue;
            }
            _ => continue,
        };
        match &event {
            ThreadEvent::TextDelta { text, .. } => streamed.push_str(text),
            ThreadEvent::Upsert { item } => match &item.body {
                ItemBody::AssistantText { text, .. } if streamed.is_empty() => {
                    streamed.push_str(text)
                }
                ItemBody::Approval(Approval { state, .. }) if !approvals.contains(&item.id) => {
                    assert_eq!(*state, Decision::Pending);
                    approvals.push(item.id.clone());
                    input
                        .send(Input::Approval {
                            item_id: item.id.clone(),
                            decision: Decision::Allowed,
                        })
                        .await
                        .unwrap();
                }
                _ => {}
            },
            ThreadEvent::TurnEnded { outcome: o, .. } => outcome = Some(*o),
            ThreadEvent::Meta { meta } => {
                let task = meta.background_tasks.iter().find(|t| t.name == TASK);
                if let Some(task) = task {
                    assert_eq!(task.kind, TaskKind::Agent);
                    match &task.ended {
                        None => task_ran = true,
                        Some(end) => {
                            assert!(task_ran, "the task ended before it was seen running");
                            assert_eq!(end.outcome, TaskOutcome::Done);
                            task_done = true;
                        }
                    }
                }
            }
            _ => {}
        }
        state.apply(state.seq + 1, &event).unwrap();
    }

    let numbers: String = (1..=30).map(|n| format!("{n}\n")).collect();
    assert_eq!(streamed, numbers, "the text as it streamed");
    let answer: Vec<&str> = state
        .items
        .iter()
        .filter_map(|item| match &item.body {
            ItemBody::AssistantText { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(answer, [numbers.as_str()]);
    assert_eq!(approvals.len(), 1, "one approval card");
    let card = state.items.iter().find(|i| i.id == approvals[0]).unwrap();
    assert!(
        matches!(&card.body, ItemBody::Approval(a) if a.state == Decision::Allowed),
        "{card:?}"
    );
    assert!(
        state.items.iter().any(|item| matches!(
            &item.body,
            ItemBody::ToolStep(step) if step.input["command"] == "echo hi"
        )),
        "the allowed command ran as a step"
    );
    assert_eq!(outcome, Some(TurnOutcome::Completed));

    // It leaves by itself once its input ends, well inside the driver's grace period.
    let closed = Instant::now();
    drop(input);
    let mut exit = None;
    while let Some(next) = tokio::time::timeout(Duration::from_secs(5), output.recv())
        .await
        .expect("the driver ends within 5 s of its input closing")
    {
        if let Output::Exited(e) = next {
            exit = Some(e);
        }
    }
    let exit = exit.expect("Exited is the last output");
    assert_eq!(exit.code, Some(0), "{exit:?}");
    assert!(
        closed.elapsed() < Duration::from_secs(2),
        "{:?}",
        closed.elapsed()
    );
}
