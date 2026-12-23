use feresa_protocol::{Approval, ItemId, Question};
use serde_json::Value;

use super::*;

fn item(id: &str, body: ItemBody) -> Item {
    Item {
        id: ItemId(id.into()),
        turn_id: None,
        parent_id: None,
        at_ms: 5,
        body,
    }
}

fn tool(id: &str, kind: ToolKind, title: &str, detail: Option<&str>, status: StepStatus) -> Item {
    item(
        id,
        ItemBody::ToolStep(ToolStep {
            kind,
            title: title.into(),
            detail: detail.map(str::to_owned),
            status,
            input: Value::Null,
            result: None,
            duration_ms: None,
            elapsed_s: None,
        }),
    )
}

fn thinking(id: &str) -> Item {
    let body = ItemBody::Thinking {
        text: "Hm".into(),
        streaming: false,
    };
    item(id, body)
}

fn reply(id: &str, text: &str) -> Item {
    let body = ItemBody::AssistantText {
        text: text.into(),
        streaming: false,
    };
    item(id, body)
}

fn place() -> Place {
    Place {
        session_id: "s".into(),
        thread_id: "t".into(),
        session_title: "Fix the queue".into(),
        project: "app".into(),
        runs: SessionPlace::Here,
    }
}

fn titles(items: &[Item]) -> Vec<(String, String)> {
    rows(items, &place())
        .into_iter()
        .map(|row| (row.id, row.title))
        .collect()
}

#[test]
fn steps_fold_into_one_row_told_as_the_window_tells_it() {
    use StepStatus::*;
    let items = [
        reply("a", "Looking.\nThen more."),
        thinking("b"),
        tool("c", ToolKind::Read, "queue.rs", Some("src/queue.rs"), Done),
        tool(
            "d",
            ToolKind::Edit,
            "queue.rs",
            Some("src/queue.rs"),
            Failed,
        ),
        tool(
            "e",
            ToolKind::Command,
            "Run the tests",
            Some("cargo test\necho"),
            Running,
        ),
        reply("f", "Done."),
    ];
    let expected = [
        ("a", "Looking."),
        (
            "b",
            "Read 1 file, edited 1 file, thought 1 time, 1 failed · running cargo test",
        ),
        ("f", "Done."),
    ];
    let titles = titles(&items);
    let titles: Vec<(&str, &str)> = titles
        .iter()
        .map(|(i, t)| (i.as_str(), t.as_str()))
        .collect();
    assert_eq!(titles, expected);
    let RowBody::Steps { steps } = &rows(&items, &place())[1].body else {
        panic!("a run is one row of steps");
    };
    let told: Vec<(&str, StepState)> = steps.iter().map(|s| (s.title.as_str(), s.state)).collect();
    assert_eq!(
        told,
        [
            ("Thought", StepState::Done),
            ("Read queue.rs", StepState::Done),
            ("Edited queue.rs", StepState::Failed),
            ("Run the tests", StepState::Running),
        ]
    );
    assert_eq!(steps[3].detail.as_deref(), Some("cargo test\necho"));
}

#[test]
fn only_what_a_sub_agent_asks_gets_a_row_and_raw_items_get_none() {
    let mut step = tool("b", ToolKind::Read, "x", None, StepStatus::Done);
    step.parent_id = Some(ItemId("a".into()));
    let mut asked = item(
        "c",
        ItemBody::Approval(Approval {
            tool_item_id: None,
            kind: ToolKind::Command,
            title: "Remove the build".into(),
            detail: Some("rm -rf build".into()),
            can_allow_for_session: true,
            state: Decision::Pending,
        }),
    );
    asked.parent_id = Some(ItemId("a".into()));
    let raw = ItemBody::Other {
        label: "x".into(),
        raw: Value::Null,
    };
    let items = [thinking("a"), step, item("r", raw), thinking("a2"), asked];
    let rows = rows(&items, &place());
    let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(ids, ["a", "c"]);
    assert_eq!(rows[0].title, "Thought 2 times");
    let RowBody::Ask { ask } = &rows[1].body else {
        panic!("a permission is an ask");
    };
    assert_eq!(ask.state, AskState::Pending);
    assert_eq!(ask.session_title, "Fix the queue");
}

#[test]
fn a_permission_says_what_would_be_done() {
    let title = |kind, title: &str| {
        let body = ItemBody::Approval(Approval {
            tool_item_id: None,
            kind,
            title: title.into(),
            detail: Some("x".into()),
            can_allow_for_session: false,
            state: Decision::Pending,
        });
        match ask(&item("a", body), &place()).unwrap().kind {
            AskKind::Permission { title, command, .. } => (title, command),
            other => panic!("expected a permission, got {other:?}"),
        }
    };
    let is = |text: &str, command| (text.to_owned(), command);
    assert_eq!(title(ToolKind::Command, "Run it"), is("Run it", true));
    assert_eq!(title(ToolKind::Write, "a.rs"), is("Write a.rs", false));
    assert_eq!(
        title(ToolKind::WebFetch, "https://a.b"),
        is("Open https://a.b", false)
    );
    let own = "Claude wants to read a.rs";
    assert_eq!(title(ToolKind::Read, own), is(own, false));
}

#[test]
fn a_message_leaves_out_the_references_its_files_were_sent_as() {
    let message = |text: &str| {
        let body = ItemBody::UserMessage {
            text: text.into(),
            images: vec![],
            mentions: vec![],
            attachments: vec![FileAttachment {
                path: "notes.txt".into(),
                folder: false,
            }],
            queued: true,
            held_back: false,
        };
        rows(&[item("m", body)], &place()).remove(0)
    };
    let row = message("Read this\n\n@notes.txt");
    assert_eq!(row.title, "Read this");
    assert_eq!(
        row.body,
        RowBody::You {
            text: "Read this".into(),
            pictures: 0,
            picture_ids: Vec::new(),
            files: vec!["notes.txt".into()],
            queued: true,
        }
    );
    assert_eq!(message("@notes.txt").title, "Files");
}

#[test]
fn home_says_what_goes_on_in_a_few_words() {
    let doing = |item: Item| doing(&item.body);
    let running = |kind, title, detail| tool("a", kind, title, detail, StepStatus::Running);
    assert_eq!(
        doing(running(ToolKind::Edit, "queue.rs", None)).as_deref(),
        Some("Editing queue.rs")
    );
    assert_eq!(
        doing(running(
            ToolKind::Command,
            "Run the tests",
            Some("cargo test")
        ))
        .as_deref(),
        Some("Running cargo test")
    );
    assert_eq!(doing(reply("a", "Done.")), None);
    let done = tool("a", ToolKind::Edit, "queue.rs", None, StepStatus::Done);
    assert_eq!(doing(done), None);
}

#[test]
fn a_question_without_words_still_has_a_title() {
    let body = ItemBody::Question(Question {
        prompts: vec![],
        answers: None,
        state: Decision::Pending,
    });
    assert!(!rows(&[item("q", body)], &place())[0].title.is_empty());
}

#[test]
fn an_ask_to_delete_is_named_by_how_many_folders_it_shows() {
    let named = |status, folders: &[&str]| {
        let folders = folders.iter().map(|one| (*one).to_owned()).collect();
        let body = ItemBody::DeleteAsk { folders, status };
        rows(&[item("d", body)], &place()).remove(0).title
    };
    let working = "Looking at the folders to delete";
    assert_eq!(named(StepStatus::Running, &[]), working);
    assert_eq!(
        named(StepStatus::Failed, &[]),
        "No folder to delete was shown"
    );
    assert_eq!(named(StepStatus::Done, &["a"]), "Asks to delete a folder");
    assert_eq!(
        named(StepStatus::Done, &["a", "b"]),
        "Asks to delete 2 folders"
    );
}

#[test]
fn a_finish_check_is_named_by_what_it_found() {
    let named = |status| {
        let body = ItemBody::SafeToRemove {
            summary: "The queue is fixed.".into(),
            facts: Vec::new(),
            still_here: Vec::new(),
            status,
        };
        let row = rows(&[item("f", body)], &place()).remove(0);
        assert!(matches!(row.body, RowBody::Unknown));
        row.title
    };
    assert_eq!(
        named(StepStatus::Running),
        "Checking whether this session can go"
    );
    assert_eq!(named(StepStatus::Failed), "Not safe to remove yet");
    assert_eq!(named(StepStatus::Done), "Found safe to remove");
}
