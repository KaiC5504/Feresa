//! Moves that fail on their way. After each, one device runs the session, and the other is as it
//! was before.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use feresa_core::store::moves::MoveState;
use feresa_protocol::*;

use crate::lab::*;

/// The check, the announcement, the first, a middle and the last of eight parts, and the install:
/// what comes before the hand-over, by how many times the sender has opened a stream before.
const STEPS: [usize; 6] = [0, 1, 2, 6, 9, 10];

#[derive(Clone, Copy, PartialEq)]
enum Where {
    There,
    Back,
}

impl Where {
    fn way(self, lab: &mut Lab) -> Way<'_> {
        match self {
            Where::There => lab.there(),
            Where::Back => lab.back(),
        }
    }

    async fn picture(self, lab: &Lab) -> BTreeMap<String, String> {
        match self {
            Where::There => picture(lab, &lab.laptop, "laptop").await,
            Where::Back => picture(lab, &lab.pc, "pc").await,
        }
    }
}

/// Has the move fail at each step in both ways a network can fail it.
async fn fails_at_every_step(lab: &mut Lab, way: Where) {
    let (pc, laptop) = lab.peers();
    let (from, to, stays) = match way {
        Where::There => (pc, laptop, "PC"),
        Where::Back => (laptop, pc, "Laptop"),
    };
    let before = way.picture(lab).await;
    for step in STEPS {
        for cut in [true, false] {
            // What the devices say to each other once they meet must not count as a step.
            until_quiet(&lab.network).await;
            if cut {
                lab.network.cut_at_open(from, step);
            } else {
                lab.network.drop_replies(to, step, 1);
            }
            let mut moving = way.way(lab);
            let params = moving.params();
            tracing::info!(step, cut, "asking");
            let started = moving.start(params).await;
            assert_eq!(started.is_err(), step == 0, "{started:?}");
            if started.is_ok() {
                let (why, _) = moving.until_failed().await;
                assert!(!why.is_empty());
            }
            if cut {
                lab.network.heal(from, to);
                lab.pc.client.until_online(true).await;
                lab.laptop.client.until_online(true).await;
            }
            until_clear(&lab.pc).await;
            until_clear(&lab.laptop).await;
            until_told(&lab.pc).await;
            until_told(&lab.laptop).await;
            assert_eq!(lab.runs_on().await, [stays], "step {step}, cut {cut}");
            let now = way.picture(lab).await;
            assert_eq!(changes(&before, &now), [""; 0], "step {step}, cut {cut}");
        }
    }
}

#[tokio::test]
async fn a_network_that_fails_at_any_step_there_changes_nothing() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let old = lab.session_at(&lab.pc).await.unwrap().workdir;
    write(Path::new(&old), "login.txt", "half done\n");
    write(Path::new(&old), ".env", "KEY=1\n");
    fails_at_every_step(&mut lab, Where::There).await;

    let mut way = lab.there();
    let params = way.params();
    way.go(params).await;
    ask(&mut lab.laptop, &chat, "more").await;
}

#[tokio::test]
async fn a_network_that_fails_at_any_step_back_changes_nothing() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let old = lab.session_at(&lab.pc).await.unwrap().workdir;
    write(Path::new(&old), "login.txt", "half done\n");
    write(Path::new(&old), ".env", "KEY=1\n");
    let mut way = lab.there();
    let params = way.params();
    way.go(params).await;
    ask(&mut lab.laptop, &chat, "more").await;
    let new = lab.session_at(&lab.laptop).await.unwrap().workdir;
    write(Path::new(&new), "login.txt", "done\n");
    write(Path::new(&new), ".env", "KEY=2\n");
    // The way back lands on an older copy, whose files, chats and conversation it replaces.
    fails_at_every_step(&mut lab, Where::Back).await;
    let mut way = lab.back();
    let params = way.params();
    way.go(params).await;
    assert_eq!(read(Path::new(&old), "login.txt"), "done\n");
    assert_eq!(read(Path::new(&old), ".env"), "KEY=2\n");
    ask(&mut lab.pc, &chat, "and here").await;
}

/// Starts a move there that fails, and answers why.
async fn fails(lab: &mut Lab, before: &BTreeMap<String, String>) -> String {
    let mut way = lab.there();
    let params = way.params();
    way.start(params).await.unwrap();
    let (why, _) = way.until_failed().await;
    until_clear(&lab.pc).await;
    until_clear(&lab.laptop).await;
    assert_eq!(lab.runs_on().await, ["PC"]);
    let now = picture(lab, &lab.laptop, "laptop").await;
    assert_eq!(changes(before, &now), [""; 0], "{why}");
    why
}

#[tokio::test]
async fn a_receiver_that_fails_is_as_it_was() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let before = picture(&lab, &lab.laptop, "laptop").await;

    lab.laptop_agents.after_ms.store(NEVER, Ordering::SeqCst);
    let why = fails(&mut lab, &before).await;
    assert_eq!(
        why,
        "Claude Code on Laptop could not open the chat \"Fix the login\"."
    );
    // The chat is told once the session is unlocked.
    let items = stored_until(&lab.pc, &chat, "the chat was not told", |_, items| {
        !notices(items).is_empty()
    })
    .await;
    assert_eq!(
        notices(&items),
        [format!(
            "This session could not move to Laptop. {why} It stays here."
        )]
    );
    lab.laptop_agents.after_ms.store(0, Ordering::SeqCst);

    // A chat of that id is another session's there.
    let projects = lab
        .laptop
        .client
        .call::<ProjectList>(ProjectListParams {})
        .await;
    let made = lab
        .laptop
        .client
        .call::<SessionCreate>(SessionCreateParams {
            project_id: projects.unwrap().remove(0).id,
            title: Some("Another".into()),
            worktree: false,
            from: None,
            more_issues: Vec::new(),
        });
    let session_id = made.await.unwrap().id;
    let agent = AgentKind::Claude;
    let made = ThreadCreateParams { session_id, agent };
    let other = lab.laptop.client.call::<ThreadCreate>(made).await;
    let (same, other) = (chat.clone(), other.unwrap().id);
    let clash = lab.laptop.core().store.call(move |db| {
        db.pragma_update(None, "foreign_keys", false)?;
        db.execute(
            "UPDATE threads SET id = ?1 WHERE id = ?2",
            [same.0, other.0],
        )?;
        db.pragma_update(None, "foreign_keys", true)?;
        Ok(())
    });
    clash.await.unwrap();
    let before = picture(&lab, &lab.laptop, "laptop").await;
    let why = fails(&mut lab, &before).await;
    assert!(!why.contains("could not open"), "{why}");
    ask(&mut lab.pc, &chat, "still there?").await;
}

#[tokio::test]
async fn a_failed_move_sends_held_messages_here_by_itself() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    send(&mut lab.pc, &chat, "count to 8 slowly").await;
    let last = send(&mut lab.pc, &chat, "and then this").await;
    lab.laptop_agents.after_ms.store(NEVER, Ordering::SeqCst);
    let mut way = lab.there();
    let mut params = way.params();
    params.running = Some(MoveRunning::Stop);
    way.start(params).await.unwrap();
    way.until_failed().await;
    until_answered(&lab.pc, &chat, &last).await;
    let (_, items) = stored(&lab.pc, &chat).await;
    assert_eq!(
        messages(&items),
        ["hello", "count to 8 slowly", "and then this"]
    );
}

#[tokio::test]
async fn trying_again_keeps_what_claude_was_to_go_on_with() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    lab.laptop_agents.after_ms.store(NEVER, Ordering::SeqCst);
    let mut way = lab.there();
    let mut params = way.params();
    params.thread_id = Some(chat.clone());
    params.continue_with = Some("the second test".into());
    way.start(params).await.unwrap();
    way.until_failed().await;
    until_clear(&lab.laptop).await;
    lab.laptop_agents.after_ms.store(0, Ordering::SeqCst);

    let mut way = lab.there();
    let params = way.params();
    way.go(params).await;
    let said = |_, items: &[Item]| {
        messages(items)
            .iter()
            .any(|it| it.contains("the second test"))
    };
    stored_until(&lab.laptop, &chat, "it was not told", said).await;
}

#[tokio::test]
async fn a_sleeping_receiver_fails_the_move_within_30_s() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let before = picture(&lab, &lab.laptop, "laptop").await;
    lab.laptop_agents.after_ms.store(4000, Ordering::SeqCst);
    let (pc, laptop) = lab.peers();
    let mut way = lab.there();
    let params = way.params();
    way.start(params).await.unwrap();
    way.until(MovePhase::Starting).await;
    lab.network.stall(pc, laptop);
    let asleep = Instant::now();
    let (why, _) = lab.there().until_failed().await;
    assert!(asleep.elapsed() < Duration::from_secs(30));
    assert_eq!(why, "Laptop stopped answering.");
    assert_eq!(lab.runs_on().await, ["PC"]);

    // It finished installing by now, for a move that is over.
    lab.network.heal(pc, laptop);
    until_state(&lab.laptop, MoveState::Undone).await;
    until_clear(&lab.laptop).await;
    assert_eq!(lab.runs_on().await, ["PC"]);
    let now = picture(&lab, &lab.laptop, "laptop").await;
    assert_eq!(changes(&before, &now), [""; 0]);
}

#[tokio::test]
async fn an_install_that_ends_after_a_cancel_undoes_itself() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let before = picture(&lab, &lab.laptop, "laptop").await;
    lab.laptop_agents.after_ms.store(3000, Ordering::SeqCst);
    let (pc, laptop) = lab.peers();
    let mut way = lab.there();
    let params = way.params();
    way.start(params).await.unwrap();
    way.until(MovePhase::Starting).await;
    // The one that asked hangs up, and is back to cancel while the other still installs.
    lab.network.cut(pc, laptop);
    lab.there().until_failed().await;
    lab.network.heal(pc, laptop);
    // Its folder is cleared before that is saved.
    until_state(&lab.laptop, MoveState::Undone).await;
    until_clear(&lab.laptop).await;
    assert_eq!(lab.runs_on().await, ["PC"]);
    let now = picture(&lab, &lab.laptop, "laptop").await;
    assert_eq!(changes(&before, &now), [""; 0]);
}

/// The laptop's staging folder, for the test below to spoil from within an install.
static STAGING: Mutex<Option<PathBuf>> = Mutex::new(None);

/// What keeps the ignored files' undo from working, once there is something to undo.
fn spoiled() -> Option<PathBuf> {
    let incoming = STAGING.lock().unwrap().clone()?;
    let one = |folder: PathBuf, begins: &str| {
        let mut inside = std::fs::read_dir(folder).ok()?.flatten();
        let begins = |name: &std::ffi::OsStr| name.to_string_lossy().starts_with(begins);
        inside
            .find(|it| begins(&it.file_name()))
            .map(|it| it.path())
    };
    let aside = one(incoming, "")?.join("aside~");
    Some(one(aside, "ignored-")?.join("outcome.json"))
}

#[tokio::test]
async fn an_undo_that_failed_is_repeated_until_it_succeeds() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let folder = lab.session_at(&lab.pc).await.unwrap().workdir;
    write(Path::new(&folder), ".env", "KEY=1\n");
    let before = picture(&lab, &lab.laptop, "laptop").await;
    *STAGING.lock().unwrap() = Some(lab.laptop.data_dir().join("incoming"));
    lab.change_laptops_claude(|home| {
        if let Some(spoiled) = spoiled() {
            std::fs::create_dir_all(spoiled).unwrap();
            home.signed_in = false;
        }
    });
    let mut way = lab.there();
    let params = way.params();
    way.start(params).await.unwrap();
    let (why, _) = way.until_failed().await;
    assert_eq!(why, "Claude Code is signed out on Laptop.");
    assert_eq!(lab.runs_on().await, ["PC"]);
    assert_eq!(states(&lab.laptop).await, [MoveState::Receiving]);

    // Also by the next core, with nobody asking for it.
    let (pc, laptop) = lab.peers();
    lab.network.cut(pc, laptop);
    lab.laptop.stop(feresa_core::Stop::Quit).await;
    lab.laptop.start_again().await;
    feresa_testing::pause(
        Duration::from_millis(500),
        "the move may not go on in this time",
    )
    .await;
    assert_eq!(states(&lab.laptop).await, [MoveState::Receiving]);
    std::fs::remove_dir(spoiled().unwrap()).unwrap();
    until_clear(&lab.laptop).await;
    until_state(&lab.laptop, MoveState::Undone).await;
    let now = picture(&lab, &lab.laptop, "laptop").await;
    assert_eq!(changes(&before, &now), [""; 0]);
}
