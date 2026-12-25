//! Claude asking for a move with `move_session`, as the owner wants it.

use feresa_core::Stop;
use feresa_protocol::*;
use serde_json::{Value, json};

use crate::lab::*;
use crate::tools::Server;
use crate::waiting::{ASKS, another_session, until_status};

const ACCEPTED: &str = "The move starts when this turn ends. End your turn now.";

/// The answer to one `move_session` of the chat's Claude, and whether it is an error.
async fn call(lab: &Lab, arguments: Value) -> (String, bool) {
    let mut server = Server::start(&lab.pc.data_dir(), &lab.thread);
    server.initialize().await;
    server.call_tool("move_session", arguments).await
}

async fn answer(lab: &Lab, arguments: Value) -> String {
    let (text, is_error) = call(lab, arguments).await;
    assert!(!is_error, "{text}");
    text
}

/// What the chat's own Claude was told by the tool it called, once it was.
async fn told_by_the_tool(lab: &Lab, chat: &ThreadId) -> String {
    let told = |items: &[Item]| {
        items.iter().find_map(|item| match &item.body {
            ItemBody::ToolStep(step) => step.result.as_ref().map(|it| format!("{it:?}")),
            _ => None,
        })
    };
    let items = stored_until(&lab.pc, chat, "the tool never answered", |_, items| {
        told(items).is_some()
    });
    told(&items.await).unwrap()
}

#[tokio::test]
async fn one_other_device_is_still_asked_about() {
    let mut lab = Lab::new(WORKTREE).await;
    let which = "Paired devices:\n- Laptop (on)\nAsk the owner which one.";
    assert_eq!(answer(&lab, json!({})).await, which);
    let unknown = answer(&lab, json!({"device": "Mac mini"})).await;
    assert_eq!(unknown, which);
    assert_eq!(move_at(&mut lab.pc, &lab.session).await, None);

    lab.laptop.stop(Stop::Quit).await;
    lab.pc.client.until_online(false).await;
    let off = answer(&lab, json!({})).await;
    assert_eq!(
        off,
        "Paired devices:\n- Laptop (off)\nAsk the owner which one."
    );
}

#[tokio::test]
async fn a_problem_is_answered_with_its_sentence() {
    let mut lab = Lab::new(WORKTREE).await;
    lab.change_laptops_claude(|home| home.signed_in = false);
    let (text, is_error) = call(&lab, json!({"device": "Laptop"})).await;
    assert!(is_error, "{text}");
    assert_eq!(
        text,
        "Claude Code is signed out on Laptop. Sign in there, then move."
    );
    assert_eq!(move_at(&mut lab.pc, &lab.session).await, None);
}

#[tokio::test]
async fn what_else_runs_is_listed_until_the_owner_chose() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let other = lab.new_chat().await;
    ask(&mut lab.pc, &other, "hello").await;
    send(&mut lab.pc, &other, ASKS).await;
    until_status(&lab.pc, &other, ThreadStatus::NeedsApproval).await;
    let title = lab.thread_at(&lab.pc, &other).await.title;

    let text = answer(&lab, json!({"device": "Laptop"})).await;
    assert_eq!(
        text,
        format!(
            "Still running:\n- an unanswered question in the chat \"{title}\" (never ends by itself: it can only be stopped)\nAsk the owner whether to wait or stop."
        )
    );
    assert_eq!(move_at(&mut lab.pc, &lab.session).await, None);

    send(&mut lab.pc, &chat, "move to Laptop stop").await;
    let told = told_by_the_tool(&lab, &chat).await;
    assert!(told.contains(ACCEPTED), "{told}");
    lab.there().until(MovePhase::Done).await;
    let items = stored_until(&lab.laptop, &other, "it never rested", |status, _| {
        status == ThreadStatus::Idle
    })
    .await;
    let cut_off = |it: &&str| it.contains("middle of an answer");
    assert!(notices(&items).iter().any(cut_off), "{items:#?}");
}

#[tokio::test]
async fn a_missing_project_is_asked_about_and_then_goes_along() {
    let mut lab = Lab::new(Begin {
        on_both: false,
        ..WORKTREE
    })
    .await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let missing = lab.there().check(None).await.missing_project.unwrap();
    let text = answer(&lab, json!({"device": "Laptop"})).await;
    assert_eq!(
        text,
        format!(
            "The project is not on Laptop. It takes 1 MB and would go into {} there.\nAsk the owner if that folder is right.",
            missing.folder
        )
    );
    assert_eq!(move_at(&mut lab.pc, &lab.session).await, None);

    let folder = lab.root.join("laptop/app");
    let text = answer(
        &lab,
        json!({
            "device": "laptop",
            "project_folder": folder,
            "continue_with": "Fix the last test.",
        }),
    )
    .await;
    assert_eq!(text, ACCEPTED);
    lab.there().until(MovePhase::Done).await;
    assert!(folder.join("login.txt").is_file());
    let items = stored_until(&lab.laptop, &chat, "it did not go on", |status, items| {
        status == ThreadStatus::Idle && messages(items).len() == 2
    })
    .await;
    assert!(messages(&items)[1].ends_with("\n\nFix the last test."));
}

#[tokio::test]
async fn a_project_in_two_folders_goes_where_the_owner_says() {
    let mut lab = Lab::new(WORKTREE).await;
    clone(&lab.root, "pc/app", "laptop/again");
    let again = lab.root.join("laptop/again");
    add_project(&mut lab.laptop, &again).await;
    let (text, is_error) = call(&lab, json!({"device": "Laptop"})).await;
    assert!(is_error, "{text}");
    assert!(text.contains("in more than one folder"), "{text}");

    let named = json!({"device": "Laptop", "project_folder": again});
    assert_eq!(answer(&lab, named).await, ACCEPTED);
    lab.there().until(MovePhase::Done).await;
    let there = lab.session_at(&lab.laptop).await.unwrap();
    assert!(there.workdir.contains("again"), "{}", there.workdir);
}

#[tokio::test]
async fn the_move_starts_only_after_the_turn_ends() {
    let mut lab = Lab::new(FOLDER).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    another_session(&mut lab).await;
    open(&mut lab.pc, &chat).await;
    lab.pc.client.heard.clear();
    send(&mut lab.pc, &chat, "move to Laptop").await;
    lab.there().until(MovePhase::Done).await;

    let answered = told_by_the_tool(&lab, &chat).await;
    assert!(answered.contains(ACCEPTED), "{answered}");
    assert!(answered.contains(r#"- \"The other one\""#), "{answered}");

    let heard = &lab.pc.client.heard;
    let turn = heard.iter().position(|(name, data)| {
        name == OnThreadEvent::NAME && data["event"]["type"] == "turn_ended"
    });
    let turn = turn.expect("the turn ended");
    assert_eq!(heard[turn].1["event"]["outcome"], "completed");
    let phases: Vec<_> = heard
        .iter()
        .enumerate()
        .filter(|(_, (name, _))| name == OnMoveChanged::NAME)
        .map(|(at, (_, data))| (at > turn, data["phase"]["type"].as_str().unwrap()))
        .collect();
    assert_eq!(phases[..2], [(false, "waiting"), (true, "closing")]);

    let (_, items) = stored(&lab.laptop, &chat).await;
    let cut_off = |it: &&str| it.contains("middle of an answer");
    assert!(!notices(&items).iter().any(cut_off), "{items:#?}");
}
