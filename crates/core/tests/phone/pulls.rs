//! What Home says of a session's branch, issues, pull request and where it went.

use std::sync::Arc;
use std::time::Duration;

use feresa_core::github::FakeGh;
use feresa_core::store::sessions;
use feresa_phone_protocol::{HomeSession, PullMark, PullState};
use feresa_protocol::*;
use serde_json::{Value, json};

use super::acts::git;
use super::lab::Lab;

const SUMMARY: &str = include_str!("../fixtures/github/summary-pull-15381.json");

/// GitHub's answer for the pull request, with this many checks in each state.
fn answer(state: &str, checks: &[(&str, u32)]) -> String {
    let mut answer: Value = serde_json::from_str(SUMMARY).unwrap();
    let pull = &mut answer["data"]["repository"]["issueOrPullRequest"];
    pull["state"] = state.into();
    let counts: Vec<Value> = checks
        .iter()
        .map(|(state, count)| json!({ "state": state, "count": count }))
        .collect();
    pull["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["contexts"]["checkRunCountsByState"] =
        counts.into();
    answer.to_string()
}

fn link_to(kind: GithubKind, number: u32) -> GithubLink {
    GithubLink {
        kind,
        number,
        title: format!("Number {number}"),
        url: format!("https://github.com/cli/cli/pull/{number}"),
        state: None,
        head: None,
    }
}

fn pull_is(state: PullState) -> impl Fn(&[HomeSession]) -> bool {
    let number = 15381;
    move |home| home[0].pull == Some(PullMark { number, state })
}

#[tokio::test]
async fn home_tells_how_the_checks_of_a_pull_request_go() {
    let gh = FakeGh::new();
    let faked: Arc<FakeGh> = gh.clone();
    let mut lab = Lab::with(move |config| {
        config.gh = faked;
        config.phone_waits.checks = Duration::from_millis(50);
    })
    .await;
    let folder = lab.folders.path().join("hub");
    std::fs::create_dir(&folder).unwrap();
    git(&folder, &["init", "-q", "-b", "fix-queue"]).await;
    let origin = "https://github.com/cli/cli.git";
    git(&folder, &["remote", "add", "origin", origin]).await;
    let path = folder.to_str().unwrap().into();
    let added = lab.window.call::<ProjectAdd>(ProjectAddParams { path });
    lab.project = added.await.unwrap();
    gh.reply("query Summary(", answer("OPEN", &[("IN_PROGRESS", 2)]));

    let (thread, agent) = lab.chat("Queue").await;
    let session = thread.session_id.clone();
    lab.running
        .core
        .store
        .call(move |db| {
            let issue = link_to(GithubKind::Issue, 96);
            let pull = link_to(GithubKind::Pull, 15381);
            sessions::set_links(db, &session, Some(&issue), Some(&pull))
        })
        .await
        .unwrap();
    let asked = |gh: &FakeGh| {
        let calls = gh.calls();
        calls
            .iter()
            .any(|call| call.line().contains("query Summary("))
    };
    assert!(!asked(&gh), "no phone is here to see it");

    let (_phone, mut link) = lab.phone().await;
    let mut home = link.watch_home().await;
    link.home_until(&mut home, pull_is(PullState::Checking))
        .await;
    assert_eq!(home[0].issues, [96]);
    assert_eq!(home[0].branch.as_deref(), Some("fix-queue"));
    assert!(asked(&gh));
    // Asked again by itself while they run.
    gh.reply("query Summary(", answer("OPEN", &[("SUCCESS", 2)]));
    link.home_until(&mut home, pull_is(PullState::Passed)).await;
    // And once a chat stops, which may have pushed something.
    gh.reply("query Summary(", answer("OPEN", &[("FAILURE", 1)]));
    agent.ends("turn").await;
    link.home_until(&mut home, pull_is(PullState::Failed)).await;

    // One opened in a turn is linked only after the turn has ended.
    gh.reply("query Summary(", answer("OPEN", &[("SUCCESS", 1)]));
    let session_id = thread.session_id.clone();
    let id = session_id.clone();
    let linking = lab.running.core.store.call(move |db| {
        let pull = link_to(GithubKind::Pull, 7);
        sessions::set_links(db, &id, None, Some(&pull))
    });
    linking.await.unwrap();
    let title = "Queue 2".to_owned();
    let renamed = SessionUpdateParams {
        session_id,
        title: Some(title),
        pinned: None,
        archived: None,
    };
    lab.window.call::<SessionUpdate>(renamed).await.unwrap();
    let passed = PullMark {
        number: 7,
        state: PullState::Passed,
    };
    link.home_until(&mut home, |home| home[0].pull == Some(passed))
        .await;
    lab.stop().await;
}
