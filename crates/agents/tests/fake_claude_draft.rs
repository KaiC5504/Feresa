//! The fake `claude` drafting an issue, proposing a batch and finishing a session through the MCP
//! server its command line names, as the end-to-end checks of these cards use them.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use feresa_agents::driver::Output;
use feresa_agents::host::LocalHost;
use feresa_agents::{
    AgentDriver, ClaudeDriver, Input, McpLaunch, Running, ThreadStart, find_claude,
};
use feresa_protocol::{
    Completed, ItemBody, ItemId, StepStatus, ThreadEvent, ThreadState, TurnOutcome,
};

const FAKE: &str = env!("CARGO_BIN_EXE_feresa-fake-claude");
const CHILD: &str = env!("CARGO_BIN_EXE_feresa-test-child");

/// Sends `text` to the fake, with the test child as its `feresa` server, and gives the chat once
/// the turn has ended.
async fn turn(text: &str) -> ThreadState {
    let install = find_claude(Some(Path::new(FAKE))).await.unwrap();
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
            mcp: Some(McpLaunch {
                command: PathBuf::from(CHILD),
                args: vec!["mcp".into()],
            }),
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
            text: text.into(),
            images: Vec::new(),
        })
        .await
        .unwrap();

    let mut state = ThreadState::new();
    let deadline = Instant::now() + Duration::from_secs(60);
    let outcome = loop {
        let next = tokio::time::timeout_at(deadline.into(), output.recv())
            .await
            .expect("the turn ends in time")
            .expect("output stays open while claude runs");
        let event = match next {
            Output::Event(event) => event,
            Output::Exited(exit) => panic!("the fake exited early: {exit:?}"),
            _ => continue,
        };
        state.apply(state.seq + 1, &event).unwrap();
        if let ThreadEvent::TurnEnded { outcome, .. } = event {
            break outcome;
        }
    };
    assert_eq!(outcome, TurnOutcome::Completed);
    state
}

#[tokio::test]
async fn the_fake_says_what_it_is_told() {
    for (message, answer) in [
        ("say see [a page](a.html)", "see [a page](a.html)"),
        ("hi", "ok"),
    ] {
        let state = turn(message).await;
        let said = state.items.iter().find_map(|item| match &item.body {
            ItemBody::AssistantText { text, .. } => Some(text.as_str()),
            _ => None,
        });
        assert_eq!(said, Some(answer));
    }
}

#[tokio::test]
async fn the_fake_drafts_an_issue_through_its_mcp_server() {
    let state = turn("Draft an issue").await;
    let drafts: Vec<&ItemBody> = state
        .items
        .iter()
        .map(|item| &item.body)
        .filter(|body| matches!(body, ItemBody::IssueDraft { .. }))
        .collect();
    assert_eq!(
        drafts,
        [&ItemBody::IssueDraft {
            draft_id: Some("d-fake01".into()),
            title: "[BUG] Fake issue".into(),
            status: StepStatus::Done,
        }]
    );
}

#[tokio::test]
async fn the_fake_proposes_a_batch_through_its_mcp_server() {
    let state = turn("Propose a batch").await;
    let batches: Vec<&ItemBody> = state
        .items
        .iter()
        .map(|item| &item.body)
        .filter(|body| matches!(body, ItemBody::IssueBatch { .. }))
        .collect();
    assert_eq!(
        batches,
        [&ItemBody::IssueBatch {
            issues: vec![1, 2],
            kept: None,
            reason: "Both touch the fake claude.".into(),
            status: StepStatus::Done,
        }]
    );
}

#[tokio::test]
async fn the_fake_finishes_a_session_through_its_mcp_server() {
    let state = turn("Finish the session").await;
    let cards = state.items.iter().map(|item| &item.body);
    let cards: Vec<&ItemBody> = cards
        .filter(|body| matches!(body, ItemBody::SafeToRemove { .. }))
        .collect();
    assert_eq!(
        cards,
        [&ItemBody::SafeToRemove {
            summary: "The fake work is done.".into(),
            facts: vec!["Nothing is still running".into()],
            still_here: Vec::new(),
            completed: vec![Completed {
                issue: None,
                done: vec!["Nothing, slowly".into()],
            }],
            how_to_test: vec!["Look at this card.".into()],
            status: StepStatus::Done,
        }]
    );
}
