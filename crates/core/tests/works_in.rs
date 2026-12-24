//! A session in the project's own folder follows its chats into the worktrees they make.

#[path = "common/lab.rs"]
mod lab;

use std::path::{Path, PathBuf};

use feresa_core::made;
use feresa_protocol::*;
use lab::{Agent, Client, Lab, git};

async fn in_the_project(lab: &mut Lab) -> (Client, Session, Agent) {
    let mut client = lab.client().await;
    let project = client.project(&lab.repo()).await;
    let session = client.session(&project, false).await;
    let agent = lab.chat(&mut client, &session).await.1;
    (client, session, agent)
}

/// The worktree the session shows, by its folder's name, and its branch.
async fn shown(client: &mut Client, agent: &mut Agent, session: &Session) -> (String, String) {
    // What a call told is taken in before the next one is answered.
    agent.begin("true").await;
    let now = listed(client, session).await;
    assert_eq!(now.workdir, session.workdir);
    assert_eq!(now.worktree, None);
    let folder = now.works_in.as_deref().map(Path::new);
    let name = folder.map_or("", |folder| folder.file_name().unwrap().to_str().unwrap());
    (name.into(), now.branch.unwrap_or_default())
}

async fn listed(client: &mut Client, session: &Session) -> Session {
    let all = client
        .call::<SessionList>(SessionListParams { project_id: None })
        .await
        .unwrap();
    all.into_iter().find(|one| one.id == session.id).unwrap()
}

/// Has the chat add a worktree on a branch of the same name.
async fn add(lab: &Lab, agent: &mut Agent, name: &str) -> PathBuf {
    let folder = lab.folders.path().join(name);
    let command = format!("git worktree add ../{name} -b {name}");
    agent
        .shell(&command, || {
            lab.git(&["worktree", "add", "-q", &format!("../{name}"), "-b", name])
        })
        .await;
    folder
}

/// Takes the worktree away once no git of the core works in it: Windows keeps such a folder.
async fn remove(lab: &Lab, folder: &Path) {
    feresa_testing::until("the worktree goes", || {
        let _ = std::fs::remove_dir_all(folder);
        !folder.exists()
    })
    .await;
    lab.git(&["worktree", "prune"]);
}

fn at(name: &str, branch: &str) -> (String, String) {
    (name.into(), branch.into())
}

#[tokio::test]
async fn the_session_shows_the_worktree_its_chat_last_worked_in() {
    let mut lab = Lab::new().await;
    let (mut client, session, mut agent) = in_the_project(&mut lab).await;
    let x = add(&lab, &mut agent, "x").await;
    let y = add(&lab, &mut agent, "y").await;
    let shows = shown(&mut client, &mut agent, &session).await;
    assert_eq!(shows, at("", "main"), "only made");

    agent.edits_file(None, &x.join("new/a.txt")).await;
    assert_eq!(shown(&mut client, &mut agent, &session).await, at("x", "x"));
    agent.edits_file(Some("a1"), &y.join("a.txt")).await;
    agent.shell("cargo test", || {}).await;
    let shows = shown(&mut client, &mut agent, &session).await;
    assert_eq!(shows, at("x", "x"), "a subagent's edit, a command in main");

    agent.shell("cd ../y && cargo test", || {}).await;
    assert_eq!(shown(&mut client, &mut agent, &session).await, at("y", "y"));
    agent.shell("git -C ../x status", || {}).await;
    assert_eq!(shown(&mut client, &mut agent, &session).await, at("x", "x"));

    agent
        .edits_file(None, &lab.dir.path().join("notes.md"))
        .await;
    let shows = shown(&mut client, &mut agent, &session).await;
    assert_eq!(shows, at("x", "x"), "a file of neither");
    agent.edits(None).await;
    let shows = shown(&mut client, &mut agent, &session).await;
    assert_eq!(shows, at("", "main"));
    lab.stop().await;
}

#[tokio::test]
async fn a_worktree_the_session_did_not_make_is_not_followed() {
    let mut lab = Lab::new().await;
    let (mut client, session, mut agent) = in_the_project(&mut lab).await;
    let mine = add(&lab, &mut agent, "mine").await;
    lab.git(&["worktree", "add", "-q", "../owners", "-b", "owners"]);
    lab.git(&["worktree", "add", "-q", "inner", "-b", "inner"]);
    let owners = lab.folders.path().join("owners");

    agent.edits_file(None, &owners.join("a.txt")).await;
    let shows = shown(&mut client, &mut agent, &session).await;
    assert_eq!(shows, at("", "main"));

    agent.edits_file(None, &mine.join("a.txt")).await;
    agent
        .edits_file(None, &lab.repo().join("inner/a.txt"))
        .await;
    let shows = shown(&mut client, &mut agent, &session).await;
    assert_eq!(shows, at("mine", "mine"), "not the project's own files");
    lab.stop().await;
}

#[tokio::test]
async fn a_session_with_its_own_worktree_stays_there() {
    let mut lab = Lab::new().await;
    let mut client = lab.client().await;
    let project = client.project(&lab.repo()).await;
    let session = client.session(&project, true).await;
    let mut agent = lab.chat(&mut client, &session).await.1;
    let x = add(&lab, &mut agent, "x").await;
    agent.edits_file(None, &x.join("a.txt")).await;
    agent.begin("true").await;
    let now = listed(&mut client, &session).await;
    assert_eq!((now.works_in, now.branch), (None, session.branch));
    lab.stop().await;
}

#[tokio::test]
async fn claude_codes_own_worktree_is_the_sessions_and_followed_in_and_out() {
    let mut lab = Lab::new().await;
    let (mut client, session, mut agent) = in_the_project(&mut lab).await;
    let own = lab.repo().join(".claude").join("worktrees").join("own");
    agent
        .enters_worktree(&own, || {
            let (path, branch) = (".claude/worktrees/own", "worktree-own");
            lab.git(&["worktree", "add", "-q", path, "-b", branch]);
            lab.git(&["worktree", "add", "-q", "../owners", "-b", "owners"]);
        })
        .await;
    let shows = shown(&mut client, &mut agent, &session).await;
    assert_eq!(shows, at("own", "worktree-own"));
    let made = made::of(lab.core(), &session.id).await.unwrap();
    let made: Vec<_> = made
        .iter()
        .filter(|one| one.kind == MadeKind::Worktree)
        .map(|one| one.path.file_name().unwrap())
        .collect();
    assert_eq!(made, ["own"]);

    agent.exits_worktree().await;
    let shows = shown(&mut client, &mut agent, &session).await;
    assert_eq!(shows, at("", "main"));
    lab.stop().await;
}

#[tokio::test]
async fn the_changes_are_the_worktrees_and_a_delete_never_takes_the_projects_folder() {
    let mut lab = Lab::new().await;
    let (mut client, session, mut agent) = in_the_project(&mut lab).await;
    std::fs::write(lab.repo().join("owners.txt"), "mine").unwrap();
    let x = add(&lab, &mut agent, "x").await;
    std::fs::write(x.join("done.txt"), "one\n").unwrap();
    git(&x, &["add", "."]);
    git(&x, &["commit", "-q", "-m", "done"]);
    std::fs::write(x.join("open.txt"), "two\n").unwrap();
    agent.edits_file(None, &x.join("open.txt")).await;
    assert_eq!(shown(&mut client, &mut agent, &session).await, at("x", "x"));

    let changes = client
        .call::<ChangesList>(ChangesListParams {
            session_id: session.id.clone(),
        })
        .await
        .unwrap();
    let files: Vec<_> = changes.files.iter().map(|file| &*file.path).collect();
    assert_eq!(
        (&*changes.base, files),
        ("main", vec!["done.txt", "open.txt"])
    );

    let check = client
        .call::<SessionDeleteCheck>(SessionDeleteCheckParams {
            session_id: session.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(check.worktree, None);
    let made: Vec<_> = check.made.iter().map(|one| one.uncommitted).collect();
    assert_eq!(made, [1], "the worktree's unsaved work is told of");
    let mut delete = async |agreed: Option<String>| {
        let params = SessionDeleteParams {
            session_id: session.id.clone(),
            delete_branch: true,
            force: true,
            agreed,
        };
        client.call::<SessionDelete>(params).await
    };
    assert!(delete(None).await.is_err(), "nobody agreed to lose it");
    assert!(x.join("open.txt").exists());
    delete(check.id).await.unwrap();
    assert!(!x.exists());
    assert!(lab.repo().join("owners.txt").exists());
    lab.stop().await;
}

#[tokio::test]
async fn a_session_whose_worktree_is_gone_shows_the_project_again() {
    let mut lab = Lab::new().await;
    let (mut client, session, mut agent) = in_the_project(&mut lab).await;
    let x = add(&lab, &mut agent, "x").await;
    agent.edits_file(None, &x.join("a.txt")).await;
    assert_eq!(shown(&mut client, &mut agent, &session).await, at("x", "x"));

    let mut lab = lab.restart().await;
    let mut client = lab.client().await;
    let now = listed(&mut client, &session).await;
    assert_eq!(now.branch.as_deref(), Some("x"), "kept over a restart");
    remove(&lab, &x).await;
    let now = listed(&mut client, &session).await;
    assert_eq!((now.works_in, now.branch.as_deref()), (None, Some("main")));

    let mut agent = lab.chat(&mut client, &session).await.1;
    let y = add(&lab, &mut agent, "y").await;
    agent.edits_file(None, &y.join("a.txt")).await;
    assert_eq!(shown(&mut client, &mut agent, &session).await, at("y", "y"));
    let command = "git worktree remove ../y";
    let call = agent.begin(command).await.0;
    remove(&lab, &y).await;
    agent.ran(&call, command).await;
    let shows = shown(&mut client, &mut agent, &session).await;
    assert_eq!(shows, at("", "main"));
    lab.stop().await;
}
