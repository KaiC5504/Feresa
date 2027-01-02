//! Pull requests chats hand over: when Feresa merges one, when it does not and who hears of it, and
//! what follows a merge: the project's command and the install of its iPhone app.

#[path = "common/lab.rs"]
mod lab;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use feresa_agents::Input;
use feresa_core::github::{FakeGh, GhOutput};
use feresa_core::store::{sessions, trips};
use feresa_core::trips::Cause;
use feresa_core::{CoreConfig, LandingTimes};
use feresa_protocol::*;
use feresa_testing::until;
use lab::{Agent, Client, Lab};
use serde_json::{Value, json};

const TIMEOUT: Duration = Duration::from_secs(120);
const MERGES: &str = "pr merge 12";

thread_local! {
    // Each test runs on a thread of its own, and so does the core it starts.
    static GH: Arc<FakeGh> = FakeGh::new();
}

fn gh() -> Arc<FakeGh> {
    GH.with(Arc::clone)
}

fn set_up(config: &mut CoreConfig) {
    config.gh = gh();
    config.landing = LandingTimes {
        look_every: Duration::from_millis(20),
        checks_appear: Duration::ZERO,
        runs_appear: Duration::ZERO,
        old_failures: Duration::ZERO,
        install_again: Duration::from_millis(20),
        ..LandingTimes::default()
    };
}

const NEVER: Duration = Duration::from_secs(60 * 60);

fn checks_may_come(config: &mut CoreConfig) {
    set_up(config);
    config.landing.checks_appear = NEVER;
}

fn runs_may_come(config: &mut CoreConfig) {
    set_up(config);
    config.landing.runs_appear = NEVER;
}

fn tries_once(config: &mut CoreConfig) {
    set_up(config);
    config.landing.install_again = NEVER;
}

fn looks_when_told(config: &mut CoreConfig) {
    set_up(config);
    config.landing.look_every = NEVER;
}

fn answer(repository: &Value) -> String {
    json!({"data": {"repository": repository}}).to_string()
}

fn check(name: &str, status: &str, conclusion: Option<&str>) -> Value {
    json!({
        "__typename": "CheckRun",
        "name": name,
        "status": status,
        "conclusion": conclusion,
        "startedAt": "2026-12-01T00:00:00Z",
        "completedAt": null,
        "detailsUrl": null,
        "checkSuite": null,
    })
}

const PASSED: (&str, Option<&str>) = ("COMPLETED", Some("SUCCESS"));
const FAILED: (&str, Option<&str>) = ("COMPLETED", Some("FAILURE"));
const RUNS: (&str, Option<&str>) = ("IN_PROGRESS", None);

/// Pull request 12 as GitHub has it, with these checks on its newest commit.
fn pull_is(state: &str, head: &str, checks: &[(&str, Option<&str>)]) {
    pull_is_from(state, head, checks, false);
}

fn pull_is_from(state: &str, head: &str, checks: &[(&str, Option<&str>)], fork: bool) {
    let (pulls, now) = github_says(12, state, head, checks, fork);
    gh().reply("query BranchPulls(", pulls);
    gh().reply("number=12", now);
}

/// What GitHub says of a branch's pull request, and of the pull request now.
fn github_says(
    number: u32,
    state: &str,
    head: &str,
    checks: &[(&str, Option<&str>)],
    fork: bool,
) -> (String, String) {
    let pull = json!({
        "number": number,
        "title": "Fix it",
        "url": format!("https://github.com/o/app/pull/{number}"),
        "state": state,
        "isCrossRepository": fork,
    });
    let pulls = json!({"defaultBranchRef": {"name": "main"}, "pullRequests": {"nodes": [pull]}});
    let counts: Vec<Value> = checks
        .iter()
        .map(|(status, end)| json!({"state": end.unwrap_or(status), "count": 1}))
        .collect();
    let nodes: Vec<Value> = checks
        .iter()
        .enumerate()
        .map(|(at, (status, end))| check(&format!("check {}", at + 1), status, *end))
        .collect();
    let contexts = json!({
        "checkRunCountsByState": counts,
        "statusContextCountsByState": [],
        "pageInfo": {"hasNextPage": false},
        "nodes": nodes,
    });
    let commit = json!({"commit": {"statusCheckRollup": {"contexts": contexts}}});
    let now = json!({"pullRequest": {
        "state": state,
        "headRefOid": head,
        "isCrossRepository": fork,
        "lastCommit": {"nodes": [commit]},
    }});
    (answer(&pulls), answer(&now))
}

/// The workflow runs of the commit, the newest first.
fn runs_are(runs: &[(&str, Option<&str>)]) {
    let workflow = |id| {
        let (status, end) = runs[id];
        let name = format!("workflow {}", id + 1);
        json!({"workflow_id": id, "event": "push", "name": name, "status": status, "conclusion": end})
    };
    let runs: Vec<Value> = (0..runs.len()).map(workflow).collect();
    gh().reply("actions/runs", json!({"workflow_runs": runs}).to_string());
}

const SUCCEEDED: (&str, Option<&str>) = ("completed", Some("success"));
const BROKE: (&str, Option<&str>) = ("completed", Some("failure"));
const GOING: (&str, Option<&str>) = ("in_progress", None);

/// The merges asked of GitHub.
fn merges() -> Vec<Vec<String>> {
    let calls = gh().calls().into_iter();
    let calls = calls.filter(|call| call.line().contains(MERGES));
    calls.map(|call| call.args).collect()
}

fn looks() -> usize {
    let calls = gh().calls().into_iter();
    calls
        .filter(|call| call.line().contains("query Landing("))
        .count()
}

/// Feresa has looked at GitHub, as it is now, from beginning to end.
async fn has_looked() {
    let before = looks();
    until("Feresa looks at GitHub twice more", || {
        looks() >= before + 2
    })
    .await;
}

struct Another {
    session: Session,
    head: String,
}

fn other_is(head: &str, check: (&str, Option<&str>)) {
    let (_, now) = github_says(13, "OPEN", head, &[check], false);
    gh().reply("number=13", now);
}

struct Work {
    lab: Lab,
    client: Client,
    project: Project,
    session: Session,
    chat: ThreadId,
    agent: Agent,
    head: String,
}

impl Work {
    /// A chat at work in a worktree of its own, whose branch ends at `head`.
    async fn new() -> Work {
        Work::with(set_up).await
    }

    async fn with(set_up: fn(&mut CoreConfig)) -> Work {
        let lab = Lab::with(set_up).await;
        lab.git(&["remote", "add", "origin", "https://github.com/o/app.git"]);
        runs_are(&[SUCCEEDED]);
        gh().reply(MERGES, "");
        let work = Work::begins(lab).await;
        work.is_pushed();
        work.lab.github();
        work
    }

    /// The same in a project without a remote.
    async fn local() -> Work {
        Work::begins(Lab::with(set_up).await).await
    }

    async fn begins(mut lab: Lab) -> Work {
        let mut client = lab.client().await;
        let project = client.project(&lab.repo()).await;
        let session = client.session(&project, true).await;
        let (chat, agent) = lab.chat(&mut client, &session).await;
        let head = lab::git(
            Path::new(&session.workdir),
            &["commit", "-q", "--allow-empty", "-m", "work"],
        );
        assert_eq!(head, "");
        let head = lab::git(Path::new(&session.workdir), &["rev-parse", "HEAD"]);
        let mut work = Work {
            lab,
            client,
            project,
            session,
            chat,
            agent,
            head: head.trim().to_owned(),
        };
        assert_eq!(work.is_told().await, "go");
        work
    }

    /// As git knows the branch after a push.
    fn is_pushed(&self) {
        let workdir = Path::new(&self.session.workdir);
        let branch = lab::git(workdir, &["branch", "--show-current"]);
        let pushed = format!("refs/remotes/origin/{}", branch.trim());
        self.lab.git(&["update-ref", &pushed, &self.head]);
    }

    async fn hands_over(&mut self) -> Result<String, RpcError> {
        self.asks(false).await
    }

    async fn asks(&mut self, cancel: bool) -> Result<String, RpcError> {
        let params = LandingAskParams {
            thread_id: self.chat.clone(),
            subject: "Merge: it works (#12)".into(),
            body: "It did not before.".into(),
            cancel,
        };
        let said = self.client.call::<LandingAsk>(params).await?;
        Ok(said.text)
    }

    /// Another session of the project, whose pull request 13 waits for its checks.
    async fn another_waits(&mut self) -> (Another, ThreadId, Agent) {
        let project = self.project.clone();
        let session = self.client.session(&project, true).await;
        let (chat, agent) = self.lab.chat(&mut self.client, &session).await;
        let folder = Path::new(&session.workdir);
        lab::git(folder, &["commit", "-q", "--allow-empty", "-m", "other"]);
        let head = lab::git(folder, &["rev-parse", "HEAD"]).trim().to_owned();
        let branch = lab::git(folder, &["branch", "--show-current"]);
        let (pulls, _) = github_says(13, "OPEN", &head, &[], false);
        gh().reply(&format!("branch={}", branch.trim()), pulls);
        other_is(&head, RUNS);
        gh().reply("pr merge 13", "");
        let params = LandingAskParams {
            thread_id: chat.clone(),
            subject: "Merge: the other (#13)".into(),
            body: "It is there.".into(),
            cancel: false,
        };
        self.client.call::<LandingAsk>(params).await.unwrap();
        (Another { session, head }, chat, agent)
    }

    /// What the bar over the message box shows of this session.
    async fn until_shown(&mut self, what: &str, mut is_it: impl FnMut(Option<&Landing>) -> bool) {
        let started = Instant::now();
        loop {
            let all = self.waiting().await;
            let its = all.iter().find(|it| it.session_id == self.session.id);
            if is_it(its) {
                return;
            }
            assert!(started.elapsed() < TIMEOUT, "{what}: {its:?}");
            feresa_testing::look_again().await;
        }
    }

    async fn ends_turn(&self) {
        let turn_id = TurnId("t1".into());
        let ended = ThreadEvent::TurnEnded {
            turn_id,
            outcome: TurnOutcome::Completed,
            usage: None,
        };
        self.agent.emit(ended).await;
        let status = ThreadStatus::Idle;
        self.agent.emit(ThreadEvent::Status { status }).await;
    }

    /// The next message Feresa sends the chat's Claude.
    async fn is_told(&mut self) -> String {
        loop {
            let input = tokio::time::timeout(TIMEOUT, self.agent.input.recv()).await;
            if let Some(Input::Send { text, .. }) = input.expect("a message") {
                return text;
            }
        }
    }

    fn was_told_nothing(&mut self) {
        while let Ok(input) = self.agent.input.try_recv() {
            assert!(!matches!(input, Input::Send { .. }), "the chat was woken");
        }
    }

    async fn waiting(&mut self) -> Vec<Landing> {
        self.client.call::<LandingList>(Empty {}).await.unwrap()
    }

    async fn until_nothing_waits(&mut self) {
        let started = Instant::now();
        while !self.waiting().await.is_empty() {
            assert!(started.elapsed() < TIMEOUT, "it still waits");
            feresa_testing::look_again().await;
        }
    }

    async fn runs_after_a_merge(&mut self, command: &str) {
        self.follows(Some(command.into()), None).await;
    }

    /// An app that is built from `ios` alone.
    async fn installs_after_a_merge(&mut self, command: &str) {
        let app = AppInstall {
            command: command.into(),
            paths: vec!["./ios/".into()],
        };
        self.follows(None, Some(app)).await;
    }

    async fn follows(&mut self, after_merge: Option<String>, app_install: Option<AppInstall>) {
        let params = SetStartSettingsParams {
            project_id: self.project.id.clone(),
            skill: None,
            files: Vec::new(),
            after_merge,
            after_merge_about: None,
            app_install,
        };
        let set = self.client.call::<ProjectSetStartSettings>(params).await;
        set.unwrap();
    }

    /// Commits this file and hands it over, with its checks still running.
    async fn lands(&mut self, file: &str) {
        self.commits(file);
        pull_is("OPEN", &self.head, &[RUNS]);
        self.hands_over().await.unwrap();
    }

    fn commits(&mut self, file: &str) {
        self.commits_here(file);
        self.is_pushed();
        self.is_on_github();
    }

    /// For the next commit.
    fn writes(&self, file: &str, text: &str) {
        let path = Path::new(&self.session.workdir).join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn commits_here(&mut self, file: &str) {
        let folder = Path::new(&self.session.workdir);
        let path = folder.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &self.head).unwrap();
        lab::git(folder, &["add", "-A"]);
        lab::git(folder, &["commit", "-q", "-m", file]);
        self.head = lab::git(folder, &["rev-parse", "HEAD"]).trim().to_owned();
    }

    /// Merges the work into the main branch in the project's folder, and returns its newest commit.
    fn is_merged_here(&self) -> String {
        self.lab.git(&[
            "merge",
            "-q",
            "--no-ff",
            "-m",
            "Merge: it works",
            &self.head,
        ]);
        self.lab.git_says(&["rev-parse", "main"]).trim().to_owned()
    }

    fn passes(&self) {
        pull_is("OPEN", &self.head, &[PASSED]);
    }

    /// The path of a file beside the project, as a command writes it.
    fn beside(&self, name: &str) -> (PathBuf, String) {
        let path = self.lab.repo().with_file_name(name);
        let text = path.to_str().unwrap().replace('\\', "/");
        (path, text)
    }

    /// The session is there to fix a failure. Returns what its Claude says once it did.
    async fn is_to_fix(&mut self) -> TripFixedParams {
        let (project, session) = (self.project.id.clone(), self.session.id.clone());
        let begun = self.lab.core().store.call(move |db| {
            let cause = Cause {
                kind: TripKind::Path,
                name: "package.json".into(),
                python: None,
                in_project: true,
            };
            for chat in ["one", "two"] {
                trips::add(db, &cause, &project, &ThreadId(chat.into()), trips_now())?;
            }
            let trip = trips::listed(db, trips_now())?.remove(0);
            trips::begin_fix(db, &trip.id, &session)
        });
        begun.await.unwrap();
        TripFixedParams {
            thread_id: self.chat.clone(),
            done: "The script has the right path".into(),
            answer: None,
        }
    }

    /// How the session's fix of the one failure stands.
    async fn fix(&mut self) -> TripFix {
        let list = self.client.call::<TripsList>(Empty {}).await.unwrap();
        list[0].fix.clone().unwrap()
    }

    /// Claude says that the work is finished.
    async fn finishes(&mut self) -> FinishReport {
        let done = Completed {
            issue: None,
            done: vec!["It works".into()],
        };
        let card = FinishCard {
            summary: "Made it work.".into(),
            completed: vec![done],
            how_to_test: vec!["Open it".into()],
        };
        let params = SessionFinishParams {
            thread_id: self.chat.clone(),
            scratch_repositories: None,
            card: Some(card),
        };
        self.client.call::<SessionFinish>(params).await.unwrap()
    }

    async fn is_safe(&mut self) -> bool {
        self.now().await.safe_to_remove
    }

    async fn now(&mut self) -> Session {
        let params = SessionListParams { project_id: None };
        let sessions = self.client.call::<SessionList>(params).await.unwrap();
        let mut sessions = sessions.into_iter();
        sessions.find(|it| it.id == self.session.id).unwrap()
    }

    /// Only once the core has heard that the turn ended.
    async fn until_it_waits_for(&mut self, what: &str) {
        let started = Instant::now();
        loop {
            let session = self.now().await;
            let waits = session.waiting.and_then(|it| it.what);
            if waits.as_deref() == Some(what) {
                return;
            }
            let status = session.status;
            assert!(started.elapsed() < TIMEOUT, "{status:?}, for {waits:?}");
            feresa_testing::look_again().await;
        }
    }

    /// GitHub has the work on its main branch, for the next fetch.
    fn is_on_github(&self) {
        let github = self.lab.github();
        self.lab
            .git(&["init", "-q", "--bare", "-b", "main", &github]);
        let work = format!("{}:refs/heads/main", self.head);
        self.lab.git(&["push", "-q", &github, &work]);
    }

    async fn has_card(&mut self) -> bool {
        let items = self.items().await;
        let mut bodies = items.iter().map(|item| &item.body);
        bodies.any(|it| matches!(it, ItemBody::SafeToRemove { .. }))
    }

    /// The card Feresa put in the chat by itself.
    async fn until_card(&mut self) -> ItemBody {
        let started = Instant::now();
        loop {
            let items = self.items().await.into_iter().map(|item| item.body);
            let mut cards = items.filter(|it| matches!(it, ItemBody::SafeToRemove { .. }));
            if let Some(card) = cards.next() {
                return card;
            }
            while let Ok(input) = self.agent.input.try_recv() {
                if let Input::Send { text, .. } = input {
                    panic!("the chat was woken in place of a card: {text}");
                }
            }
            assert!(started.elapsed() < TIMEOUT, "no card");
            feresa_testing::look_again().await;
        }
    }

    async fn deletes_the_session(&mut self) {
        let params = SessionDeleteParams {
            session_id: self.session.id.clone(),
            delete_branch: false,
            force: true,
            agreed: None,
        };
        self.client.call::<SessionDelete>(params).await.unwrap();
    }

    /// The lines in the chat that Feresa put there.
    async fn lines(&mut self) -> Vec<String> {
        let items = self.items().await.into_iter();
        items
            .filter_map(|item| match item.body {
                ItemBody::Notice { text, .. } => Some(text),
                _ => None,
            })
            .collect()
    }

    async fn items(&mut self) -> Vec<Item> {
        let params = ThreadItemsParams {
            thread_id: self.chat.clone(),
            start: 0,
            limit: 100,
        };
        self.client.call::<ThreadItems>(params).await.unwrap()
    }

    async fn until_line(&mut self, part: &str) {
        self.until_lines(part, 1).await;
    }

    async fn until_lines(&mut self, part: &str, many: usize) {
        let started = Instant::now();
        while count(&self.lines().await, part) < many {
            assert!(started.elapsed() < TIMEOUT, "no {many} with {part:?}");
            feresa_testing::look_again().await;
        }
    }
}

/// All that a window is shown until the bar goes.
async fn until_over(window: &mut Client) -> Vec<Landing> {
    let mut shown = Vec::new();
    while let Some(now) = window.event::<OnLandingChanged>().await.now {
        shown.push(now);
    }
    shown
}

#[tokio::test]
async fn it_merges_once_every_check_has_passed_and_leaves_the_chat_alone() {
    let mut work = Work::new().await;
    let mut window = work.lab.client().await;
    pull_is("OPEN", &work.head, &[PASSED, RUNS]);
    let said = work.hands_over().await.unwrap();
    assert!(said.contains("merges #12"), "{said}");
    assert!(said.contains("propose_after_merge"), "{said}");
    work.ends_turn().await;

    let counted = loop {
        let now = window.event::<OnLandingChanged>().await.now.unwrap();
        if now.total > 0 {
            break now;
        }
    };
    assert_eq!(
        (counted.pull, counted.done, counted.total),
        (Some(12), 1, 2)
    );
    assert_eq!(counted.session_id, work.session.id);
    assert_eq!(work.waiting().await, [counted]);
    has_looked().await;
    assert!(merges().is_empty());

    pull_is("OPEN", &work.head, &[PASSED, PASSED]);
    let shown = until_over(&mut window).await;
    let last = shown.last().map(|it| (it.merged, it.pull, it.done));
    assert_eq!(last, Some((true, Some(12), 2)));
    assert_eq!(shown.iter().filter(|it| it.merged).count(), 1);
    work.until_line("Merged #12").await;
    let merged = merges();
    assert_eq!(merged.len(), 1);
    assert_eq!(
        merged[0],
        [
            "pr",
            "merge",
            "12",
            "-R",
            "o/app",
            "--merge",
            &format!("--match-head-commit={}", work.head),
            "--subject=Merge: it works (#12)",
            "--body=It did not before.",
        ]
    );
    assert!(work.waiting().await.is_empty());
    work.was_told_nothing();
    work.lab.stop().await;
}

/// A job that needs another one is no check before that one has ended.
#[tokio::test]
async fn it_waits_for_a_run_whose_listed_checks_have_all_passed() {
    let mut work = Work::new().await;
    pull_is("OPEN", &work.head, &[PASSED]);
    runs_are(&[SUCCEEDED, GOING]);
    work.hands_over().await.unwrap();
    has_looked().await;
    assert!(merges().is_empty());
    runs_are(&[SUCCEEDED, SUCCEEDED]);
    work.until_nothing_waits().await;
    assert_eq!(merges().len(), 1);
    work.lab.stop().await;
}

#[tokio::test]
async fn a_failed_check_wakes_the_chat_and_merges_nothing() {
    let mut work = Work::new().await;
    pull_is("OPEN", &work.head, &[PASSED, FAILED]);
    // The rest of the run may fail too, and is told with it.
    runs_are(&[GOING]);
    work.hands_over().await.unwrap();
    work.ends_turn().await;
    has_looked().await;
    work.was_told_nothing();
    runs_are(&[SUCCEEDED]);
    let told = work.is_told().await;
    assert!(
        told.starts_with("From Feresa: #12 was not merged"),
        "{told}"
    );
    assert!(told.contains("check 2"), "{told}");
    assert!(!told.contains("check 1"), "{told}");
    let shown = until_over(&mut work.client).await;
    let last = shown.last().unwrap();
    assert_eq!(last.failed.as_deref(), Some("Failed: check 2"));
    let states: Vec<CheckState> = last.checks.iter().map(|it| it.state).collect();
    assert_eq!(states, [CheckState::Success, CheckState::Failure]);
    assert!(merges().is_empty());

    pull_is("OPEN", &work.head, &[PASSED, RUNS]);
    work.hands_over().await.unwrap();
    work.until_shown("the failed check runs again", |it| {
        let checks = it.map(|it| it.checks.as_slice()).unwrap_or_default();
        let again = checks.iter().filter(|it| it.again);
        again.map(|it| it.name.as_str()).eq(["check 2"])
    })
    .await;
    work.lab.stop().await;
}

/// A workflow GitHub cannot read fails without a job, so no check says so.
#[tokio::test]
async fn a_run_that_failed_without_a_check_wakes_the_chat_too() {
    let mut work = Work::new().await;
    pull_is("OPEN", &work.head, &[]);
    runs_are(&[SUCCEEDED, BROKE]);
    work.hands_over().await.unwrap();
    work.ends_turn().await;
    let told = work.is_told().await;
    assert!(told.contains("checks failed: workflow 2."), "{told}");
    assert!(merges().is_empty());
    work.lab.stop().await;
}

#[tokio::test]
async fn it_waits_while_checks_may_still_come() {
    let mut work = Work::with(checks_may_come).await;
    pull_is("OPEN", &work.head, &[PASSED]);
    work.hands_over().await.unwrap();
    has_looked().await;
    assert!(merges().is_empty());
    work.lab.stop().await;
}

#[tokio::test]
async fn it_waits_for_the_first_run_of_a_project_with_workflows() {
    let mut work = Work::with(runs_may_come).await;
    pull_is("OPEN", &work.head, &[]);
    runs_are(&[]);
    let workflows = Path::new(&work.session.workdir).join(".github/workflows");
    std::fs::create_dir_all(&workflows).unwrap();
    std::fs::write(workflows.join("ci.yml"), "on: push").unwrap();
    work.hands_over().await.unwrap();
    has_looked().await;
    assert!(merges().is_empty());
    runs_are(&[SUCCEEDED]);
    work.until_line("Merged #12").await;
    work.lab.stop().await;
}

#[tokio::test]
async fn one_that_is_closed_goes_back_and_one_the_owner_merged_is_done() {
    let mut work = Work::new().await;
    let mut window = work.lab.client().await;
    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();
    work.ends_turn().await;
    pull_is("CLOSED", &work.head, &[RUNS]);
    let told = work.is_told().await;
    assert!(told.contains("closed without being merged"), "{told}");
    work.until_nothing_waits().await;
    let shown = until_over(&mut window).await;
    assert!(!shown.is_empty() && shown.iter().all(|it| !it.merged));

    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();
    pull_is("MERGED", &work.head, &[RUNS]);
    work.until_line("#12 is merged").await;
    assert!(until_over(&mut window).await.last().unwrap().merged);
    assert!(merges().is_empty());
    work.lab.stop().await;
}

#[tokio::test]
async fn nothing_is_merged_for_a_session_that_was_deleted() {
    let mut work = Work::new().await;
    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();
    work.deletes_the_session().await;
    pull_is("OPEN", &work.head, &[PASSED]);
    work.until_nothing_waits().await;
    assert!(merges().is_empty());
    work.lab.stop().await;
}

#[tokio::test]
async fn commits_that_were_not_handed_over_are_not_merged() {
    let mut work = Work::new().await;
    pull_is("OPEN", "0123456789abcdef", &[PASSED]);
    let refused = work.hands_over().await.unwrap_err();
    assert!(refused.message.contains("Push first"), "{refused:?}");

    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();
    pull_is("OPEN", "0123456789abcdef", &[PASSED]);
    // Its Claude is still at work, and may hand the new ones over yet.
    has_looked().await;
    assert_eq!(work.waiting().await.len(), 1);
    work.ends_turn().await;
    let told = work.is_told().await;
    assert!(told.contains("newer commits"), "{told}");
    assert!(merges().is_empty());
    work.lab.stop().await;
}

#[tokio::test]
async fn a_pull_request_from_a_fork_is_left_to_the_owner() {
    let mut work = Work::new().await;
    pull_is_from("OPEN", &work.head, &[PASSED], true);
    let refused = work.hands_over().await.unwrap_err();
    assert!(refused.message.contains("no open pull"), "{refused:?}");

    // A session started from one is linked to it, whatever its branch.
    pull_is("OPEN", &work.head, &[PASSED]);
    let (_, now) = github_says(12, "OPEN", &work.head, &[PASSED], true);
    gh().reply("query Landing(", now);
    let refused = work.hands_over().await.unwrap_err();
    assert!(refused.message.contains("from a fork"), "{refused:?}");
    assert!(work.waiting().await.is_empty());
    assert!(merges().is_empty());
    work.lab.stop().await;
}

#[tokio::test]
async fn what_github_refuses_to_merge_goes_back_to_the_chat() {
    let mut work = Work::new().await;
    pull_is("OPEN", &work.head, &[PASSED]);
    let refusal = GhOutput {
        status: 1,
        stdout: Vec::new(),
        stderr: b"Pull request is not mergeable".to_vec(),
    };
    gh().reply_with(MERGES, refusal);
    work.hands_over().await.unwrap();
    work.ends_turn().await;
    let told = work.is_told().await;
    assert!(told.contains("is not mergeable"), "{told}");
    assert_eq!(merges().len(), 3);
    work.lab.stop().await;
}

#[tokio::test]
async fn the_owner_and_the_chat_can_call_it_off() {
    let mut work = Work::new().await;
    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();
    let params = LandingCancelParams {
        session_id: work.session.id.clone(),
    };
    let again = params.clone();
    work.client.call::<LandingCancel>(params).await.unwrap();
    work.until_line("You called off the merge of #12").await;
    assert!(work.client.call::<LandingCancel>(again).await.is_err());

    work.hands_over().await.unwrap();
    let said = work.asks(true).await.unwrap();
    assert!(said.contains("does not merge #12"), "{said}");
    assert!(work.waiting().await.is_empty());
    work.lab.stop().await;
}

/// The owner deletes a session as soon as it says that it is safe to remove.
#[tokio::test]
async fn a_session_is_safe_to_remove_only_once_the_merge_and_its_command_are_done() {
    let mut work = Work::new().await;
    work.runs_after_a_merge("until [ -f go ]; do sleep 0.1; done")
        .await;
    pull_is("OPEN", &work.head, &[RUNS]);
    let said = work.hands_over().await.unwrap();
    assert!(said.contains("Never say now"), "{said}");
    let report = work.finishes().await;
    assert!(!report.safe && report.later, "{report:?}");
    assert_eq!(
        report.left,
        ["Feresa still waits to merge pull request #12."]
    );
    assert!(report.text().starts_with("Not safe to remove yet"));
    work.ends_turn().await;
    assert!(!work.is_safe().await);
    work.until_it_waits_for("the checks of #12").await;

    work.is_on_github();
    pull_is("OPEN", &work.head, &[PASSED]);
    work.until_line("Merged #12").await;
    assert!(!work.is_safe().await);
    assert_eq!(work.now().await.waiting, None);
    let report = work.finishes().await;
    assert!(!report.safe && report.later, "{report:?}");
    assert!(report.left[0].contains("after a merge"), "{report:?}");

    std::fs::write(work.lab.repo().join("go"), "").unwrap();
    let card = work.until_card().await;
    let ItemBody::SafeToRemove {
        summary,
        facts,
        completed,
        how_to_test,
        status,
        ..
    } = card
    else {
        panic!("{card:?}");
    };
    assert_eq!(summary, "Made it work.");
    assert_eq!(completed[0].done, ["It works"]);
    assert_eq!(how_to_test, ["Open it"]);
    assert_eq!(status, StepStatus::Done);
    assert_eq!(facts[0], "All work is committed and merged into main");
    assert!(work.is_safe().await);
    work.was_told_nothing();
    work.lab.stop().await;
}

#[tokio::test]
async fn what_is_left_after_the_merge_wakes_the_chat_and_shows_no_card() {
    let mut work = Work::new().await;
    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();
    assert!(work.finishes().await.later);
    work.ends_turn().await;
    let forgotten = Path::new(&work.session.workdir).join("forgotten.txt");
    std::fs::write(forgotten, "").unwrap();
    work.is_on_github();
    pull_is("OPEN", &work.head, &[PASSED]);
    let told = work.is_told().await;
    assert!(told.contains("not safe to remove yet"), "{told}");
    assert!(told.contains("1 file in"), "{told}");
    assert!(!work.is_safe().await);
    work.lab.stop().await;
}

/// Else the card of before would say that the session can go, with what the owner asked for since.
#[tokio::test]
async fn a_message_before_the_merge_takes_the_card_back() {
    let mut work = Work::new().await;
    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();
    assert!(work.finishes().await.later);
    work.ends_turn().await;
    let chat = work.chat.clone();
    work.client.send(&chat).await;
    assert_eq!(work.is_told().await, "go");
    work.ends_turn().await;
    work.is_on_github();
    pull_is("OPEN", &work.head, &[PASSED]);
    work.until_line("Merged #12").await;
    let why = "nothing may come, and on a slow machine it comes even less";
    feresa_testing::pause(Duration::from_millis(300), why).await;
    assert!(!work.has_card().await);
    assert!(!work.is_safe().await);
    work.was_told_nothing();

    assert!(work.finishes().await.safe);
    assert!(work.is_safe().await);
    work.lab.stop().await;
}

#[tokio::test]
async fn a_merge_during_the_turn_is_checked_once_the_turn_has_ended() {
    let mut work = Work::new().await;
    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();
    assert!(work.finishes().await.later);
    work.is_on_github();
    pull_is("OPEN", &work.head, &[PASSED]);
    work.until_line("Merged #12").await;
    let why = "nothing may come, and on a slow machine it comes even less";
    feresa_testing::pause(Duration::from_millis(300), why).await;
    assert!(!work.has_card().await);
    work.ends_turn().await;
    work.until_card().await;
    assert!(work.is_safe().await);
    work.was_told_nothing();
    work.lab.stop().await;
}

#[tokio::test]
async fn the_card_still_comes_after_a_restart() {
    let mut work = Work::new().await;
    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();
    assert!(work.finishes().await.later);
    work.ends_turn().await;
    work.is_on_github();
    work.lab = work.lab.restart().await;
    work.client = work.lab.client().await;
    pull_is("OPEN", &work.head, &[PASSED]);
    work.until_card().await;
    assert!(work.is_safe().await);
    work.lab.stop().await;
}

#[tokio::test]
async fn a_session_whose_command_failed_is_not_safe() {
    let mut work = Work::new().await;
    work.runs_after_a_merge("exit 3").await;
    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();
    assert!(work.finishes().await.later);
    work.ends_turn().await;
    work.is_on_github();
    pull_is("OPEN", &work.head, &[PASSED]);
    let told = work.is_told().await;
    assert!(told.contains("ended with exit code 3"), "{told}");
    let why = "nothing may come, and on a slow machine it comes even less";
    feresa_testing::pause(Duration::from_millis(300), why).await;
    assert!(!work.has_card().await);
    assert!(!work.is_safe().await);
    work.lab.stop().await;
}

#[tokio::test]
async fn removing_a_project_whose_merge_waits_has_to_be_agreed_to() {
    let mut work = Work::new().await;
    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();
    work.ends_turn().await;
    let project_id = work.project.id.clone();
    let remove = |agreed: Option<String>| ProjectRemoveParams {
        project_id: project_id.clone(),
        agreed,
    };
    let refused = work.client.call::<ProjectRemove>(remove(None)).await;
    let refused = refused.unwrap_err().message;
    assert!(refused.contains("waits to merge #12"), "{refused}");
    let params = ProjectRemoveCheckParams {
        project_id: project_id.clone(),
    };
    let told = work.client.call::<ProjectRemoveCheck>(params).await;
    let told = told.unwrap();
    assert_eq!(told.merging, [12]);
    let removed = work.client.call::<ProjectRemove>(remove(told.id)).await;
    removed.unwrap();
    assert!(work.waiting().await.is_empty());
    assert!(merges().is_empty());
    work.lab.stop().await;
}

/// Something else that is left is told at once, while Claude is there to sort it out.
#[tokio::test]
async fn work_that_is_not_saved_is_told_before_the_merge() {
    let mut work = Work::new().await;
    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();
    let forgotten = Path::new(&work.session.workdir).join("forgotten.txt");
    std::fs::write(forgotten, "").unwrap();
    let report = work.finishes().await;
    assert!(!report.safe && !report.later, "{report:?}");
    assert!(report.left[0].contains("1 file in"), "{report:?}");
    work.lab.stop().await;
}

#[tokio::test]
async fn a_merge_that_is_called_off_is_not_safe_and_a_hand_over_takes_safe_back() {
    let mut work = Work::new().await;
    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();
    work.asks(true).await.unwrap();
    let report = work.finishes().await;
    assert!(!report.safe && !report.later, "{report:?}");
    assert!(
        report.left[0].contains("pushed but not merged"),
        "{report:?}"
    );

    // Merged by hand.
    let on_main = ["update-ref", "refs/heads/main", &work.head];
    work.lab.git(&on_main);
    assert!(work.finishes().await.safe);
    assert!(work.is_safe().await);
    work.hands_over().await.unwrap();
    assert!(!work.is_safe().await);
    work.lab.stop().await;
}

#[tokio::test]
async fn deleting_a_session_whose_merge_waits_has_to_be_agreed_to() {
    let mut work = Work::new().await;
    let check = async |work: &mut Work| {
        let session_id = work.session.id.clone();
        let params = SessionDeleteCheckParams { session_id };
        work.client
            .call::<SessionDeleteCheck>(params)
            .await
            .unwrap()
    };
    let delete = async |work: &mut Work, agreed: Option<String>| {
        let params = SessionDeleteParams {
            session_id: work.session.id.clone(),
            delete_branch: false,
            force: false,
            agreed,
        };
        work.client.call::<SessionDelete>(params).await
    };
    let before = check(&mut work).await;
    assert!(before.merging.is_empty());
    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();
    for agreed in [None, before.id] {
        let refused = delete(&mut work, agreed).await.unwrap_err();
        assert!(
            refused.message.contains("waits to merge #12"),
            "{refused:?}"
        );
    }
    assert_eq!(work.waiting().await.len(), 1);

    let told = check(&mut work).await;
    assert_eq!(told.merging, [12]);
    delete(&mut work, told.id).await.unwrap();
    assert!(work.waiting().await.is_empty());
    assert!(merges().is_empty());
    work.lab.stop().await;
}

#[tokio::test]
async fn a_restart_carries_on() {
    let mut work = Work::new().await;
    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();
    work.ends_turn().await;
    let lab = work.lab.restart().await;
    pull_is("OPEN", &work.head, &[PASSED]);
    until("it is merged after the restart", || merges().len() == 1).await;
    lab.stop().await;
}

/// How often the command ran, from the file it adds a line to.
fn ran(lab: &Lab) -> usize {
    let text = std::fs::read_to_string(lab.repo().join("ran.txt")).unwrap_or_default();
    text.lines().count()
}

#[tokio::test]
async fn the_command_runs_in_the_projects_folder_after_the_merge() {
    let mut work = Work::new().await;
    let mut window = work.lab.client().await;
    work.runs_after_a_merge("echo ran >> ran.txt").await;
    pull_is("OPEN", &work.head, &[RUNS]);
    let said = work.hands_over().await.unwrap();
    assert!(said.contains("echo ran >> ran.txt"), "{said}");
    work.ends_turn().await;
    has_looked().await;
    assert_eq!(ran(&work.lab), 0);
    pull_is("OPEN", &work.head, &[PASSED]);
    work.until_line("What runs after a merge is done").await;
    assert_eq!(ran(&work.lab), 1);
    let shown = until_over(&mut window).await;
    let merged = shown.iter().position(|it| it.merged).unwrap();
    assert_eq!(shown[merged].after, None);
    assert_eq!(shown[merged + 1].after, Some(AfterMergeStep::Due));
    work.was_told_nothing();
    work.lab.stop().await;
}

#[tokio::test]
async fn a_command_that_fails_wakes_the_chat_with_what_it_printed() {
    let mut work = Work::new().await;
    let says = r#"::feresa {"title":"Failed: the disk","failed":true}"#;
    work.runs_after_a_merge(&format!("echo the disk is full; echo '{says}'; exit 3"))
        .await;
    pull_is("OPEN", &work.head, &[PASSED]);
    work.hands_over().await.unwrap();
    work.ends_turn().await;
    let told = work.is_told().await;
    assert!(told.contains("ended with exit code 3"), "{told}");
    assert!(told.contains("\nthe disk is full\n\nFind"), "{told}");
    let shown = until_over(&mut work.client).await;
    let last = shown.last().unwrap();
    assert_eq!(last.failed.as_deref(), Some("Failed: the disk"));
    let session_id = work.session.id.clone();
    let started = last.run.as_ref().unwrap().started_ms;
    for (started_ms, printed) in [(started, 1), (started - 1, 0)] {
        let params = LandingOutputParams {
            session_id: session_id.clone(),
            started_ms: Some(started_ms),
        };
        let output = work.client.call::<LandingOutput>(params).await.unwrap();
        assert_eq!(output, vec!["the disk is full"; printed]);
    }
    work.lab.stop().await;
}

/// Such as a check that passed only on its second try.
#[tokio::test]
async fn a_command_that_went_well_can_tell_the_chat_what_to_look_into() {
    let mut work = Work::new().await;
    let stage = r#"::feresa {"title":"Second try: lint","done":1,"total":2,"again":true}"#;
    let tell = r#"::feresa {"tell":"lint failed at first."}"#;
    work.runs_after_a_merge(&format!("echo '{stage}'; echo '{tell}'"))
        .await;
    pull_is("OPEN", &work.head, &[PASSED]);
    work.hands_over().await.unwrap();
    work.ends_turn().await;
    let told = work.is_told().await;
    assert!(
        told.starts_with("From Feresa: lint failed at first."),
        "{told}"
    );
    let shown = until_over(&mut work.client).await;
    assert!(shown.iter().all(|it| it.failed.is_none()), "{shown:?}");
    let run = shown.last().and_then(|it| it.run.clone()).unwrap();
    assert!(run.done);
    assert_eq!(run.stage.unwrap().title, "Second try: lint");
    work.until_line("What runs after a merge is done").await;
    work.lab.stop().await;
}

#[tokio::test]
async fn a_command_that_fails_is_shown_elsewhere_once_its_session_is_gone() {
    let mut work = Work::new().await;
    let command = "until [ -f go ]; do sleep 0.1; done; exit 3";
    work.runs_after_a_merge(command).await;
    let project = work.project.clone();
    let other = work.client.session(&project, true).await;
    let (chat, mut agent) = work.lab.chat(&mut work.client, &other).await;
    pull_is("OPEN", &work.head, &[PASSED]);
    work.hands_over().await.unwrap();
    work.ends_turn().await;
    work.until_line("Merged #12").await;
    work.deletes_the_session().await;
    std::fs::write(work.lab.repo().join("go"), "").unwrap();
    work.chat = chat;
    work.until_line("ended with exit code 3").await;
    std::mem::swap(&mut work.agent, &mut agent);
    assert_eq!(work.is_told().await, "go");
    work.was_told_nothing();
    work.lab.stop().await;
}

/// It cannot be merged for now, so a command that waits for it would wait for nothing.
#[tokio::test]
async fn a_merge_that_waits_on_another_device_holds_up_no_command() {
    let mut work = Work::new().await;
    work.runs_after_a_merge("echo ran >> ran.txt").await;
    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();
    let (other, _, _agent) = work.another_waits().await;
    let id = other.session.id.clone();
    let moved = SessionPlace::Moved {
        device_id: DeviceId("laptop".into()),
        device: "Laptop".into(),
    };
    let store = &work.lab.core().store;
    let put = store.call(move |db| {
        let (_, epoch) = sessions::place(db, &id)?.unwrap();
        sessions::set_place(db, &id, &moved, epoch)
    });
    put.await.unwrap().unwrap();
    pull_is("OPEN", &work.head, &[PASSED]);
    work.until_line("What runs after a merge is done").await;
    assert_eq!(ran(&work.lab), 1);
    work.lab.stop().await;
}

#[tokio::test]
async fn the_owner_stops_the_command_and_the_session_is_safe_then() {
    let mut work = Work::new().await;
    // The child lives on unless all that the command started is stopped.
    let ticks = "bash -c 'while true; do echo . >> ticks.txt; sleep 0.05; done' & wait";
    work.runs_after_a_merge(ticks).await;
    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();
    assert!(work.finishes().await.later);
    work.ends_turn().await;
    let stop = LandingCancelParams {
        session_id: work.session.id.clone(),
    };
    let early = work.client.call::<LandingStop>(stop.clone()).await;
    assert!(early.is_err(), "nothing runs yet");
    work.is_on_github();
    pull_is("OPEN", &work.head, &[PASSED]);
    let file = work.lab.repo().join("ticks.txt");
    let ticked = || std::fs::metadata(&file).map_or(0, |it| it.len());
    until("the command runs", || ticked() > 4).await;
    work.until_shown("it runs", |it| runs(it) && it.unwrap().pull == Some(12))
        .await;
    work.client.call::<LandingStop>(stop).await.unwrap();
    work.until_line("You stopped what runs after a merge").await;
    work.until_shown("it is over", |it| it.is_none()).await;
    let then = ticked();
    let why = "nothing may tick, and a slow machine ticks even less";
    feresa_testing::pause(Duration::from_millis(500), why).await;
    assert_eq!(ticked(), then, "what the command started lives on");
    work.until_card().await;
    assert!(work.is_safe().await);
    work.was_told_nothing();
    work.lab.stop().await;
}

fn runs(it: Option<&Landing>) -> bool {
    it.is_some_and(|it| it.after == Some(AfterMergeStep::Runs))
}

/// The second run knows from the first how far it is.
#[tokio::test]
async fn the_bar_shows_what_runs_and_how_far_it_is() {
    let mut work = Work::new().await;
    let command = "echo building 1; until [ -f go ]; do sleep 0.1; done; rm go; echo staged 1";
    let params = SetStartSettingsParams {
        project_id: work.project.id.clone(),
        skill: None,
        files: Vec::new(),
        after_merge: Some(command.into()),
        after_merge_about: Some(" Builds it ".into()),
        app_install: None,
    };
    let set = work.client.call::<ProjectSetStartSettings>(params).await;
    set.unwrap();
    for first in [true, false] {
        pull_is("OPEN", &work.head, &[PASSED]);
        work.hands_over().await.unwrap();
        let mut run = None;
        work.until_shown("it says what it prints", |it| {
            run = it.and_then(|it| it.run.clone());
            run.as_ref().is_some_and(|run| run.last.is_some())
        })
        .await;
        let run = run.unwrap();
        assert_eq!(run.command, command);
        assert_eq!(run.about.as_deref(), Some("Builds it"));
        assert_eq!(run.last.as_deref(), Some("building 1"));
        assert_eq!(run.pace.is_none(), first);
        if let Some(pace) = run.pace {
            assert!(pace.reached_ms > 0, "{pace:?}");
            assert!(pace.reached_ms < pace.next_ms, "{pace:?}");
            assert!(pace.next_ms <= pace.whole_ms, "{pace:?}");
        }
        let session_id = work.session.id.clone();
        let output = LandingOutputParams {
            session_id,
            started_ms: None,
        };
        let output = work.client.call::<LandingOutput>(output).await.unwrap();
        assert_eq!(output, ["building 1"]);
        std::fs::write(work.lab.repo().join("go"), "").unwrap();
        // It shows for a moment only, so a look could miss it.
        loop {
            let heard = work.client.event::<OnLandingChanged>().await.now;
            if heard.and_then(|it| it.run).is_some_and(|run| run.done) {
                break;
            }
        }
        work.until_nothing_waits().await;
    }
    work.lab.stop().await;
}

/// One command for both, which starts over after a restart.
#[tokio::test]
async fn every_chat_of_a_command_hears_that_the_owner_stopped_it() {
    let mut work = Work::new().await;
    work.runs_after_a_merge("sleep 1000").await;
    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();
    let (other, chat, _agent) = work.another_waits().await;
    pull_is("OPEN", &work.head, &[PASSED]);
    let due = |it: Option<&Landing>| it.is_some_and(|it| it.after == Some(AfterMergeStep::Due));
    work.until_shown("it waits for the other", due).await;
    other_is(&other.head, PASSED);
    work.until_shown("it runs", runs).await;
    work.lab = work.lab.restart().await;
    work.client = work.lab.client().await;
    work.until_shown("it runs again", runs).await;
    let stop = LandingCancelParams {
        session_id: other.session.id,
    };
    work.client.call::<LandingStop>(stop).await.unwrap();
    work.until_line("You stopped what runs after a merge").await;
    work.chat = chat;
    work.until_line("You stopped what runs after a merge").await;
    work.until_nothing_waits().await;
    work.lab.stop().await;
}

/// The bar shows what still waits, and what runs once that is called off.
#[tokio::test]
async fn calling_off_a_second_merge_shows_the_command_of_the_first() {
    let mut work = Work::new().await;
    work.runs_after_a_merge("sleep 1000").await;
    pull_is("OPEN", &work.head, &[PASSED]);
    work.hands_over().await.unwrap();
    work.until_shown("it runs", runs).await;
    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();
    work.until_shown("it waits", |it| it.is_some_and(|it| it.after.is_none()))
        .await;
    work.asks(true).await.unwrap();
    work.until_shown("it runs", runs).await;
    work.lab.stop().await;
}

#[tokio::test]
async fn a_github_that_cannot_be_asked_is_shown_until_it_can() {
    let mut work = Work::new().await;
    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();
    work.until_shown("it waits", |it| it.is_some_and(|it| it.trouble.is_none()))
        .await;
    let signed_out = GhOutput {
        status: 4,
        stdout: Vec::new(),
        stderr: b"To get started with GitHub CLI, please run: gh auth login".to_vec(),
    };
    gh().reply_with("query Landing(", signed_out);
    let says = |it: Option<&Landing>| it.and_then(|it| it.trouble.clone());
    work.until_shown("it is signed out", |it| {
        says(it).is_some_and(|why| why.contains("signed out"))
    })
    .await;
    pull_is("OPEN", &work.head, &[RUNS]);
    work.until_shown("it can be asked again", |it| {
        it.is_some_and(|it| it.trouble.is_none())
    })
    .await;
    work.was_told_nothing();
    work.lab.stop().await;
}

/// Only the newest build counts, so the command waits for what is about to be merged.
#[tokio::test]
async fn it_runs_once_for_merges_that_follow_each_other() {
    let mut work = Work::new().await;
    work.runs_after_a_merge("echo ran >> ran.txt").await;
    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();

    let (other, chat, _agent) = work.another_waits().await;

    pull_is("OPEN", &work.head, &[PASSED]);
    work.until_line("Merged #12").await;
    has_looked().await;
    assert_eq!(ran(&work.lab), 0);
    // What is due is still due after a restart.
    work.lab = work.lab.restart().await;
    work.client = work.lab.client().await;
    has_looked().await;
    assert_eq!(ran(&work.lab), 0);
    other_is(&other.head, PASSED);
    let first = std::mem::replace(&mut work.chat, chat);
    work.until_line("What runs after a merge is done").await;
    assert_eq!(ran(&work.lab), 1);
    work.chat = first;
    let lines = work.lines().await;
    assert!(!lines.iter().any(|line| line.contains("is done")));
    work.lab.stop().await;
}

#[tokio::test]
async fn work_that_is_on_main_already_only_runs_the_command() {
    let mut work = Work::new().await;
    work.runs_after_a_merge("echo ran >> ran.txt").await;
    let none = json!({"defaultBranchRef": {"name": "main"}, "pullRequests": {"nodes": []}});
    gh().reply("query BranchPulls(", answer(&none));
    let refused = work.hands_over().await.unwrap_err();
    assert!(
        refused.message.contains("no open pull request"),
        "{refused:?}"
    );

    let on_main = ["update-ref", "refs/remotes/origin/main", &work.head];
    work.lab.git(&on_main);
    let said = work.hands_over().await.unwrap();
    assert!(said.contains("on the main branch already"), "{said}");
    work.until_line("What runs after a merge is done").await;
    assert_eq!(ran(&work.lab), 1);
    assert!(merges().is_empty());
    work.lab.stop().await;
}

#[tokio::test]
async fn only_a_command_the_owner_approved_runs() {
    let mut work = Work::new().await;
    work.runs_after_a_merge("echo old >> ran.txt").await;
    let suggest = async |work: &mut Work, command: &str| {
        let params = AfterMergeProposeParams {
            thread_id: work.chat.clone(),
            command: command.into(),
            why: "The script has a new name.".into(),
            about: (command != "echo old >> ran.txt").then(|| format!("Does {command}")),
            app_paths: None,
        };
        work.client.call::<AfterMergePropose>(params).await
    };
    let decide = async |work: &mut Work, id: &str, approve| {
        let id = id.to_owned();
        let params = AfterMergeDecideParams { id, approve };
        work.client.call::<AfterMergeDecide>(params).await
    };
    let now = async |work: &mut Work| {
        let project_id = work.project.id.clone();
        let params = StartSettingsParams { project_id };
        let settings = work.client.call::<ProjectStartSettings>(params).await;
        settings.unwrap().after_merge.unwrap()
    };
    assert!(suggest(&mut work, "echo old >> ran.txt").await.is_err());
    let first = suggest(&mut work, "echo one").await.unwrap();
    assert_eq!(first.before.as_deref(), Some("echo old >> ran.txt"));
    let second = suggest(&mut work, "echo two").await.unwrap();
    assert!(decide(&mut work, &first.id, true).await.is_err());
    let params = AfterMergeParams { id: first.id };
    let first = work.client.call::<AfterMergeGet>(params).await.unwrap();
    assert_eq!(first.state, AfterMergeState::Replaced);
    assert_eq!(now(&mut work).await, "echo old >> ran.txt");

    let declined = decide(&mut work, &second.id, false).await.unwrap();
    assert_eq!(declined.state, AfterMergeState::Declined);
    assert_eq!(now(&mut work).await, "echo old >> ran.txt");
    let third = suggest(&mut work, "echo three").await.unwrap();
    decide(&mut work, &third.id, true).await.unwrap();
    assert_eq!(now(&mut work).await, "echo three");
    let shown = async |work: &mut Work| {
        let project_id = work.project.id.clone();
        let params = StartSettingsParams { project_id };
        let settings = work.client.call::<ProjectStartSettings>(params).await;
        settings.unwrap().after_merge_about
    };
    assert_eq!(shown(&mut work).await.as_deref(), Some("Does echo three"));

    // A window that does not know of the command leaves it as it is.
    let params = SetStartSettingsParams {
        project_id: work.project.id.clone(),
        skill: None,
        files: Vec::new(),
        after_merge: None,
        after_merge_about: None,
        app_install: None,
    };
    work.client
        .call::<ProjectSetStartSettings>(params)
        .await
        .unwrap();
    assert_eq!(now(&mut work).await, "echo three");
    work.lab.stop().await;
}

fn lines_of(path: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    text.lines().map(str::to_owned).collect()
}

fn count(lines: &[String], part: &str) -> usize {
    lines.iter().filter(|line| line.contains(part)).count()
}

fn facts(card: &ItemBody) -> &[String] {
    let ItemBody::SafeToRemove { facts, .. } = card else {
        panic!("not a card: {card:?}");
    };
    facts
}

#[tokio::test]
async fn the_app_is_installed_from_what_was_merged_when_its_files_changed() {
    let mut work = Work::new().await;
    let (built, file) = work.beside("built.txt");
    let command =
        format!("git rev-parse HEAD >> '{file}'; cat ios/a; echo; echo installed build 7.");
    work.installs_after_a_merge(&command).await;
    work.lands("ios/a").await;
    assert!(work.finishes().await.later);
    work.ends_turn().await;
    work.passes();
    let card = work.until_card().await;
    let fact = "iPhone app: installed build 7".to_owned();
    assert!(facts(&card).contains(&fact), "{card:?}");
    assert_eq!(count(&work.lines().await, &fact), 1);
    assert_eq!(lines_of(&built), [work.head.clone()]);
    assert!(
        !work.lab.repo().join("ios").exists(),
        "the project's folder is left alone"
    );
    let listed = lab::git(&work.lab.repo(), &["worktree", "list"]);
    assert!(!listed.contains(".app-install"), "{listed}");

    work.lands("docs/b").await;
    work.passes();
    work.until_nothing_waits().await;
    assert_eq!(lines_of(&built).len(), 1, "nothing of the app changed");

    work.lands("ios/c").await;
    work.passes();
    let has_both = || lines_of(&built).len() == 2;
    until("the app is installed again", has_both).await;
    assert_eq!(lines_of(&built)[1], work.head);
    work.until_nothing_waits().await;
    work.was_told_nothing();
    work.lab.stop().await;
}

#[tokio::test]
async fn an_iphone_that_is_away_is_tried_until_it_is_there() {
    let mut work = Work::new().await;
    let (here, flag) = work.beside("here.txt");
    let (tries, log) = work.beside("tries.txt");
    let command = format!(
        "git rev-parse HEAD >> '{log}'; [ -f '{flag}' ] && echo installed build 8 || {{ echo unlock the iPhone; exit 75; }}"
    );
    work.installs_after_a_merge(&command).await;
    work.lands("ios/a").await;
    assert!(work.finishes().await.later);
    work.ends_turn().await;
    work.passes();
    let card = work.until_card().await;
    let says = "iPhone app not installed yet, Feresa keeps trying: unlock the iPhone".to_owned();
    assert!(facts(&card).contains(&says), "{card:?}");
    assert!(
        work.is_safe().await,
        "the install needs nothing of the session"
    );
    let waits = |it: Option<&Landing>| {
        it.is_some_and(|it| {
            it.after == Some(AfterMergeStep::Away)
                && it.needs.as_deref() == Some("unlock the iPhone")
        })
    };
    work.until_shown("the bar says so", waits).await;
    until("it is tried again", || lines_of(&tries).len() > 2).await;
    work.lands("docs/b").await;
    work.passes();
    let says = "iPhone app not installed yet: unlock the iPhone";
    work.until_lines(says, 2).await;
    assert_eq!(lines_of(&tries).last(), Some(&work.head));
    // A core that stops before the merge's own try has ended says it once more.
    let before = lines_of(&tries).len();
    until("that try has ended", || lines_of(&tries).len() > before).await;
    work.lab = work.lab.restart().await;
    work.client = work.lab.client().await;
    let before = lines_of(&tries).len();
    until("the next core goes on", || lines_of(&tries).len() > before).await;

    std::fs::write(&here, "").unwrap();
    work.until_line("iPhone app: installed build 8").await;
    work.until_nothing_waits().await;
    let lines = work.lines().await;
    assert_eq!(count(&lines, says), 2, "once for each merge");
    assert_eq!(count(&lines, "installed build 8"), 1);
    work.lab.stop().await;
}

#[tokio::test]
async fn without_github_the_app_is_installed_once_the_work_is_on_main_here() {
    let mut work = Work::local().await;
    let (built, file) = work.beside("built.txt");
    let (go, goes) = work.beside("go.txt");
    let command = format!(
        "until [ -f '{goes}' ]; do sleep 0.1; done; git rev-parse HEAD >> '{file}'; cat ios/a; echo; echo installed build 7"
    );
    work.installs_after_a_merge(&command).await;
    let refused = async |work: &mut Work| work.hands_over().await.unwrap_err().message;

    let draft = Path::new(&work.session.workdir).join("draft.txt");
    std::fs::write(&draft, "").unwrap();
    let said = refused(&mut work).await;
    assert!(said.contains("is not all committed"), "{said}");
    std::fs::remove_file(draft).unwrap();
    work.commits_here("ios/a");
    let said = refused(&mut work).await;
    assert!(said.contains("is not in it yet"), "{said}");
    assert!(work.waiting().await.is_empty());

    let merged = work.is_merged_here();
    let said = work.hands_over().await.unwrap();
    assert!(said.contains("on the main branch already"), "{said}");
    let report = work.finishes().await;
    assert!(report.later, "{report:?}");
    work.ends_turn().await;
    std::fs::write(go, "").unwrap();
    let card = work.until_card().await;
    let fact = "iPhone app: installed build 7".to_owned();
    assert!(facts(&card).contains(&fact), "{card:?}");
    assert_eq!(lines_of(&built), [merged]);

    work.commits_here("ios/b");
    work.lab.git(&["merge", "-q", "--squash", &work.head]);
    work.lab.git(&["commit", "-q", "-m", "squashed"]);
    work.hands_over().await.unwrap();
    until("it is installed again", || lines_of(&built).len() == 2).await;
    let main = work.lab.git_says(&["rev-parse", "main"]);
    assert_eq!(lines_of(&built)[1], main.trim());
    work.until_nothing_waits().await;
    let report = work.finishes().await;
    assert!(report.safe, "{report:?}");
    assert!(merges().is_empty());
    work.lab.stop().await;
}

#[tokio::test]
async fn with_another_host_the_main_branch_here_counts_too() {
    let lab = Lab::with(set_up).await;
    // As git knows a remote it cannot reach.
    lab.git(&[
        "remote",
        "add",
        "origin",
        "https://git.example.invalid/o/app.git",
    ]);
    lab.git(&["update-ref", "refs/remotes/origin/main", "main"]);
    let head = [
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ];
    lab.git(&head);
    let mut work = Work::begins(lab).await;
    let base = work.session.worktree.as_ref().map(|it| it.base.clone());
    assert_eq!(base.as_deref(), Some("origin/main"));
    work.commits_here("a");
    let left = work.finishes().await.left.join("\n");
    assert!(left.contains("is not merged into main."), "{left}");
    work.is_merged_here();
    let report = work.finishes().await;
    assert!(report.safe, "{report:?}");
    work.lab.stop().await;
}

#[tokio::test]
async fn the_card_names_the_branch_the_work_is_in() {
    let lab = Lab::with(set_up).await;
    lab.git(&["switch", "-q", "-c", "wip"]);
    let mut work = Work::begins(lab).await;
    let base = work.session.worktree.as_ref().map(|it| it.base.clone());
    assert_eq!(base.as_deref(), Some("wip"));
    work.commits_here("a");
    work.lab.git(&["switch", "-q", "main"]);
    work.is_merged_here();
    let report = work.finishes().await;
    let fact = "All work is committed and merged into main";
    assert!(report.safe && report.facts[0] == fact, "{report:?}");
    work.lab.stop().await;
}

#[tokio::test]
async fn files_left_out_in_the_projects_own_folder_are_told() {
    let mut work = Work::local().await;
    work.runs_after_a_merge("echo ran").await;
    let project = work.project.clone();
    let session = work.client.session(&project, false).await;
    let (chat, _agent) = work.lab.chat(&mut work.client, &session).await;
    work.chat = chat;
    let said = work.hands_over().await.unwrap();
    assert!(!said.contains("Not committed"), "{said}");
    std::fs::write(work.lab.repo().join("draft.txt"), "").unwrap();
    let said = work.hands_over().await.unwrap();
    assert!(said.contains("not part of this: 1 file."), "{said}");
    work.follows(Some(String::new()), None).await;
    let said = work.hands_over().await.unwrap();
    assert!(said.contains("nothing runs after a merge"), "{said}");
    assert!(said.contains("not part of this: 1 file."), "{said}");
    work.lab.stop().await;
}

/// A script that says what its app is built from, and leaves the commit it runs on in `log`.
fn script(names: &str, log: &str) -> String {
    format!(
        "# Feresa installs this app after a merge that changes: {names}
import subprocess, sys
head = subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True)
open('{log}', 'a').write(head)
print('installed build 7 by', *sys.argv[1:])
"
    )
}

#[tokio::test]
async fn the_line_in_the_code_installs_the_app_by_itself() {
    let mut work = Work::new().await;
    let (built, log) = work.beside("built.txt");
    work.writes("scripts/mac.py", &script("ios, scripts/mac.py", &log));
    work.commits("docs/a");
    pull_is("OPEN", &work.head, &[RUNS]);
    let said = work.hands_over().await.unwrap();
    let what = "installs the iPhone app if the merge changes ios, scripts/mac.py";
    assert!(said.contains(what), "{said}");
    work.passes();
    work.until_line("iPhone app: installed build 7 by phone")
        .await;
    assert_eq!(lines_of(&built), [work.head.clone()]);

    work.lands("docs/b").await;
    work.passes();
    work.until_lines("Merged #12", 2).await;
    work.until_nothing_waits().await;
    assert_eq!(lines_of(&built).len(), 1, "nothing of the app changed");
    work.was_told_nothing();
    work.lab.stop().await;
}

#[tokio::test]
async fn a_merge_without_the_line_installs_what_main_already_names() {
    let mut work = Work::new().await;
    let (built, log) = work.beside("built.txt");
    let (before, branch) = (work.head.clone(), work.session.workdir.clone());
    work.writes("scripts/mac.py", &script("ios", &log));
    work.commits("docs/a");
    work.passes();
    work.hands_over().await.unwrap();
    work.until_line("iPhone app: installed build 7").await;
    work.until_nothing_waits().await;

    // Work that began before the line was there, merged beside it on GitHub.
    let named = work.head.clone();
    lab::git(Path::new(&branch), &["reset", "-q", "--hard", &before]);
    work.commits_here("ios/a");
    work.is_pushed();
    lab::git(Path::new(&branch), &["branch", "both", &named]);
    let merged = ["commit-tree", "-p", &named, "-p", &work.head, "-m", "both"];
    let tree = ["merge-tree", "--write-tree", &named, &work.head];
    let tree = work.lab.git_says(&tree).trim().to_owned();
    let merged = work.lab.git_says(&[&merged[..], &[&tree]].concat());
    let to = format!("{}:refs/heads/main", merged.trim());
    work.lab.git(&["push", "-q", &work.lab.github(), &to]);
    work.passes();
    work.hands_over().await.unwrap();
    until("it is installed again", || lines_of(&built).len() == 2).await;
    assert_eq!(lines_of(&built)[1], merged.trim());
    work.lab.stop().await;
}

#[tokio::test]
async fn a_line_that_came_or_went_on_github_counts_as_it_is_there() {
    let mut work = Work::new().await;
    let (built, log) = work.beside("built.txt");
    work.writes("scripts/mac.py", "print('no line yet')");
    work.commits("ios/a");
    let without = work.head.clone();
    work.passes();
    work.hands_over().await.unwrap();
    work.until_line("Merged #12").await;
    work.until_nothing_waits().await;
    assert!(!built.exists());

    // The line is merged from elsewhere, so nothing here knows of it.
    let branch = work.session.workdir.clone();
    let branch = Path::new(&branch);
    work.writes("scripts/mac.py", &script("ios", &log));
    work.commits_here("docs/a");
    let named = work.head.clone();
    lab::git(branch, &["reset", "-q", "--hard", &without]);
    work.commits_here("ios/b");
    work.is_pushed();
    let tree = ["merge-tree", "--write-tree", &named, &work.head];
    let tree = work.lab.git_says(&tree).trim().to_owned();
    let merged = ["commit-tree", "-p", &named, "-p", &work.head, "-m", "both"];
    let merged = work.lab.git_says(&[&merged[..], &[&tree]].concat());
    let merged = merged.trim().to_owned();
    let to = format!("{merged}:refs/heads/main");
    work.lab.git(&["push", "-q", &work.lab.github(), &to]);
    work.passes();
    work.hands_over().await.unwrap();
    until("the app is installed", || lines_of(&built).len() == 1).await;
    assert_eq!(lines_of(&built), [&*merged]);
    work.until_nothing_waits().await;

    lab::git(branch, &["reset", "-q", "--hard", &merged]);
    work.writes("scripts/mac.py", "print('the line is gone')");
    work.commits("ios/c");
    pull_is("OPEN", &work.head, &[RUNS]);
    let said = work.hands_over().await.unwrap();
    assert!(said.contains("Nothing runs after a merge"), "{said}");
    work.lab.stop().await;
}

#[tokio::test]
async fn without_github_the_line_installs_too_and_the_owner_has_the_last_word() {
    let mut work = Work::local().await;
    let (built, log) = work.beside("built.txt");
    let params = StartSettingsParams {
        project_id: work.project.id.clone(),
    };
    let settings = async |work: &mut Work| {
        let asked = work.client.call::<ProjectStartSettings>(params.clone());
        asked.await.unwrap()
    };
    work.commits_here("docs/a");
    work.is_merged_here();
    let said = work.hands_over().await.unwrap();
    assert!(said.contains("nothing runs after a merge"), "{said}");
    assert_eq!(settings(&mut work).await.app_install, None);

    work.writes("scripts/mac.py", &script("ios, scripts/mac.py", &log));
    work.commits_here("docs/b");
    let suggested = AfterMergeProposeParams {
        thread_id: work.chat.clone(),
        command: "python scripts/mac.py phone".into(),
        why: "The app is new.".into(),
        about: None,
        app_paths: Some(vec!["ios".into(), "scripts/mac.py".into()]),
    };
    let refused = work.client.call::<AfterMergePropose>(suggested).await;
    let refused = refused.unwrap_err().message;
    assert!(refused.contains("already runs"), "{refused}");
    let merged = work.is_merged_here();
    work.hands_over().await.unwrap();
    work.until_line("iPhone app: installed build 7 by phone")
        .await;
    assert_eq!(lines_of(&built), [merged]);
    let found = AppInstall {
        command: "python scripts/mac.py phone".into(),
        paths: vec!["ios".into(), "scripts/mac.py".into()],
    };
    let now = settings(&mut work).await;
    assert_eq!(
        (now.app_install, now.app_install_found),
        (Some(found), true)
    );

    work.follows(None, None).await;
    assert!(
        settings(&mut work).await.app_install_found,
        "left to the code"
    );
    work.installs_after_a_merge("echo installed the owner\\'s way")
        .await;
    assert!(!settings(&mut work).await.app_install_found);
    work.commits_here("ios/a");
    work.is_merged_here();
    work.hands_over().await.unwrap();
    work.until_line("iPhone app: installed the owner's way")
        .await;
    work.until_nothing_waits().await;

    work.installs_after_a_merge("").await;
    work.follows(None, None).await;
    let now = settings(&mut work).await;
    assert_eq!((now.app_install, now.app_install_found), (None, false));
    work.commits_here("ios/b");
    work.is_merged_here();
    let said = work.hands_over().await.unwrap();
    assert!(said.contains("nothing runs after a merge"), "{said}");
    assert!(work.waiting().await.is_empty());
    assert_eq!(lines_of(&built).len(), 1);
    work.lab.stop().await;
}

#[tokio::test]
async fn without_github_an_iphone_that_is_away_is_tried_again_too() {
    let mut work = Work::local().await;
    let (here, flag) = work.beside("here.txt");
    let (tries, log) = work.beside("tries.txt");
    let command = format!(
        "echo try >> '{log}'; [ -f '{flag}' ] && echo installed build 8 || {{ echo unlock the iPhone; exit 75; }}"
    );
    work.installs_after_a_merge(&command).await;
    work.commits_here("ios/a");
    work.is_merged_here();
    work.hands_over().await.unwrap();
    work.until_line("iPhone app not installed yet: unlock the iPhone")
        .await;
    until("it is tried again", || lines_of(&tries).len() > 2).await;
    std::fs::write(&here, "").unwrap();
    work.until_line("iPhone app: installed build 8").await;
    work.until_nothing_waits().await;
    work.lab.stop().await;
}

#[tokio::test]
async fn the_owner_ends_the_wait_for_the_iphone() {
    let mut work = Work::with(tries_once).await;
    work.installs_after_a_merge("echo unlock it; exit 75").await;
    work.lands("ios/a").await;
    work.passes();
    let away = |it: Option<&Landing>| it.is_some_and(|it| it.after == Some(AfterMergeStep::Away));
    work.until_shown("it waits", away).await;
    let stop = LandingCancelParams {
        session_id: work.session.id.clone(),
    };
    work.client.call::<LandingStop>(stop.clone()).await.unwrap();
    work.until_nothing_waits().await;
    let again = work.client.call::<LandingStop>(stop).await;
    assert!(again.unwrap_err().message.contains("has ended already"));
    work.lab.stop().await;
}

/// The bar says so only once what was merged is fetched, which takes as long as GitHub does.
#[tokio::test]
async fn the_owner_ends_the_wait_while_the_next_try_begins() {
    let mut work = Work::new().await;
    let (tries, log) = work.beside("tries.txt");
    let command = format!("echo try >> '{log}'; echo unlock it; exit 75");
    work.installs_after_a_merge(&command).await;
    work.lands("ios/a").await;
    work.passes();
    work.until_line("iPhone app not installed yet").await;

    let (asked, asks) = work.beside("asked.txt");
    let (go, goes) = work.beside("go.txt");
    let (script, slow) = work.beside("slow.sh");
    let text = format!(
        "echo >> '{asks}'; while [ ! -f '{goes}' ]; do sleep 0.05; done; exec git upload-pack \"$@\""
    );
    std::fs::write(script, text).unwrap();
    let slow = format!("sh '{slow}'");
    work.lab.git(&["config", "remote.origin.uploadpack", &slow]);
    until("the next try fetches", || asked.exists()).await;
    let before = lines_of(&tries).len();
    let stop = LandingCancelParams {
        session_id: work.session.id.clone(),
    };
    work.client.call::<LandingStop>(stop).await.unwrap();
    std::fs::write(go, "").unwrap();
    work.until_line("You stopped the install of the iPhone app")
        .await;
    work.until_nothing_waits().await;
    assert_eq!(lines_of(&tries).len(), before);
    work.lab.stop().await;
}

#[tokio::test]
async fn the_owner_stops_an_install() {
    let mut work = Work::new().await;
    work.installs_after_a_merge("sleep 1000").await;
    work.lands("ios/a").await;
    // Pushing it made that one.
    work.lab
        .git(&["update-ref", "-d", "refs/remotes/origin/main"]);
    work.passes();
    let installs =
        |it: Option<&Landing>| it.is_some_and(|it| it.after == Some(AfterMergeStep::Installs));
    work.until_shown("it is installed", installs).await;
    let main = ["for-each-ref", "refs/remotes/origin/main"];
    let main = lab::git(&work.lab.repo(), &main);
    assert_eq!(main, "", "a command that fetches as well would fail");
    let stop = LandingCancelParams {
        session_id: work.session.id.clone(),
    };
    work.client.call::<LandingStop>(stop).await.unwrap();
    work.until_line("You stopped the install of the iPhone app")
        .await;
    work.until_nothing_waits().await;
    work.was_told_nothing();
    work.lab.stop().await;
}

/// The merge that came is held back for the one that still waits, and the iPhone is away.
#[tokio::test]
async fn an_app_that_is_held_back_does_not_ask_github_all_the_time() {
    let mut work = Work::with(looks_when_told).await;
    work.installs_after_a_merge("echo unlock it; exit 75").await;
    work.commits("ios/a");
    work.passes();
    work.hands_over().await.unwrap();
    work.until_line("iPhone app not installed yet").await;
    let (_other, _chat, _agent) = work.another_waits().await;
    work.commits("ios/b");
    work.passes();
    work.hands_over().await.unwrap();
    until("it is merged too", || merges().len() == 2).await;

    let started = Instant::now();
    loop {
        let before = looks();
        let why = "a slow machine asks less, and it is looked at until it has come to rest";
        feresa_testing::pause(Duration::from_millis(500), why).await;
        if looks() == before {
            break;
        }
        assert!(started.elapsed() < TIMEOUT, "GitHub is asked on and on");
    }
    work.lab.stop().await;
}

#[tokio::test]
async fn an_install_that_fails_wakes_the_chat_and_holds_no_command_up() {
    let mut work = Work::new().await;
    let app = AppInstall {
        command: "echo no profile; exit 1".into(),
        paths: Vec::new(),
    };
    work.follows(Some("echo ran >> ran.txt".into()), Some(app))
        .await;
    work.lands("docs/a").await;
    work.passes();
    work.ends_turn().await;
    let told = work.is_told().await;
    let what = "installs the iPhone app after a merge";
    assert!(told.contains(what), "{told}");
    assert!(told.contains("ended with exit code 1"), "{told}");
    assert!(told.contains("\nno profile"), "{told}");
    work.until_line("What runs after a merge is done").await;
    assert_eq!(ran(&work.lab), 1);
    work.lab.stop().await;
}

#[tokio::test]
async fn a_command_that_fails_holds_no_install_up() {
    let mut work = Work::new().await;
    let app = AppInstall {
        command: "echo installed build 9".into(),
        paths: Vec::new(),
    };
    work.follows(Some("echo the disk is full; exit 3".into()), Some(app))
        .await;
    work.lands("docs/a").await;
    work.passes();
    work.ends_turn().await;
    let told = work.is_told().await;
    assert!(told.contains("the disk is full"), "{told}");
    work.until_line("iPhone app: installed build 9").await;
    work.lab.stop().await;
}

#[tokio::test]
async fn a_suggested_install_stands_beside_the_command() {
    let mut work = Work::new().await;
    work.runs_after_a_merge("echo build").await;
    let suggest = async |work: &mut Work, command: &str, paths: Option<&[&str]>| {
        let params = AfterMergeProposeParams {
            thread_id: work.chat.clone(),
            command: command.into(),
            why: "The app is new.".into(),
            about: None,
            app_paths: paths.map(|it| it.iter().map(|path| (*path).to_owned()).collect()),
        };
        work.client.call::<AfterMergePropose>(params).await
    };
    assert!(
        suggest(&mut work, "echo app", Some(&["../other"]))
            .await
            .is_err()
    );
    let app = suggest(&mut work, "echo app", Some(&["ios/"]))
        .await
        .unwrap();
    assert_eq!(app.app_paths.as_deref(), Some(&["ios".to_owned()][..]));
    let other = suggest(&mut work, "echo newer build", None).await.unwrap();
    assert_eq!(other.before.as_deref(), Some("echo build"));
    let params = AfterMergeDecideParams {
        id: app.id,
        approve: true,
    };
    let approved = work.client.call::<AfterMergeDecide>(params).await.unwrap();
    assert_eq!(approved.state, AfterMergeState::Approved);
    let project_id = work.project.id.clone();
    let params = StartSettingsParams { project_id };
    let settings = work.client.call::<ProjectStartSettings>(params).await;
    let settings = settings.unwrap();
    assert_eq!(settings.after_merge.as_deref(), Some("echo build"));
    let install = AppInstall {
        command: "echo app".into(),
        paths: vec!["ios".into()],
    };
    assert_eq!(settings.app_install, Some(install));
    assert!(
        suggest(&mut work, "echo app", Some(&["ios"]))
            .await
            .is_err()
    );
    let wider = suggest(&mut work, "echo app", Some(&["ios", "crates/phone"]));
    let wider = wider.await.unwrap();
    assert_eq!(
        wider.app_paths_before.as_deref(),
        Some(&["ios".to_owned()][..])
    );
    work.lab.stop().await;
}

#[tokio::test]
async fn what_a_session_fixed_leaves_the_failures_once_it_is_merged() {
    let mut work = Work::new().await;
    let fixed = work.is_to_fix().await;
    let report = work.finishes().await;
    assert!(
        !report.safe && report.left[0].contains("failure_fixed"),
        "{report:?}"
    );

    pull_is("OPEN", &work.head, &[RUNS]);
    let early = work.client.call::<TripFixed>(fixed.clone()).await;
    let early = early.unwrap_err().message;
    assert!(early.contains("#12"), "nobody merges it yet: {early}");
    work.hands_over().await.unwrap();
    work.client.call::<TripFixed>(fixed).await.unwrap();
    work.ends_turn().await;
    let stands = work.fix().await;
    assert_eq!((stands.state, stands.done), (TripFixState::Working, None));

    pull_is("OPEN", &work.head, &[PASSED]);
    work.until_nothing_waits().await;
    while work.fix().await.state != TripFixState::Fixed {
        feresa_testing::look_again().await;
    }
    let done = work.fix().await.done;
    assert_eq!(done.as_deref(), Some("The script has the right path"));
    work.lab.stop().await;
}

#[tokio::test]
async fn what_a_session_fixed_leaves_the_failures_too_when_it_is_merged_by_hand() {
    let mut work = Work::new().await;
    let fixed = work.is_to_fix().await;
    pull_is("OPEN", &work.head, &[RUNS]);
    work.hands_over().await.unwrap();
    work.client.call::<TripFixed>(fixed).await.unwrap();
    work.asks(true).await.unwrap();
    assert!(!work.finishes().await.safe);
    assert_ne!(work.fix().await.state, TripFixState::Fixed);

    let on_main = ["update-ref", "refs/heads/main", &work.head];
    work.lab.git(&on_main);
    assert!(work.finishes().await.safe);
    assert_eq!(work.fix().await.state, TripFixState::Fixed);
    work.lab.stop().await;
}

fn trips_now() -> i64 {
    let since = std::time::UNIX_EPOCH.elapsed().unwrap();
    i64::try_from(since.as_millis()).unwrap()
}
