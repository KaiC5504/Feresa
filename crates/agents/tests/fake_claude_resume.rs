//! The fake `claude` killed in the middle of a turn and resumed, as Claude Code is when a chat's
//! turn is cut off.

use std::path::Path;
use std::time::Duration;

use feresa_agents::driver::Output;
use feresa_agents::host::LocalHost;
use feresa_agents::{AgentDriver, ClaudeDriver, Input, Running, ThreadStart, find_claude};
use feresa_protocol::{ItemId, ThreadEvent};
use tokio::sync::mpsc;

const FAKE: &str = env!("CARGO_BIN_EXE_feresa-fake-claude");

fn message(id: &str, text: &str) -> Input {
    Input::Send {
        item_id: ItemId(id.into()),
        text: text.into(),
        images: Vec::new(),
        uuid: format!("uuid-{id}"),
    }
}

async fn until(output: &mut mpsc::Receiver<Output>, wanted: impl Fn(&Output) -> bool) {
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let next = output.recv().await.expect("the fake runs on");
            if wanted(&next) {
                return;
            }
        }
    })
    .await
    .expect("said within 10 s");
}

fn turn_started(output: &Output) -> bool {
    matches!(output, Output::Event(ThreadEvent::TurnStarted { .. }))
}

fn turn_ended(output: &Output) -> bool {
    matches!(output, Output::Event(ThreadEvent::TurnEnded { .. }))
}

#[tokio::test]
async fn a_kill_loses_what_waited_and_the_resumed_turn_takes_messages() {
    let folder = tempfile::tempdir().unwrap();
    let driver = ClaudeDriver {
        install: find_claude(Some(Path::new(FAKE))).await.unwrap(),
        host: LocalHost::new(None),
    };
    let mut start = ThreadStart {
        cwd: folder.path().to_path_buf(),
        ..ThreadStart::default()
    };
    let Running {
        input, mut output, ..
    } = driver.start(start.clone(), "thread-1").await.unwrap();
    input
        .send(message("first", "count to 500 slowly"))
        .await
        .unwrap();
    until(&mut output, turn_started).await;
    input.send(message("lost", "ok?")).await.unwrap();
    until(&mut output, |output| {
        matches!(output, Output::Event(ThreadEvent::TextDelta { .. }))
    })
    .await;
    input.send(Input::Kill).await.unwrap();
    while output.recv().await.is_some() {}

    start.resume = Some("0197f3c2-5f0e-7d11-9c1a-3b6f0d2e4a55".into());
    start.continue_interrupted = true;
    let Running {
        input, mut output, ..
    } = driver.start(start, "thread-1").await.unwrap();
    until(&mut output, |output| {
        assert!(!matches!(output, Output::Commands(_)));
        turn_started(output)
    })
    .await;
    until(&mut output, turn_ended).await;
    let more = tokio::time::timeout(Duration::from_millis(500), until(&mut output, turn_started));
    assert!(more.await.is_err(), "the message that waited was kept");

    input.send(message("again", "ok?")).await.unwrap();
    until(&mut output, turn_ended).await;
}
