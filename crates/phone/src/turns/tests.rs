use feresa_phone_protocol::{
    About, Ask, AskState, Compacting, PcCard, PcCardKind, PcCardState, StepKind,
};

use super::*;

fn row(id: &str, at_ms: i64, body: RowBody) -> Row {
    Row {
        id: id.into(),
        at_ms,
        title: id.into(),
        body,
    }
}

fn you(id: &str, at_ms: i64, worked: Option<Worked>) -> Row {
    let body = RowBody::You {
        text: id.into(),
        pictures: 0,
        picture_ids: Vec::new(),
        files: Vec::new(),
        queued: false,
        given: false,
        worked,
    };
    row(id, at_ms, body)
}

fn queued(id: &str, at_ms: i64) -> Row {
    let mut row = you(id, at_ms, None);
    if let RowBody::You { queued, .. } = &mut row.body {
        *queued = true;
    }
    row
}

fn says(id: &str, at_ms: i64, turn: &str, length: usize) -> Row {
    let body = RowBody::Reply {
        text: "x".repeat(length),
        streaming: false,
        turn: Some(turn.into()),
    };
    row(id, at_ms, body)
}

fn step(title: &str, state: StepState) -> Step {
    Step {
        title: title.into(),
        detail: None,
        state,
        thought: false,
        kind: StepKind::Other,
    }
}

fn steps(id: &str, at_ms: i64, states: &[StepState]) -> Row {
    let steps = states.iter().map(|state| step("Review", *state)).collect();
    row(id, at_ms, RowBody::Steps { steps })
}

fn thought(id: &str, at_ms: i64) -> Row {
    let steps = vec![Step {
        thought: true,
        kind: StepKind::Other,
        ..step("Thought", StepState::Done)
    }];
    row(id, at_ms, RowBody::Steps { steps })
}

fn notice(id: &str, at_ms: i64, error: bool, kind: NoticeKind) -> Row {
    let body = RowBody::Notice {
        text: id.into(),
        error,
        kind,
        compacted: None,
    };
    row(id, at_ms, body)
}

fn asks(id: &str, at_ms: i64, kind: AskKind) -> Row {
    let ask = Ask {
        session_id: "s".into(),
        thread_id: "t".into(),
        item_id: id.into(),
        session_title: String::new(),
        project: String::new(),
        at_ms,
        state: AskState::Allowed,
        kind,
    };
    row(id, at_ms, RowBody::Ask { ask })
}

fn question(id: &str, at_ms: i64) -> Row {
    let kind = AskKind::Question {
        prompts: Vec::new(),
        answers: None,
    };
    asks(id, at_ms, kind)
}

fn permission(id: &str, at_ms: i64) -> Row {
    let kind = AskKind::Permission {
        title: String::new(),
        detail: None,
        command: false,
        can_allow_for_session: false,
        held: None,
    };
    asks(id, at_ms, kind)
}

fn took(ms: u64, outcome: Outcome) -> Option<Worked> {
    Some(Worked {
        ms,
        since_ms: None,
        outcome: Some(outcome),
    })
}

const DONE: StepState = StepState::Done;

fn page(rows: Vec<Row>, running: bool) -> ChatPage {
    ChatPage {
        thread_id: "t".into(),
        session_id: "s".into(),
        title: String::new(),
        project: String::new(),
        mark: if running { Mark::Running } else { Mark::Idle },
        first_item: 0,
        rows,
        about: Some(About {
            can_stop: running,
            ..About::default()
        }),
        read: None,
    }
}

fn read_to(to_ms: i64, page: ChatPage) -> ChatPage {
    let after = Vec::new();
    ChatPage {
        read: Some(ReadMark { to_ms, after }),
        ..page
    }
}

/// The lines in short: `Worked ›` for a fold, `-` before a row with a line above it, `*` for a
/// new one.
fn drawn(page: ChatPage, reader: &Reader) -> Vec<String> {
    let lines = drawn_chat(page, reader.clone()).lines;
    let short = |line: Line| match line {
        Line::Turn { turn, .. } => {
            let fold = match (turn.folds, turn.open) {
                (false, _) => "",
                (true, false) => " ›",
                (true, true) => " v",
            };
            format!("{:?}{fold}", turn.state)
        }
        Line::Row { row, mark, .. } => match mark {
            None => row.id,
            Some(mark) if mark.is_new => format!("*{}", row.id),
            Some(_) => format!("-{}", row.id),
        },
    };
    lines.into_iter().map(short).collect()
}

fn folded(rows: Vec<Row>) -> Vec<String> {
    drawn(page(rows, false), &Reader::default())
}

fn turns(page: ChatPage) -> Vec<Turn> {
    let lines = drawn_chat(page, Reader::default()).lines.into_iter();
    lines
        .filter_map(|line| match line {
            Line::Turn { turn, .. } => Some(turn),
            Line::Row { .. } => None,
        })
        .collect()
}

fn finished() -> Vec<Row> {
    vec![
        you("m", 0, took(224_000, Outcome::Completed)),
        says("lead", 1, "a", 9),
        steps("s", 2, &[DONE, DONE]),
        says("answer", 3, "a", 9),
    ]
}

#[test]
fn a_finished_turn_folds_to_its_answer_until_it_is_opened() {
    assert_eq!(folded(finished()), ["m", "Completed ›", "answer"]);
    let reader = Reader {
        open: vec!["turn:m".into()],
        ..Reader::default()
    };
    assert_eq!(
        drawn(page(finished(), false), &reader),
        ["m", "Completed v", "lead", "s", "answer"]
    );
    let turn = turns(page(finished(), false)).remove(0);
    assert_eq!((turn.ms, turn.at_ms, turn.bare), (224_000, Some(3), false));
}

#[test]
fn nothing_folds_while_the_agent_works() {
    let mut rows = finished();
    rows[0] = you(
        "m",
        0,
        Some(Worked {
            since_ms: Some(50),
            ..Worked::default()
        }),
    );
    let chat = drawn_chat(page(rows.clone(), true), Reader::default());
    assert_eq!(chat.live.as_deref(), Some("turn:m"));
    assert_eq!(
        drawn(page(rows.clone(), true), &Reader::default()),
        ["m", "Working", "lead", "s", "answer"]
    );
    assert_eq!(turns(page(rows, true))[0].since_ms, Some(50));
}

#[test]
fn a_turn_woken_by_a_background_agent_keeps_what_was_finished_folded() {
    let mut rows = finished();
    rows[0] = you(
        "m",
        0,
        Some(Worked {
            ms: 30,
            since_ms: Some(100),
            outcome: Some(Outcome::Completed),
        }),
    );
    rows.push(says("more", 100, "b", 9));
    assert_eq!(
        drawn(page(rows.clone(), true), &Reader::default()),
        ["m", "Working ›", "answer", "-more"]
    );
    assert_eq!(turns(page(rows, true))[0].since_ms, Some(70));
}

#[test]
fn what_the_owner_answers_or_must_see_stays() {
    let rows = vec![
        you("m", 0, took(1, Outcome::Completed)),
        says("hidden", 1, "a", 9),
        steps("s1", 2, &[DONE]),
        says("leads in", 3, "a", 9),
        thought("t", 3),
        question("q", 4),
        steps("s2", 5, &[DONE]),
        permission("p", 6),
        notice("retried", 7, true, NoticeKind::Other),
        notice("compacted", 8, false, NoticeKind::Compaction),
        steps("s3", 9, &[DONE]),
        row(
            "card",
            10,
            RowBody::Card {
                card: PcCard {
                    kind: PcCardKind::DraftIssue,
                    label: String::new(),
                    title: String::new(),
                    text: String::new(),
                    lines: Vec::new(),
                    note: String::new(),
                    state: PcCardState::Open,
                    proposal: None,
                },
            },
        ),
        row("newer", 11, RowBody::Unknown),
        steps("s4", 12, &[DONE]),
        says("answer", 13, "a", 9),
        notice("last", 14, false, NoticeKind::Other),
    ];
    assert_eq!(
        folded(rows),
        [
            "m",
            "Completed ›",
            "leads in",
            "q",
            "p",
            "compacted",
            "card",
            "newer",
            "answer",
            "last"
        ]
    );
}

#[test]
fn a_turn_that_was_cut_short_has_no_answer_before_its_last_steps() {
    let cut = |outcome| {
        folded(vec![
            you("m", 0, took(1, outcome)),
            says("lead", 1, "a", 9),
            steps("s", 2, &[DONE]),
            notice("why", 3, true, NoticeKind::Other),
        ])
    };
    assert_eq!(cut(Outcome::Stopped), ["m", "Stopped ›", "why"]);
    assert_eq!(cut(Outcome::Failed), ["m", "Failed ›", "why"]);
    assert_eq!(cut(Outcome::Completed), ["m", "Completed ›", "lead", "why"]);
}

#[test]
fn an_agent_at_work_in_the_background_stays_in_sight() {
    let rows = |state| {
        vec![
            you("m", 0, took(1, Outcome::Completed)),
            steps("s", 1, &[DONE, state]),
            says("answer", 2, "a", 9),
        ]
    };
    assert_eq!(folded(rows(DONE)), ["m", "Completed ›", "answer"]);
    let page = page(rows(StepState::Background), false);
    let lines = drawn_chat(page, Reader::default()).lines;
    let Line::Row { row, .. } = &lines[2] else {
        panic!("the agent has a row");
    };
    assert_eq!(row.title, "Running Review");
    assert!(matches!(&row.body, RowBody::Steps { steps } if steps.len() == 1));
    // With nothing else to fold there is no arrow.
    let only = vec![
        you("m", 0, took(1, Outcome::Completed)),
        steps("s", 1, &[StepState::Background]),
        says("answer", 2, "a", 9),
    ];
    assert_eq!(folded(only), ["m", "Completed", "s", "answer"]);
}

#[test]
fn of_several_answers_the_first_and_the_last_stay_and_a_longer_one_before_a_short_last() {
    let answers = |lengths: &[usize]| {
        let mut rows = vec![you("m", 0, took(1, Outcome::Completed))];
        for (n, length) in (1..).zip(lengths) {
            rows.push(steps(&format!("s{n}"), 10 * n, &[DONE]));
            rows.push(says(&format!("a{n}"), 10 * n + 1, &n.to_string(), *length));
        }
        folded(rows)
    };
    assert_eq!(answers(&[100, 100, 100]), ["m", "Completed ›", "a1", "-a3"]);
    assert_eq!(
        answers(&[100, 150, 149, 100]),
        ["m", "Completed ›", "a1", "-a2", "-a4"]
    );
    assert_eq!(
        answers(&[100, 1_000, 600]),
        ["m", "Completed ›", "a1", "-a3"]
    );
}

#[test]
fn a_new_answer_never_folds_and_says_so() {
    let rows = || {
        let mut rows = vec![you("m", 0, took(1, Outcome::Completed))];
        rows.extend((1..=4).map(|n| says(&format!("a{n}"), n, &n.to_string(), 9)));
        rows
    };
    let unread = |to_ms| read_to(to_ms, page(rows(), false));
    let reader = Reader::default();
    assert_eq!(
        drawn(unread(1), &reader),
        ["m", "Completed", "a1", "*a2", "*a3", "*a4"]
    );
    assert_eq!(
        drawn(unread(0), &reader)[2],
        "*a1",
        "the first has the pill under the turn's line"
    );
    assert!(turns(unread(0))[0].bare);
    assert_eq!(drawn(unread(4), &reader), ["m", "Completed ›", "a1", "-a4"]);
    // Read by now, but the owner is still among them.
    let reader = Reader {
        held: vec!["a2".into()],
        lined: vec!["a1".into()],
        ..Reader::default()
    };
    assert_eq!(
        drawn(unread(4), &reader),
        ["m", "Completed ›", "-a1", "-a2", "-a4"]
    );
    // An older PC does not say what was read.
    assert_eq!(folded(rows()), ["m", "Completed ›", "a1", "-a4"]);
}

#[test]
fn a_page_that_starts_within_a_turn_says_earlier_steps() {
    let cut = |first_item| {
        let rows = vec![steps("s", 1, &[DONE]), says("answer", 2, "a", 9)];
        let page = ChatPage {
            first_item,
            ..page(rows, false)
        };
        drawn(page, &Reader::default())
    };
    assert_eq!(cut(60), ["Earlier ›", "answer"]);
    assert_eq!(cut(0), ["s", "answer"]);
}

#[test]
fn a_waiting_message_ends_no_turn_and_stands_last() {
    let mut rows = finished();
    rows[0] = you("m", 0, None);
    rows.insert(2, queued("later", 9));
    assert_eq!(
        drawn(page(rows, true), &Reader::default()),
        ["m", "Working", "lead", "s", "answer", "later"]
    );
}

#[test]
fn a_chat_of_an_older_pc_is_drawn_as_it_came() {
    let mut rows = finished();
    rows[0] = you("m", 0, None);
    for row in &mut rows {
        if let RowBody::Reply { turn, .. } = &mut row.body {
            *turn = None;
        }
    }
    assert_eq!(folded(rows), ["m", "lead", "s", "answer"]);
}

#[test]
fn a_message_without_a_time_of_its_own_takes_it_from_its_rows() {
    let mut rows = finished();
    rows[0] = you("m", 1, None);
    let turn = turns(page(rows, false)).remove(0);
    assert_eq!((turn.state, turn.ms), (TurnState::Completed, 2));
    let bare = vec![you("m", 1, None), says("answer", 3, "a", 9)];
    assert_eq!(folded(bare), ["m", "answer"]);
}

#[test]
fn only_the_last_reply_of_a_finished_turn_can_be_forked() {
    let can_fork = |page| {
        let lines = drawn_chat(page, Reader::default()).lines.into_iter();
        lines
            .filter_map(|line| match line {
                Line::Row {
                    row,
                    can_fork: true,
                    ..
                } => Some(row.id),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let mut rows = finished();
    rows.push(you("n", 5, None));
    rows.push(says("now", 6, "b", 9));
    assert_eq!(can_fork(page(rows.clone(), true)), ["answer"]);
    assert_eq!(can_fork(page(rows, false)), ["answer", "now"]);
}

#[test]
fn the_wait_shows_only_while_nothing_moves() {
    let waits = |rows: Vec<Row>| drawn_chat(page(rows, true), Reader::default()).wait;
    let sent = vec![you("m", 7, None), queued("later", 9)];
    let after = |id: &str, sent_ms| {
        Some(Wait {
            after: id.into(),
            sent_ms,
        })
    };
    assert_eq!(waits(sent), after("m", Some(7)));
    let still = |state| {
        vec![
            you("m", 7, None),
            steps("s", 8, &[DONE, state]),
            permission("p", 9),
        ]
    };
    assert_eq!(waits(still(DONE)), after("p", None));
    assert_eq!(waits(still(StepState::Background)), after("p", None));
    assert_eq!(waits(still(StepState::Running)), None);
    let mut asks = page(still(DONE), true);
    asks.mark = Mark::NeedsYou;
    assert_eq!(drawn_chat(asks, Reader::default()).wait, None);
    let mut compacts = page(still(DONE), true);
    compacts.about.as_mut().unwrap().compacting = Some(Compacting {
        started_ms: 0,
        from_tokens: None,
        last: None,
    });
    assert_eq!(drawn_chat(compacts, Reader::default()).wait, None);
    // Agents in the background are no turn.
    let mut rests = page(still(StepState::Background), true);
    rests.about.as_mut().unwrap().can_stop = false;
    assert_eq!(drawn_chat(rests, Reader::default()).wait, None);
}
