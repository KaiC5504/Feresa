//! The Claude driver on a host with tapes, with the fake claude standing in for Claude Code.

use std::path::Path;
use std::sync::{Arc, Once};
use std::time::Duration;

use feresa_agents::claude::{Position, SpawnTag, control, replay};
use feresa_agents::driver::Output;
use feresa_agents::host::{LocalHost, ProcessHost, RecordBody, tape_path};
use feresa_agents::{
    AgentDriver, ClaudeDriver, HookAnswer, Input, Reattach, Running, ThreadStart, find_claude,
};
use feresa_helper_protocol::read_tape;
use feresa_protocol::{
    Decision, ImageInput, ItemBody, ItemId, StepStatus, ThreadEvent, TurnOutcome,
};
use tokio::sync::mpsc;

const FAKE: &str = env!("CARGO_BIN_EXE_feresa-fake-claude");
const WAIT: Duration = Duration::from_secs(60);

struct Setup {
    host: Arc<LocalHost>,
    tapes: tempfile::TempDir,
    folder: tempfile::TempDir,
    driver: ClaudeDriver,
}

async fn setup() -> Setup {
    static ENV: Once = Once::new();
    // SAFETY: set once, before any test of this binary starts a child.
    ENV.call_once(|| unsafe {
        std::env::set_var("FAKE_CLAUDE_INTERVAL_MS", "10");
        std::env::set_var("FAKE_CLAUDE_TASK_MS", "300");
    });
    let tapes = tempfile::tempdir().unwrap();
    let host = LocalHost::new(Some(tapes.path().to_path_buf()));
    let install = find_claude(Some(Path::new(FAKE))).await.unwrap();
    Setup {
        driver: ClaudeDriver {
            install,
            host: host.clone(),
        },
        host,
        tapes,
        folder: tempfile::tempdir().unwrap(),
    }
}

impl Setup {
    async fn start(&self) -> Running {
        let spec = ThreadStart {
            cwd: self.folder.path().to_path_buf(),
            ..ThreadStart::default()
        };
        self.driver.start(spec, "thread-1").await.unwrap()
    }
}

fn send(text: &str, images: Vec<ImageInput>) -> Input {
    Input::Send {
        item_id: ItemId("user-1".into()),
        uuid: "00000000-0000-7000-8000-000000000001".into(),
        text: text.into(),
        images,
    }
}

async fn next(output: &mut mpsc::Receiver<Output>) -> Option<Output> {
    tokio::time::timeout(WAIT, output.recv())
        .await
        .expect("an output within the wait")
}

/// What a test reads from a run: the text as it streamed, the marks, and how it ended.
#[derive(Default)]
struct Seen {
    text: String,
    marks: Vec<Position>,
    approvals: Vec<ItemId>,
    outcome: Option<TurnOutcome>,
    exited: Option<Option<i32>>,
}

impl Seen {
    fn take(&mut self, output: &Output) {
        match output {
            Output::Event(ThreadEvent::TextDelta { text, .. }) => self.text.push_str(text),
            Output::Event(ThreadEvent::TurnEnded { outcome, .. }) => self.outcome = Some(*outcome),
            Output::Event(ThreadEvent::Upsert { item }) => {
                // A text item starts with its first piece; the rest stream as deltas.
                if let ItemBody::AssistantText { text, .. } = &item.body
                    && self.text.is_empty()
                {
                    self.text.push_str(text);
                }
                if let ItemBody::Approval(a) = &item.body
                    && a.state == Decision::Pending
                    && !self.approvals.contains(&item.id)
                {
                    self.approvals.push(item.id.clone());
                }
            }
            Output::Mark(position) => self.marks.push(*position),
            Output::Exited(exit) => self.exited = Some(exit.code),
            _ => {}
        }
    }
}

/// Lets a command through its hooks, as a core with nothing to say does.
async fn pass_hook(input: &mpsc::Sender<Input>, output: &Output) {
    if let Output::Hook(ask) = output {
        let answer = HookAnswer::Nothing;
        let id = ask.id.clone();
        input.send(Input::Hook { id, answer }).await.unwrap();
    }
}

/// Answers every approval with allow, until `done` says so or the output ends.
async fn run_until(running: &mut Running, seen: &mut Seen, done: impl Fn(&Seen) -> bool) -> bool {
    while !done(seen) {
        let Some(output) = next(&mut running.output).await else {
            return false;
        };
        let asked = seen.approvals.len();
        seen.take(&output);
        pass_hook(&running.input, &output).await;
        if seen.approvals.len() > asked {
            let item_id = seen.approvals.last().unwrap().clone();
            running
                .input
                .send(Input::Approval {
                    item_id,
                    decision: Decision::Allowed,
                })
                .await
                .unwrap();
        }
    }
    true
}

fn numbers(to: u32) -> String {
    (1..=to).map(|n| format!("{n}\n")).collect()
}

#[tokio::test]
async fn a_turn_through_the_host_matches_the_direct_path() {
    let s = setup().await;
    let mut running = s.start().await;
    running
        .input
        .send(send("count to 30 slowly", Vec::new()))
        .await
        .unwrap();
    let mut seen = Seen::default();
    assert!(run_until(&mut running, &mut seen, |seen| seen.outcome.is_some()).await);
    assert_eq!(seen.text, numbers(30));
    assert_eq!(seen.approvals.len(), 1, "one approval card");
    assert_eq!(seen.outcome, Some(TurnOutcome::Completed));
    drop(running.input);
    while let Some(output) = next(&mut running.output).await {
        seen.take(&output);
    }
    assert_eq!(seen.exited, Some(Some(0)), "Exited is the last output");
}

#[tokio::test]
async fn marks_follow_every_record_and_input() {
    let s = setup().await;
    let mut running = s.start().await;
    let key = running.link.as_ref().unwrap().key.clone();
    let mut seen = Seen::default();
    // The initialize Write is marked before anything is sent.
    assert!(run_until(&mut running, &mut seen, |seen| !seen.marks.is_empty()).await);
    let before = seen.marks.last().unwrap().writes;
    running.input.send(send("hello", Vec::new())).await.unwrap();
    assert!(
        run_until(&mut running, &mut seen, |seen| {
            seen.marks.iter().any(|mark| mark.writes == before + 1)
        })
        .await
    );
    assert!(run_until(&mut running, &mut seen, |seen| seen.outcome.is_some()).await);
    drop(running.input);
    let mut last = None;
    while let Some(output) = next(&mut running.output).await {
        if let Output::Exited(_) = output {
            assert!(
                matches!(last, Some(Output::Mark(_))),
                "a mark before Exited"
            );
        }
        seen.take(&output);
        last = Some(output);
    }
    assert!(seen.exited.is_some());

    let tape = read_tape(&tape_path(s.tapes.path(), &key)).unwrap();
    let exit = tape.records.last().unwrap();
    assert!(matches!(exit.body, RecordBody::Exit { .. }));
    for record in &tape.records {
        assert!(
            seen.marks.iter().any(|mark| mark.seq == record.seq),
            "no mark for record {}",
            record.seq
        );
    }
    assert!(seen.marks.windows(2).all(|w| w[0].seq <= w[1].seq));
    // The last mark is exactly what a later core would rebuild with nothing left to show.
    let mark = *seen.marks.last().unwrap();
    assert_eq!(mark.seq, exit.seq);
    let tag = SpawnTag::decode(&tape.tag).unwrap();
    let replayed = replay(&tag, &tape.records, mark).unwrap();
    assert!(replayed.live.is_empty(), "{:?}", replayed.live);
    assert!(replayed.unsent.is_empty());
}

#[tokio::test]
async fn a_message_with_large_images_goes_in_chunks() {
    let s = setup().await;
    let mut running = s.start().await;
    let key = running.link.as_ref().unwrap().key.clone();
    let image = ImageInput {
        media_type: "image/png".into(),
        data_base64: "QUJD".repeat(3 << 18),
    };
    running
        .input
        .send(send("what is this?", vec![image.clone()]))
        .await
        .unwrap();
    let mut seen = Seen::default();
    assert!(run_until(&mut running, &mut seen, |seen| seen.outcome.is_some()).await);
    drop(running.input);
    while next(&mut running.output).await.is_some() {}

    let tape = read_tape(&tape_path(s.tapes.path(), &key)).unwrap();
    let pieces: Vec<(bool, &[u8])> = tape
        .records
        .iter()
        .filter_map(|record| match &record.body {
            RecordBody::In {
                tag, last, bytes, ..
            } if tag.contains("\"send\"") => Some((*last, bytes.as_slice())),
            _ => None,
        })
        .collect();
    assert!(pieces.len() > 1, "{} pieces", pieces.len());
    let (finals, rest) = pieces.split_last().unwrap();
    assert!(finals.0 && rest.iter().all(|(last, _)| !last));
    let joined: Vec<u8> = pieces
        .iter()
        .flat_map(|(_, bytes)| *bytes)
        .copied()
        .collect();
    let (_, text, images) = control::parse_user_message(joined.trim_ascii_end()).unwrap();
    assert_eq!(text, "what is this?");
    assert_eq!(images, [image]);
}

#[tokio::test]
async fn detach_leaves_claude_running_with_stdin_open() {
    let s = setup().await;
    let mut running = s.start().await;
    let key = running.link.as_ref().unwrap().key.clone();
    running
        .input
        .send(send("count to 60 slowly", Vec::new()))
        .await
        .unwrap();
    let mut first = Seen::default();
    assert!(
        run_until(&mut running, &mut first, |seen| seen
            .text
            .contains("\n25\n"))
        .await
    );
    running.input.send(Input::Detach).await.unwrap();
    while let Some(output) = next(&mut running.output).await {
        first.take(&output);
    }
    assert_eq!(first.exited, None, "no Exited after Detach");
    let saved = *first.marks.last().unwrap();
    s.host.detach().await;

    // A second core takes it over: the tape first, then what the host kept since.
    let tape = read_tape(&tape_path(s.tapes.path(), &key)).unwrap();
    let info = s
        .host
        .children()
        .into_iter()
        .find(|info| info.key == key.0)
        .unwrap();
    assert!(info.alive, "claude runs on with no core");
    let taped = tape.records.last().unwrap().seq;
    let child = s.host.attach(&key, taped + 1).await.unwrap();
    let reattached = s
        .driver
        .reattach(Reattach {
            child,
            tag: SpawnTag::decode(&tape.tag).unwrap(),
            tape: tape.records,
            saved,
            last_seq: info.last_seq,
        })
        .await
        .unwrap();
    let mut running = reattached.running;
    let mut second = Seen::default();
    assert!(run_until(&mut running, &mut second, |seen| seen.outcome.is_some()).await);
    assert_eq!(second.outcome, Some(TurnOutcome::Completed));
    assert_eq!(
        format!("{}{}", first.text, second.text),
        numbers(60),
        "every number once"
    );
    // Its input stayed open: a new message is answered.
    running.input.send(send("hello", Vec::new())).await.unwrap();
    second.outcome = None;
    assert!(run_until(&mut running, &mut second, |seen| seen.outcome.is_some()).await);
    drop(running.input);
    while let Some(output) = next(&mut running.output).await {
        second.take(&output);
    }
    assert_eq!(second.exited, Some(Some(0)));
}

/// Detaches while the permission card waits, then answers it through the driver that took
/// over, from a save made before the card showed or after.
async fn reattach_mid_permission(saved_before_card: bool) {
    let s = setup().await;
    let mut running = s.start().await;
    let key = running.link.as_ref().unwrap().key.clone();
    running
        .input
        .send(send("count to 12 slowly", Vec::new()))
        .await
        .unwrap();
    let mut first = Seen::default();
    let mut before_card = None;
    while first.approvals.is_empty() {
        let output = next(&mut running.output).await.expect("the card shows");
        first.take(&output);
        if first.approvals.is_empty() {
            before_card = first.marks.last().copied();
        }
    }
    let card = first.approvals[0].clone();
    running.input.send(Input::Detach).await.unwrap();
    while let Some(output) = next(&mut running.output).await {
        first.take(&output);
    }
    assert_eq!(first.outcome, None, "the turn waits for the answer");
    let saved = if saved_before_card {
        before_card.expect("a mark before the card")
    } else {
        *first.marks.last().unwrap()
    };
    s.host.detach().await;

    let tape = read_tape(&tape_path(s.tapes.path(), &key)).unwrap();
    let info = s
        .host
        .children()
        .into_iter()
        .find(|info| info.key == key.0)
        .unwrap();
    let taped = tape.records.last().unwrap().seq;
    let child = s.host.attach(&key, taped + 1).await.unwrap();
    let reattached = s
        .driver
        .reattach(Reattach {
            child,
            tag: SpawnTag::decode(&tape.tag).unwrap(),
            tape: tape.records,
            saved,
            last_seq: info.last_seq,
        })
        .await
        .unwrap();
    let card_shown = |output: &Output| {
        matches!(output, Output::Event(ThreadEvent::Upsert { item })
            if item.id == card
                && matches!(&item.body, ItemBody::Approval(a) if a.state == Decision::Pending))
    };
    assert_eq!(
        reattached.silent.iter().any(card_shown),
        !saved_before_card,
        "the card is already shown only when the save came after it"
    );
    let mut running = reattached.running;
    running
        .input
        .send(Input::Approval {
            item_id: card.clone(),
            decision: Decision::Allowed,
        })
        .await
        .unwrap();
    let mut second = Seen::default();
    let mut shown_again = false;
    let mut ran = false;
    while second.outcome.is_none() {
        let output = next(&mut running.output)
            .await
            .expect("the turn ends once the answer reaches claude");
        pass_hook(&running.input, &output).await;
        shown_again |= card_shown(&output);
        ran |= matches!(&output, Output::Event(ThreadEvent::Upsert { item })
            if matches!(&item.body, ItemBody::ToolStep(step) if step.status == StepStatus::Done));
        second.take(&output);
    }
    assert_eq!(shown_again, saved_before_card);
    assert_eq!(second.outcome, Some(TurnOutcome::Completed));
    assert!(ran, "the allowed command ran");
    drop(running.input);
    while next(&mut running.output).await.is_some() {}

    let tape = read_tape(&tape_path(s.tapes.path(), &key)).unwrap();
    let answered = tape.records.iter().any(|record| {
        matches!(&record.body, RecordBody::In { tag, .. }
            if tag.contains("\"t\":\"approval\"") && tag.contains(&card.0))
    });
    assert!(answered, "the answer was written to claude");
}

#[tokio::test]
async fn reattach_mid_permission_answers_after() {
    reattach_mid_permission(false).await;
}

#[tokio::test]
async fn reattach_mid_permission_answers_after_from_a_save_before_the_card() {
    reattach_mid_permission(true).await;
}
