//! Every word GitHub has for an event, a review, a reaction and a check, as the window gets it.

#[path = "common/lab.rs"]
mod lab;

use std::path::Path;
use std::sync::Arc;

use feresa_core::github::FakeGh;
use feresa_protocol::*;
use lab::{Lab, git};
use serde_json::{Value, json};

thread_local! {
    // Each test runs on a thread of its own, and so does the core it starts.
    static GH: Arc<FakeGh> = FakeGh::new();
}

fn gh() -> Arc<FakeGh> {
    GH.with(Arc::clone)
}

fn recorded(name: &str) -> Value {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/github");
    serde_json::from_slice(&std::fs::read(folder.join(name)).unwrap()).unwrap()
}

/// What a project at `cli/cli` gets when GitHub answers `answer` to `query`.
async fn asked<M>(query: &str, answer: Value) -> M::Result
where
    M: Method<Params = GithubItemParams>,
{
    let lab = Lab::with(|config| config.gh = gh()).await;
    gh().reply(query, answer.to_string());
    let mut client = lab.client().await;
    let origin = "https://github.com/cli/cli.git";
    git(&lab.repo(), &["remote", "add", "origin", origin]);
    let project = client.project(&lab.repo()).await;
    let params = GithubItemParams {
        project_id: project.id,
        number: 1,
        cached: None,
    };
    let answer = client.call::<M>(params).await.unwrap();
    lab.stop().await;
    answer
}

#[tokio::test]
async fn every_event_is_told_with_its_subject() {
    use GithubEventKind as Kind;
    let here =
        json!({ "number": 8, "title": "Eight", "repository": { "nameWithOwner": "CLI/cli" } });
    let there =
        json!({ "number": 9, "title": "Nine", "repository": { "nameWithOwner": "acme/app" } });
    let label = json!({ "label": { "name": "bug", "color": "d73a4a" } });
    let told = [
        ("LabeledEvent", label.clone(), Kind::Labeled, "bug"),
        ("UnlabeledEvent", label, Kind::Unlabeled, "bug"),
        (
            "AssignedEvent",
            json!({ "assignee": { "login": "ann" } }),
            Kind::Assigned,
            "ann",
        ),
        (
            "UnassignedEvent",
            json!({ "assignee": null }),
            Kind::Unassigned,
            "",
        ),
        (
            "ClosedEvent",
            json!({ "stateReason": "COMPLETED" }),
            Kind::Closed,
            "",
        ),
        (
            "ClosedEvent",
            json!({ "stateReason": null }),
            Kind::Closed,
            "",
        ),
        (
            "ClosedEvent",
            json!({ "stateReason": "DUPLICATE" }),
            Kind::Closed,
            "a duplicate",
        ),
        ("ReopenedEvent", json!({}), Kind::Reopened, ""),
        (
            "CrossReferencedEvent",
            json!({ "source": there }),
            Kind::Referenced,
            "acme/app#9 Nine",
        ),
        // A pull request that this account may not see.
        (
            "CrossReferencedEvent",
            json!({ "source": {} }),
            Kind::Referenced,
            "",
        ),
        (
            "ConnectedEvent",
            json!({ "source": here, "subject": there }),
            Kind::Connected,
            "#8 Eight",
        ),
        (
            "ConnectedEvent",
            json!({ "source": { "number": 14053, "title": "This" }, "subject": there }),
            Kind::Connected,
            "acme/app#9 Nine",
        ),
        (
            "MergedEvent",
            json!({ "commit": { "abbreviatedOid": "abc1234" } }),
            Kind::Merged,
            "abc1234",
        ),
        (
            "ReviewRequestedEvent",
            json!({ "requestedReviewer": { "name": "Team" } }),
            Kind::ReviewRequested,
            "Team",
        ),
        (
            "RenamedTitleEvent",
            json!({ "currentTitle": "New" }),
            Kind::Renamed,
            "New",
        ),
        (
            "MilestonedEvent",
            json!({ "milestoneTitle": "v3" }),
            Kind::Milestoned,
            "v3",
        ),
        (
            "DemilestonedEvent",
            json!({ "milestoneTitle": "v3" }),
            Kind::Demilestoned,
            "v3",
        ),
        ("LockedEvent", json!({}), Kind::Locked, ""),
        ("UnlockedEvent", json!({}), Kind::Unlocked, ""),
        ("PinnedEvent", json!({}), Kind::Pinned, ""),
        ("UnpinnedEvent", json!({}), Kind::Unpinned, ""),
        (
            "SubIssueAddedEvent",
            json!({ "subIssue": here }),
            Kind::SubIssueAdded,
            "#8 Eight",
        ),
        (
            "SubIssueRemovedEvent",
            json!({ "subIssue": there }),
            Kind::SubIssueRemoved,
            "acme/app#9 Nine",
        ),
    ];
    let mut nodes = vec![Value::Null, json!({ "__typename": "SomethingNewEvent" })];
    for (name, more, ..) in &told {
        let mut node = json!({
            "__typename": name,
            "actor": { "login": "eve", "avatarUrl": "https://avatars.test/eve" },
            "createdAt": "2026-09-01T10:00:00Z",
        });
        let fields = more.as_object().unwrap().clone();
        node.as_object_mut().unwrap().extend(fields);
        nodes.push(node);
    }
    let mut answer = recorded("issue-14053.json");
    let issue = &mut answer["data"]["repository"]["issue"];
    issue["timelineItems"]["nodes"] = nodes.into();
    issue["reactionGroups"] = [
        "THUMBS_UP",
        "THUMBS_DOWN",
        "LAUGH",
        "HOORAY",
        "CONFUSED",
        "HEART",
        "ROCKET",
        "EYES",
        "SOMETHING_NEW",
    ]
    .map(|it| json!({ "content": it, "viewerHasReacted": false, "reactors": { "totalCount": 2 } }))
    .to_vec()
    .into();

    let issue = asked::<GithubIssueGet>("query Issue(", answer).await;
    let events = issue.timeline.iter().map(|entry| match entry {
        TimelineEntry::Event(event) => {
            assert_eq!(event.actor.as_deref(), Some("eve"));
            assert_eq!(
                event.avatar_url.as_deref(),
                Some("https://avatars.test/eve")
            );
            let is_label = matches!(event.kind, Kind::Labeled | Kind::Unlabeled);
            assert_eq!(event.color.as_deref(), is_label.then_some("d73a4a"));
            (event.kind, event.subject.as_deref().unwrap_or_default())
        }
        other => panic!("{other:?} is no event"),
    });
    let expected = told.iter().map(|&(.., kind, subject)| (kind, subject));
    assert_eq!(events.collect::<Vec<_>>(), expected.collect::<Vec<_>>());
    let reactions = issue.around.reactions.iter().map(|it| it.kind);
    assert_eq!(
        reactions.collect::<Vec<_>>(),
        [
            GithubReactionKind::ThumbsUp,
            GithubReactionKind::ThumbsDown,
            GithubReactionKind::Laugh,
            GithubReactionKind::Hooray,
            GithubReactionKind::Confused,
            GithubReactionKind::Heart,
            GithubReactionKind::Rocket,
            GithubReactionKind::Eyes,
        ]
    );
}

#[tokio::test]
async fn every_state_of_a_review_and_of_a_check_is_known() {
    let mut answer = recorded("pull-15178.json");
    let pull = &mut answer["data"]["repository"]["pullRequest"];
    let review = |state: &str| {
        json!({
            "__typename": "PullRequestReview", "id": state, "author": null, "state": state,
            "submittedAt": null, "createdAt": "2026-09-02T10:00:00Z", "bodyHTML": "", "body": "",
            "url": "https://github.com/x", "lastEditedAt": null, "viewerDidAuthor": true,
            "viewerCanUpdate": true, "viewerCanDelete": true, "viewerCanReact": true,
            "reactionGroups": [],
        })
    };
    let states = [
        "APPROVED",
        "CHANGES_REQUESTED",
        "COMMENTED",
        "DISMISSED",
        // One still being written, and one GitHub has no name for yet.
        "PENDING",
        "SOMETHING_NEW",
    ];
    pull["timelineItems"]["nodes"] = states.map(review).to_vec().into();
    pull["reviewThreads"]["nodes"] = json!([]);
    pull["reviewDecision"] = "REVIEW_REQUIRED".into();

    let run = |status: &str, conclusion: Value| {
        json!({
            "__typename": "CheckRun", "name": "it", "status": status, "conclusion": conclusion,
            "startedAt": null, "completedAt": null, "detailsUrl": null, "checkSuite": null,
        })
    };
    let context = |state: &str| {
        json!({
            "__typename": "StatusContext", "context": "it", "state": state,
            "createdAt": "2026-09-02T10:00:00Z", "targetUrl": null,
        })
    };
    let checks = [
        (run("COMPLETED", "SUCCESS".into()), CheckState::Success),
        (run("COMPLETED", "FAILURE".into()), CheckState::Failure),
        (run("COMPLETED", "TIMED_OUT".into()), CheckState::Failure),
        (run("COMPLETED", "CANCELLED".into()), CheckState::Failure),
        (
            run("COMPLETED", "STARTUP_FAILURE".into()),
            CheckState::Failure,
        ),
        (
            run("COMPLETED", "ACTION_REQUIRED".into()),
            CheckState::Failure,
        ),
        (run("COMPLETED", "SKIPPED".into()), CheckState::Neutral),
        (run("COMPLETED", "NEUTRAL".into()), CheckState::Neutral),
        (run("COMPLETED", "STALE".into()), CheckState::Neutral),
        (run("COMPLETED", Value::Null), CheckState::Neutral),
        (run("QUEUED", Value::Null), CheckState::Pending),
        (run("SOMETHING_NEW", Value::Null), CheckState::Pending),
        (context("SUCCESS"), CheckState::Success),
        (context("FAILURE"), CheckState::Failure),
        (context("ERROR"), CheckState::Failure),
        (context("PENDING"), CheckState::Pending),
        (context("EXPECTED"), CheckState::Pending),
    ];
    let nodes: Vec<Value> = checks.iter().map(|(node, _)| node.clone()).collect();
    let counted = |states: &[&str]| -> Value {
        let states = states.iter().zip(1..);
        states
            .map(|(state, count)| json!({ "state": state, "count": count }))
            .collect()
    };
    let commits = json!({ "nodes": [{ "commit": { "statusCheckRollup": { "contexts": {
        "checkRunCountsByState": counted(&["SUCCESS", "IN_PROGRESS", "TIMED_OUT", "SKIPPED"]),
        "statusContextCountsByState": counted(&["EXPECTED", "SUCCESS", "ERROR"]),
        "pageInfo": { "hasNextPage": false },
        "nodes": nodes,
    } } } }] });
    pull["commits"] = commits.clone();
    pull["lastCommit"] = commits;

    // Its commits are asked for beside it.
    let pull = asked::<GithubPullGet>("query Pull", answer).await;
    let reviews = pull.timeline.iter().map(|entry| match entry {
        TimelineEntry::Review(review) => review.state,
        other => panic!("{other:?} is no review"),
    });
    assert_eq!(
        reviews.collect::<Vec<_>>(),
        [
            ReviewState::Approved,
            ReviewState::ChangesRequested,
            ReviewState::Commented,
            ReviewState::Dismissed,
        ]
    );
    assert_eq!(pull.summary.review, Some(ReviewDecision::ReviewRequired));
    let found = pull.checks.iter().map(|check| check.state);
    let expected = checks.iter().map(|&(_, state)| state);
    assert_eq!(found.collect::<Vec<_>>(), expected.collect::<Vec<_>>());
    let summary = pull.summary.checks.unwrap();
    assert_eq!(
        (
            summary.state,
            summary.passed,
            summary.failed,
            summary.pending
        ),
        (CheckState::Failure, 3, 6, 3)
    );
}
