//! What a session made: its temp folder, and the worktrees its own commands added.

#[path = "common/lab.rs"]
mod lab;

use std::collections::HashMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use feresa_agents::driver::HookAnswer;
use feresa_core::claude_home::{ClaudeHome, HomeStatus};
use feresa_core::load::{LoadSource, Sample, Space, Use, Working};
use feresa_core::made::{self, Agreed, Kind, Outcome, Scope, Why};
use feresa_core::store::made as store;
use feresa_core::store::sessions;
use feresa_core::unused;
use feresa_protocol::*;
use futures_util::future::BoxFuture;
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
    let remove = |lab: &Lab| lab.git(&["worktree", "remove", "../x-core"]);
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

#[tokio::test]
async fn a_worktree_that_was_in_the_way_is_not_the_commands() {
    let mut lab = Lab::new().await;
    let (_, [(a, mut first), (b, mut second)]) = two(&mut lab).await;
    let command = "git worktree add ../x-core";
    let add = |name: &str| lab.git(&["worktree", "add", "-q", name]);
    // Made by the owner while the command waited to be allowed.
    let call = first.begin(command).await.0;
    add("../x-core");
    let error = "Exit code 128\nPreparing worktree\nfatal: '../x-core' already exists";
    first.failed(&call, command, error).await;
    assert_eq!(worktrees(&lab, &a).await, [] as [&str; 0]);

    // One that failed after its worktree was made.
    let command = "git worktree add ../y && cargo build";
    let call = first.begin(command).await.0;
    add("../y");
    first
        .failed(&call, command, "error: could not compile")
        .await;
    assert_eq!(worktrees(&lab, &a).await, ["y"]);

    // Another session's command in the background makes it only later.
    let command = "git worktree add ../z";
    let call = first.begin(command).await.0;
    first.left_running(&call, command).await;
    let call = second.begin(command).await.0;
    add("../z");
    second.ran(&call, command).await;
    assert_eq!(worktrees(&lab, &a).await, ["y"]);
    assert_eq!(worktrees(&lab, &b).await, [] as [&str; 0]);
    lab.stop().await;
}

#[tokio::test]
async fn a_worktree_that_became_a_project_is_no_longer_the_sessions() {
    let mut lab = Lab::new().await;
    let (mut client, [(a, mut first), _]) = two(&mut lab).await;
    let extra = add_worktree(&lab, &mut first, "x").await;
    assert_eq!(worktrees(&lab, &a).await, ["x"]);
    client.project(&extra).await;
    assert_eq!(worktrees(&lab, &a).await, [] as [&str; 0]);
    lab.stop().await;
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

    let text = tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            let (call, _) = first.begin("ls").await;
            if let HookAnswer::Tell(text) = first.ran(&call, "ls").await {
                return text;
            }
            feresa_testing::look_again().await;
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
async fn records_and_their_folders_go_with_the_session() {
    let mut lab = Lab::new().await;
    let mut client = lab.client().await;
    let project = client.project(&lab.repo()).await;
    let session = client.session(&project, false).await;
    let (_, mut agent) = lab.chat(&mut client, &session).await;
    agent
        .shell("git worktree add ../x", || {
            lab.git(&["worktree", "add", "-q", "../x"]);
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
    assert!(!lab.folders.path().join("x").exists());
    lab.stop().await;
}

fn junction(link: &Path, target: &Path) {
    let mut mklink = std::process::Command::new("cmd");
    mklink.args(["/c", "mklink", "/J"]).arg(link).arg(target);
    let made = feresa_agents::spawn_alone_std(&mut mklink).unwrap().wait();
    assert!(made.unwrap().success());
}

async fn add_worktree(lab: &Lab, agent: &mut Agent, name: &str) -> PathBuf {
    let folder = format!("../{name}");
    agent
        .shell(&format!("git worktree add {folder}"), || {
            lab.git(&["worktree", "add", "-q", &folder]);
        })
        .await;
    lab.folders.path().join(name)
}

async fn finish(lab: &Lab, session: &Session) -> Vec<Outcome> {
    made::remove(lab.core(), &session.id, Scope::Finish(Agreed::Nothing))
        .await
        .unwrap()
}

/// The files of a folder set aside go in the background.
async fn gone(folder: &Path) {
    let gone = async {
        while folder.exists() {
            feresa_testing::look_again().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(120), gone)
        .await
        .unwrap_or_else(|_| panic!("{} is still there", folder.display()));
}

#[tokio::test]
async fn a_finished_session_loses_its_clean_worktrees_and_temp_files() {
    let mut lab = Lab::new().await;
    let (_, [(a, mut first), (_, second)]) = two(&mut lab).await;
    std::fs::write(lab.repo().join(".git/info/exclude"), "*.log").unwrap();
    let extra = add_worktree(&lab, &mut first, "x-core").await;
    std::fs::write(extra.join("ignored.log"), [0; 1000]).unwrap();
    std::fs::write(temp(&first).join("notes"), [0; 500]).unwrap();
    std::fs::create_dir_all(temp(&first).join("claude/tasks")).unwrap();
    std::fs::write(temp(&second).join("theirs"), "x").unwrap();

    let outcomes = finish(&lab, &a).await;
    assert!(
        outcomes.iter().all(|one| one.kept.is_none()),
        "{outcomes:?}"
    );
    let freed = |kind: Kind| outcomes.iter().find(|one| one.kind == kind).unwrap().freed;
    assert_eq!(freed(Kind::Temp), Some(500));
    assert!(freed(Kind::Worktree).unwrap() >= 1000);
    assert!(!extra.exists());
    gone(&lab.folders.path().join(".deleting-x-core")).await;
    assert!(!lab.git_says(&["worktree", "list"]).contains("x-core"));
    assert!(lab.git_says(&["branch"]).contains("x-core"));
    assert!(!temp(&first).join("notes").exists());
    assert!(
        temp(&first).join("claude/tasks").is_dir(),
        "its Claude still runs"
    );
    assert!(temp(&second).join("theirs").is_file());
    assert!(Path::new(&a.workdir).join(".git").exists());
    lab.stop().await;
}

#[tokio::test]
async fn a_worktree_with_unsaved_work_stays() {
    let mut lab = Lab::new().await;
    let (_, [(a, mut first), _]) = two(&mut lab).await;
    let dirty = add_worktree(&lab, &mut first, "dirty").await;
    std::fs::write(dirty.join("new.txt"), "work").unwrap();
    let loose = add_worktree(&lab, &mut first, "loose").await;
    git(&loose, &["checkout", "-q", "--detach"]);
    git(
        &loose,
        &["commit", "-q", "--allow-empty", "-m", "nowhere else"],
    );
    let broken = add_worktree(&lab, &mut first, "broken").await;
    std::fs::write(lab.repo().join(".git/worktrees/broken/index"), "no index").unwrap();

    for scope in [
        Scope::Finish(Agreed::Nothing),
        Scope::Delete(Agreed::Nothing),
    ] {
        let outcomes = made::remove(lab.core(), &a.id, scope).await.unwrap();
        let kept = |name: &str| {
            let one = outcomes.iter().find(|one| one.path.ends_with(name));
            one.unwrap().kept.clone().unwrap()
        };
        let counts = |name: &str| match kept(name) {
            Why::Unsaved(check) => (check.uncommitted, check.unbranched),
            other => panic!("{other:?}"),
        };
        assert_eq!(counts("dirty"), (1, 0));
        assert_eq!(counts("loose"), (0, 1));
        let Why::Unreadable(err) = kept("broken") else {
            panic!("{outcomes:?}");
        };
        assert!(err.contains("index file smaller than expected"), "{err}");
        assert!(dirty.join("new.txt").is_file() && loose.is_dir() && broken.is_dir());
    }
    lab.stop().await;
}

#[tokio::test]
async fn a_worktree_in_use_or_locked_stays() {
    let mut lab = Lab::new().await;
    let (_, [(a, mut first), _]) = two(&mut lab).await;
    let used = add_worktree(&lab, &mut first, "used").await;
    let locked = add_worktree(&lab, &mut first, "locked").await;
    lab.git(&["worktree", "lock", "../locked"]);
    let mut shell = std::process::Command::new("cmd");
    shell
        .args(["/c", "echo in & set /p wait="])
        .current_dir(&used)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    let mut shell = feresa_agents::spawn_alone_std(&mut shell).unwrap();
    io::Read::read_exact(shell.stdout.as_mut().unwrap(), &mut [0; 2]).unwrap();

    let outcomes = finish(&lab, &a).await;
    let worktrees = outcomes.iter().filter(|one| one.kind == Kind::Worktree);
    let kept: Vec<_> = worktrees.map(|one| one.kept.clone()).collect();
    assert_eq!(kept, [Some(Why::InUse), Some(Why::InUse)]);
    assert!(used.join(".git").exists() && locked.join(".git").exists());
    assert!(lab.git_says(&["worktree", "list"]).contains("used"));

    drop(shell.stdin.take());
    shell.wait().unwrap();
    finish(&lab, &a).await;
    assert!(!used.exists() && locked.exists());
    lab.stop().await;
}

#[tokio::test]
async fn a_worktree_holding_one_of_the_owners_stays() {
    let mut lab = Lab::new().await;
    let (_, [(a, mut first), _]) = two(&mut lab).await;
    std::fs::write(lab.repo().join(".git/info/exclude"), "inner").unwrap();
    let outer = add_worktree(&lab, &mut first, "outer").await;
    lab.git(&["worktree", "add", "-q", "../outer/inner"]);
    let outcomes = finish(&lab, &a).await;
    let kept = outcomes.iter().find(|one| one.path.ends_with("outer"));
    assert_eq!(kept.unwrap().kept, Some(Why::Around));
    assert!(outer.join("inner").join(".git").exists());
    lab.stop().await;
}

#[tokio::test]
async fn a_link_goes_and_what_it_points_to_stays() {
    let mut lab = Lab::new().await;
    let (_, [(a, mut first), _]) = two(&mut lab).await;
    std::fs::write(lab.repo().join(".git/info/exclude"), "link").unwrap();
    let extra = add_worktree(&lab, &mut first, "x").await;
    let real = lab.folders.path().join("real");
    std::fs::create_dir_all(real.join("deep")).unwrap();
    std::fs::write(real.join("deep/file"), "x").unwrap();
    let sub = temp(&first).join("sub");
    std::fs::create_dir(&sub).unwrap();
    junction(&sub.join("link"), &real);
    junction(&temp(&first).join("link"), &real);
    junction(&extra.join("link"), &real);
    finish(&lab, &a).await;
    gone(&lab.folders.path().join(".deleting-x")).await;
    assert!(!extra.exists() && !temp(&first).join("sub").exists());
    assert!(std::fs::symlink_metadata(temp(&first).join("link")).is_err());
    assert!(real.join("deep/file").is_file());
    lab.stop().await;
}

#[tokio::test]
async fn what_the_owner_agreed_to_covers_unsaved_work_and_never_someone_elses_folder() {
    let mut lab = Lab::new().await;
    let (_, [(a, mut first), (b, second)]) = two(&mut lab).await;
    let dirty = add_worktree(&lab, &mut first, "dirty").await;
    std::fs::write(dirty.join("new.txt"), "work").unwrap();
    let shared = add_worktree(&lab, &mut first, "shared").await;
    let (other, path) = (b.id.clone(), shared.clone());
    let claim = move |db: &mut _| store::add(db, &other, &path, Kind::Worktree);
    assert!(lab.core().store.call(claim).await.unwrap());
    std::fs::write(temp(&first).join("notes"), "x").unwrap();
    std::fs::write(temp(&second).join("theirs"), "x").unwrap();

    let agreed = Scope::Delete(Agreed::Anything);
    let outcomes = made::remove(lab.core(), &a.id, agreed).await.unwrap();
    let kept = |name: &Path| {
        let one = outcomes.iter().find(|one| one.path.ends_with(name));
        one.unwrap().kept.clone()
    };
    assert_eq!(kept(Path::new("dirty")), None);
    assert_eq!(kept(Path::new("shared")), Some(Why::Shared));
    assert_eq!(kept(&temp(&first)), None);
    assert!(!dirty.exists() && !temp(&first).exists());
    assert!(shared.join(".git").exists() && temp(&second).join("theirs").is_file());
    lab.stop().await;
}

fn kept_as(outcomes: &[Outcome], name: &str) -> Option<Why> {
    let one = outcomes.iter().find(|one| one.path.ends_with(name));
    one.unwrap_or_else(|| panic!("{name} in {outcomes:?}"))
        .kept
        .clone()
}

#[tokio::test]
async fn work_in_the_temp_folder_is_not_emptied_with_it() {
    let mut lab = Lab::new().await;
    let (_, [(a, mut first), _]) = two(&mut lab).await;
    let temp = temp(&first);
    let in_temp = |name: &str| temp.join(name).to_str().unwrap().to_owned();
    for name in ["dirty", "clean", "locked"] {
        let folder = in_temp(name);
        first
            .shell(&format!("git worktree add '{folder}'"), || {
                lab.git(&["worktree", "add", "-q", &folder])
            })
            .await;
    }
    std::fs::write(temp.join("dirty/new.txt"), "work").unwrap();
    lab.git(&["worktree", "lock", &in_temp("locked")]);
    std::fs::create_dir(temp.join("deep")).unwrap();
    lab.git(&["worktree", "add", "-q", &in_temp("deep/scripted")]);
    std::fs::write(temp.join("deep/scripted/new.txt"), "work").unwrap();
    lab.git(&["clone", "-q", ".", &in_temp("copy")]);
    lab.git(&["clone", "-q", ".", &in_temp("ahead")]);
    git(
        &temp.join("ahead"),
        &["commit", "-q", "--allow-empty", "-m", "nowhere else"],
    );
    std::fs::write(temp.join("notes"), [0; 500]).unwrap();

    for scope in [
        Scope::Finish(Agreed::Nothing),
        Scope::Delete(Agreed::Nothing),
    ] {
        let finishing = matches!(scope, Scope::Finish(_));
        let outcomes = made::remove(lab.core(), &a.id, scope).await.unwrap();
        for (name, files, commits) in [("dirty", 1, 0), ("deep/scripted", 1, 0), ("ahead", 0, 1)] {
            let Some(Why::Unsaved(check)) = kept_as(&outcomes, name) else {
                panic!("{name}: {outcomes:?}");
            };
            assert_eq!((check.uncommitted, check.unbranched), (files, commits));
        }
        assert_eq!(kept_as(&outcomes, "locked"), Some(Why::InUse));
        let emptied = outcomes.iter().find(|one| one.path == temp).unwrap();
        if finishing {
            assert!(emptied.freed.unwrap() >= 500);
        }
        for kept in [
            "dirty/new.txt",
            "deep/scripted/new.txt",
            "ahead/.git",
            "locked/.git",
        ] {
            assert!(temp.join(kept).exists(), "{kept}");
        }
        for gone in ["notes", "copy", "clean"] {
            assert!(!temp.join(gone).exists(), "{gone}");
        }
    }

    let agreed = Scope::Delete(Agreed::Anything);
    let outcomes = made::remove(lab.core(), &a.id, agreed).await.unwrap();
    assert_eq!(kept_as(&outcomes, "locked"), Some(Why::InUse));
    assert!(temp.join("locked/.git").exists());
    assert!(!temp.join("dirty").exists() && !temp.join("deep").exists());
    lab.stop().await;
}

#[tokio::test]
async fn a_worktree_that_stays_keeps_the_one_around_it() {
    let mut lab = Lab::new().await;
    let (_, [(a, mut first), _]) = two(&mut lab).await;
    std::fs::write(lab.repo().join(".git/info/exclude"), "inner").unwrap();
    let outer = add_worktree(&lab, &mut first, "outer").await;
    let inner = add_worktree(&lab, &mut first, "outer/inner").await;
    lab.git(&["worktree", "lock", "../outer/inner"]);
    let outcomes = finish(&lab, &a).await;
    assert_eq!(kept_as(&outcomes, "inner"), Some(Why::InUse));
    assert_eq!(kept_as(&outcomes, "outer"), Some(Why::Around));

    // Removed, and made again by the owner.
    lab.git(&["worktree", "unlock", "../outer/inner"]);
    lab.git(&["worktree", "remove", "../outer/inner"]);
    lab.git(&["worktree", "add", "-q", "../outer/inner", "inner"]);
    let outcomes = finish(&lab, &a).await;
    assert_eq!(kept_as(&outcomes, "outer"), Some(Why::Around));
    assert!(inner.join(".git").exists() && outer.join(".git").exists());
    lab.stop().await;
}

async fn check(client: &mut Client, session: &Session) -> DeleteCheck {
    let session_id = session.id.clone();
    client
        .call::<SessionDeleteCheck>(SessionDeleteCheckParams { session_id })
        .await
        .unwrap()
}

async fn delete(
    client: &mut Client,
    session: &Session,
    agreed: Option<String>,
) -> Result<SessionDeleted, RpcError> {
    client
        .call::<SessionDelete>(SessionDeleteParams {
            session_id: session.id.clone(),
            delete_branch: false,
            force: false,
            agreed,
        })
        .await
}

fn made_as<'a>(check: &'a DeleteCheck, name: &str) -> &'a MadeCheck {
    let named = |one: &&MadeCheck| Path::new(&one.path).ends_with(name);
    let found = check.made.iter().find(named);
    found.unwrap_or_else(|| panic!("{name} in {:?}", check.made))
}

#[tokio::test]
async fn a_delete_takes_the_folders_its_check_told_of() {
    let mut lab = Lab::new().await;
    let (mut client, [(a, mut first), (b, second)]) = two(&mut lab).await;
    let extra = add_worktree(&lab, &mut first, "extra").await;
    let clean = add_worktree(&lab, &mut first, "clean").await;
    let own_temp = temp(&first);
    let in_temp = own_temp.join("copy");
    lab.git(&["clone", "-q", ".", in_temp.to_str().unwrap()]);
    std::fs::write(in_temp.join("new.txt"), "work").unwrap();
    std::fs::write(extra.join("one.txt"), "work").unwrap();
    std::fs::write(temp(&second).join("theirs"), "x").unwrap();

    let told = check(&mut client, &a).await;
    assert_eq!(made_as(&told, "extra").uncommitted, 1);
    assert_eq!(made_as(&told, "clean").uncommitted, 0);
    assert_eq!(made_as(&told, "copy").uncommitted, 1);
    let kind = |path: &Path| made_as(&told, path.to_str().unwrap()).kind;
    assert_eq!(kind(&own_temp), MadeKind::Temp);
    assert_eq!(told.made.len(), 4);

    let refused = delete(&mut client, &a, None).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::Conflict);
    std::fs::write(extra.join("two.txt"), "work").unwrap();
    let refused = delete(&mut client, &a, told.id).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::Conflict);
    // Refused before anything stopped or went.
    let (_, _) = first.begin("ls").await;
    assert!(extra.join("two.txt").is_file() && clean.join(".git").exists());
    assert!(in_temp.join("new.txt").is_file() && Path::new(&a.workdir).is_dir());

    let told = check(&mut client, &a).await;
    let done = delete(&mut client, &a, told.id).await.unwrap();
    assert_eq!(done, SessionDeleted::default());
    for gone in [&extra, &clean, &own_temp, &PathBuf::from(&a.workdir)] {
        assert!(!gone.exists(), "{}", gone.display());
    }
    assert!(temp(&second).join("theirs").is_file() && Path::new(&b.workdir).is_dir());
    lab.stop().await;
}

#[tokio::test]
async fn a_delete_leaves_what_nobody_can_agree_to_and_tells_of_it() {
    let mut lab = Lab::new().await;
    let (mut client, [(a, mut first), (b, _)]) = two(&mut lab).await;
    let locked = add_worktree(&lab, &mut first, "locked").await;
    lab.git(&["worktree", "lock", "../locked"]);
    let shared = add_worktree(&lab, &mut first, "shared").await;
    let (other, path) = (b.id.clone(), shared.clone());
    let claim = move |db: &mut _| store::add(db, &other, &path, Kind::Worktree);
    assert!(lab.core().store.call(claim).await.unwrap());

    let told = check(&mut client, &a).await;
    assert!(made_as(&told, "locked").stays.is_some());
    assert!(!told.made.iter().any(|one| one.path.ends_with("shared")));
    let done = delete(&mut client, &a, told.id).await.unwrap();
    let stays = done.folders_stay.unwrap();
    assert!(stays.contains(locked.to_str().unwrap()), "{stays}");
    assert!(!stays.contains("shared"), "{stays}");
    assert!(locked.join(".git").exists() && shared.join(".git").exists());
    lab.stop().await;
}

#[tokio::test]
async fn a_folder_around_someone_elses_worktree_is_told_to_stay() {
    let mut lab = Lab::new().await;
    let (mut client, [(a, mut first), _]) = two(&mut lab).await;
    std::fs::write(lab.repo().join(".git/info/exclude"), "inner\nmid").unwrap();
    let outer = add_worktree(&lab, &mut first, "outer").await;
    let mid = add_worktree(&lab, &mut first, "outer/mid").await;
    let around_own = add_worktree(&lab, &mut first, "around-own").await;
    let own = add_worktree(&lab, &mut first, "around-own/inner").await;
    lab.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "theirs",
        "../outer/mid/inner",
    ]);

    let told = check(&mut client, &a).await;
    for stays in ["outer", "mid"] {
        assert!(made_as(&told, stays).stays.is_some(), "{stays}");
    }
    for goes in ["around-own", "inner"] {
        assert_eq!(made_as(&told, goes).stays, None, "{goes}");
    }
    let done = delete(&mut client, &a, told.id).await.unwrap();
    let stays = done.folders_stay.unwrap();
    assert!(stays.contains(outer.to_str().unwrap()), "{stays}");
    assert!(!stays.contains("around-own"), "{stays}");
    assert!(mid.join("inner").join(".git").exists());
    assert!(!own.exists() && !around_own.exists());
    lab.stop().await;
}

#[tokio::test]
async fn a_worktree_inside_the_sessions_own_is_told_once() {
    let mut lab = Lab::new().await;
    let (mut client, [(a, mut first), _]) = two(&mut lab).await;
    let inner = Path::new(&a.workdir).join("inner");
    let folder = inner.to_str().unwrap().to_owned();
    first
        .shell(&format!("git worktree add '{folder}'"), || {
            lab.git(&["worktree", "add", "-q", &folder])
        })
        .await;
    std::fs::write(inner.join("new.txt"), "work").unwrap();
    assert_eq!(worktrees(&lab, &a).await, ["inner"]);
    let told = check(&mut client, &a).await;
    // Nor is a temp folder nothing was put in.
    assert_eq!(told.made, []);
    assert!(told.worktree.unwrap().uncommitted > 0);
    delete(&mut client, &a, told.id).await.unwrap();
    assert!(!inner.exists());
    lab.stop().await;
}

#[tokio::test]
async fn a_session_in_the_projects_folder_takes_only_what_it_made() {
    let mut lab = Lab::new().await;
    let mut client = lab.client().await;
    let project = client.project(&lab.repo()).await;
    let session = client.session(&project, false).await;
    let (_, mut agent) = lab.chat(&mut client, &session).await;
    let extra = add_worktree(&lab, &mut agent, "extra").await;
    std::fs::write(extra.join("one.txt"), "work").unwrap();
    std::fs::write(lab.repo().join("mine.txt"), "the owner's").unwrap();
    std::fs::write(temp(&agent).join("notes"), [0; 700]).unwrap();

    let sizes = client
        .call::<SessionMadeSizes>(SessionDeleteCheckParams {
            session_id: session.id.clone(),
        })
        .await
        .unwrap();
    let notes = sizes
        .iter()
        .find(|one| Path::new(&one.path) == temp(&agent));
    assert!(notes.unwrap().bytes.unwrap() >= 700);
    assert_eq!(sizes.len(), 2);

    let told = check(&mut client, &session).await;
    assert_eq!(
        (told.worktree.is_none(), made_as(&told, "extra").uncommitted),
        (true, 1)
    );
    delete(&mut client, &session, told.id).await.unwrap();
    assert!(!extra.exists() && lab.repo().join("mine.txt").is_file());
    lab.stop().await;
}

#[tokio::test]
async fn a_worktree_at_a_path_the_command_does_not_tell_is_its_sessions_when_nobody_else_can_be() {
    let mut lab = Lab::new().await;
    let (_, [(a, mut first), (b, mut second)]) = two(&mut lab).await;
    let add = |name: &str| lab.git(&["worktree", "add", "-q", &format!("../{name}")]);
    let command = "D=$(mktemp -d); git worktree add \"$D\"";
    let said = |name: &str| format!("Preparing worktree (new branch '{name}')\nHEAD is now at 1 x");
    let one = first.begin(command).await.0;
    add("one");
    first.ran_saying(&one, command, &said("one")).await;
    assert_eq!(worktrees(&lab, &a).await, ["one"]);

    // The owner adds one at the same moment.
    let call = first.begin(command).await.0;
    add("two");
    add("owners");
    first.ran_saying(&call, command, &said("two")).await;
    // The command's own is gone again when it ends, or was in another repository.
    let call = first.begin(command).await.0;
    add("hotfix");
    first.ran_saying(&call, command, &said("gone")).await;
    first.shell(command, || add("untold")).await;
    // It failed, and the owner added one.
    let call = first.begin(command).await.0;
    add("three");
    first.failed(&call, command, "fatal: no such branch").await;
    assert_eq!(worktrees(&lab, &a).await, ["one"]);

    // Two sessions at once: nobody can tell whose is whose, whichever ends first.
    let one = first.begin(command).await.0;
    let two = second.begin(command).await.0;
    add("left");
    add("right");
    first.ran_saying(&one, command, &said("left")).await;
    second.ran_saying(&two, command, &said("right")).await;
    let one = first.begin(command).await.0;
    let two = second.begin(command).await.0;
    add("only");
    first.ran_saying(&one, command, &said("only")).await;
    second.ran(&two, command).await;
    assert_eq!(worktrees(&lab, &a).await, ["one"]);
    assert_eq!(worktrees(&lab, &b).await, [] as [&str; 0]);

    // One the other session's command names is that session's.
    let named = "git worktree add ../named";
    let one = first.begin(command).await.0;
    let two = second.begin(named).await.0;
    add("unnamed");
    add("named");
    first.ran_saying(&one, command, &said("unnamed")).await;
    second.ran(&two, named).await;
    assert_eq!(worktrees(&lab, &a).await, ["one", "unnamed"]);

    // One in the session's temp folder is its own, whatever git told.
    let inside = temp(&first).join("inside");
    let folder = inside.to_str().unwrap();
    first
        .shell(command, || {
            lab.git(&["worktree", "add", "-q", "--detach", folder])
        })
        .await;
    assert_eq!(worktrees(&lab, &a).await, ["inside", "one", "unnamed"]);
    assert_eq!(worktrees(&lab, &b).await, ["named"]);
    lab.stop().await;
}

/// A repository with one commit that is nowhere else.
fn unsaved_repo(folder: &Path) {
    std::fs::create_dir_all(folder).unwrap();
    git(folder, &["init", "-q"]);
    git(
        folder,
        &["commit", "-q", "--allow-empty", "-m", "only here"],
    );
}

async fn is_gone(folder: &Path) {
    let gone = async {
        while folder.exists() {
            feresa_testing::look_again().await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_secs(120), gone).await;
    assert!(waited.is_ok(), "{} is still there", folder.display());
}

#[tokio::test]
async fn a_removed_projects_temp_folders_go_and_unsaved_work_in_them_is_told_first() {
    let mut lab = Lab::new().await;
    let (mut client, [(a, first), (_, second)]) = two(&mut lab).await;
    let other = lab.folders.path().join("other");
    unsaved_repo(&other);
    let other = client.project(&other).await;
    let session = client.session(&other, false).await;
    let others = lab.chat(&mut client, &session).await.1;
    for agent in [&first, &second, &others] {
        std::fs::write(temp(agent).join("notes.txt"), "x").unwrap();
    }
    let scratch = temp(&first).join("scratch");
    unsaved_repo(&scratch);
    unsaved_repo(&temp(&others).join("scratch"));
    let clean = temp(&second).join("clean");
    lab.git(&["worktree", "add", "-q", clean.to_str().unwrap()]);

    let project_id = a.project_id.clone();
    let params = ProjectRemoveCheckParams {
        project_id: project_id.clone(),
    };
    let told = client.call::<ProjectRemoveCheck>(params).await.unwrap();
    assert_eq!(told.made.len(), 1, "{told:?}");
    assert_eq!(Path::new(&told.made[0].path), scratch);
    assert_eq!(told.made[0].unbranched, 1);
    let remove = |agreed| ProjectRemoveParams {
        project_id: project_id.clone(),
        agreed,
    };
    let refused = client.call::<ProjectRemove>(remove(None)).await;
    assert_eq!(refused.unwrap_err().code, ErrorCode::Conflict);
    assert!(scratch.exists() && made::of(lab.core(), &a.id).await.unwrap().len() == 1);

    client.call::<ProjectRemove>(remove(told.id)).await.unwrap();
    is_gone(&temp(&first)).await;
    is_gone(&temp(&second)).await;
    // Git still has the branch, and no longer takes it for in use.
    let deleted = async {
        while lab.git_says(&["worktree", "list"]).contains("clean") {
            feresa_testing::look_again().await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_secs(120), deleted).await;
    assert!(waited.is_ok(), "git still lists the worktree");
    lab.git(&["branch", "-D", "clean"]);
    assert!(temp(&others).join("notes.txt").exists());
    assert!(Path::new(&a.workdir).exists() && lab.repo().exists());
    lab.stop().await;
}

#[tokio::test]
async fn temp_folders_no_session_has_any_more_go_when_the_core_starts() {
    let mut lab = Lab::new().await;
    let (_, [(_, first), _]) = two(&mut lab).await;
    std::fs::write(temp(&first).join("notes.txt"), "x").unwrap();
    let temps = temp(&first).parent().unwrap().to_path_buf();
    let (forgotten, unsaved) = (temps.join("0123456789ab"), temps.join("ba9876543210"));
    std::fs::create_dir(&forgotten).unwrap();
    std::fs::write(forgotten.join("big.bin"), "x").unwrap();
    unsaved_repo(&unsaved.join("scratch"));
    std::fs::write(unsaved.join("notes.txt"), "x").unwrap();
    std::fs::create_dir(temps.join("something else")).unwrap();

    let lab = lab.restart().await;
    is_gone(&forgotten).await;
    is_gone(&unsaved.join("notes.txt")).await;
    assert!(unsaved.join("scratch").join(".git").exists());
    assert!(temp(&first).join("notes.txt").exists());
    assert!(temps.join("something else").exists());
    lab.stop().await;
}

#[tokio::test]
async fn temp_folders_stay_when_the_database_may_have_lost_their_sessions() {
    let lab = Lab::new().await;
    let temps = lab.core().config.session_temps.clone();
    let lost = temps.join("0123456789ab");
    std::fs::create_dir_all(&lost).unwrap();
    std::fs::write(lost.join("notes.txt"), "x").unwrap();

    let mut lab = lab.restart().await;
    two(&mut lab).await;
    // Sorted after the other, so it is gone only once that one was looked at.
    let forgotten = temps.join("ba9876543210");
    std::fs::create_dir(&forgotten).unwrap();
    let lab = lab.restart().await;
    is_gone(&forgotten).await;
    assert!(lost.join("notes.txt").exists());
    lab.stop().await;
}

/// The core's `git_bash`: a copy, as the PC's own Git Bash has its `/tmp` from whatever else runs.
fn copied_bash(data_dir: &Path) -> PathBuf {
    data_dir.join("git/usr/bin/bash.exe")
}

/// Two sessions, with a Git Bash of their own that no other program uses.
async fn two_with_git_bash() -> (Lab, Client, [(Session, Agent); 2]) {
    let mut lab = Lab::with(|config| config.git_bash = Some(copied_bash(&config.data_dir))).await;
    let bash = copied_bash(lab.dir.path());
    let programs = PathBuf::from(git(&lab.repo(), &["--exec-path"]).trim());
    let mut above = programs.ancestors();
    let real = above
        .find(|folder| folder.join("usr/bin/bash.exe").is_file())
        .expect("Git Bash");
    std::fs::create_dir_all(bash.parent().unwrap()).unwrap();
    std::fs::create_dir(lab.dir.path().join("git/etc")).unwrap();
    for file in [
        "usr/bin/bash.exe",
        "usr/bin/cygpath.exe",
        "usr/bin/msys-2.0.dll",
        "etc/fstab",
    ] {
        std::fs::copy(real.join(file), lab.dir.path().join("git").join(file)).unwrap();
    }
    std::fs::create_dir(lab.folders.path().join("usual")).unwrap();
    let (client, sessions) = two(&mut lab).await;
    (lab, client, sessions)
}

/// The Git Bash of a session's Claude, with `TMP` as given in the core's own environment.
fn bash_of(lab: &Lab, agent: &Agent, tmp: &Path, command: &str) -> std::process::Command {
    let mut parent: Vec<_> = std::env::vars_os().collect();
    parent.retain(|(name, _)| !name.eq_ignore_ascii_case("TMP"));
    parent.push(("TMP".into(), tmp.into()));
    let mut bash = std::process::Command::new(copied_bash(lab.dir.path()));
    bash.args(["-c", command])
        .env_clear()
        .envs(feresa_agents::claude::args::env(parent, &agent.spec));
    bash
}

/// Runs until it is dropped, and has `/tmp` stay where it is.
struct KeptRunning(std::process::Child);

impl KeptRunning {
    fn start(mut bash: std::process::Command) -> KeptRunning {
        bash.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut bash = KeptRunning(feresa_agents::spawn_alone_std(&mut bash).unwrap());
        let mut said = [0; 2];
        let out = bash.0.stdout.as_mut().unwrap();
        out.read_exact(&mut said).unwrap();
        assert_eq!(&said, b"up");
        bash
    }
}

impl Drop for KeptRunning {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

const WAITS: &str = "printf up; read -r _";

/// Writes a file to `/tmp`, and says where it is.
fn writes_to_tmp(lab: &Lab, agent: &Agent, tmp: &Path) -> PathBuf {
    let command = "echo mine > /tmp/out.log && /usr/bin/cygpath -w /tmp/out.log";
    let mut bash = bash_of(lab, agent, tmp, command);
    let said = feresa_agents::spawn_alone_std(bash.stdin(Stdio::null()).stdout(Stdio::piped()))
        .unwrap()
        .wait_with_output()
        .unwrap();
    let file = PathBuf::from(String::from_utf8(said.stdout).unwrap().trim());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine\n");
    file
}

#[tokio::test]
async fn what_a_session_writes_to_tmp_stays_when_another_goes() {
    let (lab, mut client, [(a, first), (_, second)]) = two_with_git_bash().await;
    let usual = lab.folders.path().join("usual");
    std::fs::write(temp(&first).join("notes.txt"), "x").unwrap();
    let runs = KeptRunning::start(bash_of(&lab, &first, &usual, WAITS));
    let file = writes_to_tmp(&lab, &second, &usual);
    assert!(!file.starts_with(temp(&first)), "{}", file.display());

    finish(&lab, &a).await;
    assert!(!temp(&first).join("notes.txt").exists());
    assert!(file.exists());
    delete(&mut client, &a, None).await.unwrap();
    gone(&temp(&first)).await;
    assert!(file.exists());
    // Its files are in the folder that goes with the lab.
    drop(runs);
    lab.stop().await;
}

#[tokio::test]
async fn a_temp_folder_that_tmp_leads_to_stays_while_it_does() {
    let (lab, mut client, [(a, first), (_, second)]) = two_with_git_bash().await;
    let inside = temp(&first).join("inside");
    std::fs::create_dir(&inside).unwrap();
    // As a program can set it, and as Claudes had it that an older Feresa started.
    let runs = KeptRunning::start(bash_of(&lab, &first, &inside, WAITS));
    let usual = lab.folders.path().join("usual");
    let file = writes_to_tmp(&lab, &second, &usual);
    assert!(file.starts_with(&inside), "{}", file.display());

    let outcomes = finish(&lab, &a).await;
    assert_eq!(outcomes[0].kept, Some(Why::Shared));
    assert!(file.exists());
    delete(&mut client, &a, None).await.unwrap();
    // Sorted after the other, so it is gone only once that one was looked at.
    let forgotten = temp(&first).with_file_name("ffffffffffff");
    std::fs::create_dir(&forgotten).unwrap();
    let lab = lab.restart().await;
    is_gone(&forgotten).await;
    assert!(file.exists());

    drop(runs);
    let lab = lab.restart().await;
    is_gone(&temp(&first)).await;
    lab.stop().await;
}

/// Keeps Claude Code's conversations in the core's data folder.
struct Home(PathBuf);

impl ClaudeHome for Home {
    fn status(&self) -> BoxFuture<'static, anyhow::Result<HomeStatus>> {
        let status = HomeStatus {
            signed_in: true,
            projects_dir: self.0.clone(),
            version: "2.1.0".into(),
        };
        Box::pin(std::future::ready(Ok(status)))
    }
}

/// A project whose git ignores what a build makes and `.env`.
async fn with_agents() -> (Lab, Client, Project) {
    let lab = Lab::with(|config| {
        let conversations = config.data_dir.join("conversations");
        std::fs::create_dir_all(&conversations).unwrap();
        config.claude_home = Arc::new(Home(conversations));
    })
    .await;
    let ignored = "/.claude/worktrees/\ntarget/\nnode_modules/\n.env\n*.local\n";
    std::fs::write(lab.repo().join(".gitignore"), ignored).unwrap();
    std::fs::write(lab.repo().join("package.json"), "{}").unwrap();
    lab.git(&["add", "."]);
    lab.git(&["commit", "-q", "-m", "files"]);
    let mut client = lab.client().await;
    let project = client.project(&lab.repo()).await;
    (lab, client, project)
}

/// What Claude Code does before it starts a subagent in a worktree of its own.
fn worktree_for(lab: &Lab, id: &str) -> PathBuf {
    let path = format!(".claude/worktrees/agent-{id}");
    let branch = format!("worktree-agent-{id}");
    lab.git(&["worktree", "add", "-q", "-b", &branch, &path]);
    lab.repo().join(path)
}

fn branches(lab: &Lab) -> Vec<String> {
    let said = lab.git_says(&["branch", "--format=%(refname:short)"]);
    said.lines().map(str::to_owned).collect()
}

/// What Cargo leaves in a worktree; returns its `debug`.
fn build_in(worktree: &Path) -> PathBuf {
    let debug = worktree.join("target").join("debug");
    std::fs::create_dir_all(&debug).unwrap();
    std::fs::write(debug.join(".cargo-lock"), "").unwrap();
    let tag = "# This file is a cache directory tag created by cargo.";
    std::fs::write(worktree.join("target").join("CACHEDIR.TAG"), tag).unwrap();
    debug
}

/// Everything there counts as unused.
async fn clear_unused(lab: &Lab) {
    let later = SystemTime::now() + Duration::from_secs(60);
    unused::clear(lab.core(), later).await.unwrap();
}

#[tokio::test]
async fn a_subagents_worktree_is_its_sessions_and_goes_as_it_finishes() {
    let (mut lab, mut client, project) = with_agents().await;
    let session = client.session(&project, false).await;
    let mut agent = lab.chat(&mut client, &session).await.1;
    let waited_for = worktree_for(&lab, "a1111111111111111");
    agent.starts_agent("a1111111111111111").await;
    let left_running = worktree_for(&lab, "a2222222222222222");
    agent.launched_agent("a2222222222222222").await;
    worktree_for(&lab, "a3333333333333333");
    agent.starts_agent("a4444444444444444").await;
    let its = ["agent-a1111111111111111", "agent-a2222222222222222"];
    assert_eq!(worktrees(&lab, &session).await, its);

    // The chat does not work there, even when it looks into it.
    agent.edits_file(None, &waited_for.join("a.txt")).await;
    agent.begin("true").await;
    let sessions = lab.core().store.call(|db| sessions::list(db, None)).await;
    assert_eq!(sessions.unwrap()[0].works_in, None);

    let in_worktree = client.session(&project, true).await;
    let (_, mut other) = lab.chat(&mut client, &in_worktree).await;
    worktree_for(&lab, "a6666666666666666");
    other.starts_agent("a6666666666666666").await;
    assert_eq!(
        worktrees(&lab, &in_worktree).await,
        ["agent-a6666666666666666"]
    );

    clear_unused(&lab).await;
    assert!(waited_for.exists() && left_running.exists());
    finish(&lab, &session).await;
    assert!(!waited_for.exists() && !left_running.exists());
    lab.stop().await;
}

#[tokio::test]
async fn a_worktree_a_subagent_left_goes_with_its_branch() {
    let (lab, _, _) = with_agents().await;
    std::fs::write(lab.repo().join("same.local"), "the project's").unwrap();
    let left = worktree_for(&lab, "a1111111111111111");
    std::fs::write(left.join("done.txt"), "done").unwrap();
    git(&left, &["add", "."]);
    git(&left, &["commit", "-q", "-m", "done"]);
    lab.git(&[
        "merge",
        "-q",
        "--no-ff",
        "-m",
        "merge",
        "worktree-agent-a1111111111111111",
    ]);
    std::fs::write(left.join("same.local"), "the project's").unwrap();
    std::fs::write(build_in(&left).join("app.exe"), "built").unwrap();
    std::fs::create_dir(left.join("node_modules")).unwrap();
    std::fs::write(left.join("node_modules").join("x.js"), "").unwrap();
    // The Claude Code that locked it is gone: no process has an odd id.
    let why = "claude agent agent-a1111111111111111 (pid 4294967295)";
    lab.git(&["worktree", "lock", "--reason", why, left.to_str().unwrap()]);

    // Merged on GitHub, and not pulled here yet.
    let fetched = worktree_for(&lab, "a5555555555555555");
    git(
        &fetched,
        &["commit", "-q", "--allow-empty", "-m", "on origin"],
    );
    let branch = "worktree-agent-a5555555555555555";
    lab.git(&["update-ref", "refs/remotes/origin/main", branch]);
    let (head, main) = ("refs/remotes/origin/HEAD", "refs/remotes/origin/main");
    lab.git(&["symbolic-ref", head, main]);
    lab.git(&["branch", "worktree-agent-a2222222222222222"]);
    lab.git(&["branch", "worktree-agent-mine"]);

    unused::clear(lab.core(), SystemTime::now() - Duration::from_secs(3600))
        .await
        .unwrap();
    assert!(left.exists(), "it was used within the hour");
    clear_unused(&lab).await;
    assert!(!left.exists() && !fetched.exists());
    assert_eq!(branches(&lab), ["main", "worktree-agent-mine"]);
    assert!(!lab.git_says(&["worktree", "list"]).contains("agent-a1"));
    gone(&left).await;
    lab.stop().await;
}

#[tokio::test]
async fn a_subagents_worktree_stays_for_each_reason_to_keep_it() {
    let (mut lab, mut client, project) = with_agents().await;
    let mut stays = Vec::new();
    let mut left = |why: &str| {
        let id = format!("a{:016x}", stays.len());
        let path = worktree_for(&lab, &id);
        stays.push((why.to_owned(), path.clone()));
        path
    };
    let unmerged = left("a commit that is not merged");
    git(&unmerged, &["commit", "-q", "--allow-empty", "-m", "own"]);
    let detached = left("a commit on no branch");
    git(&detached, &["checkout", "-q", "--detach"]);
    git(&detached, &["commit", "-q", "--allow-empty", "-m", "own"]);
    std::fs::write(left("a changed file").join("package.json"), "{ }").unwrap();
    std::fs::write(left("an untracked file").join("new.txt"), "new").unwrap();
    std::fs::write(left("an ignored file").join(".env"), "secret").unwrap();
    let differs = left("an ignored file unlike the project's");
    std::fs::write(lab.repo().join("same.local"), "one").unwrap();
    std::fs::write(differs.join("same.local"), "two").unwrap();
    let no_build = left("an ignored folder that is no build");
    std::fs::create_dir(no_build.join("target")).unwrap();
    std::fs::write(no_build.join("target").join("notes.txt"), "mine").unwrap();
    let locked = left("a lock");
    lab.git(&["worktree", "lock", locked.to_str().unwrap()]);
    let at_work = left("a lock of a Claude Code that runs");
    let why = format!("claude agent agent-a1 (pid {})", std::process::id());
    lab.git(&[
        "worktree",
        "lock",
        "--reason",
        &why,
        at_work.to_str().unwrap(),
    ]);
    let unreadable = left("git failing");
    let entry = lab.repo().join(".git").join("worktrees");
    let entry = entry.join(unreadable.file_name().unwrap());
    std::fs::write(entry.join("index"), "no index").unwrap();

    let works = left("a program that works in it");
    let runs = left("a program of it that runs");
    let built = build_in(&runs);
    let beside_a_build = left("a script beside a build");
    let scratch = build_in(&beside_a_build).with_file_name("scratch");
    std::fs::create_dir(&scratch).unwrap();
    std::fs::write(scratch.join("x.py"), "mine").unwrap();
    let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
    let findstr = windows.join("System32").join("findstr.exe");
    std::fs::copy(&findstr, built.join("run.exe")).unwrap();
    // Each runs until its input ends.
    let start = |program: PathBuf, folder: PathBuf| {
        let mut command = std::process::Command::new(program);
        command.arg("x").current_dir(folder);
        command.stdin(Stdio::piped()).stdout(Stdio::null());
        feresa_agents::spawn_alone_std(&mut command).unwrap()
    };
    let programs = [
        start(findstr, works),
        start(built.join("run.exe"), lab.repo()),
    ];

    let session = client.session(&project, false).await;
    let (_, mut agent) = lab.chat(&mut client, &session).await;
    let recorded = worktree_for(&lab, "b1111111111111111");
    agent.starts_agent("b1111111111111111").await;
    stays.push(("a session that made it".into(), recorded));
    let conversation = "0c9f5a52-6f0e-4a8e-9d7c-3f6f5a0b1c2d";
    agent.has_conversation(conversation).await;
    agent.begin("true").await;
    let earlier = worktree_for(&lab, "b2222222222222222");
    let wrote = lab.dir.path().join("conversations").join("app");
    let wrote = wrote.join(conversation).join("subagents");
    std::fs::create_dir_all(&wrote).unwrap();
    std::fs::write(wrote.join("agent-b2222222222222222.jsonl"), "{}").unwrap();
    stays.push((
        "a session that made it before they were recorded".into(),
        earlier,
    ));

    let owners = lab.repo().join(".claude/worktrees/mine");
    lab.git(&["worktree", "add", "-q", owners.to_str().unwrap()]);
    lab.git(&["worktree", "add", "-q", "../agent-a7777777777777777"]);
    stays.push(("the owner's own".into(), owners));
    let elsewhere = lab.folders.path().join("agent-a7777777777777777");
    stays.push(("one that is elsewhere".into(), elsewhere));
    // The look itself works: this one goes.
    let plain = worktree_for(&lab, "a8888888888888888");

    let before = branches(&lab);
    clear_unused(&lab).await;
    assert!(!plain.exists());
    for (why, path) in &stays {
        assert!(path.join(".git").exists(), "{why}");
    }
    let after = branches(&lab);
    let lost: Vec<_> = before.iter().filter(|it| !after.contains(it)).collect();
    // No worktree is on the first any more, and `main` has all of it.
    assert_eq!(
        lost,
        [
            "worktree-agent-a0000000000000001",
            "worktree-agent-a8888888888888888"
        ]
    );
    for mut program in programs {
        drop(program.stdin.take());
        program.wait().unwrap();
    }
    clear_unused(&lab).await;
    for (why, path) in &stays {
        assert_eq!(path.exists(), !why.starts_with("a program"), "{why}");
    }
    lab.stop().await;
}

#[tokio::test]
async fn a_worktree_a_command_in_the_background_adds_is_its_sessions_until_the_command_ends() {
    let mut lab = Lab::new().await;
    let (_, [(a, mut first), _]) = two(&mut lab).await;
    let beside = |name: &str| Path::new(&a.workdir).with_file_name(name);
    let add = |name: &str| {
        let path = beside(name);
        let path = path.to_str().unwrap();
        lab.git(&["worktree", "add", "-q", "--detach", path, "HEAD"]);
    };
    let task = |call: &str, ended| ThreadEvent::Meta {
        meta: ThreadMeta {
            background_tasks: vec![BackgroundTask {
                id: format!("task of {call}"),
                kind: TaskKind::Command,
                name: "Measure".into(),
                detail: None,
                by_subagent: false,
                item_id: Some(ItemId(call.into())),
                started_ms: 1,
                ended,
                for_good: false,
            }],
            ..ThreadMeta::default()
        },
    };
    let ended = Some(TaskEnd {
        outcome: TaskOutcome::Done,
        at_ms: 2,
    });

    let script = "git worktree add -q --detach ../slow HEAD && cd ../slow && python - <<'E'\nx\nE";
    let call = first.begin(script).await.0;
    first.left_running(&call, script).await;
    first.emit(task(&call, None)).await;
    add("slow");
    let (_, answer) = first.begin("git worktree remove --force ../slow").await;
    assert_eq!(answer, HookAnswer::Nothing);
    assert_eq!(worktrees(&lab, &a).await, ["slow"]);
    first.emit(task(&call, ended)).await;

    // Nobody looked while this one ran.
    let command = "git worktree add --detach ../quick";
    let call = first.begin(command).await.0;
    first.left_running(&call, command).await;
    first.emit(task(&call, None)).await;
    add("quick");
    first.emit(task(&call, ended)).await;

    // Claude Code moved this one to the background when it took long.
    let command = "git worktree add --detach ../moved";
    let call = first.begin(command).await.0;
    first.moved_to_background(&call, command).await;
    first.emit(task(&call, None)).await;
    add("moved");
    assert_eq!(worktrees(&lab, &a).await, ["moved", "quick", "slow"]);
    first.emit(task(&call, ended)).await;

    // This one was over before its call was answered.
    let command = "git worktree add --detach ../early nothing";
    let call = first.begin(command).await.0;
    first.emit(task(&call, None)).await;
    first.emit(task(&call, ended)).await;
    first.left_running(&call, command).await;
    first.begin("true").await;
    add("early");

    // This one failed, and the owner makes the worktree later.
    let command = "git worktree add --detach ../late nothing";
    let call = first.begin(command).await.0;
    first.left_running(&call, command).await;
    first.emit(task(&call, None)).await;
    first.emit(task(&call, ended)).await;
    first.begin("true").await;
    add("late");
    let (_, answer) = first.begin("git worktree remove --force ../late").await;
    assert!(matches!(answer, HookAnswer::Refuse(_)), "{answer:?}");
    assert_eq!(worktrees(&lab, &a).await, ["moved", "quick", "slow"]);
    lab.stop().await;
}
