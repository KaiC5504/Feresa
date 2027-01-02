use feresa_protocol::{
    Approval, Completed, GithubKind, ItemId, KeptIssue, ProjectId, Question, ThreadId,
};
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
        is_git: true,
        runs: SessionPlace::Here,
        drafts: Vec::new(),
        suggestions: Vec::new(),
        issue_titles: Vec::new(),
        device: None,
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
fn a_call_feresa_held_is_not_told_as_failed() {
    let failed = |id, message: &str| {
        let mut step = tool(id, ToolKind::Command, "Build", None, StepStatus::Failed);
        let ItemBody::ToolStep(body) = &mut step.body else {
            unreachable!()
        };
        body.result = Some(ToolResult::Error {
            message: message.into(),
        });
        step
    };
    let agent = |id, summary: &str| {
        let body = ItemBody::Subagent {
            label: "Explore".into(),
            prompt: "Look".into(),
            status: StepStatus::Failed,
            background: false,
            latest_step: None,
            summary: Some(summary.into()),
        };
        item(id, body)
    };
    let held = "PreToolUse:Bash hook error: Feresa held this call; nothing is wrong with it.";
    let stopped = "PreToolUse:Bash hook error: Feresa stopped this: it posts the issue.";
    let agent_held =
        "PreToolUse:Agent hook error: Feresa held this call; nothing is wrong with it.";
    let items = [
        failed("a", held),
        failed("b", stopped),
        agent("c", agent_held),
    ];
    assert_eq!(titles(&items)[0].1, "Ran 2 commands, started 1 agent");
    let items = [
        failed("a", "Exit code 1\nFeresa held this call"),
        agent("b", "Out of turns"),
        failed(
            "c",
            "PreToolUse:Bash hook error: Feresa could not read this command, so it was not run.",
        ),
        failed("d", "Feresa did not answer in time."),
    ];
    assert_eq!(
        titles(&items)[0].1,
        "Ran 3 commands, started 1 agent, 4 failed"
    );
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
            held: None,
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
            held: None,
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
fn a_held_command_says_why_and_what_claude_makes_of_it() {
    let told = |why: &str, check| {
        let body = ItemBody::Approval(Approval {
            tool_item_id: None,
            kind: ToolKind::Command,
            title: "Feresa held this command. Run it?".into(),
            detail: Some(format!("{why}\n\nsh fix.sh")),
            can_allow_for_session: false,
            state: Decision::Pending,
            held: Some(HeldCommand {
                why: why.into(),
                check,
            }),
        });
        match ask(&item("a", body), &place()).unwrap().kind {
            AskKind::Permission {
                detail: Some(detail),
                held: Some(held),
                ..
            } => {
                assert_eq!(detail, format!("{}\n\nsh fix.sh", held.why));
                held
            }
            other => panic!("expected a held command, got {other:?}"),
        }
    };
    // What hides or turns text around is shown, wherever the words come from.
    let held = told("It runs a\u{202e}b.", HeldCheck::Reading);
    assert_eq!(held.why, "It runs a\u{fffd}b.");
    assert_eq!(held.check, phone::HeldCheck::Reading);
    for (verdict, as_told) in [
        (OutsideVerdict::LooksFine, phone::HeldVerdict::LooksFine),
        (OutsideVerdict::NotSure, phone::HeldVerdict::NotSure),
        (OutsideVerdict::DontAllow, phone::HeldVerdict::DontAllow),
    ] {
        let why = "It gets\u{200b} a file.".into();
        let said = phone::HeldCheck::Said {
            verdict: as_told,
            why: "It gets\u{fffd} a file.".into(),
        };
        assert_eq!(told("W", HeldCheck::Said { verdict, why }).check, said);
    }
    let problem = "No answer.\u{1b}".into();
    let failed = phone::HeldCheck::Failed {
        problem: "No answer.\u{fffd}".into(),
    };
    assert_eq!(told("W", HeldCheck::Failed { problem }).check, failed);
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
            given: true,
            worked: None,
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
            given: true,
            worked: None,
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
        Some("Run the tests")
    );
    let unnamed = running(ToolKind::Command, "cargo test", Some("cargo test"));
    assert_eq!(doing(unnamed).as_deref(), Some("Running cargo test"));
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
fn an_ask_to_delete_shows_the_folders_it_is_about() {
    let named = |status, folders: &[&str]| {
        let folders: Vec<String> = folders.iter().map(|one| (*one).to_owned()).collect();
        let body = ItemBody::DeleteAsk {
            folders: folders.clone(),
            status,
        };
        let row = rows(&[item("d", body)], &place()).remove(0);
        let RowBody::Card { card } = row.body else {
            panic!("it is a card");
        };
        assert_eq!(card.lines, folders);
        row.title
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
        "Asks to delete folders"
    );
}

#[test]
fn a_finish_check_is_named_by_what_it_found() {
    let named = |status| {
        let body = ItemBody::SafeToRemove {
            summary: "The queue is fixed.".into(),
            facts: vec!["Nothing is unsaved".into()],
            still_here: vec!["C:\\old".into()],
            completed: vec![
                Completed {
                    issue: Some(12),
                    done: vec!["Messages keep their order".into()],
                },
                Completed {
                    issue: None,
                    done: vec!["The guide is shorter".into()],
                },
            ],
            how_to_test: vec!["Send two messages.".into()],
            status,
        };
        let row = rows(&[item("f", body)], &place()).remove(0);
        let RowBody::Card { card } = row.body else {
            panic!("it is a card");
        };
        assert_eq!(card.text, "The queue is fixed.");
        assert_eq!(
            card.lines,
            [
                "#12: Messages keep their order",
                "The guide is shorter",
                "To test: Send two messages.",
                "Nothing is unsaved",
                "Still here: C:\\old"
            ]
        );
        assert_eq!(
            card.kind == PcCardKind::SafeToRemove,
            status == StepStatus::Done
        );
        row.title
    };
    assert_eq!(
        named(StepStatus::Running),
        "Checking whether this session can go"
    );
    assert_eq!(named(StepStatus::Failed), "Not safe to remove yet");
    assert_eq!(named(StepStatus::Done), "Safe to remove");
}

#[test]
fn a_batch_names_its_issues_as_far_as_they_are_known() {
    let place = Place {
        issue_titles: vec![(7, "Uploads vanish".into()), (8, "Another".into())],
        ..place()
    };
    let body = ItemBody::IssueBatch {
        issues: vec![7, 9],
        kept: None,
        reason: "Both touch the queue.".into(),
        status: StepStatus::Done,
    };
    let row = rows(&[item("b", body)], &place).remove(0);
    let RowBody::Card { card } = row.body else {
        panic!("it is a card");
    };
    assert_eq!(card.lines, ["#7 Uploads vanish", "#9"]);
    assert_eq!(row.title, "Issues for one session: #7, #9");

    let kept_here = ItemBody::IssueBatch {
        issues: vec![7, 8],
        kept: Some(vec![KeptIssue {
            number: 7,
            title: "Crash on save".into(),
        }]),
        reason: "Both touch the queue.".into(),
        status: StepStatus::Done,
    };
    let row = rows(&[item("b", kept_here)], &place).remove(0);
    let RowBody::Card { card } = row.body else {
        panic!("it is a card");
    };
    assert_eq!(card.lines, ["#7 Crash on save", "#8"]);
}

#[test]
fn a_draft_issue_is_shown_as_it_stands_now() {
    let draft = IssueDraft {
        id: "d-abc234".into(),
        project_id: ProjectId("p".into()),
        thread_id: None,
        title: "Uploads vanish after a failure".into(),
        body: "They should be tried again.".into(),
        labels: vec!["bug".into()],
        assignees: Vec::new(),
        state: DraftState::Draft,
        posted: None,
        created_ms: 0,
        updated_ms: 0,
    };
    let drafted = |draft_id: Option<&str>, status| {
        let body = ItemBody::IssueDraft {
            draft_id: draft_id.map(Into::into),
            title: "Uploads vanish".into(),
            status,
        };
        item("d", body)
    };
    let shown = |item: Item, drafts: Vec<IssueDraft>| {
        let place = Place { drafts, ..place() };
        let row = rows(&[item], &place).remove(0);
        let RowBody::Card { card } = row.body else {
            panic!("it is a card");
        };
        (row.title, card)
    };
    let (title, card) = shown(drafted(None, StepStatus::Running), vec![draft.clone()]);
    assert_eq!(title, "Draft issue: Uploads vanish");
    assert_eq!(
        (card.text.as_str(), card.note.as_str()),
        ("", "Being drafted")
    );

    let known = || drafted(Some("d-abc234"), StepStatus::Done);
    let (title, card) = shown(known(), vec![draft.clone()]);
    assert_eq!(title, "Draft issue: Uploads vanish after a failure");
    assert_eq!(card.text, "They should be tried again.");
    assert_eq!(card.lines, ["bug"]);
    assert_eq!(card.state, PcCardState::Open);

    let posted = IssueDraft {
        state: DraftState::Posted,
        posted: Some(GithubLink {
            kind: GithubKind::Issue,
            number: 131,
            title: String::new(),
            url: "https://github.com/o/app/issues/131".into(),
            state: None,
            head: None,
        }),
        ..draft.clone()
    };
    let (title, card) = shown(known(), vec![posted.clone()]);
    assert_eq!(title, "#131 Posted: Uploads vanish after a failure");
    assert_eq!(card.label, "#131 Posted");
    assert_eq!(card.state, PcCardState::Done);
    assert_eq!(card.lines, ["bug"]);

    let mut kept_here = posted;
    kept_here.posted.as_mut().unwrap().url.clear();
    let (_, card) = shown(known(), vec![kept_here]);
    assert_eq!(card.label, "#131 on your PC");

    let discarded = IssueDraft {
        state: DraftState::Discarded,
        ..draft
    };
    for (drafts, label) in [
        (vec![discarded], "Discarded"),
        (Vec::new(), "This draft is gone"),
    ] {
        let (_, card) = shown(known(), drafts);
        assert_eq!(card.label, label);
        assert_eq!(card.state, PcCardState::Closed);
        assert!(card.text.is_empty() && card.lines.is_empty());
    }
}

#[test]
fn a_command_after_a_merge_can_be_decided_while_it_is_open_and_here() {
    let it = AfterMerge {
        id: "a-k3x9qa".into(),
        revision: 1,
        thread_id: ThreadId("t".into()),
        project_id: ProjectId("p".into()),
        project: "Lighthouse".into(),
        command: "pwsh new.ps1\u{202e}".into(),
        why: "It has a new name.".into(),
        about: None,
        before: Some("pwsh old.ps1".into()),
        app_paths: None,
        app_paths_before: None,
        state: AfterMergeState::Open,
    };
    let shown = |it: &AfterMerge, runs| {
        let body = ItemBody::AfterMergeCard {
            suggestion_id: Some(it.id.clone()),
            command: "what the chat said".into(),
            status: StepStatus::Done,
        };
        let place = Place {
            suggestions: vec![it.clone()],
            runs,
            ..place()
        };
        match rows(&[item("m", body)], &place).remove(0).body {
            RowBody::Card { card } => card,
            _ => panic!("it is a card"),
        }
    };
    let card = shown(&it, SessionPlace::Here);
    assert_eq!(card.title, "Run this after a merge in Lighthouse?");
    let proposal = card.proposal.unwrap();
    assert_eq!(proposal.id.as_deref(), Some("a-k3x9qa"));
    assert_eq!(proposal.why, "It has a new name.");
    assert_eq!(proposal.now.unwrap().command, "pwsh old.ps1");
    assert_eq!(proposal.new.command, "pwsh new.ps1\u{fffd}");

    let device = "Laptop".to_owned();
    let card = shown(&it, SessionPlace::Moving { device });
    assert_eq!(card.proposal.unwrap().id, None);
    assert_eq!(card.note, "Approve or decline it on your PC");

    for (state, now, note) in [
        (
            AfterMergeState::Approved,
            PcCardState::Done,
            "Runs after every merge",
        ),
        (AfterMergeState::Declined, PcCardState::Closed, "Declined"),
        (
            AfterMergeState::Replaced,
            PcCardState::Closed,
            "A newer card has the latest command",
        ),
    ] {
        let card = shown(
            &AfterMerge {
                state,
                ..it.clone()
            },
            SessionPlace::Here,
        );
        assert_eq!((card.state, card.note.as_str()), (now, note));
        assert_eq!(card.proposal.unwrap().id, None);
    }

    let described = AfterMerge {
        about: Some("Stages the newest build".into()),
        before: Some(it.command.clone()),
        ..it.clone()
    };
    let card = shown(&described, SessionPlace::Here);
    assert_eq!(
        card.lines,
        ["While it runs, the bar says “Stages the newest build”."]
    );
    let proposal = card.proposal.unwrap();
    assert!(proposal.now.is_none());
    assert_eq!(proposal.new.label, "");

    let install = AfterMerge {
        app_paths: Some(vec!["ios".into(), "crates/phone".into()]),
        app_paths_before: Some(Vec::new()),
        ..it
    };
    let card = shown(&install, SessionPlace::Here);
    assert_eq!(
        card.title,
        "Install the iPhone app after a merge in Lighthouse?"
    );
    assert_eq!(
        card.lines,
        ["Installed only when ios or crates/phone changes"]
    );
    assert_eq!(
        card.proposal.unwrap().now.unwrap().label,
        "Runs now, after every merge, until you approve"
    );
}

#[test]
fn what_only_a_device_decides_names_it_when_the_phone_has_several() {
    let draft = IssueDraft {
        id: "d".into(),
        project_id: ProjectId("p".into()),
        thread_id: None,
        title: "Uploads vanish".into(),
        body: String::new(),
        labels: Vec::new(),
        assignees: Vec::new(),
        state: DraftState::Draft,
        posted: None,
        created_ms: 0,
        updated_ms: 0,
    };
    let status = StepStatus::Done;
    let items = [
        item(
            "draft",
            ItemBody::IssueDraft {
                draft_id: Some("d".into()),
                title: String::new(),
                status,
            },
        ),
        item(
            "batch",
            ItemBody::IssueBatch {
                issues: vec![7],
                kept: None,
                reason: String::new(),
                status,
            },
        ),
        item(
            "safe",
            ItemBody::SafeToRemove {
                summary: String::new(),
                facts: Vec::new(),
                still_here: Vec::new(),
                completed: Vec::new(),
                how_to_test: Vec::new(),
                status,
            },
        ),
        item(
            "folders",
            ItemBody::DeleteAsk {
                folders: vec!["C:\\old".into()],
                status,
            },
        ),
        item(
            "skill",
            ItemBody::SkillCard {
                skill_id: None,
                name: "tidy".into(),
                status,
            },
        ),
    ];
    let notes = |device: Option<&str>| {
        let place = Place {
            drafts: vec![draft.clone()],
            device: device.map(Into::into),
            ..place()
        };
        let note = |row: Row| match row.body {
            RowBody::Card { card } => card.note,
            _ => panic!("it is a card"),
        };
        rows(&items, &place)
            .into_iter()
            .map(note)
            .collect::<Vec<_>>()
    };
    for (device, pc) in [(None, "your PC"), (Some("Laptop"), "Laptop")] {
        assert_eq!(
            notes(device),
            [
                format!("Edit and post it on {pc}"),
                format!("Start it on {pc}"),
                format!("Delete it with the bin on Home, or on {pc}"),
                format!("Only {pc} deletes them"),
                format!("Read its review and decide on {pc}"),
            ]
        );
    }
}
