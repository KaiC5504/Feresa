//! What a session made: its temp folder, and the worktrees its own commands added.

#[path = "common/lab.rs"]
mod lab;

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use feresa_agents::driver::HookAnswer;
use feresa_core::load::{LoadSource, Sample, Space, Use, Working};
use feresa_core::made::{self, Kind};
use feresa_protocol::*;
use lab::{Agent, Client, Lab, git};

async fn worktrees(lab: &Lab, session: &Session) -> Vec<String> {
    let made = made::of(lab.core(), &session.id).await.unwrap();
    let mut names: Vec<String> = made
        .into_iter()
        .filter(|folder| folder.kind == Kind::Worktree)
        .map(|folder| folder.path.file_name().unwrap().to_str().unwrap().into())
        .collect();
    names.sort();
    names
}

fn temp(agent: &Agent) -> PathBuf {
    agent.spec.temp.clone().expect("a temp folder")
}

/// Two worktree sessions of one project, each with a chat at work.
async fn two(lab: &mut Lab) -> (Client, [(Session, Agent); 2]) {
    let mut client = lab.client().await;
    let project = client.project(&lab.repo()).await;
    let a = client.session(&project, true).await;
    let b = client.session(&project, true).await;
    let first = lab.chat(&mut client, &a).await.1;
    let second = lab.chat(&mut client, &b).await.1;
    (client, [(a, first), (b, second)])
}

#[tokio::test]
async fn the_chats_of_a_session_share_a_temp_folder_and_sessions_never_do() {
    let mut lab = Lab::new().await;
    let (mut client, [(a, first), (b, second)]) = two(&mut lab).await;
    let other = lab.chat(&mut client, &a).await.1;
    assert_eq!(temp(&first), temp(&other));
    assert_ne!(temp(&first), temp(&second));
    assert!(temp(&first).is_dir() && temp(&second).is_dir());

    std::fs::write(temp(&second).join("notes.txt"), "12345").unwrap();
    let made = made::of(lab.core(), &b.id).await.unwrap();
    assert_eq!(made.len(), 1);
    assert_eq!((made[0].kind, made[0].bytes), (Kind::Temp, Some(5)));
    assert_eq!(made[0].path, temp(&second));
    lab.stop().await;
}

#[tokio::test]
async fn a_worktree_a_chat_adds_is_its_sessions_also_after_a_restart() {
    let mut lab = Lab::new().await;
    let (_, [(a, mut first), (b, _)]) = two(&mut lab).await;
    let command = "git worktree add ../x-core -b x-core && cargo build";
    first
        .shell(command, || {
            lab.git(&["worktree", "add", "-q", "../x-core", "-b", "x-core"])
        })
        .await;
    // Named by its branch only, as the folder is in a variable.
    let command = "W=../x-shell; git worktree add -b topic \"$W\"";
    first
        .shell(command, || {
            lab.git(&["worktree", "add", "-q", "-b", "topic", "../x-shell"])
        })
        .await;
    assert_eq!(worktrees(&lab, &a).await, ["x-core", "x-shell"]);
    assert_eq!(worktrees(&lab, &b).await, [] as [&str; 0]);

    let lab = lab.restart().await;
    assert_eq!(worktrees(&lab, &a).await, ["x-core", "x-shell"]);
    lab.stop().await;
}

#[tokio::test]
async fn a_worktree_the_command_does_not_name_is_nobodys() {
    let mut lab = Lab::new().await;
    let (_, [(a, mut first), _]) = two(&mut lab).await;
    let add = |name: &str, branch: &str| {
        lab.git(&["worktree", "add", "-q", &format!("../{name}"), "-b", branch]);
    };
    first.shell("./worktrees.sh", || add("scripted", "s")).await;
    // The owner adds one while the command runs.
    first
        .shell("git worktree add ../x-core main", || {
            add("x-core", "x");
            add("core", "o1");
            add("main", "o2");
        })
        .await;
    first
        .shell("git worktree list && cargo test -p owner", || {
            add("owner", "o3")
        })
        .await;
    first
        .shell("git worktree add ../y && cargo test -p owner2", || {
            add("y", "y");
            add("owner2", "o4");
        })
        .await;
    assert_eq!(worktrees(&lab, &a).await, ["x-core", "y"]);
    lab.stop().await;
}

#[tokio::test]
async fn a_worktree_that_was_there_before_is_nobodys() {
    let mut lab = Lab::new().await;
    let (_, [(a, mut first), _]) = two(&mut lab).await;
    lab.git(&["worktree", "add", "-q", "../x-core", "-b", "x-core"]);
    first.shell("git worktree add ../x-core", || {}).await;
    assert_eq!(worktrees(&lab, &a).await, [] as [&str; 0]);
    lab.stop().await;
}

#[tokio::test]
async fn one_two_sessions_could_have_added_belongs_to_neither() {
    let mut lab = Lab::new().await;
    let (_, [(a, mut first), (b, mut second)]) = two(&mut lab).await;
    let command = "git worktree add ../x-core";
    let one = first.begin(command).await.0;
    let two = second.begin(command).await.0;
    lab.git(&["worktree", "add", "-q", "../x-core"]);
    first.ran(&one, command).await;
    second.ran(&two, command).await;
    assert_eq!(worktrees(&lab, &a).await, [] as [&str; 0]);
    assert_eq!(worktrees(&lab, &b).await, [] as [&str; 0]);

    // Two adding different ones at the same time each get their own.
    let (command_a, command_b) = ("git worktree add ../left", "git worktree add ../right");
    let one = first.begin(command_a).await.0;
    let two = second.begin(command_b).await.0;
    lab.git(&["worktree", "add", "-q", "../left"]);
    lab.git(&["worktree", "add", "-q", "../right"]);
    first.ran(&one, command_a).await;
    second.ran(&two, command_b).await;
    assert_eq!(worktrees(&lab, &a).await, ["left"]);
    assert_eq!(worktrees(&lab, &b).await, ["right"]);
    lab.stop().await;
}

#[tokio::test]
async fn a_worktree_feresa_makes_for_a_session_is_not_anothers() {
    let mut lab = Lab::new().await;
    let (mut client, [(a, mut first), _]) = two(&mut lab).await;
    let command = "git worktree add ../.feresa-worktrees/app/issue-7";
    let call = first.begin(command).await.0;
    let session = client
        .call::<SessionCreate>(SessionCreateParams {
            project_id: a.project_id.clone(),
            title: None,
            worktree: true,
            from: Some(GithubLink {
                kind: GithubKind::Issue,
                number: 7,
                title: "Seven".into(),
                url: "https://github.com/a/b/issues/7".into(),
                state: None,
                head: None,
            }),
            more_issues: Vec::new(),
        })
        .await
        .unwrap();
    first.ran(&call, command).await;
    assert!(session.workdir.ends_with("issue-7"), "{}", session.workdir);
    assert_eq!(worktrees(&lab, &a).await, [] as [&str; 0]);
    lab.stop().await;
}

#[tokio::test]
async fn a_folder_made_again_by_someone_else_is_no_longer_the_sessions() {
    let mut lab = Lab::new().await;
    let (_, [(a, mut first), (b, mut second)]) = two(&mut lab).await;
    let command = "git worktree add ../x-core";
    let add = |lab: &Lab| lab.git(&["worktree", "add", "-q", "--detach", "../x-core"]);
    let remove = |lab: &Lab| {
        lab.git(&["worktree", "remove", "../x-core"]);
        // Windows gives a name used again within 15 s the creation time it had before.
        rename_away(&lab.repo().join(".git").join("worktrees"));
    };
    first.shell(command, || add(&lab)).await;
    assert_eq!(worktrees(&lab, &a).await, ["x-core"]);
    remove(&lab);
    assert_eq!(worktrees(&lab, &a).await, [] as [&str; 0]);
    add(&lab);
    assert_eq!(worktrees(&lab, &a).await, [] as [&str; 0], "the owner's");

    remove(&lab);
    second.shell(command, || add(&lab)).await;
    assert_eq!(worktrees(&lab, &a).await, [] as [&str; 0]);
    assert_eq!(worktrees(&lab, &b).await, ["x-core"]);
    lab.stop().await;
}

/// Puts the folder's content in a new folder of the same name.
fn rename_away(folder: &Path) {
    if !folder.exists() {
        return;
    }
    let aside = folder.with_file_name("aside");
    std::fs::rename(folder, &aside).unwrap();
    std::fs::create_dir(folder).unwrap();
    for entry in std::fs::read_dir(&aside).unwrap() {
        let entry = entry.unwrap();
        std::fs::rename(entry.path(), folder.join(entry.file_name())).unwrap();
    }
    std::fs::remove_dir(&aside).unwrap();
}

/// The drive of the temp folder is full; nothing else is wrong.
struct FullDrive;

impl LoadSource for FullDrive {
    fn read(&self, _: bool) -> io::Result<Sample> {
        let letter = std::env::temp_dir().to_str().unwrap()[..1].to_uppercase();
        Ok(Sample {
            cpu: 1,
            threads: 1,
            ram_used: 0,
            ram_total: 1,
            drives: Some(vec![Space {
                letter,
                free: 0,
                total: 10_000,
            }]),
        })
    }

    fn uses(&self, _: &[Working]) -> io::Result<HashMap<ThreadId, Use>> {
        Ok(HashMap::new())
    }
}

#[tokio::test]
async fn a_full_drive_is_told_to_the_session_with_the_largest_folders() {
    let mut lab = Lab::with(|config| {
        config.load_source = Some(Arc::new(FullDrive));
        config.policy.load_every = Duration::from_millis(20);
    })
    .await;
    let mut client = lab.client().await;
    let project = client.project(&lab.repo()).await;
    let (a, b) = (
        client.session(&project, true).await,
        client.session(&project, true).await,
    );
    std::fs::write(Path::new(&a.workdir).join("build.bin"), [0; 5000]).unwrap();
    let mut first = lab.chat(&mut client, &a).await.1;
    let mut second = lab.chat(&mut client, &b).await.1;

    let text = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let (call, _) = first.begin("ls").await;
            if let HookAnswer::Tell(text) = first.ran(&call, "ls").await {
                return text;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("a warning");
    assert!(text.contains("has 0 GB left"), "{text}");
    let (call, _) = second.begin("ls").await;
    assert_eq!(second.ran(&call, "ls").await, HookAnswer::Nothing);
    lab.stop().await;
}

#[tokio::test]
async fn records_go_with_the_session() {
    let mut lab = Lab::new().await;
    let mut client = lab.client().await;
    let project = client.project(&lab.repo()).await;
    let session = client.session(&project, false).await;
    let (_, mut agent) = lab.chat(&mut client, &session).await;
    agent
        .shell("git worktree add ../x", || {
            git(&lab.repo(), &["worktree", "add", "-q", "../x"])
        })
        .await;
    assert_eq!(worktrees(&lab, &session).await, ["x"]);
    drop(agent);
    client
        .call::<SessionDelete>(SessionDeleteParams {
            session_id: session.id.clone(),
            delete_branch: false,
            force: false,
            agreed: None,
        })
        .await
        .unwrap();
    let made = made::of(lab.core(), &session.id).await.unwrap();
    assert_eq!(made.len(), 0);
    assert!(lab.folders.path().join("x").is_dir());
    lab.stop().await;
}
