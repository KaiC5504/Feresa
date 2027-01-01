//! Issues Feresa keeps itself for a project without a GitHub remote, over a real core, with a
//! `gh` that knows no answer until a test gives it one.

#![expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]

#[path = "common/lab.rs"]
mod lab;
#[path = "common/tools.rs"]
mod tools;

use std::path::Path;
use std::sync::Arc;

use feresa_core::github::{FakeGh, GhError};
use feresa_protocol::*;
use lab::{Client, Lab, git};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use tools::Server;

thread_local! {
    // Each test runs on a thread of its own, and so does the core it starts.
    static GH: Arc<FakeGh> = FakeGh::new();
}

fn gh() -> Arc<FakeGh> {
    GH.with(Arc::clone)
}

async fn start() -> (Lab, Client, Project) {
    let lab = Lab::with(|config| config.gh = gh()).await;
    let mut client = lab.client().await;
    let project = client.project(&lab.repo()).await;
    assert_eq!(project.github, None);
    (lab, client, project)
}

async fn create(client: &mut Client, project: &Project, title: &str, labels: &[&str]) -> u32 {
    let link = client
        .call::<GithubCreateIssue>(GithubCreateIssueParams {
            project_id: project.id.clone(),
            title: title.into(),
            body: format!("Body of {title}."),
            labels: labels.iter().map(|&name| name.into()).collect(),
            assignees: Vec::new(),
        })
        .await
        .unwrap();
    assert_eq!((link.kind, link.url.as_str()), (GithubKind::Issue, ""));
    link.number
}

fn asked_for(project: &Project, closed: bool, query: &str) -> GithubListParams {
    GithubListParams {
        project_id: project.id.clone(),
        kind: GithubKind::Issue,
        closed,
        query: query.into(),
        cursor: None,
        priority_first: None,
        cached: None,
    }
}

async fn listed(client: &mut Client, params: GithubListParams) -> Vec<u32> {
    let page = client.call::<GithubList>(params).await.unwrap();
    assert_eq!(page.items.len(), page.total as usize);
    page.items.iter().map(|issue| issue.number).collect()
}

async fn local(client: &mut Client, project: &Project) -> Vec<u32> {
    let params = asked_for(project, false, "");
    let page = client.call::<LocalIssuesList>(params).await.unwrap();
    page.items.iter().map(|issue| issue.number).collect()
}

fn item(project: &Project, number: u32) -> GithubItemParams {
    GithubItemParams {
        project_id: project.id.clone(),
        number,
        cached: None,
    }
}

async fn comment(client: &mut Client, project: &Project, number: u32, body: &str) {
    client
        .call::<LocalIssueComment>(GithubCommentParams {
            project_id: project.id.clone(),
            number,
            body: body.into(),
        })
        .await
        .unwrap();
}

async fn set_open(client: &mut Client, project: &Project, number: u32, open: bool) {
    let changed = client
        .call::<LocalIssueSetState>(GithubSetStateParams {
            project_id: project.id.clone(),
            kind: GithubKind::Issue,
            number,
            open,
            closed_as: None,
            duplicate_of: None,
        })
        .await
        .unwrap();
    assert_eq!(changed.state == GithubState::Open, open);
}

fn link(number: u32, title: &str) -> GithubLink {
    GithubLink {
        kind: GithubKind::Issue,
        number,
        title: title.into(),
        url: String::new(),
        state: None,
        head: None,
    }
}

async fn session_from(client: &mut Client, project: &Project, from: GithubLink) -> Session {
    client
        .call::<SessionCreate>(SessionCreateParams {
            project_id: project.id.clone(),
            title: None,
            worktree: true,
            from: Some(from),
            more_issues: Vec::new(),
        })
        .await
        .unwrap()
}

async fn session(client: &mut Client, id: &SessionId) -> Session {
    let all = client
        .call::<SessionList>(SessionListParams { project_id: None })
        .await
        .unwrap();
    all.into_iter().find(|it| it.id == *id).unwrap()
}

async fn chat(client: &mut Client, session: &Session) -> ThreadId {
    client
        .call::<ThreadCreate>(ThreadCreateParams {
            session_id: session.id.clone(),
            agent: AgentKind::Claude,
        })
        .await
        .unwrap()
        .id
}

fn add_remote(lab: &Lab) {
    lab.git(&["remote", "add", "origin", "https://github.com/cli/cli.git"]);
}

/// Opens the project's issues as the window does, which is when a new remote is noticed.
async fn open_issues(client: &mut Client, project: &Project) -> GithubCounts {
    client
        .call::<LocalIssuesCounts>(GithubProjectParams {
            project_id: project.id.clone(),
        })
        .await
        .unwrap()
}

fn on_github(number: u32, title: &str) -> String {
    json!({
        "number": number,
        "title": title,
        "html_url": format!("https://github.com/cli/cli/issues/{number}"),
    })
    .to_string()
}

fn post(project: &Project, number: u32) -> LocalIssuePostParams {
    LocalIssuePostParams {
        project_id: project.id.clone(),
        number,
    }
}

#[tokio::test]
async fn issues_are_made_found_and_closed_without_gh() {
    gh().fail("", GhError::Missing);
    let (lab, mut client, project) = start().await;
    let first = create(
        &mut client,
        &project,
        "Crash on save",
        &["bug", "priority: low"],
    )
    .await;
    let second = create(
        &mut client,
        &project,
        "Dark theme",
        &["priority: high", "UI"],
    )
    .await;
    let third = create(&mut client, &project, "Slow start", &["bug"]).await;
    assert_eq!([first, second, third], [1, 2, 3]);

    let all = asked_for(&project, false, "");
    assert_eq!(listed(&mut client, all.clone()).await, [3, 2, 1]);
    let by_priority = GithubListParams {
        priority_first: Some(true),
        ..all
    };
    assert_eq!(listed(&mut client, by_priority).await, [2, 1, 3]);
    for (query, found) in [
        ("label:bug", &[3, 1][..]),
        ("label:\"priority: low\"", &[1]),
        ("label:ui", &[2]),
        ("THEME", &[2]),
        ("body slow", &[3]),
        ("nothing", &[]),
    ] {
        let params = asked_for(&project, false, query);
        assert_eq!(listed(&mut client, params).await, found, "{query}");
    }

    comment(&mut client, &project, 1, "Only with **big** files.").await;
    set_open(&mut client, &project, 1, false).await;
    assert_eq!(
        listed(&mut client, asked_for(&project, false, "")).await,
        [3, 2]
    );
    let closed = asked_for(&project, true, "big files");
    assert_eq!(listed(&mut client, closed).await, [1]);
    let counts = open_issues(&mut client, &project).await;
    assert_eq!((counts.issues, counts.pulls), (2, 0));

    let issue = client.call::<GithubIssueGet>(item(&project, 1)).await;
    let issue = issue.unwrap();
    assert_eq!(issue.markdown.as_deref(), Some("Body of Crash on save."));
    assert_eq!(issue.summary.state, GithubState::Completed);
    assert_eq!(
        (issue.summary.author.as_str(), issue.summary.comments),
        ("You", 1)
    );
    let [TimelineEntry::Comment(said), TimelineEntry::Event(closed)] = &issue.timeline[..] else {
        panic!("{:?}", issue.timeline);
    };
    assert_eq!(said.markdown.as_deref(), Some("Only with **big** files."));
    assert_eq!(closed.kind, GithubEventKind::Closed);

    set_open(&mut client, &project, 1, true).await;
    assert_eq!(
        listed(&mut client, asked_for(&project, false, "")).await,
        [3, 2, 1]
    );
    let meta = client
        .call::<GithubMetaGet>(GithubProjectParams {
            project_id: project.id.clone(),
        })
        .await
        .unwrap();
    let labels: Vec<&str> = meta
        .labels
        .iter()
        .map(|label| label.name.as_str())
        .collect();
    assert!(
        labels.contains(&"priority: medium") && labels.contains(&"UI"),
        "{labels:?}"
    );

    let missing = client.call::<GithubIssueGet>(item(&project, 9)).await;
    assert_eq!(missing.unwrap_err().code, ErrorCode::NotFound);
    let pulls = GithubListParams {
        kind: GithubKind::Pull,
        ..asked_for(&project, false, "")
    };
    let pulls = client.call::<GithubList>(pulls).await;
    assert_eq!(pulls.unwrap_err().code, ErrorCode::GithubUnavailable);
    assert!(gh().calls().is_empty(), "{:?}", gh().calls());
    lab.stop().await;
}

#[tokio::test]
async fn issues_outlast_a_restart_and_the_projects_removal() {
    let (lab, mut client, project) = start().await;
    create(&mut client, &project, "Crash on save", &[]).await;
    create(&mut client, &project, "Dark theme", &[]).await;
    let lab = lab.restart().await;
    let mut client = lab.client().await;
    assert_eq!(local(&mut client, &project).await, [2, 1]);

    client
        .call::<ProjectRemove>(ProjectRemoveParams {
            project_id: project.id.clone(),
            agreed: None,
        })
        .await
        .unwrap();
    let again = client.project(&lab.repo()).await;
    assert_ne!(again.id, project.id);
    assert_eq!(local(&mut client, &again).await, [2, 1]);
    assert_eq!(create(&mut client, &again, "Slow start", &[]).await, 3);
    lab.stop().await;
}

#[tokio::test]
async fn a_draft_is_posted_into_feresa() {
    let (lab, mut client, project) = start().await;
    let session = client.session(&project, false).await;
    let thread = chat(&mut client, &session).await;
    let mut claude = Server::start(lab.dir.path(), &thread);
    claude.initialize().await;
    let mut found = json!({"title": "[BUG] Crash on save", "body": "Steps.", "labels": ["bug", "priority: high"], "owner_brought_it_up": true});
    let (text, is_error) = claude.call_tool("draft_issue", found.clone()).await;
    assert!(!is_error, "{text}");
    let draft = draft_id_in(&text).unwrap().to_owned();
    assert!(local(&mut client, &project).await.is_empty());

    let mut window = lab.client().await;
    let (text, is_error) = claude
        .call_tool("post_issue", json!({"draft": draft}))
        .await;
    assert!(!is_error, "{text}");
    assert_eq!(
        text,
        format!("Posted {draft} as #1. It is kept only in Feresa on this PC, not on GitHub.")
    );
    let told = window.event::<OnLocalIssueChanged>().await;
    assert_eq!((told.project_id, told.number), (project.id.clone(), 1));
    let issue = client.call::<LocalIssueGet>(item(&project, 1)).await;
    let issue = issue.unwrap();
    assert_eq!(issue.summary.author, "Claude");
    assert_eq!(issue.markdown.as_deref(), Some("Steps."));
    assert_eq!(issue.summary.labels.len(), 2);

    found["owner_brought_it_up"] = json!(false);
    found["left_because"] = json!("big");
    found["why_not_now"] = json!("It takes another file format.");
    let (text, is_error) = claude.call_tool("draft_issue", found).await;
    assert!(!is_error, "{text}");
    let draft = draft_id_in(&text).unwrap();
    let kept =
        format!("Posted {draft} as #2. It is kept only in Feresa on this PC, not on GitHub.");
    assert_eq!(text, drafted_text(draft, &kept));
    assert_eq!(local(&mut client, &project).await, [2, 1]);
    assert!(gh().calls().is_empty());
    lab.stop().await;
}

#[tokio::test]
async fn a_remote_added_later_is_noticed_and_nothing_is_posted_by_itself() {
    let (lab, mut client, project) = start().await;
    create(&mut client, &project, "Crash on save", &[]).await;
    let mut window = lab.client().await;
    add_remote(&lab);
    assert_eq!(open_issues(&mut client, &project).await.issues, 1);
    let told = window.event::<OnProjectChanged>().await;
    let repo = told.github.expect("the project is on GitHub now");
    assert_eq!((repo.owner.as_str(), repo.repo.as_str()), ("cli", "cli"));
    assert_eq!(local(&mut client, &project).await, [1]);
    assert!(gh().calls().is_empty(), "{:?}", gh().calls());

    // From here on a new issue goes to GitHub.
    gh().reply("repos/cli/cli/issues", on_github(41, "Dark theme"));
    let made = client
        .call::<GithubCreateIssue>(GithubCreateIssueParams {
            project_id: project.id.clone(),
            title: "Dark theme".into(),
            body: String::new(),
            labels: Vec::new(),
            assignees: Vec::new(),
        })
        .await
        .unwrap();
    assert_eq!(made.number, 41);
    assert_eq!(local(&mut client, &project).await, [1]);
    lab.stop().await;
}

#[tokio::test]
async fn posting_one_to_github_takes_its_comments_and_leads_its_session_there() {
    let (lab, mut client, project) = start().await;
    let number = create(&mut client, &project, "Crash on save", &["bug"]).await;
    let closed = create(&mut client, &project, "Dark theme", &[]).await;
    comment(&mut client, &project, number, "Only with big files.").await;
    set_open(&mut client, &project, closed, false).await;
    let held = session_from(&mut client, &project, link(number, "Crash on save")).await;
    let refused = client.call::<LocalIssuePost>(post(&project, number)).await;
    assert_eq!(refused.unwrap_err().code, ErrorCode::GithubUnavailable);
    add_remote(&lab);
    open_issues(&mut client, &project).await;

    // Without an answer from gh nothing has changed.
    client
        .call::<LocalIssuePost>(post(&project, number))
        .await
        .unwrap_err();
    assert_eq!(local(&mut client, &project).await, [number]);
    let refused = client.call::<LocalIssuePost>(post(&project, closed)).await;
    assert_eq!(refused.unwrap_err().code, ErrorCode::Conflict);

    let before = gh().calls().len();
    gh().reply("repos/cli/cli/issues", on_github(41, "Crash on save"));
    let there = client.call::<LocalIssuePost>(post(&project, number)).await;
    let there = there.unwrap();
    assert_eq!(there.url, "https://github.com/cli/cli/issues/41");
    let calls = gh().calls();
    assert_eq!(calls.len(), before + 1);
    let sent: Value = calls[before].stdin_json();
    assert_eq!(sent["title"], "Crash on save");
    assert_eq!(sent["labels"], json!(["bug"]));
    assert_eq!(
        sent["body"],
        "Body of Crash on save.\n\n---\n\n**Comment**\n\nOnly with big files."
    );

    assert!(local(&mut client, &project).await.is_empty());
    let again = client.call::<LocalIssuePost>(post(&project, number)).await;
    assert_eq!(again.unwrap_err().code, ErrorCode::NotFound);
    assert_eq!(session(&mut client, &held.id).await.issue, Some(there));
    let thread = chat(&mut client, &held).await;
    let mut claude = Server::start(lab.dir.path(), &thread);
    claude.initialize().await;
    let (text, is_error) = claude
        .call_tool("read_local_issues", json!({"issue": number}))
        .await;
    assert!(is_error, "{text}");
    assert_eq!(
        text,
        "#1 is on GitHub now, as #41: https://github.com/cli/cli/issues/41"
    );
    lab.stop().await;
}

fn batch(issues: &[u64], status: StepStatus) -> ThreadEvent {
    ThreadEvent::Upsert {
        item: Item {
            id: ItemId(format!("batch-{issues:?}")),
            turn_id: None,
            parent_id: None,
            at_ms: 1,
            body: ItemBody::IssueBatch {
                issues: issues.to_vec(),
                kept: None,
                reason: "They go together.".into(),
                status,
            },
        },
    }
}

/// The issues the next finished card names, as the window is told.
async fn card(window: &mut Client) -> Option<Vec<KeptIssue>> {
    loop {
        if let ThreadEvent::Upsert { item } = window.event::<OnThreadEvent>().await.event
            && let ItemBody::IssueBatch {
                kept,
                status: StepStatus::Done,
                ..
            } = item.body
        {
            return kept;
        }
    }
}

#[tokio::test]
async fn a_proposed_batch_keeps_meaning_its_issues_once_there_is_a_remote() {
    let (mut lab, mut client, project) = start().await;
    create(&mut client, &project, "Crash on save", &[]).await;
    create(&mut client, &project, "Dark theme", &[]).await;
    let kept = |number, title: &str| KeptIssue {
        number,
        title: title.into(),
    };
    let session = client.session(&project, false).await;
    let (thread, agent) = lab.chat(&mut client, &session).await;
    client
        .call::<ThreadOpen>(ThreadOpenParams {
            thread_id: thread.clone(),
            tail: None,
        })
        .await
        .unwrap();
    agent.emit(batch(&[2, 1, 9], StepStatus::Running)).await;
    agent.emit(batch(&[2, 1, 9], StepStatus::Done)).await;
    let named = Some(vec![kept(2, "Dark theme"), kept(1, "Crash on save")]);
    assert_eq!(card(&mut client).await, named);

    // The driver sends the item again without them, and by now the numbers are GitHub's.
    add_remote(&lab);
    agent.emit(batch(&[2, 1, 9], StepStatus::Done)).await;
    assert_eq!(card(&mut client).await, named);
    agent.emit(batch(&[2, 1], StepStatus::Done)).await;
    assert_eq!(card(&mut client).await, None);

    gh().reply("repos/cli/cli/issues", on_github(14053, "Crash on save"));
    client
        .call::<LocalIssuePost>(post(&project, 1))
        .await
        .unwrap();
    let mut follow = async |issue| {
        let project_id = project.id.clone();
        let params = LocalIssueFollowParams { project_id, issue };
        client.call::<LocalIssueFollow>(params).await
    };
    let still_here = follow(kept(2, "Dark theme")).await.unwrap();
    assert_eq!((still_here.number, still_here.url.as_str()), (2, ""));
    let another = follow(kept(2, "Another device's")).await.unwrap_err();
    assert_eq!(another.code, ErrorCode::NotFound);

    let there = include_str!("fixtures/github/summary-issue-14053.json");
    let there = there.replace("\"author\":", "\"viewerDidAuthor\":true,\"author\":");
    gh().reply("query Summary(", there);
    let posted = follow(kept(1, "Crash on save")).await.unwrap();
    assert_eq!(posted.number, 14053);

    // One of each kind can have the same number, and both go in one session.
    let mut together = async |more: GithubLink| {
        let params = SessionCreateParams {
            project_id: project.id.clone(),
            title: None,
            worktree: false,
            from: Some(link(2, "Dark theme")),
            more_issues: vec![more],
        };
        client.call::<SessionCreate>(params).await
    };
    let theirs = GithubLink {
        url: "https://github.com/cli/cli/issues/2".into(),
        ..link(2, "Crash on save")
    };
    let made = together(theirs.clone()).await.unwrap();
    assert_eq!(made.more_issues, [theirs]);
    let twice = together(link(2, "Dark theme")).await.unwrap_err();
    assert_eq!(twice.code, ErrorCode::BadRequest);
    lab.stop().await;
}

#[tokio::test]
async fn an_issue_is_posted_once_when_pressed_twice() {
    let (lab, mut client, project) = start().await;
    create(&mut client, &project, "Crash on save", &[]).await;
    add_remote(&lab);
    open_issues(&mut client, &project).await;
    let gate = Arc::new(Semaphore::new(0));
    gh().reply_after(
        "repos/cli/cli/issues",
        gate.clone(),
        on_github(41, "Crash on save"),
    );
    let mut other = lab.client().await;
    let first = client.call::<LocalIssuePost>(post(&project, 1));
    let second = async {
        feresa_testing::until("GitHub is asked", || !gh().calls().is_empty()).await;
        let again = other.call::<LocalIssuePost>(post(&project, 1)).await;
        let said = other
            .call::<LocalIssueComment>(GithubCommentParams {
                project_id: project.id.clone(),
                number: 1,
                body: "Too late.".into(),
            })
            .await;
        gate.add_permits(1);
        (again, said)
    };
    let (first, (again, said)) = tokio::join!(first, second);
    assert_eq!(first.unwrap().number, 41);
    assert_eq!(again.unwrap_err().code, ErrorCode::Conflict);
    assert_eq!(said.unwrap_err().code, ErrorCode::Conflict);
    assert_eq!(gh().calls().len(), 1);
    lab.stop().await;
}

#[tokio::test]
async fn claude_reads_comments_and_closes_only_what_is_merged() {
    let (lab, mut client, project) = start().await;
    create(&mut client, &project, "Crash on save", &["bug"]).await;
    let session = session_from(&mut client, &project, link(1, "Crash on save")).await;
    let folder = Path::new(&session.workdir).to_owned();
    let thread = chat(&mut client, &session).await;
    let mut claude = Server::start(lab.dir.path(), &thread);
    claude.initialize().await;

    let (text, _) = claude.call_tool("read_local_issues", json!({})).await;
    assert_eq!(text, "#1 Crash on save [bug]");
    let (text, _) = claude
        .call_tool("read_local_issues", json!({"issue": 1}))
        .await;
    assert!(
        text.contains("Open, by You\n\nBody of Crash on save."),
        "{text}"
    );
    let (text, _) = claude
        .call_tool("read_local_issues", json!({"closed": true}))
        .await;
    assert_eq!(text, "No closed issues are kept on this PC.");

    let close = json!({"issue": 1, "comment": "Saved in parts now.", "state": "closed"});
    std::fs::write(folder.join("save.rs"), "one").unwrap();
    let (text, is_error) = claude.call_tool("update_local_issue", close.clone()).await;
    assert!(is_error && text.contains("not all committed"), "{text}");
    git(&folder, &["add", "save.rs"]);
    git(&folder, &["commit", "-q", "-m", "Save in parts"]);
    let (text, is_error) = claude.call_tool("update_local_issue", close.clone()).await;
    assert!(is_error && text.contains("not merged into main"), "{text}");
    let branch = session_branch(&folder);
    git(&folder, &["checkout", "-q", "--detach"]);
    let (text, is_error) = claude.call_tool("update_local_issue", close.clone()).await;
    assert!(is_error && text.contains("not merged into main"), "{text}");
    let issue = client.call::<LocalIssueGet>(item(&project, 1)).await;
    assert!(
        issue.unwrap().timeline.is_empty(),
        "a refusal changes nothing"
    );

    // A squash leaves the branch's own commit out of main.
    lab.git(&["merge", "-q", "--squash", &branch]);
    lab.git(&["commit", "-q", "-m", "Save in parts, squashed"]);
    std::fs::write(lab.repo().join("later.rs"), "two").unwrap();
    lab.git(&["add", "later.rs"]);
    lab.git(&["commit", "-q", "-m", "Later"]);
    let (text, is_error) = claude.call_tool("update_local_issue", close).await;
    assert!(!is_error, "{text}");
    assert_eq!(text, "Commented on #1. #1 is closed.");
    let issue = client.call::<LocalIssueGet>(item(&project, 1)).await;
    let issue = issue.unwrap();
    assert_eq!(issue.summary.state, GithubState::Completed);
    let TimelineEntry::Comment(said) = &issue.timeline[0] else {
        panic!("{:?}", issue.timeline);
    };
    assert_eq!(said.author, "Claude");
    lab.stop().await;
}

fn session_branch(folder: &Path) -> String {
    let branch = git(folder, &["branch", "--show-current"]);
    branch.trim().to_owned()
}

#[tokio::test]
async fn another_devices_issue_of_the_same_number_is_left_alone() {
    let (lab, mut client, project) = start().await;
    create(&mut client, &project, "Crash on save", &[]).await;
    let session = session_from(&mut client, &project, link(1, "Dark theme")).await;
    let thread = chat(&mut client, &session).await;
    let mut claude = Server::start(lab.dir.path(), &thread);
    claude.initialize().await;
    for (tool, arguments) in [
        ("read_local_issues", json!({"issue": 1})),
        ("update_local_issue", json!({"issue": 1, "state": "closed"})),
    ] {
        let (text, is_error) = claude.call_tool(tool, arguments).await;
        assert!(is_error && text.contains("another issue"), "{text}");
    }
    assert_eq!(local(&mut client, &project).await, [1]);
    let page = client
        .call::<LocalIssuesList>(asked_for(&project, false, ""))
        .await
        .unwrap();
    assert_eq!(page.items[0].session_id, None);

    add_remote(&lab);
    open_issues(&mut client, &project).await;
    gh().reply("repos/cli/cli/issues", on_github(41, "Crash on save"));
    client
        .call::<LocalIssuePost>(post(&project, 1))
        .await
        .unwrap();
    let after = self::session(&mut client, &session.id).await;
    assert_eq!(after.issue, Some(link(1, "Dark theme")));
    lab.stop().await;
}

#[tokio::test]
async fn work_merged_on_a_remote_counts_once_it_is_fetched() {
    let (lab, mut client, project) = start().await;
    create(&mut client, &project, "Crash on save", &[]).await;
    let session = session_from(&mut client, &project, link(1, "Crash on save")).await;
    let folder = Path::new(&session.workdir).to_owned();
    let thread = chat(&mut client, &session).await;
    let mut claude = Server::start(lab.dir.path(), &thread);
    claude.initialize().await;
    std::fs::write(folder.join("save.rs"), "one").unwrap();
    git(&folder, &["add", "save.rs"]);
    git(&folder, &["commit", "-q", "-m", "Save in parts"]);
    let close = json!({"issue": 1, "state": "closed"});
    let (text, is_error) = claude.call_tool("update_local_issue", close.clone()).await;
    assert!(is_error && text.contains("git fetch"), "{text}");
    git(&folder, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let (text, is_error) = claude.call_tool("update_local_issue", close).await;
    assert!(!is_error, "{text}");
    lab.stop().await;
}

#[tokio::test]
async fn a_folder_without_git_has_issues_and_sessions_from_them() {
    let (lab, mut client, _) = start().await;
    let folder = lab.folders.path().join("notes");
    std::fs::create_dir(&folder).unwrap();
    let project = client.project(&folder).await;
    assert!(!project.is_git);
    create(&mut client, &project, "Crash on save", &[]).await;
    let session = session_from(&mut client, &project, link(1, "Crash on save")).await;
    assert_eq!(session.worktree, None);
    assert_eq!(session.issue, Some(link(1, "Crash on save")));
    let page = client
        .call::<LocalIssuesList>(asked_for(&project, false, ""))
        .await
        .unwrap();
    assert_eq!(page.items[0].session_id, Some(session.id));
    lab.stop().await;
}

#[tokio::test]
async fn a_pull_request_closes_no_issue_of_github_for_a_local_one() {
    let (lab, mut client, project) = start().await;
    create(&mut client, &project, "Crash on save", &[]).await;
    let session = session_from(&mut client, &project, link(1, "Crash on save")).await;
    add_remote(&lab);
    open_issues(&mut client, &project).await;
    let none = include_str!("fixtures/github/preview-none.json");
    gh().reply("query Preview(", none);
    let preview = client
        .call::<GithubPrPreview>(GithubPrPreviewParams {
            session_id: session.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        (preview.title.as_str(), preview.body.as_str()),
        ("New session", "")
    );
    lab.stop().await;
}

async fn change(
    client: &mut Client,
    project: &Project,
    number: u32,
    change: GithubChange,
) -> Result<Empty, RpcError> {
    let params = GithubChangeParams {
        project_id: project.id.clone(),
        kind: GithubKind::Issue,
        number,
        change,
    };
    client.call::<LocalIssueChange>(params).await
}

async fn read(client: &mut Client, project: &Project, number: u32) -> GithubIssue {
    let issue = client.call::<LocalIssueGet>(item(project, number)).await;
    issue.unwrap()
}

fn label_names(issue: &GithubIssue) -> Vec<&str> {
    let labels = issue.summary.labels.iter();
    labels.map(|label| label.name.as_str()).collect()
}

#[tokio::test]
async fn a_renamed_issue_is_still_its_sessions_and_cards() {
    let (lab, mut client, project) = start().await;
    let old = "[BUG] Crash on save";
    create(&mut client, &project, old, &["priority: high"]).await;
    let held = session_from(&mut client, &project, link(1, old)).await;
    let new = "[FEATURE] Save without a crash";
    let title = |was: &str| GithubChange::Title {
        was: was.into(),
        title: new.into(),
    };
    let refused = change(&mut client, &project, 1, title("[BUG] Crash")).await;
    assert_eq!(refused.unwrap_err().code, ErrorCode::Conflict);
    change(&mut client, &project, 1, title(old)).await.unwrap();

    let issue = read(&mut client, &project, 1).await;
    assert_eq!(issue.summary.title, new);
    assert_eq!(label_names(&issue), ["feature", "priority: high"]);
    assert_eq!(issue.summary.session_id, Some(held.id.clone()));
    let held = session(&mut client, &held.id).await;
    assert_eq!(held.issue, Some(link(1, new)));

    // One started from a list that did not show the new title yet.
    let late = session_from(&mut client, &project, link(1, old)).await;
    assert_eq!(late.issue, Some(link(1, new)));

    // A card in a chat goes on naming it as it was.
    for title in [old, new] {
        let found = client
            .call::<LocalIssueFollow>(LocalIssueFollowParams {
                project_id: project.id.clone(),
                issue: KeptIssue {
                    number: 1,
                    title: title.into(),
                },
            })
            .await;
        assert_eq!(found.unwrap().title, new);
    }
    let other = client
        .call::<LocalIssueFollow>(LocalIssueFollowParams {
            project_id: project.id.clone(),
            issue: KeptIssue {
                number: 1,
                title: "Never its title".into(),
            },
        })
        .await;
    assert_eq!(other.unwrap_err().code, ErrorCode::NotFound);

    // Another category's label takes the title along.
    let docs = GithubChange::Label {
        name: "documentation".into(),
        on: true,
    };
    change(&mut client, &project, 1, docs).await.unwrap();
    let issue = read(&mut client, &project, 1).await;
    assert_eq!(issue.summary.title, "[DOCS] Save without a crash");
    assert_eq!(label_names(&issue), ["documentation", "priority: high"]);
    let held = session(&mut client, &held.id).await;
    assert_eq!(held.issue, Some(link(1, "[DOCS] Save without a crash")));
    lab.stop().await;
}

#[tokio::test]
async fn texts_of_a_kept_issue_are_edited_and_a_comment_deleted() {
    let (lab, mut client, project) = start().await;
    create(&mut client, &project, "Crash on save", &[]).await;
    comment(&mut client, &project, 1, "First").await;
    comment(&mut client, &project, 1, "Second").await;
    let ids = |issue: &GithubIssue| -> Vec<(String, String)> {
        let entries = issue.timeline.iter().filter_map(|entry| match entry {
            TimelineEntry::Comment(it) => Some((it.id.clone(), it.markdown.clone().unwrap())),
            _ => None,
        });
        entries.collect()
    };
    let before = read(&mut client, &project, 1).await;
    assert!(before.around.can_edit && !before.around.edited && !before.around.can_react);
    let (first, second) = (ids(&before)[0].0.clone(), ids(&before)[1].0.clone());

    let body = |was: &str| GithubChange::Body {
        was: was.into(),
        body: "New".into(),
    };
    let refused = change(&mut client, &project, 1, body("Something else")).await;
    assert_eq!(refused.unwrap_err().code, ErrorCode::Conflict);
    let was = before.markdown.clone().unwrap();
    change(&mut client, &project, 1, body(&was)).await.unwrap();
    let edit = |was: &str| GithubChange::EditComment {
        id: first.clone(),
        was: was.into(),
        body: "First, better".into(),
    };
    let refused = change(&mut client, &project, 1, edit("Else")).await;
    assert_eq!(refused.unwrap_err().code, ErrorCode::Conflict);
    change(&mut client, &project, 1, edit("First"))
        .await
        .unwrap();
    let delete = GithubChange::DeleteComment { id: second };
    change(&mut client, &project, 1, delete.clone())
        .await
        .unwrap();
    let gone = change(&mut client, &project, 1, delete).await;
    assert_eq!(gone.unwrap_err().code, ErrorCode::NotFound);

    let after = read(&mut client, &project, 1).await;
    assert_eq!(after.markdown.as_deref(), Some("New"));
    assert!(after.around.edited);
    assert_eq!(ids(&after), [(first, "First, better".to_owned())]);
    assert_eq!(after.summary.comments, 1);

    let lock = GithubChange::Locked { on: true };
    let refused = change(&mut client, &project, 1, lock).await;
    assert_eq!(refused.unwrap_err().code, ErrorCode::BadRequest);
    assert!(gh().calls().is_empty(), "{:?}", gh().calls());
    lab.stop().await;
}

#[tokio::test]
async fn a_kept_issue_closes_as_not_planned_or_a_duplicate() {
    let (lab, mut client, project) = start().await;
    for title in ["Crash on save", "Crash when saving"] {
        create(&mut client, &project, title, &[]).await;
    }
    let close = |number, closed_as, duplicate_of| GithubSetStateParams {
        project_id: project.id.clone(),
        kind: GithubKind::Issue,
        number,
        open: false,
        closed_as: Some(closed_as),
        duplicate_of,
    };
    for (of, code) in [
        (None, ErrorCode::BadRequest),
        (Some(2), ErrorCode::BadRequest),
        (Some(9), ErrorCode::NotFound),
    ] {
        let params = close(2, GithubClosedAs::Duplicate, of);
        let refused = client.call::<LocalIssueSetState>(params).await;
        assert_eq!(refused.unwrap_err().code, code, "{of:?}");
    }
    let params = close(2, GithubClosedAs::Duplicate, Some(1));
    let closed = client.call::<LocalIssueSetState>(params).await.unwrap();
    assert_eq!(closed.state, GithubState::Closed);
    let issue = read(&mut client, &project, 2).await;
    assert_eq!(issue.closed_as, Some(GithubClosedAs::Duplicate));
    assert_eq!(
        issue.duplicate_of.map(|it| (it.number, it.state)),
        Some((1, Some(GithubState::Open)))
    );
    let [TimelineEntry::Event(event)] = &issue.timeline[..] else {
        panic!("{:?}", issue.timeline);
    };
    assert_eq!(
        event.subject.as_deref(),
        Some("a duplicate of #1 Crash on save")
    );

    set_open(&mut client, &project, 2, true).await;
    let issue = read(&mut client, &project, 2).await;
    assert_eq!((issue.closed_as, issue.duplicate_of), (None, None));
    let params = close(2, GithubClosedAs::NotPlanned, None);
    let closed = client.call::<LocalIssueSetState>(params).await.unwrap();
    assert_eq!(closed.state, GithubState::Closed);
    lab.stop().await;
}
