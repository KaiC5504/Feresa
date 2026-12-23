//! Cores that end in the middle of a move, restored backups, and sessions taken back.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use feresa_core::Stop;
use feresa_core::store::moves::MoveState;
use feresa_protocol::*;

use crate::lab::*;
use crate::pair::Device;

/// The check, the announcement, eight parts and the install.
const BEFORE_THE_GO: usize = 11;

async fn answered_once() -> Lab {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    lab
}

async fn start(lab: &mut Lab) {
    let mut way = lab.there();
    let params = way.params();
    way.start(params).await.unwrap();
}

/// Up to where the session is the laptop's, which has not heard of it and cannot be reached.
async fn hand_over_unheard(lab: &mut Lab) {
    // What the devices say to each other as they meet must not count.
    feresa_testing::pause(
        Duration::from_millis(300),
        "what the devices say as they meet is over; the cut counts only the go",
    )
    .await;
    let (pc, _) = lab.peers();
    lab.network.cut_at_open(pc, BEFORE_THE_GO);
    start(lab).await;
    until_state(&lab.pc, MoveState::Moved).await;
    until_state(&lab.laptop, MoveState::Ready).await;
    lab.pc.client.until_online(false).await;
    assert_eq!(lab.runs_on().await, [""; 0]);
}

fn heal(lab: &Lab) {
    let (pc, laptop) = lab.peers();
    lab.network.heal(pc, laptop);
}

async fn take(device: &mut Device, session: &SessionId) -> Result<Session, RpcError> {
    let session_id = session.clone();
    let taken = device
        .client
        .call::<SessionTake>(SessionTakeParams { session_id });
    taken.await
}

async fn until_one_runs(lab: &Lab) {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let on = lab.runs_on().await;
        if on.len() == 1 {
            return;
        }
        assert!(Instant::now() < deadline, "{on:?}");
        feresa_testing::look_again().await;
    }
}

#[tokio::test]
async fn a_sender_that_ends_before_the_hand_over_keeps_the_session() {
    let mut lab = answered_once().await;
    let chat = lab.thread.clone();
    let before = picture(&lab, &lab.laptop, "laptop").await;

    // Still closing or packing.
    start(&mut lab).await;
    lab.pc.stop(Stop::Quit).await;
    lab.pc.start_again().await;
    lab.pc.client.until_online(true).await;
    until_clear(&lab.laptop).await;
    assert_eq!(lab.runs_on().await, ["PC"]);

    // While the laptop installs, which then waits for a go that never comes.
    lab.laptop_agents.after_ms.store(3000, Ordering::SeqCst);
    start(&mut lab).await;
    lab.there().until(MovePhase::Starting).await;
    lab.pc.stop(Stop::Quit).await;
    until_state(&lab.laptop, MoveState::Ready).await;
    lab.pc.start_again().await;
    until_state(&lab.laptop, MoveState::Undone).await;
    until_clear(&lab.laptop).await;
    assert_eq!(lab.runs_on().await, ["PC"]);
    let now = picture(&lab, &lab.laptop, "laptop").await;
    assert_eq!(changes(&before, &now), [""; 0]);
    let said = "This session could not move to Laptop. Feresa was closed before the move was done. It stays here.";
    stored_until(&lab.pc, &chat, "it does not say why", |_, items| {
        notices(items).contains(&said)
    })
    .await;
    ask(&mut lab.pc, &chat, "still there?").await;
}

#[tokio::test]
async fn a_waiting_move_ends_with_the_core() {
    let mut lab = answered_once().await;
    let chat = lab.thread.clone();
    let sent = send(&mut lab.pc, &chat, "count to 30 slowly").await;
    let mut way = lab.there();
    let mut params = way.params();
    params.running = Some(MoveRunning::Wait);
    way.start(params).await.unwrap();
    way.until(MovePhase::Waiting).await;
    lab.pc.stop(Stop::Quit).await;
    lab.pc.start_again().await;
    until_answered(&lab.pc, &chat, &sent).await;
    assert_eq!(states(&lab.pc).await, [MoveState::Cancelled]);
    assert_eq!(lab.runs_on().await, ["PC"]);
}

#[tokio::test]
async fn a_landing_cut_off_by_a_crash_is_undone_at_the_next_start_with_the_other_device_off() {
    let mut lab = answered_once().await;
    let before = picture(&lab, &lab.laptop, "laptop").await;
    // Longer than a stopping core lets it go on.
    lab.laptop_agents.after_ms.store(30_000, Ordering::SeqCst);
    start(&mut lab).await;
    let agents = &lab.laptop_agents.count;
    let starting = || agents.load(Ordering::SeqCst) > 0;
    feresa_testing::until("its agent is started", starting).await;
    let (pc, laptop) = lab.peers();
    lab.network.cut(pc, laptop);
    lab.laptop.stop(Stop::Quit).await;
    let landed = files(&lab, "laptop");
    assert!(landed.keys().any(|it| !before.contains_key(it)));

    lab.laptop.start_again().await;
    until_state(&lab.laptop, MoveState::Undone).await;
    until_clear(&lab.laptop).await;
    let now = picture(&lab, &lab.laptop, "laptop").await;
    assert_eq!(changes(&before, &now), [""; 0]);
    lab.there().until_failed().await;
    assert_eq!(lab.runs_on().await, ["PC"]);
}

#[tokio::test]
async fn the_go_is_repeated_until_answered() {
    let mut lab = answered_once().await;
    let chat = lab.thread.clone();
    hand_over_unheard(&mut lab).await;
    // Both cores know of it from their databases only.
    lab.pc.stop(Stop::Quit).await;
    lab.laptop.stop(Stop::Quit).await;
    lab.laptop.start_again().await;
    lab.pc.start_again().await;
    assert_eq!(states(&lab.laptop).await, [MoveState::Ready]);
    heal(&lab);
    lab.there().until(MovePhase::Done).await;
    assert_eq!(lab.runs_on().await, ["Laptop"]);
    until_clear(&lab.laptop).await;
    ask(&mut lab.laptop, &chat, "more").await;
}

#[tokio::test]
async fn a_go_whose_answer_was_lost_is_said_again() {
    let mut lab = answered_once().await;
    feresa_testing::pause(
        Duration::from_millis(300),
        "what the devices say after the answer is over",
    )
    .await;
    let (_, laptop) = lab.peers();
    lab.network.drop_replies(laptop, BEFORE_THE_GO, 1);
    start(&mut lab).await;
    lab.there().until(MovePhase::Done).await;
    assert_eq!(lab.runs_on().await, ["Laptop"]);
    let chat = lab.thread.clone();
    let (_, items) = stored(&lab.laptop, &chat).await;
    assert_eq!(notices(&items), ["Moved here from PC."]);
}

#[tokio::test]
async fn taking_back_during_the_hand_over_ends_the_move_as_cancelled() {
    let mut lab = answered_once().await;
    let chat = lab.thread.clone();
    let before = picture(&lab, &lab.laptop, "laptop").await;
    hand_over_unheard(&mut lab).await;
    let session = lab.session.clone();
    let taken = take(&mut lab.pc, &session).await.unwrap();
    assert!(taken.place.is_here());
    let shown = move_at(&mut lab.pc, &session).await.unwrap();
    assert_eq!(shown.phase, MovePhase::Cancelled);
    assert_eq!(lab.runs_on().await, ["PC"]);
    ask(&mut lab.pc, &chat, "still there?").await;

    // The other side undoes what it has instead of going live.
    heal(&lab);
    until_state(&lab.laptop, MoveState::Undone).await;
    until_clear(&lab.laptop).await;
    assert_eq!(lab.runs_on().await, ["PC"]);
    let now = picture(&lab, &lab.laptop, "laptop").await;
    assert_eq!(changes(&before, &now), [""; 0]);
}

#[tokio::test]
async fn carrying_on_there_without_the_go_keeps_the_session_there() {
    let mut lab = answered_once().await;
    let chat = lab.thread.clone();
    hand_over_unheard(&mut lab).await;
    let session = lab.session.clone();
    let taken = take(&mut lab.laptop, &session).await.unwrap();
    assert!(taken.place.is_here());
    ask(&mut lab.laptop, &chat, "more").await;
    heal(&lab);
    lab.there().until(MovePhase::Done).await;
    assert_eq!(lab.runs_on().await, ["Laptop"]);
}

#[tokio::test]
async fn a_cancel_after_carry_on_here_undoes_nothing() {
    let mut lab = answered_once().await;
    let chat = lab.thread.clone();
    hand_over_unheard(&mut lab).await;
    let session = lab.session.clone();
    take(&mut lab.laptop, &session).await.unwrap();
    take(&mut lab.pc, &session).await.unwrap();
    assert_eq!(
        lab.runs_on().await,
        ["PC", "Laptop"],
        "the owner said so of both"
    );
    heal(&lab);
    until_one_runs(&lab).await;
    until_clear(&lab.laptop).await;
    assert_eq!(states(&lab.laptop).await, [MoveState::Live]);
    let there = lab.session_at(&lab.laptop).await.unwrap().workdir;
    assert!(Path::new(&there).exists());
    let device = match lab.runs_on().await[..] {
        ["PC"] => &mut lab.pc,
        _ => &mut lab.laptop,
    };
    ask(device, &chat, "who has it?").await;
}

#[tokio::test]
async fn take_makes_it_run_here_and_the_other_locks_when_they_meet() {
    let mut lab = answered_once().await;
    let chat = lab.thread.clone();
    let mut way = lab.there();
    let params = way.params();
    way.go(params).await;
    ask(&mut lab.laptop, &chat, "more").await;
    let there = lab.session_at(&lab.laptop).await.unwrap().workdir;
    write(Path::new(&there), "login.txt", "done there\n");

    let (pc, laptop) = lab.peers();
    lab.network.cut(pc, laptop);
    lab.pc.client.until_online(false).await;
    // At work as the two meet.
    send(&mut lab.laptop, &chat, "count to 40 slowly").await;
    let session = lab.session.clone();
    take(&mut lab.pc, &session).await.unwrap();
    let shown = move_at(&mut lab.pc, &session).await.unwrap();
    assert_eq!(shown.phase, MovePhase::Done, "that move did take place");
    ask(&mut lab.pc, &chat, "again here").await;
    heal(&lab);
    until_one_runs(&lab).await;
    assert_eq!(lab.runs_on().await, ["PC"]);
    let locked = lab.session_at(&lab.laptop).await.unwrap();
    let place = SessionPlace::Moved {
        device_id: lab.pc_id.clone(),
        device: "PC".into(),
    };
    assert_eq!(locked.place, place);
    let says = "This session goes on from its newer copy on PC, so it stopped here. Its files here stay as they are.";
    stored_until(&lab.laptop, &chat, "it does not say why", |_, items| {
        notices(items).contains(&says)
    })
    .await;
    assert_eq!(read(Path::new(&there), "login.txt"), "done there\n");
    let refused = lab
        .laptop
        .client
        .call::<ThreadSend>(message(&chat, "no"))
        .await;
    assert_eq!(refused.unwrap_err().code, ErrorCode::Conflict);
}

#[tokio::test]
async fn a_backup_from_before_the_move_does_not_run_it_twice() {
    let mut lab = answered_once().await;
    let chat = lab.thread.clone();
    let database = lab.pc.data_dir().join("feresa.db");
    lab.pc.stop(Stop::Quit).await;
    let older = std::fs::read(&database).unwrap();
    lab.pc.start_again().await;
    lab.pc.client.until_online(true).await;
    let mut way = lab.there();
    let params = way.params();
    way.go(params).await;

    lab.pc.stop(Stop::Quit).await;
    for more in ["feresa.db-wal", "feresa.db-shm"] {
        let _ = std::fs::remove_file(lab.pc.data_dir().join(more));
    }
    std::fs::write(&database, older).unwrap();
    lab.pc.start_again().await;
    until_one_runs(&lab).await;
    assert_eq!(lab.runs_on().await, ["Laptop"]);
    ask(&mut lab.laptop, &chat, "more").await;
}

#[tokio::test]
async fn an_ask_from_a_device_unpaired_meanwhile_changes_nothing() {
    let mut lab = answered_once().await;
    hand_over_unheard(&mut lab).await;
    // Only the database knows, as when the owner unpairs it at the same moment.
    let pc = lab.pc_id.clone();
    let removed = lab.laptop.core().store.call(move |db| {
        feresa_core::store::devices::remove(db, &pc)?;
        Ok(())
    });
    removed.await.unwrap();
    heal(&lab);
    feresa_testing::pause(
        Duration::from_secs(2),
        "the session may not come back in this time",
    )
    .await;
    assert_eq!(states(&lab.laptop).await, [MoveState::Ready]);
    assert_eq!(lab.session_at(&lab.laptop).await, None);
}
