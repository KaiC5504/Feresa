//! Moves that are refused before anything stops.

use std::path::Path;
use std::sync::atomic::Ordering;

use feresa_protocol::*;

use crate::lab::*;

/// Asks for a move that is refused, and answers why.
async fn refused(lab: &mut Lab, params: impl FnOnce(&mut SessionMoveParams)) -> String {
    let mut way = lab.there();
    let mut asked = way.params();
    params(&mut asked);
    way.start(asked).await.unwrap_err().message
}

#[tokio::test]
async fn a_refused_move_stops_nothing() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let folder = lab.session_at(&lab.pc).await.unwrap().workdir;
    let folder = Path::new(&folder);
    let before = picture(&lab, &lab.laptop, "laptop").await;
    let agents = lab.pc_agents.count.load(Ordering::SeqCst);

    lab.change_laptops_claude(|home| home.signed_in = false);
    let why = refused(&mut lab, |_| ()).await;
    assert_eq!(
        why,
        "Claude Code is signed out on Laptop. Sign in there, then move."
    );

    lab.change_laptops_claude(|home| home.version = "0.0.1".into());
    let why = refused(&mut lab, |_| ()).await;
    assert_eq!(
        why,
        "Claude Code on Laptop is older than on this device. Update it there first."
    );
    lab.change_laptops_claude(|_| ());

    lab.set_laptops_room(10);
    let why = refused(&mut lab, |_| ()).await;
    assert!(
        why.starts_with("There is not enough room on Laptop"),
        "{why}"
    );
    lab.set_laptops_room(u64::MAX);

    git(folder, &["checkout", "-q", "--detach"]);
    let why = refused(&mut lab, |_| ()).await;
    assert!(why.contains("not on a branch"), "{why}");
    git(folder, &["checkout", "-q", "-"]);

    let (pc, laptop) = lab.peers();
    lab.network.cut(pc, laptop);
    lab.pc.client.until_online(false).await;
    let why = refused(&mut lab, |_| ()).await;
    assert_eq!(why, "Laptop is off.");
    lab.network.heal(pc, laptop);
    lab.pc.client.until_online(true).await;

    // The agent that answered before answers again, so nothing ended it.
    ask(&mut lab.pc, &chat, "still there?").await;
    assert_eq!(lab.pc_agents.count.load(Ordering::SeqCst), agents);
    assert_eq!(lab.runs_on().await, ["PC"]);
    assert!(states(&lab.pc).await.is_empty() && states(&lab.laptop).await.is_empty());
    let now = picture(&lab, &lab.laptop, "laptop").await;
    assert_eq!(changes(&before, &now), [""; 0]);
}

#[tokio::test]
async fn a_chat_without_a_project_stays_on_its_device() {
    let mut lab = Lab::new(WORKTREE).await;
    let client = &mut lab.pc.client;
    let chats = client.call::<ProjectChats>(Empty {}).await.unwrap();
    let new = SessionCreateParams {
        project_id: chats.id,
        title: None,
        worktree: false,
        from: None,
        more_issues: Vec::new(),
    };
    let chat = client.call::<SessionCreate>(new).await.unwrap();
    let why = refused(&mut lab, |params| params.session_id = chat.id).await;
    assert_eq!(why, "A chat without a project stays on its device.");
}

#[tokio::test]
async fn a_prepare_that_does_not_fit_is_refused() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let before = picture(&lab, &lab.laptop, "laptop").await;
    let mut way = lab.there();
    let params = way.params();
    way.start(params).await.unwrap();
    // The check is over by now, and the work is still to be packed.
    lab.set_laptops_room(10);
    let mut way = lab.there();
    let (why, _) = way.until_failed().await;
    assert!(
        why.starts_with("There is not enough room on Laptop"),
        "{why}"
    );
    until_clear(&lab.laptop).await;
    assert_eq!(lab.runs_on().await, ["PC"]);
    let now = picture(&lab, &lab.laptop, "laptop").await;
    assert_eq!(changes(&before, &now), [""; 0]);
    ask(&mut lab.pc, &chat, "still there?").await;
}

#[tokio::test]
async fn a_project_that_a_session_arrives_in_cannot_be_removed() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    lab.laptop_agents.after_ms.store(3000, Ordering::SeqCst);
    let mut way = lab.there();
    let params = way.params();
    way.start(params).await.unwrap();
    way.until(MovePhase::Starting).await;
    let projects = lab
        .laptop
        .client
        .call::<ProjectList>(ProjectListParams {})
        .await;
    let project_id = projects.unwrap().remove(0).id;
    let removed = lab
        .laptop
        .client
        .call::<ProjectRemove>(ProjectRemoveParams {
            project_id,
            agreed: None,
        })
        .await;
    assert_eq!(removed.unwrap_err().code, ErrorCode::Conflict);
    lab.there().until(MovePhase::Done).await;
}
