//! Home, chats and answers as a paired phone sees them.

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use feresa_agents::host::{
    BoxFuture, Child, ChildInfo, ChildKey, HostKind, LocalHost, ProcessHost, SpawnSpec,
};
use feresa_agents::{ClaudeDriver, Input, Install, find_claude};
use feresa_core::outside::{Advice, HeldQuestion, OutsideAdvisor};
use feresa_core::store::sessions;
use feresa_core::{CoreConfig, PhoneNet, RunningCore, Stop, TAPES_DIR};
use feresa_phone_protocol::{
    Answer, Answered, Ask, AskKind, AskState, Event, Failure, Group, HeldCheck, HeldVerdict,
    HomeSession, Mark, PushSetup, Reply, Request, Row, RowBody,
};
use feresa_protocol::*;
use tokio::sync::Semaphore;

use super::common::fake_claude;
use super::keys::{NAMED, new_key, set};
use super::lab::{
    Agent, Lab, Link, Phone, Window, item, permission, read_code, start_core, text, within,
};
use super::pushes::{DEVICE, FakeApple, notes_only, tell_pc};

fn waiting(home: &[HomeSession]) -> Vec<&str> {
    let asks = home.iter().flat_map(HomeSession::waiting);
    asks.map(|ask| ask.item_id.as_str()).collect()
}

async fn asks(agent: &Agent, id: &str) {
    agent.put(permission(id, Decision::Pending)).await;
    agent.status(ThreadStatus::NeedsApproval).await;
}

pub fn give(id: &str, thread: &Thread, item: &str, answer: Answer) -> Request {
    Request::Answer {
        answer_id: id.into(),
        thread_id: thread.id.0.clone(),
        item_id: item.into(),
        answer,
    }
}

pub fn answered(state: AskState, yours: bool) -> Reply {
    Reply::Answered(Answered { state, yours })
}

fn is_decision(input: &Input, item: &str, wanted: Decision) -> bool {
    matches!(input, Input::Approval { item_id, decision }
        if item_id.0 == item && *decision == wanted)
}

#[tokio::test]
async fn home_shows_what_waits_and_what_works() {
    let mut lab = Lab::new().await;
    let (asking, agent) = lab.chat("Asks").await;
    asks(&agent, "one").await;
    let (_, busy) = lab.chat("Works").await;
    busy.put(item(
        "edit",
        ItemBody::ToolStep(ToolStep {
            kind: ToolKind::Edit,
            title: "src/queue.rs".into(),
            detail: None,
            status: StepStatus::Running,
            input: serde_json::json!({}),
            result: None,
            duration_ms: None,
            elapsed_s: None,
        }),
    ))
    .await;
    let (_, done) = lab.chat("Done").await;
    done.put(text("said", "All good", false)).await;
    done.ends("turn").await;

    let (_phone, mut link) = lab.phone().await;
    let mut home = link.watch_home().await;
    link.home_until(&mut home, |home| {
        let is = |title: &str, group, mark| {
            let session = home.iter().find(|session| session.title == title);
            session.is_some_and(|session| (session.group, session.mark) == (group, mark))
        };
        waiting(home) == ["one"]
            && is("Asks", Group::NeedsYou, Mark::NeedsYou)
            && is("Works", Group::Working, Mark::Running)
            && is("Done", Group::Unread, Mark::Finished)
    })
    .await;
    let titled = |title: &str| home.iter().find(|session| session.title == title).unwrap();
    assert_eq!(titled("Asks").thread_id, asking.id.0);
    assert_eq!(titled("Asks").asks[0].session_title, "Asks");
    assert_eq!(titled("Asks").project, lab.project.name);
    let line = titled("Works").line.as_deref().unwrap();
    assert!(line.contains("queue.rs"), "{line}");

    busy.ends("turn").await;
    link.home_until(&mut home, |home| {
        home.iter().all(|session| session.group != Group::Working)
    })
    .await;
    lab.stop().await;
}

#[tokio::test]
async fn watching_home_marks_nothing_read() {
    let mut lab = Lab::new().await;
    // Unread before Home starts to follow it.
    let (asking, asker) = lab.chat("Asks").await;
    asks(&asker, "one").await;
    lab.window
        .event::<OnThreadChanged>(|changed| changed.unread)
        .await;
    let (_phone, mut link) = lab.phone().await;
    let mut home = link.watch_home().await;
    link.home_until(&mut home, |home| waiting(home) == ["one"])
        .await;
    assert!(lab.window.unread(&asking).await);

    let (thread, agent) = lab.chat("Quiet work").await;
    link.home_until(&mut home, |home| {
        home.iter().any(|session| session.group == Group::Working)
    })
    .await;
    agent.ends("turn").await;
    link.home_until(&mut home, |home| {
        home.iter().any(|session| session.group == Group::Unread)
    })
    .await;
    assert!(lab.window.unread(&thread).await);

    link.watch_home().await;
    assert!(lab.window.unread(&thread).await);
    lab.stop().await;
}

#[tokio::test]
async fn opening_a_chat_marks_it_read() {
    let mut lab = Lab::new().await;
    let (thread, agent) = lab.chat("Read me").await;
    agent.put(text("said", "All good", false)).await;
    agent.ends("turn").await;
    let is_unread = |unread| {
        let id = thread.id.clone();
        move |changed: &Thread| changed.id == id && changed.unread == unread
    };
    lab.window.event::<OnThreadChanged>(is_unread(true)).await;

    let (_phone, mut link) = lab.phone().await;
    let mut home = link.watch_home().await;
    let page = link.open(&thread.id).await;
    let said = page.rows.iter().any(
        |row| matches!(&row.body, RowBody::Reply { text, streaming: false, .. } if text == "All good"),
    );
    assert!(said, "{:?}", page.rows);
    lab.window.event::<OnThreadChanged>(is_unread(false)).await;
    let begun = thread.read.clone().unwrap().to_ms;
    let read = |changed: &Thread| changed.read.as_ref().is_some_and(|read| read.to_ms > begun);
    lab.window.event::<OnThreadChanged>(read).await;
    link.home_until(&mut home, |home| home[0].group == Group::Quiet)
        .await;

    // What ends while the phone shows the chat has been seen too.
    agent.begins("next").await;
    agent.ends("next").await;
    let running = |changed: &Thread| changed.status == ThreadStatus::Running;
    lab.window.event::<OnThreadChanged>(running).await;
    let seen = |changed: &Thread| changed.status == ThreadStatus::Idle && !changed.unread;
    lab.window.event::<OnThreadChanged>(seen).await;
    lab.stop().await;
}

#[tokio::test]
async fn a_closed_chat_turns_unread_again() {
    let mut lab = Lab::new().await;
    let (thread, agent) = lab.chat("Left").await;
    let (_phone, mut link) = lab.phone().await;
    link.open(&thread.id).await;
    let thread_id = thread.id.0.clone();
    assert_eq!(
        link.ask(Request::CloseChat { thread_id }).await,
        Reply::Done {}
    );
    agent.ends("turn").await;
    let unread = |changed: &Thread| changed.unread;
    lab.window.event::<OnThreadChanged>(unread).await;
    lab.stop().await;
}

#[tokio::test]
async fn an_answer_reaches_the_agent_and_comes_back_decided() {
    let mut lab = Lab::new().await;
    let (thread, mut agent) = lab.chat("Asks").await;
    asks(&agent, "one").await;
    let (_phone, mut link) = lab.phone().await;
    let mut home = link.watch_home().await;
    link.home_until(&mut home, |home| waiting(home) == ["one"])
        .await;

    let id = link.fire(give("a", &thread, "one", Answer::Allow)).await;
    assert!(is_decision(&agent.answer().await, "one", Decision::Allowed));
    // Home is answered while the answer is still on its way.
    link.watch_home().await;
    agent.put(permission("one", Decision::Allowed)).await;
    agent.status(ThreadStatus::Running).await;
    assert_eq!(link.reply(id).await, answered(AskState::Allowed, true));
    link.home_until(&mut home, |home| {
        waiting(home).is_empty() && home[0].group == Group::Working
    })
    .await;
    lab.stop().await;
}

#[tokio::test]
async fn a_session_that_moves_away_neither_asks_nor_takes_answers() {
    let mut lab = Lab::new().await;
    let (thread, mut agent) = lab.chat("Moves").await;
    asks(&agent, "one").await;
    let (_phone, mut link) = lab.phone().await;
    let mut home = link.watch_home().await;
    link.home_until(&mut home, |home| waiting(home) == ["one"])
        .await;
    assert_eq!(link.open(&thread.id).await.mark, Mark::NeedsYou);
    let core = lab.running.core.clone();
    let put = async |place: SessionPlace, epoch: u64| {
        let id = thread.session_id.clone();
        let put = core.commit(move |db, out| {
            let session = sessions::set_place(db, &id, &place, epoch)?.unwrap();
            out.broadcast::<OnSessionChanged>(&session);
            Ok(())
        });
        put.await.unwrap();
    };

    let device = || "Laptop".to_owned();
    assert_eq!(home[0].epoch, Some(0));
    put(SessionPlace::Moving { device: device() }, 0).await;
    link.home_until(&mut home, |home| {
        waiting(home).is_empty()
            && home[0].group == Group::Working
            && home[0].line.as_deref() == Some("Moving to Laptop")
    })
    .await;
    let answer = give("a", &thread, "one", Answer::Allow);
    assert_eq!(link.fails(answer).await, Failure::Unavailable);
    agent.has_no_answer();

    let device_id = DeviceId("5f0c".into());
    let device = device();
    put(SessionPlace::Moved { device_id, device }, 1).await;
    link.home_until(&mut home, |home| {
        waiting(home).is_empty() && home[0].group == Group::Quiet
    })
    .await;
    let left = (home[0].moved_to.as_deref(), home[0].epoch);
    assert_eq!(left, (Some("Laptop"), Some(1)));
    assert_eq!(link.open(&thread.id).await.mark, Mark::Idle);

    put(SessionPlace::Here, 2).await;
    link.home_until(&mut home, |home| waiting(home) == ["one"])
        .await;
    assert_eq!(home[0].epoch, Some(2));
    lab.stop().await;
}

#[tokio::test]
async fn a_question_is_answered_in_the_phones_words() {
    let mut lab = Lab::new().await;
    let (thread, mut agent) = lab.chat("Asks").await;
    let question = |state, answers| {
        item(
            "which",
            ItemBody::Question(Question {
                prompts: vec![QuestionPrompt {
                    header: "Colour".into(),
                    question: "Which one?".into(),
                    multi_select: false,
                    options: vec![],
                }],
                answers,
                state,
            }),
        )
    };
    agent.put(question(Decision::Pending, None)).await;
    agent.status(ThreadStatus::NeedsAnswer).await;
    let (_phone, mut link) = lab.phone().await;
    let answers = vec![vec!["Blue".to_owned()]];
    let wrong = link.ask(give("a", &thread, "which", Answer::Allow)).await;
    assert!(matches!(wrong, Reply::Failed { .. }), "{wrong:?}");
    let given = Answer::Question {
        answers: answers.clone(),
    };
    let id = link.fire(give("b", &thread, "which", given)).await;
    match agent.answer().await {
        Input::Question { answers: got, .. } => assert_eq!(got, answers),
        other => panic!("expected an answer, got {other:?}"),
    }
    agent.put(question(Decision::Allowed, Some(answers))).await;
    assert_eq!(link.reply(id).await, answered(AskState::Allowed, true));
    lab.stop().await;
}

#[tokio::test]
async fn the_same_answer_twice_is_one_decision() {
    let mut lab = Lab::new().await;
    let (thread, mut agent) = lab.chat("Asks").await;
    asks(&agent, "one").await;
    let (phone, mut link) = lab.phone().await;
    let same = || give("a", &thread, "one", Answer::Allow);
    let first = link.fire(same()).await;
    let second = link.fire(same()).await;
    assert!(is_decision(&agent.answer().await, "one", Decision::Allowed));
    // The phone lost its connection before it heard, and asks again on the next.
    let mut again = phone.link().await;
    let third = again.fire(same()).await;
    again.watch_home().await;
    agent.put(permission("one", Decision::Allowed)).await;
    let allowed = answered(AskState::Allowed, true);
    assert_eq!(link.reply(first).await, allowed);
    assert_eq!(link.reply(second).await, allowed);
    assert_eq!(again.reply(third).await, allowed);
    assert_eq!(again.ask(same()).await, allowed);
    agent.has_no_answer();
    lab.stop().await;
}

#[tokio::test]
async fn the_window_and_the_phone_agree_on_who_was_first() {
    let mut lab = Lab::new().await;
    let (thread, mut agent) = lab.chat("Asks").await;
    let (_phone, mut link) = lab.phone().await;

    // Decided on the PC before the phone's answer comes.
    asks(&agent, "early").await;
    let mut home = link.watch_home().await;
    link.home_until(&mut home, |home| waiting(home) == ["early"])
        .await;
    let window = &mut lab.window;
    window
        .decide(&thread.id, "early", Decision::Denied)
        .await
        .unwrap();
    agent.answer().await;
    agent.put(permission("early", Decision::Denied)).await;
    link.home_until(&mut home, |home| waiting(home).is_empty())
        .await;
    let late = link.ask(give("a", &thread, "early", Answer::Allow)).await;
    assert_eq!(late, answered(AskState::Denied, false));

    // Both at the same moment: the agent takes the first.
    asks(&agent, "both").await;
    link.home_until(&mut home, |home| waiting(home) == ["both"])
        .await;
    window
        .decide(&thread.id, "both", Decision::Denied)
        .await
        .unwrap();
    let id = link.fire(give("b", &thread, "both", Answer::Allow)).await;
    agent.answer().await;
    agent.answer().await;
    agent.put(permission("both", Decision::Denied)).await;
    assert_eq!(link.reply(id).await, answered(AskState::Denied, false));

    // The phone first: the window is told it is too late.
    asks(&agent, "phone").await;
    let id = link.fire(give("c", &thread, "phone", Answer::Allow)).await;
    agent.answer().await;
    agent.put(permission("phone", Decision::Allowed)).await;
    assert_eq!(link.reply(id).await, answered(AskState::Allowed, true));
    let late = window.decide(&thread.id, "phone", Decision::Denied).await;
    assert_eq!(late.unwrap_err().code, ErrorCode::Conflict);
    lab.stop().await;
}

#[tokio::test]
async fn two_asks_in_one_chat_are_told_apart() {
    let mut lab = Lab::new().await;
    let (thread, mut agent) = lab.chat("Asks twice").await;
    asks(&agent, "one").await;
    asks(&agent, "two").await;
    let (_phone, mut link) = lab.phone().await;
    let mut home = link.watch_home().await;
    link.home_until(&mut home, |home| waiting(home) == ["one", "two"])
        .await;
    let id = link.fire(give("a", &thread, "two", Answer::Deny)).await;
    assert!(is_decision(&agent.answer().await, "two", Decision::Denied));
    agent.put(permission("two", Decision::Denied)).await;
    assert_eq!(link.reply(id).await, answered(AskState::Denied, true));
    link.home_until(&mut home, |home| waiting(home) == ["one"])
        .await;
    assert_eq!(home[0].group, Group::NeedsYou);
    agent.has_no_answer();
    lab.stop().await;
}

/// What a phone is told of the only held command among these.
fn told<'a>(asks: impl IntoIterator<Item = &'a Ask>) -> Option<&'a HeldCheck> {
    asks.into_iter().find_map(|ask| match &ask.kind {
        AskKind::Permission {
            held: Some(held), ..
        } => Some(&held.check),
        _ => None,
    })
}

/// Reads a held command once it is let, and gives no answer the first time.
struct Reader {
    lets: Arc<Semaphore>,
    has_failed: Arc<AtomicBool>,
}

impl OutsideAdvisor for Reader {
    fn advise(
        &self,
        _: Advice,
        _: futures_util::future::BoxFuture<'static, ()>,
    ) -> futures_util::future::BoxFuture<'static, io::Result<OutsideOpinion>> {
        unreachable!("no text is asked about")
    }

    fn check(
        &self,
        _: HeldQuestion,
        _: futures_util::future::BoxFuture<'static, ()>,
    ) -> futures_util::future::BoxFuture<'static, io::Result<OutsideOpinion>> {
        let (lets, has_failed) = (self.lets.clone(), self.has_failed.clone());
        Box::pin(async move {
            lets.acquire().await.unwrap().forget();
            if !has_failed.swap(true, Ordering::SeqCst) {
                return Err(io::Error::other("No answer."));
            }
            Ok(OutsideOpinion {
                verdict: OutsideVerdict::DontAllow,
                why: "It gets a file.".into(),
                does: String::new(),
            })
        })
    }
}

#[tokio::test]
async fn what_claude_makes_of_a_held_command_reaches_home_and_the_chat() {
    let lets = Arc::new(Semaphore::new(0));
    let reader = Reader {
        lets: lets.clone(),
        has_failed: Arc::default(),
    };
    let mut lab = Lab::with(|config| config.outside_advisor = Arc::new(reader)).await;
    let (thread, mut agent) = lab.chat("Held").await;
    let mut asked = permission("one", Decision::Pending);
    let ItemBody::Approval(approval) = &mut asked.body else {
        unreachable!()
    };
    let why = "It hides what it runs.".to_owned();
    approval.detail = Some(format!("{why}\n\nsh fix.sh"));
    approval.held = Some(HeldCommand {
        why,
        check: feresa_protocol::HeldCheck::Reading,
    });
    agent.put(asked).await;
    agent.status(ThreadStatus::NeedsApproval).await;

    let (phone, mut watcher) = lab.phone().await;
    let mut home = watcher.watch_home().await;
    let mut link = phone.link().await;
    let mut rows = link.open(&thread.id).await.rows;
    let failed = HeldCheck::Failed {
        problem: "No answer.".into(),
    };
    let said = HeldCheck::Said {
        verdict: HeldVerdict::DontAllow,
        why: "It gets a file.".into(),
    };
    for wanted in [HeldCheck::Reading, failed, HeldCheck::Reading, said] {
        let on_home = |home: &[HomeSession]| {
            told(home.iter().flat_map(HomeSession::waiting)) == Some(&wanted)
        };
        watcher.home_until(&mut home, on_home).await;
        let in_chat = |rows: &[Row]| {
            let asks = rows.iter().filter_map(|row| match &row.body {
                RowBody::Ask { ask } => Some(ask),
                _ => None,
            });
            told(asks) == Some(&wanted)
        };
        follow(&mut link, &mut rows, in_chat).await;
        match wanted {
            HeldCheck::Reading => lets.add_permits(1),
            HeldCheck::Failed { .. } => {
                let again = Request::CheckHeld {
                    thread_id: thread.id.0.clone(),
                    item_id: "one".into(),
                };
                assert!(matches!(link.ask(again).await, Reply::Done { .. }));
            }
            _ => {}
        }
    }
    agent.has_no_answer();
    lab.stop().await;
}

#[tokio::test]
async fn a_held_command_that_is_gone_is_not_read_again() {
    let mut lab = Lab::new().await;
    let (thread, _agent) = lab.chat("Held").await;
    let (_phone, mut link) = lab.phone().await;
    let again = Request::CheckHeld {
        thread_id: thread.id.0.clone(),
        item_id: "gone".into(),
    };
    let why = link.fails(again).await;
    assert_ne!(why, Failure::Unsupported, "the PC knows what is asked");
    lab.stop().await;
}

/// The chat's rows as a phone keeps them, and how many of the changes were text at the end.
pub async fn follow(link: &mut Link, rows: &mut Vec<Row>, until: impl Fn(&[Row]) -> bool) -> usize {
    let mut appends = 0;
    while !until(rows) {
        match link.event().await {
            Event::Rows {
                after, rows: new, ..
            } => {
                let kept = after.map_or(0, |after| {
                    1 + rows.iter().position(|row| row.id == after).unwrap()
                });
                rows.truncate(kept);
                rows.extend(new);
            }
            Event::Append {
                row_id, text: more, ..
            } => {
                let row = rows.iter_mut().find(|row| row.id == row_id).unwrap();
                let RowBody::Reply { text, .. } = &mut row.body else {
                    panic!("text for a row that is no reply");
                };
                text.push_str(&more);
                appends += 1;
            }
            _ => {}
        }
    }
    appends
}

fn last_reply(rows: &[Row]) -> Option<(&str, bool)> {
    match &rows.last()?.body {
        RowBody::Reply {
            text, streaming, ..
        } => Some((text, *streaming)),
        _ => None,
    }
}

#[tokio::test]
async fn text_streams_as_appends() {
    let mut lab = Lab::new().await;
    let (thread, agent) = lab.chat("Streams").await;
    let (_phone, mut link) = lab.phone().await;
    let mut rows = link.open(&thread.id).await.rows;
    agent.put(text("said", "", true)).await;
    let mut whole = String::new();
    let mut appends = 0;
    for n in 0..30 {
        let word = format!("word {n} ");
        whole.push_str(&word);
        agent
            .emit(ThreadEvent::TextDelta {
                item_id: ItemId("said".into()),
                field: DeltaField::Text,
                text: word,
            })
            .await;
        if n % 10 == 9 {
            let so_far = Some((whole.as_str(), true));
            appends += follow(&mut link, &mut rows, |rows| last_reply(rows) == so_far).await;
        }
    }
    assert!(appends >= 2, "the text was sent whole each time");
    agent.put(text("said", &whole, false)).await;
    let ended = Some((whole.as_str(), false));
    follow(&mut link, &mut rows, |rows| last_reply(rows) == ended).await;
    assert_eq!(rows, link.open(&thread.id).await.rows);
    lab.stop().await;
}

#[tokio::test]
async fn older_rows_come_page_by_page() {
    let mut lab = Lab::new().await;
    let (thread, agent) = lab.chat("Long").await;
    for n in 0..60 {
        agent
            .put(text(&format!("said-{n}"), &format!("line {n}"), false))
            .await;
    }
    agent.ends("turn").await;
    let unread = |changed: &Thread| changed.unread;
    lab.window.event::<OnThreadChanged>(unread).await;
    let (_phone, mut link) = lab.phone().await;
    let thread_id = thread.id.0.clone();
    let items = 20;
    let mut request = Request::OpenChat { thread_id, items };
    let mut rows: Vec<Row> = Vec::new();
    loop {
        let Reply::Chat { page } = link.ask(request).await else {
            panic!("no page");
        };
        rows.splice(0..0, page.rows);
        if page.first_item == 0 {
            break;
        }
        request = Request::OlderRows {
            thread_id: thread.id.0.clone(),
            before: page.first_item,
            items,
        };
    }
    let said: Vec<&str> = rows
        .iter()
        .filter_map(|row| match &row.body {
            RowBody::Reply { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    let expected: Vec<String> = (0..60).map(|n| format!("line {n}")).collect();
    assert_eq!(said, expected);
    lab.stop().await;
}

#[tokio::test]
async fn an_ask_is_found_however_much_came_after_it() {
    let mut lab = Lab::new().await;
    let (thread, mut agent) = lab.chat("Asks").await;
    asks(&agent, "one").await;
    // A background agent works on meanwhile.
    for n in 0..=1000 {
        let mut said = text(&format!("said-{n}"), "on it", false);
        said.parent_id = Some(ItemId("helper".into()));
        agent.put(said).await;
    }
    let (_phone, mut link) = lab.phone().await;
    let mut home = link.watch_home().await;
    link.home_until(&mut home, |home| waiting(home) == ["one"])
        .await;
    let id = link.fire(give("a", &thread, "one", Answer::Allow)).await;
    assert!(is_decision(&agent.answer().await, "one", Decision::Allowed));
    agent.put(permission("one", Decision::Allowed)).await;
    assert_eq!(link.reply(id).await, answered(AskState::Allowed, true));
    lab.stop().await;
}

#[tokio::test]
async fn a_session_that_waits_for_a_command_stays_among_the_working_ones_and_names_it() {
    let mut lab = Lab::new().await;
    let (_, agent) = lab.chat("Ships").await;
    let task = BackgroundTask {
        id: "c1".into(),
        kind: TaskKind::Command,
        name: "Wait for the checks".into(),
        detail: Some("gh pr checks 5 --watch".into()),
        by_subagent: false,
        for_good: false,
        item_id: None,
        started_ms: 1_000,
        ended: None,
    };
    let meta = ThreadMeta {
        background_tasks: vec![task],
        ..ThreadMeta::default()
    };
    agent.begins("t1").await;
    agent.emit(ThreadEvent::Meta { meta }).await;
    agent.ends("t1").await;
    let (_phone, mut link) = lab.phone().await;
    let mut home = link.watch_home().await;
    link.home_until(&mut home, |home| {
        home.iter().any(|it| {
            let waits = it.waits.as_ref().and_then(|it| it.what.as_deref());
            it.group == Group::Working
                && it.line.as_deref() == Some("Wait for the checks")
                && waits == Some("Wait for the checks")
        })
    })
    .await;
    lab.stop().await;
}

fn is_not_taken(reply: &Reply) -> bool {
    let code = Failure::Unavailable;
    matches!(reply, Reply::Failed { code: got, .. } if *got == code)
}

/// What the agent is given, while the phone hears each time that it has not taken it. The phone's
/// wait can run out before the answer is even passed on, so it asks until it was.
async fn given_not_taken(link: &mut Link, agent: &mut Agent, ask: impl Fn() -> Request) -> Input {
    let given = async {
        loop {
            let reply = link.ask(ask()).await;
            assert!(is_not_taken(&reply), "{reply:?}");
            if let Some(input) = agent.has_answer() {
                break input;
            }
        }
    };
    within("the agent was not answered", given).await
}

/// What the answer came to, asked for until the phone's wait is long enough to hear it.
async fn came_to(link: &mut Link, ask: impl Fn() -> Request) -> Reply {
    let over = async {
        loop {
            let reply = link.ask(ask()).await;
            if !is_not_taken(&reply) {
                break reply;
            }
        }
    };
    within("the answer came to nothing", over).await
}

#[tokio::test]
async fn an_answer_the_agent_does_not_take_is_given_once() {
    let mut lab = Lab::with(|config| {
        config.phone_waits.answer = Duration::from_millis(300);
    })
    .await;
    let (thread, mut agent) = lab.chat("Asks").await;
    asks(&agent, "one").await;
    asks(&agent, "two").await;
    let (_phone, mut link) = lab.phone().await;
    let mut home = link.watch_home().await;
    link.home_until(&mut home, |home| waiting(home).len() == 2)
        .await;
    let one = || give("a", &thread, "one", Answer::Allow);
    let given = given_not_taken(&mut link, &mut agent, one).await;
    assert!(is_decision(&given, "one", Decision::Allowed));
    for _ in 0..2 {
        let reply = link.ask(one()).await;
        assert!(is_not_taken(&reply), "{reply:?}");
    }
    agent.has_no_answer();
    agent.put(permission("one", Decision::Allowed)).await;
    let taken = came_to(&mut link, one).await;
    assert_eq!(taken, answered(AskState::Allowed, true));

    // It ends with the chat, too.
    let two = || give("b", &thread, "two", Answer::Allow);
    let given = given_not_taken(&mut link, &mut agent, two).await;
    assert!(is_decision(&given, "two", Decision::Allowed));
    tokio::spawn(agent.leaves_when_let_go());
    let deleted = SessionDeleteParams {
        session_id: thread.session_id.clone(),
        delete_branch: false,
        force: false,
        agreed: None,
    };
    lab.window.call::<SessionDelete>(deleted).await.unwrap();
    let gone = came_to(&mut link, two).await;
    // Asked while the chat is being deleted, what it waited for is over but still there.
    let not_found = matches!(
        gone,
        Reply::Failed {
            code: Failure::NotFound,
            ..
        }
    );
    assert!(
        not_found || gone == answered(AskState::Expired, false),
        "{gone:?}"
    );
    lab.stop().await;
}

#[tokio::test]
async fn a_chat_that_could_not_be_read_is_followed_once_it_can() {
    let mut lab = Lab::new().await;
    let (_thread, agent) = lab.chat("Works").await;
    agent.put(text("said", "On it", false)).await;
    let (mut phone, mut link) = lab.phone().await;
    let mut home = link.watch_home().await;
    let is_marked = |mark| move |home: &[HomeSession]| home.iter().any(|one| one.mark == mark);
    link.home_until(&mut home, is_marked(Mark::Running)).await;

    let rename = |folder: &Path, from: &str, to: &str| {
        let db = rusqlite::Connection::open(folder.join("feresa.db")).unwrap();
        let sql = "UPDATE items SET json = replace(json, ?1, ?2) WHERE instr(json, ?1)";
        assert_ne!(db.execute(sql, [from, to]).unwrap(), 0);
    };
    let (good, bad) = ("\"assistant_text\"", "\"unreadable\"");
    let (mut lab, ()) = lab.restart_after(|folder| rename(folder, good, bad)).await;
    phone.moved_to(&lab.code().await);
    let mut link = phone.link().await;
    let mut home = link.watch_home().await;
    assert!(is_marked(Mark::Running)(&home), "{home:?}");

    // Once it is read, it says that its agent went with the last core.
    rename(lab.dir.path(), bad, good);
    link.home_until(&mut home, is_marked(Mark::Failed)).await;
    lab.stop().await;
}

/// Agents that live on in the host while one core hands over to the next, as in an update.
struct Hosted {
    dir: feresa_testing::TempDir,
    folders: feresa_testing::TempDir,
    host: Arc<LocalHost>,
    install: Install,
    apple: FakeApple,
}

impl Hosted {
    async fn new() -> Hosted {
        let dir = feresa_testing::tempdir().unwrap();
        Hosted {
            host: LocalHost::new(Some(dir.path().join(TAPES_DIR))),
            dir,
            folders: feresa_testing::tempdir().unwrap(),
            install: find_claude(Some(fake_claude())).await.unwrap(),
            apple: FakeApple::start().await,
        }
    }

    async fn core(&self) -> (RunningCore, Window) {
        self.core_that_reads_once(Arc::new(Semaphore::new(1))).await
    }

    /// The core reaches the agent left running, and so reads its chat, once `reached` has a
    /// permit.
    async fn core_that_reads_once(&self, reached: Arc<Semaphore>) -> (RunningCore, Window) {
        let mut config = CoreConfig::new(self.dir.path().to_path_buf(), true);
        config.phone_net = PhoneNet::Local;
        config.apple_push = Some(self.apple.base.clone());
        config.phone_waits.first_home = Duration::from_millis(200);
        config.host = Some(Arc::new(SlowToReach {
            host: self.host.clone(),
            reached,
        }));
        config.drivers.register(Arc::new(ClaudeDriver {
            install: self.install.clone(),
            host: self.host.clone(),
        }));
        let running = start_core(config).await;
        let window = Window::connect(&running).await;
        (running, window)
    }

    /// A paired phone, and a chat about to ask it something.
    async fn asking(&self, window: &mut Window, push: PushSetup) -> (Phone, Link, Thread) {
        let project = window.add_project(self.folders.path()).await;
        let status = window.call::<PhonePairStart>(Empty {}).await.unwrap();
        let code = read_code(&status.code.unwrap());
        let phone = Phone::new(&code).await;
        phone.pair(&code).await.unwrap();
        let mut link = phone.link().await;
        set(window, self.folders.path(), NAMED, &new_key(), None)
            .await
            .unwrap();
        tell_pc(&mut link, push).await;
        let thread = window.new_chat(&project.id, "Counts").await;
        window.send(&thread.id, "count to 12 slowly").await;
        (phone, link, thread)
    }
}

/// A host whose children are reached once `reached` has a permit.
struct SlowToReach {
    host: Arc<LocalHost>,
    reached: Arc<Semaphore>,
}

impl ProcessHost for SlowToReach {
    fn kind(&self) -> HostKind {
        self.host.kind()
    }

    fn spawn(&self, spec: SpawnSpec) -> BoxFuture<'_, io::Result<Child>> {
        self.host.spawn(spec)
    }

    fn attach(&self, key: &ChildKey, from_seq: u64) -> BoxFuture<'_, io::Result<Child>> {
        let key = key.clone();
        Box::pin(async move {
            let _reached = self.reached.acquire().await.unwrap();
            self.host.attach(&key, from_seq).await
        })
    }

    fn children(&self) -> Vec<ChildInfo> {
        self.host.children()
    }

    fn detach(&self) -> BoxFuture<'_, ()> {
        self.host.detach()
    }

    fn leave(&self) -> BoxFuture<'_, ()> {
        self.host.leave()
    }

    fn shutdown(&self) -> BoxFuture<'_, ()> {
        self.host.shutdown()
    }
}

async fn link_again(phone: &mut Phone, window: &mut Window) -> Link {
    let status = window.call::<PhonePairStart>(Empty {}).await.unwrap();
    phone.moved_to(&read_code(&status.code.unwrap()));
    phone.link().await
}

#[tokio::test]
async fn asks_survive_a_restart_of_the_core() {
    let mut hosted = Hosted::new().await;
    let (first, mut window) = hosted.core().await;
    let (mut phone, mut link, thread) = hosted.asking(&mut window, notes_only()).await;
    let mut home = link.watch_home().await;
    link.home_until(&mut home, |home| !waiting(home).is_empty())
        .await;
    let ask = waiting(&home)[0].to_owned();
    assert_eq!(hosted.apple.next().await.token, DEVICE);
    hosted.apple.is_quiet().await;
    first.stop(Stop::Handover).await;
    assert_ne!(link.closed().await, super::NOT_PAIRED);

    // The next core shows Home before it has read the chat.
    let reached = Arc::new(Semaphore::new(0));
    let (second, mut window) = hosted.core_that_reads_once(reached.clone()).await;
    let mut link = link_again(&mut phone, &mut window).await;
    let mut home = link.watch_home().await;
    assert!(waiting(&home).is_empty(), "{home:?}");
    reached.add_permits(1);
    link.home_until(&mut home, |home| waiting(home) == [ask.as_str()])
        .await;
    hosted.apple.is_quiet().await;
    let reply = link.ask(give("a", &thread, &ask, Answer::Allow)).await;
    assert_eq!(reply, answered(AskState::Allowed, true));
    link.home_until(&mut home, |home| waiting(home).is_empty())
        .await;
    second.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_push_on_its_way_as_the_core_stops_is_not_sent_again() {
    let mut hosted = Hosted::new().await;
    let (first, mut window) = hosted.core().await;
    hosted.apple.answers_after(Duration::from_millis(600));
    let (mut phone, link, _) = hosted.asking(&mut window, notes_only()).await;
    assert_eq!(hosted.apple.next().await.token, DEVICE);
    first.stop(Stop::Handover).await;
    link.closed().await;

    let (second, mut window) = hosted.core().await;
    let mut link = link_again(&mut phone, &mut window).await;
    let mut home = link.watch_home().await;
    link.home_until(&mut home, |home| !waiting(home).is_empty())
        .await;
    hosted.apple.is_quiet().await;
    second.stop(Stop::Quit).await;
}
