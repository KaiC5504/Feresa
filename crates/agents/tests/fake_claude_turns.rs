//! What the fake `claude` does for Send now and for questions, as the end-to-end checks of the
//! queue and the question card use it.

use std::path::Path;
use std::time::Duration;

use feresa_agents::driver::Output;
use feresa_agents::host::LocalHost;
use feresa_agents::{AgentDriver, ClaudeDriver, Input, Running, ThreadStart, find_claude};
use feresa_protocol::{
    Decision, Item, ItemBody, ItemId, StepStatus, ThreadEvent, ThreadState, TurnOutcome,
};
use tokio::sync::mpsc;

const FAKE: &str = env!("CARGO_BIN_EXE_feresa-fake-claude");
/// Well under the 20 seconds its long command takes.
const LIMIT: Duration = Duration::from_secs(12);

struct Chat {
    input: mpsc::Sender<Input>,
    output: mpsc::Receiver<Output>,
    state: ThreadState,
    outcome: Option<TurnOutcome>,
    _folder: tempfile::TempDir,
}

impl Chat {
    async fn new(text: &str) -> Chat {
        let install = find_claude(Some(Path::new(FAKE))).await.unwrap();
        let driver = ClaudeDriver {
            install,
            host: LocalHost::new(None),
        };
        let folder = tempfile::tempdir().unwrap();
        let spec = ThreadStart {
            cwd: folder.path().to_path_buf(),
            ..ThreadStart::default()
        };
        let Running { input, output, .. } = driver.start(spec, "thread-1").await.unwrap();
        let chat = Chat {
            input,
            output,
            state: ThreadState::new(),
            outcome: None,
            _folder: folder,
        };
        chat.send(1, text).await;
        chat
    }

    async fn send(&self, n: u8, text: &str) {
        let message = Input::Send {
            item_id: ItemId(format!("user-{n}")),
            uuid: format!("00000000-0000-7000-8000-00000000000{n}"),
            text: text.into(),
            images: Vec::new(),
        };
        self.input.send(message).await.unwrap();
    }

    async fn until(&mut self, what: &str, done: impl Fn(&Chat) -> bool) {
        tokio::time::timeout(LIMIT, async {
            while !done(self) {
                match self.output.recv().await.expect("claude runs") {
                    Output::Event(event) => {
                        if let ThreadEvent::TurnEnded { outcome, .. } = &event {
                            self.outcome = Some(*outcome);
                        }
                        self.state.apply(self.state.seq + 1, &event).unwrap();
                    }
                    Output::Exited(exit) => panic!("the fake exited early: {exit:?}"),
                    _ => {}
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("in time: {what}"));
    }

    fn said(&self) -> Vec<&str> {
        let texts = self.state.items.iter().filter_map(|item| match &item.body {
            ItemBody::AssistantText { text, .. } => Some(text.as_str()),
            _ => None,
        });
        texts.collect()
    }
}

fn runs_a_command(item: &Item) -> bool {
    matches!(&item.body, ItemBody::ToolStep(step) if step.status == StepStatus::Running)
}

#[tokio::test]
async fn send_now_moves_the_command_to_the_background_and_is_answered_in_the_same_turn() {
    let mut chat = Chat::new("run a long command").await;
    chat.until("the command runs", |chat| {
        chat.state.items.iter().any(runs_a_command)
    })
    .await;
    chat.send(2, "hello").await;
    let item_id = ItemId("user-2".into());
    chat.input.send(Input::SendNow { item_id }).await.unwrap();
    chat.until("the turn ends", |chat| chat.outcome.is_some())
        .await;
    assert_eq!(chat.outcome, Some(TurnOutcome::Completed));
    assert_eq!(chat.said(), ["ok; read: hello"]);
    let tasks = &chat.state.meta.background_tasks;
    assert!(
        tasks
            .iter()
            .any(|task| task.name == "Build everything" && task.ended.is_none()),
        "the command goes on: {tasks:?}"
    );
}

#[tokio::test]
async fn the_questions_come_with_previews_and_take_their_answers() {
    let mut chat = Chat::new("ask me something").await;
    let asked = |chat: &Chat| {
        chat.state.items.iter().find_map(|item| match &item.body {
            ItemBody::Question(question) => Some((item.id.clone(), question.clone())),
            _ => None,
        })
    };
    chat.until("it asks", |chat| asked(chat).is_some()).await;
    let (item_id, question) = asked(&chat).unwrap();
    let several: Vec<bool> = question.prompts.iter().map(|p| p.multi_select).collect();
    assert_eq!(several, [false, true, false]);
    let mut previews = question.prompts[0].options.iter();
    assert!(previews.all(|o| o.preview.as_deref().is_some_and(|p| p.contains("Nav"))));

    let answers = vec![
        vec!["Top bar".to_string()],
        vec!["Usage".into(), "Issues".into()],
        Vec::new(),
    ];
    let answer = Input::Question {
        item_id,
        answers: answers.clone(),
    };
    chat.input.send(answer).await.unwrap();
    chat.until("the turn ends", |chat| chat.outcome.is_some())
        .await;
    assert_eq!(chat.outcome, Some(TurnOutcome::Completed));
    assert_eq!(chat.said(), ["Thanks."]);
    let (_, question) = asked(&chat).unwrap();
    assert_eq!(question.state, Decision::Allowed);
    assert_eq!(question.answers, Some(answers));
}
