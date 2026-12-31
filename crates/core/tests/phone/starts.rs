//! Sessions started from a phone, and a phone woken when its PC is back.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use feresa_agents::Input;
use feresa_core::github::FakeGh;
use feresa_phone::SessionPicks;
use feresa_phone_protocol::{Failure, IssueLink, NewSession, Reply, Request, StartOptions};
use feresa_protocol::*;
use feresa_testing::until;

use super::acts::{git, library};
use super::lab::{Lab, Link, within};
use super::pushes::{DEVICE, FakeApple, give_key, notes_only, setup, tell_pc};

const SEND: &str = "0197a5b2-6c1e-7a50-9d5e-3f1d2c4b5a01";
const SESSION: &str = "0197a5b2-6c1e-7a50-9d5e-3f1d2c4b5a02";
const THREAD: &str = "0197a5b2-6c1e-7a50-9d5e-3f1d2c4b5a03";
const ISSUES: &str = include_str!("../fixtures/github/list-issues-open.json");

/// A session does not start from somebody else's issue until it is allowed.
fn issues_by_the_owner() -> String {
    ISSUES.replace("\"author\":", "\"viewerDidAuthor\":true,\"author\":")
}

fn new_session(lab: &Lab) -> NewSession {
    NewSession {
        session_id: SESSION.into(),
        thread_id: THREAD.into(),
        project_id: lab.project.id.0.clone(),
        ..NewSession::default()
    }
}

fn start(session: &NewSession) -> Request {
    Request::Start {
        send_id: SEND.into(),
        session: Box::new(session.clone()),
        text: "go".into(),
        pictures: Vec::new(),
        videos: Vec::new(),
    }
}

async fn sessions(lab: &mut Lab) -> Vec<Session> {
    let all = SessionListParams { project_id: None };
    lab.window.call::<SessionList>(all).await.unwrap()
}

async fn make_repo(lab: &mut Lab, folder: &Path) {
    std::fs::create_dir_all(folder).unwrap();
    std::fs::write(folder.join("a.txt"), "one\n").unwrap();
    git(folder, &["init", "-q"]).await;
    git(folder, &["add", "-A"]).await;
    git(folder, &["commit", "-q", "-m", "first"]).await;
    let origin = "https://github.com/cli/cli.git";
    git(folder, &["remote", "add", "origin", origin]).await;
    let path = folder.to_str().unwrap().into();
    let added = lab.window.call::<ProjectAdd>(ProjectAddParams { path });
    lab.project = added.await.unwrap();
}

#[tokio::test]
async fn the_chats_without_a_project_are_not_offered_to_start_in() {
    let mut lab = Lab::new().await;
    let (_phone, mut link) = lab.phone().await;
    let chats = lab.window.call::<ProjectChats>(Empty {}).await.unwrap();
    lab.window.new_chat(&chats.id, "A question").await;
    let offered = options(&mut link).await.projects;
    let offered: Vec<_> = offered.into_iter().map(|one| one.id).collect();
    assert_eq!(offered, [lab.project.id.0.clone()]);
    lab.stop().await;
}

async fn options(link: &mut Link) -> StartOptions {
    match link.ask(Request::StartOptions {}).await {
        Reply::StartOptions(options) => options,
        other => panic!("expected what to start with, got {other:?}"),
    }
}

#[tokio::test]
async fn the_same_start_again_makes_one_session_with_one_message() {
    let mut lab = Lab::new().await;
    let (mut phone, mut link) = lab.phone().await;
    let session = NewSession {
        model: Some("one".into()),
        mode: Some("plan".into()),
        ..new_session(&lab)
    };
    // The first goes on its way and its connection breaks at once.
    link.fire(start(&session)).await;
    link.fire(start(&session)).await;
    let mut again = phone.link().await;
    drop(link);
    assert_eq!(again.ask(start(&session)).await, Reply::Sent {});
    assert_eq!(again.ask(start(&session)).await, Reply::Sent {});

    let made = sessions(&mut lab).await;
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].id.0, SESSION);
    let mut agent = lab.agent().await;
    let given = agent.answer().await;
    assert!(
        matches!(&given, Input::Send { item_id, .. } if item_id.0 == SEND),
        "{given:?}"
    );
    agent.has_no_answer();
    let page = again.open(&ThreadId(THREAD.into())).await;
    assert_eq!(page.rows.iter().filter(|row| row.id == SEND).count(), 1);
    let about = page.about.unwrap();
    assert_eq!(about.model.as_deref(), Some("one"));
    assert_eq!(about.mode.as_deref(), Some("plan"));
    let next = options(&mut again).await;
    assert_eq!(next.model.as_deref(), Some("one"));
    assert_eq!(next.mode.as_deref(), Some("auto"), "never Plan by itself");
    drop(agent);

    // Known after a restart, also once the owner has deleted the session.
    let mut lab = lab.restart().await;
    let gone = SessionDeleteParams {
        session_id: SessionId(SESSION.into()),
        delete_branch: true,
        force: true,
        agreed: None,
    };
    lab.window.call::<SessionDelete>(gone).await.unwrap();
    phone.moved_to(&lab.code().await);
    let mut link = phone.link().await;
    assert_eq!(link.ask(start(&session)).await, Reply::Sent {});
    assert!(sessions(&mut lab).await.is_empty());
    lab.stop().await;
}

#[tokio::test]
async fn a_start_that_fails_leaves_nothing_and_says_why() {
    let mut lab = Lab::new().await;
    let taken = lab.window.new_chat(&lab.project.id, "Another").await;
    let (_phone, mut link) = lab.phone().await;
    let in_worktree = NewSession {
        worktree: true,
        ..new_session(&lab)
    };
    match link.ask(start(&in_worktree)).await {
        Reply::Failed { code, message } => {
            assert_eq!(code, Failure::Other);
            assert!(message.contains("not a git repository"), "{message}");
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    let odd = NewSession {
        session_id: "../up".into(),
        ..new_session(&lab)
    };
    assert_eq!(link.fails(start(&odd)).await, Failure::Other);
    assert_eq!(sessions(&mut lab).await.len(), 1);

    // It fails with its worktree made: the chat is one of another session.
    let folder = lab.folders.path().join("repo");
    make_repo(&mut lab, &folder).await;
    let late = NewSession {
        thread_id: taken.id.0.clone(),
        worktree: true,
        ..new_session(&lab)
    };
    let made = async |lab: &mut Lab| {
        let id = SessionId(SESSION.into());
        lab.window
            .event::<OnSessionChanged>(|session| session.id == id)
            .await
    };
    assert_eq!(link.fails(start(&late)).await, Failure::Other);
    let worktree = made(&mut lab).await.workdir;
    assert_ne!(Path::new(&worktree), folder);
    assert!(!Path::new(&worktree).exists(), "its worktree stays");
    let left = sessions(&mut lab).await;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].id, taken.session_id);

    // The same message goes once what was wrong is put right.
    let right = NewSession {
        worktree: true,
        ..new_session(&lab)
    };
    assert_eq!(link.ask(start(&right)).await, Reply::Sent {});
    let worktree = made(&mut lab).await.workdir;
    assert!(Path::new(&worktree).join("a.txt").exists());
    lab.stop().await;
}

#[tokio::test]
async fn a_session_being_made_when_its_pc_stops_is_not_made_twice() {
    let patient = |config: &mut feresa_core::CoreConfig| {
        config.phone_waits.making = Duration::from_secs(60);
    };
    let mut lab = Lab::with(patient).await;
    let folder = lab.folders.path().join("repo");
    make_repo(&mut lab, &folder).await;
    let (began, go) = (folder.join(".git/began"), folder.join(".git/go"));
    // Git is halfway through its worktree until the test says so.
    let hook = "#!/bin/sh\ncd \"$(git rev-parse --git-common-dir)\"\ntouch began\nuntil [ -f go ]; do sleep 0.05; done\n";
    let hooks = folder.join(".git/hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::write(hooks.join("post-checkout"), hook).unwrap();
    let (mut phone, mut link) = lab.phone().await;
    let session = NewSession {
        worktree: true,
        ..new_session(&lab)
    };
    link.fire(start(&session)).await;
    until("the worktree is begun", || began.exists()).await;
    let stopped = async {
        link.closed().await;
        std::fs::write(&go, "").unwrap();
    };
    let (mut lab, ()) = tokio::join!(lab.restart(), stopped);

    phone.moved_to(&lab.code().await);
    let mut link = phone.link().await;
    assert_eq!(link.ask(start(&session)).await, Reply::Sent {});
    assert_eq!(sessions(&mut lab).await.len(), 1);
    let made = std::fs::read_dir(folder.join(".git/worktrees")).unwrap();
    assert_eq!(made.count(), 1);
    lab.stop().await;
}

#[tokio::test]
async fn a_session_starts_from_an_issue_picked_on_the_phone() {
    let gh = FakeGh::new();
    let faked: Arc<FakeGh> = gh.clone();
    let mut lab = Lab::with(move |config| config.gh = faked).await;
    let folder = lab.folders.path().join("repo");
    make_repo(&mut lab, &folder).await;
    gh.reply("query List(", issues_by_the_owner());
    let (phone, _dir) = library(&mut lab).await;
    let options = within("what to start with", phone.start_options(None)).await;
    let options = options.unwrap();
    let project = options
        .projects
        .iter()
        .find(|project| project.id == lab.project.id.0)
        .unwrap();
    assert!(project.is_git && project.has_issues, "{project:?}");

    let issues = phone.issues(None, project.id.clone(), String::new());
    let issue = within("the issues", issues).await.unwrap().remove(0);
    let heading = format!("Work on issue #{}: {}", issue.number, issue.title);
    assert_eq!(issue.message, format!("{heading}\n{}", issue.url));
    let picks = SessionPicks {
        device: None,
        project_id: project.id.clone(),
        project: project.name.clone(),
        worktree: true,
        issue: Some(IssueLink {
            number: issue.number,
            title: issue.title.clone(),
            url: issue.url.clone(),
        }),
        model: None,
        effort: None,
        mode: options.mode.clone(),
    };
    let started = phone.start(picks, issue.message.clone(), Vec::new(), None);
    let thread_id = within("starting", started).await.unwrap();
    until("the session is made", || phone.home().waiting.is_empty()).await;
    let made = sessions(&mut lab).await;
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].issue.as_ref().unwrap().number, issue.number);
    assert!(made[0].worktree.is_some());
    let opened = phone.open_chat(thread_id);
    let page = within("the chat", opened).await.unwrap();
    assert_eq!(page.rows[0].title.lines().next(), Some(&*heading));

    gh.reply("query List(", issues_by_the_owner());
    let again = phone.issues(None, lab.project.id.0.clone(), String::new());
    assert!(within("the issues", again).await.unwrap()[0].has_session);
    lab.stop().await;
}

#[tokio::test]
async fn a_session_starts_from_an_issue_kept_on_the_pc() {
    let gh = FakeGh::new();
    let faked: Arc<FakeGh> = gh.clone();
    let mut lab = Lab::with(move |config| config.gh = faked).await;
    let folder = lab.folders.path().join("notes");
    std::fs::create_dir(&folder).unwrap();
    let path = folder.to_str().unwrap().into();
    let added = lab.window.call::<ProjectAdd>(ProjectAddParams { path });
    lab.project = added.await.unwrap();
    let new = GithubCreateIssueParams {
        project_id: lab.project.id.clone(),
        title: "Crash on save".into(),
        body: String::new(),
        labels: Vec::new(),
        assignees: Vec::new(),
    };
    lab.window.call::<GithubCreateIssue>(new).await.unwrap();
    let (phone, _dir) = library(&mut lab).await;
    let options = within("what to start with", phone.start_options(None)).await;
    let mut projects = options.unwrap().projects.into_iter();
    let project = projects.find(|it| it.id == lab.project.id.0).unwrap();
    assert!(!project.is_git && project.has_issues, "{project:?}");

    let issues = phone.issues(None, project.id.clone(), String::new());
    let issue = within("the issues", issues).await.unwrap().remove(0);
    assert_eq!(
        issue.message,
        "Work on issue #1: Crash on save\nIt is kept only in Feresa: read it with read_local_issues."
    );
    let picks = SessionPicks {
        device: None,
        project_id: project.id,
        project: project.name,
        worktree: false,
        issue: Some(IssueLink {
            number: issue.number,
            title: issue.title,
            url: issue.url,
        }),
        model: None,
        effort: None,
        mode: None,
    };
    let started = phone.start(picks, issue.message, Vec::new(), None);
    within("starting", started).await.unwrap();
    until("the session is made", || phone.home().waiting.is_empty()).await;
    let made = sessions(&mut lab).await;
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].issue.as_ref().unwrap().number, 1);
    assert_eq!(made[0].worktree, None);
    assert!(gh.calls().is_empty(), "{:?}", gh.calls());
    lab.stop().await;
}

#[tokio::test]
async fn a_phone_is_woken_when_its_pc_starts() {
    let mut apple = FakeApple::start().await;
    let base = apple.base.clone();
    let mut lab = Lab::with(|config| config.apple_push = Some(base)).await;
    give_key(&mut lab).await;
    let (_phone, mut link) = lab.phone().await;
    tell_pc(&mut link, notes_only()).await;
    let (_other, mut other) = lab.phone().await;
    let nowhere = feresa_phone_protocol::PushSetup {
        device_token: None,
        ..setup()
    };
    tell_pc(&mut other, nowhere).await;
    assert!(apple.wakes.try_recv().is_err(), "nobody was left waiting");

    // The PC is up before its internet.
    apple.will_answer(500, "InternalServerError");
    let base = apple.base.clone();
    let configure = |config: &mut feresa_core::CoreConfig| {
        config.apple_push = Some(base);
        config.phone_waits.push_again = Duration::from_millis(50);
    };
    let (lab, ()) = lab.restart_with(|_| (), configure).await;
    for _ in 0..2 {
        let wake = within("the phone is not woken", apple.wakes.recv()).await;
        let wake = wake.unwrap();
        assert_eq!((&*wake.token, &*wake.kind), (DEVICE, "background"));
    }
    apple.is_quiet().await;
    assert!(apple.wakes.try_recv().is_err(), "it was woken again");
    lab.stop().await;
}
