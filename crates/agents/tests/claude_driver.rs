//! The Claude driver's run loop, with the test child standing in for claude.

use std::path::Path;
use std::time::{Duration, Instant};

use feresa_agents::driver::Output;
use feresa_agents::host::LocalHost;
use feresa_agents::{AgentDriver, ClaudeDriver, Input, Running, ThreadStart, find_claude};
use feresa_protocol::{ImageInput, ItemId};
use tokio::sync::mpsc;

const CHILD: &str = env!("CARGO_BIN_EXE_feresa-test-child");

/// The driver with the test child as a CLI that never reads its input.
async fn start_deaf() -> Running {
    let install = find_claude(Some(Path::new(CHILD))).await.unwrap();
    ClaudeDriver {
        install,
        host: LocalHost::new(None),
    }
    .start(
        ThreadStart {
            cwd: std::env::temp_dir(),
            ..ThreadStart::default()
        },
        "thread-1",
    )
    .await
    .unwrap()
}

/// A message far bigger than a pipe holds, so writing it can only finish if the child reads.
fn huge_send() -> Input {
    let image = ImageInput {
        media_type: "image/png".into(),
        data_base64: "A".repeat(8 << 20),
    };
    Input::Send {
        item_id: ItemId("user-1".into()),
        text: "what is this?".into(),
        images: vec![image],
        uuid: "uuid-1".into(),
    }
}

/// Every output until the driver ends, and the last one.
async fn last_output(output: &mut mpsc::Receiver<Output>) -> Option<Output> {
    tokio::time::timeout(Duration::from_secs(60), async {
        let mut last = None;
        while let Some(next) = output.recv().await {
            last = Some(next);
        }
        last
    })
    .await
    .expect("the driver ends")
}

#[tokio::test]
async fn a_cli_that_never_reads_its_input_still_ends_when_input_is_dropped() {
    let running = start_deaf().await;
    running.input.send(huge_send()).await.unwrap();
    feresa_testing::pause(
        Duration::from_millis(300),
        "the pipe fills up; a CLI that reads late only makes this easier",
    )
    .await;
    let dropped = Instant::now();
    drop(running.input);
    let mut output = running.output;
    let last = last_output(&mut output).await;
    assert!(matches!(last, Some(Output::Exited(_))), "{last:?}");
    assert!(
        dropped.elapsed() < Duration::from_secs(30),
        "took {:?}",
        dropped.elapsed()
    );
}

#[tokio::test]
async fn a_cli_that_stops_reading_is_ended_once_its_input_queue_fills() {
    let Running {
        input, mut output, ..
    } = start_deaf().await;
    // Past the host's 16 MiB stdin queue.
    for _ in 0..3 {
        input.send(huge_send()).await.unwrap();
    }
    let flooded = Instant::now();
    let ended = tokio::spawn(async move {
        let last = last_output(&mut output).await;
        (last, flooded.elapsed())
    });
    // Each stop queues a line behind the write that cannot finish. Once the driver has ended,
    // sends fail.
    for _ in 0..10_000 {
        if input.send(Input::Stop).await.is_err() {
            break;
        }
    }
    let (last, took) = ended.await.unwrap();
    assert!(matches!(last, Some(Output::Exited(_))), "{last:?}");
    assert!(took < Duration::from_secs(30), "took {took:?}");
    // The input was never dropped: the full queue alone ended the agent.
    drop(input);
}

#[tokio::test]
async fn kill_ends_the_cli_at_once_and_exited_comes_last() {
    let mut took = Vec::new();
    // A busy PC can make one slow, but none is this quick after the grace period an ended input
    // gets.
    while took.len() < 10 && !took.iter().any(|took| *took < Duration::from_secs(2)) {
        let Running {
            input, mut output, ..
        } = start_deaf().await;
        feresa_testing::pause(
            Duration::from_millis(300),
            "the pipe fills up; one try of ten is enough",
        )
        .await;
        let killed = Instant::now();
        input.send(Input::Kill).await.unwrap();
        let last = last_output(&mut output).await;
        assert!(matches!(last, Some(Output::Exited(_))), "{last:?}");
        took.push(killed.elapsed());
        drop(input);
    }
    assert!(took[took.len() - 1] < Duration::from_secs(2), "{took:?}");
}
