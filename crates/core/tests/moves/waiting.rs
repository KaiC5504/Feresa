//! What still runs in a session as it is asked to move.

use std::path::PathBuf;

use feresa_protocol::*;

use crate::lab::*;
use crate::pair::Device;

/// A turn that asks nothing, and that only a stop ends in time.
const FOR_LONG: &str = "compact slowly 4000";
/// A turn that soon asks to run a command, and waits for the answer.
pub const ASKS: &str = "count to 500 slowly";

/// A turn that asks nothing, and the file that ends it once written.
fn held(lab: &Lab) -> (String, PathBuf) {
    let end = lab.root.join("end");
    (format!("compact until {}", end.display()), end)
}

pub async fn until_status(device: &Device, chat: &ThreadId, wanted: ThreadStatus) {
    stored_until(device, chat, &format!("never {wanted:?}"), |status, _| {
        status == wanted
    })
    .await;
}

fn kinds(running: &[RunningThing]) -> Vec<(RunningKind, bool, bool)> {
    let kind = |it: &RunningThing| (it.kind, it.can_wait, it.can_stop);
    running.iter().map(kind).collect()
}

async fn terminal(lab: &mut Lab) -> TerminalId {
    let made = lab.pc.client.call::<TerminalCreate>(TerminalCreateParams {
        session_id: lab.session.clone(),
        host: None,
        run: None,
    });
    made.await.unwrap().id
}

/// Another session in the project's folder, with a chat.
pub async fn another_session(lab: &mut Lab) -> ThreadId {
    let client = &mut lab.pc.client;
    let made = client.call::<SessionCreate>(SessionCreateParams {
        project_id: lab.project.clone(),
        title: Some("The other one".into()),
        worktree: false,
        from: None,
        more_issues: Vec::new(),
    });
    let session_id = made.await.unwrap().id;
    let made = client.call::<ThreadCreate>(ThreadCreateParams {
        session_id,
        agent: AgentKind::Claude,
    });
    made.await.unwrap().id
}

#[tokio::test]
async fn other_chats_wait_or_stop() {
    for running in [MoveRunning::Wait, MoveRunning::Stop] {
        let mut lab = Lab::new(WORKTREE).await;
        let asks = lab.thread.clone();
        ask(&mut lab.pc, &asks, "hello").await;
        let other = lab.new_chat().await;
        ask(&mut lab.pc, &other, "hello").await;
        let waits = running == MoveRunning::Wait;
        let (turn, end) = held(&lab);
        send(&mut lab.pc, &other, &turn).await;
        until_status(&lab.pc, &other, ThreadStatus::Running).await;

        let mut way = lab.there();
        let check = way.check(Some(&asks)).await;
        assert_eq!(kinds(&check.running), [(RunningKind::Chat, true, true)]);
        let mut params = way.params();
        params.thread_id = Some(asks);
        let refused = way.start(params.clone()).await.unwrap_err();
        assert_eq!(refused.code, ErrorCode::BadRequest);
        assert!(
            refused.message.contains(&check.running[0].name),
            "{refused:?}"
        );

        params.running = Some(running);
        let begun = way.start(params).await.unwrap();
        assert_eq!(begun.phase == MovePhase::Waiting, waits, "{begun:?}");
        if waits {
            std::fs::write(end, "").unwrap();
        }
        way.until(MovePhase::Done).await;
        let items = stored_until(&lab.laptop, &other, "it never rested", |status, _| {
            status == ThreadStatus::Idle
        })
        .await;
        let cut_off = notices(&items)
            .iter()
            .any(|it| it.contains("middle of an answer"));
        assert_eq!(cut_off, !waits, "{running:?}: {items:#?}");
    }
}

#[tokio::test]
async fn a_question_or_busy_terminal_cannot_wait() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    let shell = terminal(&mut lab).await;
    let typed = lab.pc.client.call::<TerminalInput>(TerminalInputParams {
        terminal_id: shell,
        data: "cmd /c pause\r".into(),
    });
    typed.await.unwrap();
    let deadline = std::time::Instant::now() + TIMEOUT;
    let mut way = lab.there();
    while way.check(None).await.running.is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "the terminal is not busy"
        );
    }
    let check = way.check(None).await;
    assert_eq!(
        kinds(&check.running),
        [(RunningKind::Terminal, false, true)]
    );
    let mut params = way.params();
    params.running = Some(MoveRunning::Wait);
    let refused = way.start(params.clone()).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::BadRequest);

    send(&mut lab.pc, &chat, ASKS).await;
    until_status(&lab.pc, &chat, ThreadStatus::NeedsApproval).await;
    let mut way = lab.there();
    let check = way.check(None).await;
    assert_eq!(
        kinds(&check.running),
        [
            (RunningKind::Question, false, true),
            (RunningKind::Terminal, false, true)
        ]
    );
    let refused = way.start(params.clone()).await.unwrap_err();
    assert!(
        refused.message.starts_with("This never ends by itself: "),
        "{refused:?}"
    );
    params.running = Some(MoveRunning::Stop);
    params.continue_with = Some("Go on.".into());
    way.go(params).await;
    let items = stored_until(&lab.laptop, &chat, "it did not go on", |status, items| {
        status == ThreadStatus::Idle && messages(items).len() == 2
    })
    .await;
    let said = messages(&items)[1];
    assert!(said.contains("\n- Stopped by the move: "), "{said}");
}

#[tokio::test]
async fn another_sessions_turn_in_the_folder_can_only_wait() {
    let mut lab = Lab::new(FOLDER).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let other = another_session(&mut lab).await;
    ask(&mut lab.pc, &other, "hello").await;
    send(&mut lab.pc, &chat, ASKS).await;
    until_status(&lab.pc, &chat, ThreadStatus::NeedsApproval).await;
    let (turn, end) = held(&lab);
    send(&mut lab.pc, &other, &turn).await;
    until_status(&lab.pc, &other, ThreadStatus::Running).await;

    let mut way = lab.there();
    let check = way.check(None).await;
    assert_eq!(check.shares_folder, ["The other one"]);
    assert_eq!(
        kinds(&check.running),
        [
            (RunningKind::Question, false, true),
            (RunningKind::OtherSession, true, false)
        ]
    );
    let mut params = way.params();
    params.running = Some(MoveRunning::Wait);
    let refused = way.start(params.clone()).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::BadRequest);

    // The question can be stopped, and the other session only waited for.
    params.running = Some(MoveRunning::Stop);
    let begun = way.start(params).await.unwrap();
    assert_eq!(begun.phase, MovePhase::Waiting);
    std::fs::write(end, "").unwrap();
    way.until(MovePhase::Done).await;
    let (status, items) = stored(&lab.pc, &other).await;
    assert_eq!(status, ThreadStatus::Idle);
    assert!(notices(&items).iter().all(|it| !it.contains("Moved")));
}

#[tokio::test]
async fn an_owner_message_cancels_a_waiting_move() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let other = lab.new_chat().await;
    ask(&mut lab.pc, &other, "hello").await;
    let (turn, end) = held(&lab);
    send(&mut lab.pc, &other, &turn).await;
    until_status(&lab.pc, &other, ThreadStatus::Running).await;
    let mut way = lab.there();
    let mut params = way.params();
    params.running = Some(MoveRunning::Wait);
    let begun = way.start(params).await.unwrap();
    assert_eq!(begun.phase, MovePhase::Waiting);

    let sent = send(&mut lab.pc, &chat, "wait, one more").await;
    let mut way = lab.there();
    way.until(MovePhase::Cancelled).await;
    std::fs::write(end, "").unwrap();
    until_answered(&lab.pc, &chat, &sent).await;
    until_status(&lab.pc, &other, ThreadStatus::Idle).await;
    feresa_testing::pause(
        std::time::Duration::from_millis(2500),
        "no other device may start it in this time",
    )
    .await;
    assert_eq!(lab.runs_on().await, ["PC"]);
    let mut way = lab.there();
    way.until(MovePhase::Cancelled).await;
}

#[tokio::test]
async fn a_waiting_move_can_be_cancelled_and_only_then() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    let session_id = lab.session.clone();
    let cancel = || SessionMoveCancelParams {
        session_id: session_id.clone(),
    };
    let none = lab.pc.client.call::<SessionMoveCancel>(cancel()).await;
    assert_eq!(none.unwrap_err().code, ErrorCode::Conflict);
    ask(&mut lab.pc, &chat, "hello").await;
    send(&mut lab.pc, &chat, FOR_LONG).await;
    until_status(&lab.pc, &chat, ThreadStatus::Running).await;
    let mut way = lab.there();
    let mut params = way.params();
    params.running = Some(MoveRunning::Wait);
    way.start(params.clone()).await.unwrap();
    lab.pc
        .client
        .call::<SessionMoveCancel>(cancel())
        .await
        .unwrap();
    assert_eq!(lab.runs_on().await, ["PC"]);

    let mut way = lab.there();
    way.until(MovePhase::Cancelled).await;
    params.running = Some(MoveRunning::Stop);
    way.go(params).await;
    let late = lab.pc.client.call::<SessionMoveCancel>(cancel()).await;
    assert_eq!(late.unwrap_err().code, ErrorCode::Conflict);
}

#[tokio::test]
async fn a_second_move_answers_conflict() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let (turn, end) = held(&lab);
    send(&mut lab.pc, &chat, &turn).await;
    until_status(&lab.pc, &chat, ThreadStatus::Running).await;
    let mut way = lab.there();
    let mut params = way.params();
    params.running = Some(MoveRunning::Wait);
    way.start(params.clone()).await.unwrap();
    let second = way.start(params.clone()).await.unwrap_err();
    assert_eq!(second.code, ErrorCode::Conflict);
    std::fs::write(end, "").unwrap();
    way.until(MovePhase::Done).await;
    let third = way.start(params).await.unwrap_err();
    assert_eq!(third.code, ErrorCode::Conflict);
}

#[tokio::test]
async fn a_waiting_move_starts_only_after_the_messages_the_agent_already_has() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let (turn, end) = held(&lab);
    send(&mut lab.pc, &chat, &turn).await;
    until_status(&lab.pc, &chat, ThreadStatus::Running).await;
    send(&mut lab.pc, &chat, "one?").await;
    let mut way = lab.there();
    let mut params = way.params();
    // The turn of the chat that asks is waited for, whatever is to happen to the others.
    params.thread_id = Some(chat.clone());
    let begun = way.start(params).await.unwrap();
    assert_eq!(begun.phase, MovePhase::Waiting);
    std::fs::write(end, "").unwrap();
    way.until(MovePhase::Done).await;
    let told = lab.told(&lab.pc, &chat).await;
    assert_eq!(told, ["hello", turn.as_str(), "one?"]);
    let (_, items) = stored(&lab.pc, &chat).await;
    let last = items
        .iter()
        .rposition(|it| matches!(it.body, ItemBody::AssistantText { .. }));
    let asked = items
        .iter()
        .rposition(|it| matches!(it.body, ItemBody::UserMessage { .. }));
    assert!(
        asked < last,
        "it was answered before the session went: {items:#?}"
    );
    let (_, items) = stored(&lab.laptop, &chat).await;
    assert!(
        notices(&items)
            .iter()
            .all(|it| !it.contains("middle of an answer"))
    );
}
