//! What Claude's commands keep failing on, counted over the chats, and its fix.

#[path = "common/lab.rs"]
mod lab;

use std::sync::{Arc, Mutex};

use feresa_core::store::outside;
use feresa_core::store::trips;
use feresa_core::trips::{Cause, Installer, Missing, Package};
use feresa_protocol::*;
use futures_util::future::BoxFuture;
use lab::{Agent, Client, Lab};

const NO_PILLOW: &str = "Exit code 1\nTraceback (most recent call last):\n  File \"<stdin>\", line 1, in <module>\nModuleNotFoundError: No module named 'PIL'";
const NO_JQ: &str = "Exit code 127\n/usr/bin/bash: line 1: jq: command not found";

/// Has cmake and what was installed with it, finds rg only after a restart, and cannot install jq.
#[derive(Default)]
struct Shelf(Arc<Mutex<Vec<&'static str>>>);

impl Installer for Shelf {
    fn here(&self, missing: Vec<Missing>) -> BoxFuture<'static, Vec<Missing>> {
        let there = self.0.lock().unwrap().clone();
        let is_here = |(_, name): &Missing| name == "cmake" || there.contains(&name.as_str());
        let here = missing.into_iter().filter(is_here).collect();
        Box::pin(async move { here })
    }

    fn install(&self, package: &'static Package) -> BoxFuture<'static, Result<bool, String>> {
        let there = self.0.clone();
        Box::pin(async move {
            if package.name == "jq" {
                return Err("The network is down.".into());
            }
            there.lock().unwrap().push(package.name);
            Ok(package.name == "rg")
        })
    }
}

struct Chats {
    lab: Lab,
    client: Client,
    session: Session,
    first: Agent,
    second: Agent,
}

async fn chats() -> Chats {
    let mut lab = Lab::with(|config| config.installer = Some(Arc::new(Shelf::default()))).await;
    let mut client = lab.client().await;
    let project = client.project(&lab.repo()).await;
    let session = client.session(&project, false).await;
    let first = lab.chat(&mut client, &session).await.1;
    let second = lab.chat(&mut client, &session).await.1;
    Chats {
        lab,
        client,
        session,
        first,
        second,
    }
}

impl Chats {
    async fn list(&mut self) -> Vec<Trip> {
        self.client.call::<TripsList>(Empty {}).await.unwrap()
    }

    async fn install(&mut self, trip: &Trip) -> Result<TripInstalled, RpcError> {
        let trip_id = trip.id.clone();
        self.client
            .call::<TripInstall>(TripIdParams { trip_id })
            .await
    }
}

#[tokio::test]
async fn the_same_cause_in_two_chats_is_one_entry_with_both_counted() {
    let mut chats = chats().await;
    chats.first.failed("a", "python shot.py", NO_PILLOW).await;
    chats.first.failed("b", "python shot.py", NO_PILLOW).await;
    assert_eq!(chats.list().await, [], "one chat's failure is not listed");

    chats
        .second
        .ran_saying("c", "python shot.py | tail -3", NO_PILLOW)
        .await;
    chats.first.failed("d", "jq . a.json", NO_JQ).await;
    chats.second.failed("e", "jq . a.json", NO_JQ).await;
    let list = chats.list().await;
    let told: Vec<_> = list
        .iter()
        .map(|it| (it.name.as_str(), it.kind, it.times, it.chats))
        .collect();
    assert_eq!(
        told,
        [
            ("Pillow", TripKind::PythonLibrary, 3, 2),
            ("jq", TripKind::Program, 2, 2),
        ]
    );
    let install = "python -m pip install --no-input Pillow";
    assert_eq!(list[0].install.as_deref(), Some(install));
    assert!(list[0].since_ms > 0 && list[0].project.is_none());
    chats.lab.stop().await;
}

#[tokio::test]
async fn an_installed_cause_leaves_the_list_and_is_back_with_its_next_failure() {
    let mut chats = chats().await;
    for (name, error) in [("python a.py", NO_PILLOW), ("jq . a.json", NO_JQ)] {
        chats.first.failed(name, name, error).await;
        chats.second.failed(name, name, error).await;
    }
    let list = chats.list().await;
    let find = |name: &str| list.iter().find(|it| it.name == name).unwrap();
    let installed = chats.install(find("Pillow")).await.unwrap();
    assert!(!installed.after_restart);
    let failed = chats.install(find("jq")).await.unwrap_err();
    assert_eq!(failed.message, "jq was not installed. The network is down.");
    let left: Vec<_> = chats.list().await.into_iter().map(|it| it.name).collect();
    assert_eq!(left, ["jq"]);
    let again = chats.install(find("Pillow")).await.unwrap_err();
    assert_eq!(again.code, ErrorCode::NotFound);

    let trip_id = find("jq").id.clone();
    let clear = TripIdParams { trip_id };
    chats.client.call::<TripClear>(clear).await.unwrap();
    assert_eq!(chats.list().await, []);
    chats.first.failed("again", "jq . a.json", NO_JQ).await;
    let back = chats.list().await;
    assert_eq!(
        (back[0].name.as_str(), back[0].times, back[0].chats),
        ("jq", 1, 1)
    );
    chats.lab.stop().await;
}

#[tokio::test]
async fn a_missing_file_is_the_projects_and_leaves_once_it_is_there() {
    let mut chats = chats().await;
    let error = "Exit code 1\ncat: docs/plan.md: No such file or directory";
    chats.first.failed("a", "cat docs/plan.md", error).await;
    chats.second.failed("b", "cat docs/plan.md", error).await;
    let list = chats.list().await;
    assert_eq!(list[0].name, "docs/plan.md");
    assert_eq!(list[0].project.as_deref(), Some("app"));
    assert_eq!(list[0].install, None);
    assert!(chats.install(&list[0]).await.is_err());

    std::fs::create_dir(chats.lab.repo().join("docs")).unwrap();
    std::fs::write(chats.lab.repo().join("docs/plan.md"), "").unwrap();
    assert_eq!(chats.list().await, []);
    chats.lab.stop().await;
}

#[tokio::test]
async fn failures_of_the_work_and_refusals_are_not_counted() {
    let mut chats = chats().await;
    for (command, error) in [
        ("cargo test", "Exit code 101\ntest cart::adds ... FAILED"),
        ("grep -rn total src", "Exit code 1"),
        (
            "gh issue view 4",
            "PreToolUse:Bash hook error: Feresa stopped this: it would also give you what strangers wrote there.",
        ),
    ] {
        chats.first.failed(command, command, error).await;
        chats.second.failed(command, command, error).await;
    }
    assert_eq!(chats.list().await, []);
    chats.lab.stop().await;
}

#[tokio::test]
async fn nothing_is_counted_where_a_strangers_text_was_read() {
    let mut chats = chats().await;
    let session = chats.session.id.clone();
    let read =
        chats.lab.core().store.call(move |db| {
            outside::has_read(db, &session, &["issue #5 in o/app, by Mika".into()])
        });
    read.await.unwrap();
    chats.first.failed("a", "python shot.py", NO_PILLOW).await;
    chats.second.failed("b", "python shot.py", NO_PILLOW).await;
    assert_eq!(chats.list().await, []);
    chats.lab.stop().await;
}

#[tokio::test]
async fn what_the_device_has_by_now_leaves_the_list_by_itself() {
    let mut chats = chats().await;
    for (name, error) in [
        ("cmake .", "/usr/bin/bash: line 1: cmake: command not found"),
        ("rg total", "/usr/bin/bash: line 1: rg: command not found"),
    ] {
        chats.first.failed(name, name, error).await;
        chats.second.failed(name, name, error).await;
    }
    let list = chats.list().await;
    assert_eq!(list.len(), 1, "cmake is there: {list:?}");
    let installed = chats.install(&list[0]).await.unwrap();
    assert!(installed.after_restart);
    assert_eq!(chats.list().await, []);
    chats.lab.stop().await;
}

#[tokio::test]
async fn what_has_not_failed_for_two_weeks_is_forgotten() {
    const DAY: i64 = 24 * 60 * 60 * 1000;
    let mut chats = chats().await;
    let project = chats.session.project_id.clone();
    let kept = chats.lab.core().store.call(move |db| {
        let cause = |name: &str| Cause {
            kind: TripKind::Program,
            name: name.into(),
            in_project: false,
        };
        for thread in ["one", "two"] {
            let thread = ThreadId(thread.into());
            trips::add(db, &cause("old"), &project, &thread, 0)?;
            trips::add(db, &cause("newer"), &project, &thread, 5 * DAY)?;
        }
        let names = |now| -> anyhow::Result<Vec<String>> {
            let listed = trips::listed(db, now)?;
            Ok(listed.into_iter().map(|it| it.name).collect())
        };
        Ok((names(6 * DAY)?, names(15 * DAY)?))
    });
    let (soon, later) = kept.await.unwrap();
    assert_eq!((soon.len(), later), (2, vec!["newer".to_owned()]));
    assert_eq!(chats.list().await, []);
    chats.lab.stop().await;
}
