//! A window that works with the sessions of another device, over the link between their cores.

#![allow(
    clippy::disallowed_methods,
    reason = "git in a test needs no job of its own"
)]

#[path = "common/pair.rs"]
mod pair;
#[path = "common/played.rs"]
mod played;

use std::path::Path;
use std::process::Command;

use feresa_core::Stop;
use feresa_link::memory::Network;
use feresa_protocol::*;

use pair::{Client, Device};
use played::{Played, hello, two, two_paired};

const AWAY: u16 = 4000;
const UPDATE: u16 = 4001;

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// A project at `folder` with one commit, which `origin` beside it has as well.
fn repo_at(folder: &Path) {
    std::fs::create_dir_all(folder).unwrap();
    let origin = folder.with_extension("git");
    git(folder, &["-c", "init.defaultBranch=main", "init", "-q"]);
    std::fs::write(folder.join("a.txt"), "one\n").unwrap();
    git(folder, &["add", "."]);
    git(folder, &["commit", "-q", "-m", "first"]);
    let origin = origin.to_str().unwrap();
    git(folder, &["clone", "-q", "--bare", ".", origin]);
    git(folder, &["remote", "add", "origin", origin]);
    git(folder, &["fetch", "-q"]);
}

async fn add(client: &mut Client, folder: &Path) -> Project {
    let path = folder.to_str().unwrap().to_owned();
    let added = client.call::<ProjectAdd>(ProjectAddParams { path });
    added.await.unwrap()
}

async fn sessions(client: &mut Client) -> Vec<Session> {
    let all = client.call::<SessionList>(SessionListParams { project_id: None });
    all.await.unwrap()
}

fn new_session(project: &Project) -> SessionCreateParams {
    SessionCreateParams {
        project_id: project.id.clone(),
        title: Some("Fix the login".into()),
        worktree: false,
        from: None,
        more_issues: Vec::new(),
    }
}

async fn own_work(client: &mut Client, project: &Project) -> OwnWork {
    let project_id = project.id.clone();
    let asked = client.call::<ProjectOwnWork>(OwnWorkParams { project_id });
    asked.await.unwrap()
}

#[tokio::test]
async fn a_window_works_with_the_sessions_of_another_device() {
    let folders = feresa_testing::tempdir().unwrap();
    let app = folders.path().join("app");
    std::fs::create_dir_all(&app).unwrap();
    let (_network, mut pc, mut laptop) = two_paired().await;
    let project = add(&mut laptop.client, &app).await;
    let id = pc.paired_with().await.id;
    let mut afar = pc.window_on(&id).await;

    let there = afar.call::<ProjectList>(ProjectListParams {}).await;
    assert_eq!(there.unwrap()[0].id, project.id);
    let made = afar.call::<SessionCreate>(new_session(&project)).await;
    let made = made.unwrap();
    assert_eq!(sessions(&mut laptop.client).await[0].id, made.id);
    assert!(sessions(&mut pc.client).await.is_empty());

    let renamed = SessionUpdateParams {
        session_id: made.id.clone(),
        title: Some("Renamed there".into()),
        pinned: None,
        archived: None,
    };
    let done = laptop.client.call::<SessionUpdate>(renamed).await;
    done.unwrap();
    let heard = afar.until_event::<OnSessionChanged>(|it| it.title == "Renamed there");
    assert_eq!(heard.await.id, made.id);
}

#[tokio::test]
async fn what_belongs_to_a_device_is_refused_from_afar() {
    let (_network, mut pc, mut laptop) = two_paired().await;
    let id = pc.paired_with().await.id;
    let mut afar = pc.window_on(&id).await;
    let refused = afar.call::<DeviceList>(Empty {}).await.unwrap_err();
    let shut = afar.call::<CoreAtWork>(Empty {}).await.unwrap_err();
    assert_eq!(refused.code, shut.code);
    let hosts = afar.call::<SshHosts>(Empty {}).await.unwrap_err();
    assert_eq!(hosts.code, shut.code);
    assert!(sessions(&mut afar).await.is_empty());
    // The same is answered to its own window.
    laptop.client.call::<DeviceList>(Empty {}).await.unwrap();
    laptop.client.call::<CoreAtWork>(Empty {}).await.unwrap();
    laptop.client.call::<SshHosts>(Empty {}).await.unwrap();
}

#[tokio::test]
async fn what_belongs_to_a_device_is_not_told_afar() {
    let folders = feresa_testing::tempdir().unwrap();
    let app = folders.path().join("app");
    std::fs::create_dir_all(&app).unwrap();
    let (_network, mut pc, mut laptop) = two_paired().await;
    let id = pc.paired_with().await.id;
    let mut afar = pc.window_on(&id).await;

    let renamed = DeviceRenameParams {
        device_id: None,
        name: "Attic".into(),
    };
    laptop.client.call::<DeviceRename>(renamed).await.unwrap();
    laptop.client.until(|it| it.name == "Attic").await;
    add(&mut laptop.client, &app).await;
    loop {
        let ServerFrame::Event { event, .. } = afar.read_frame().await else {
            continue;
        };
        assert_ne!(event, OnDevicesChanged::NAME);
        if event == OnProjectChanged::NAME {
            break;
        }
    }
}

#[tokio::test]
async fn a_window_hears_that_the_other_device_went_away() {
    let (_network, mut pc, mut laptop) = two_paired().await;
    let id = pc.paired_with().await.id;
    let mut afar = pc.window_on(&id).await;
    laptop.stop(Stop::Quit).await;
    assert_eq!(afar.until_closed().await.0, AWAY);
    pc.client.until_online(false).await;
    let (code, why) = pc.dial(&id).await.until_closed().await;
    assert_eq!((code, why.contains("Laptop")), (AWAY, true), "{why}");

    laptop.start_again().await;
    pc.client.until_online(true).await;
    assert!(sessions(&mut pc.window_on(&id).await).await.is_empty());
}

#[tokio::test]
async fn an_unpaired_device_reaches_nothing() {
    let (_network, mut pc, mut laptop) = two_paired().await;
    let id = pc.paired_with().await.id;
    let mut afar = pc.window_on(&id).await;
    let device_id = laptop.paired_with().await.id;
    let unpaired = laptop
        .client
        .call::<DeviceUnpair>(DeviceUnpairParams { device_id });
    unpaired.await.unwrap();
    assert_eq!(afar.until_closed().await.0, AWAY);
    assert_eq!(pc.dial(&id).await.until_closed().await.0, AWAY);
}

#[tokio::test]
async fn an_older_feresa_has_to_be_updated_first() {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let mut laptop = Played::paired(&network, &mut pc, hello("Laptop")).await;
    let id = pc.paired_with().await.id;
    let mut afar = pc.dial(&id).await;
    let (asked, stream) = laptop.asked().await;
    assert_eq!(asked["said"], "window", "{asked}");
    drop(stream);
    let told = afar.until_closed().await;
    assert_eq!(told, (UPDATE, "Update Feresa on Laptop first.".into()));
}

#[tokio::test]
async fn a_session_starts_from_the_work_no_remote_has() {
    let folders = feresa_testing::tempdir().unwrap();
    let app = folders.path().join("app");
    repo_at(&app);
    let (_network, mut pc, _laptop) = two().await;
    let project = add(&mut pc.client, &app).await;
    let none = own_work(&mut pc.client, &project).await;
    assert_eq!((none.has_remote, none.commits, none.files), (true, 0, 0));

    std::fs::write(app.join("a.txt"), "two\n").unwrap();
    git(&app, &["commit", "-q", "-am", "second"]);
    std::fs::write(app.join("a.txt"), "three\n").unwrap();
    std::fs::write(app.join("new.txt"), "new\n").unwrap();
    let own = own_work(&mut pc.client, &project).await;
    assert_eq!((own.has_remote, own.commits, own.files), (true, 1, 2));

    let project_id = project.id.clone();
    let made = pc
        .client
        .call::<SessionFromOwn>(SessionFromOwnParams { project_id });
    let made = made.await.unwrap();
    let there = Path::new(&made.workdir);
    assert_eq!(git(there, &["log", "-1", "--format=%s"]), "second");
    assert_eq!(git(there, &["status", "--porcelain"]), "");
    let from_github = SessionCreateParams {
        worktree: true,
        ..new_session(&project)
    };
    let made = pc.client.call::<SessionCreate>(from_github).await.unwrap();
    let there = Path::new(&made.workdir);
    assert_eq!(git(there, &["log", "-1", "--format=%s"]), "first");
}
