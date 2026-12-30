//! GitHub over a real core, with a fake `gh` that answers with replies recorded from
//! github.com (read only, `cli/cli` and `github/docs`), and real git in temp folders.

#![expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]

mod common;

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use feresa_agents::find_claude;
use feresa_core::github::{FakeGh, GhError, GhOutput};
use feresa_core::issue_writer::ClaudeIssueWriter;
use feresa_core::{CoreConfig, RunningCore, StartError, Stop, base_router, start};
use feresa_protocol::*;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

use common::fake_claude;

const TIMEOUT: Duration = Duration::from_secs(60);

fn fixture(name: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/github")
        .join(name);
    std::fs::read(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display()))
}

fn fixture_json(name: &str) -> Value {
    serde_json::from_slice(&fixture(name)).unwrap()
}

struct TestCore {
    dir: feresa_testing::TempDir,
    running: RunningCore,
    client: Client,
    gh: Arc<FakeGh>,
}

impl TestCore {
    async fn start(gh: Arc<FakeGh>) -> Self {
        Self::start_with(gh, |_| {}).await
    }

    /// With the fake claude writing issues.
    async fn start_writing(gh: Arc<FakeGh>) -> Self {
        let install = find_claude(Some(fake_claude())).await.unwrap();
        Self::start_with(gh, move |config| {
            config.issue_writer = Arc::new(ClaudeIssueWriter { install });
        })
        .await
    }

    async fn start_with(gh: Arc<FakeGh>, setup: impl FnOnce(&mut CoreConfig)) -> Self {
        let dir = feresa_testing::tempdir().unwrap();
        let mut config = CoreConfig::new(dir.path().join("data"), true);
        config.gh = gh.clone();
        setup(&mut config);
        let running = match start(config, base_router()).await {
            Ok(running) => running,
            Err(StartError::AlreadyRunning) => panic!("a core is already running"),
            Err(StartError::Other(err)) => panic!("the core failed to start: {err:#}"),
        };
        let client = Client::connect(running.port, &running.token).await;
        TestCore {
            dir,
            running,
            client,
            gh,
        }
    }

    fn folder(&self, name: &str) -> PathBuf {
        let folder = self.dir.path().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// A project whose `origin` is `cli/cli` on GitHub; nothing is fetched from it.
    async fn github_project(&mut self) -> Project {
        let folder = self.folder("app");
        git(&folder, &["-c", "init.defaultBranch=trunk", "init", "-q"]).await;
        git(
            &folder,
            &["remote", "add", "origin", "https://github.com/cli/cli.git"],
        )
        .await;
        let project = self.add_project(&folder).await;
        assert_eq!(
            project.github,
            Some(GithubRepo {
                owner: "cli".into(),
                repo: "cli".into()
            })
        );
        project
    }

    async fn add_project(&mut self, folder: &Path) -> Project {
        self.client
            .call::<ProjectAdd>(ProjectAddParams {
                path: folder.to_str().unwrap().into(),
            })
            .await
            .unwrap()
    }

    async fn folder_session(&mut self, project: &Project) -> Session {
        self.client
            .call::<SessionCreate>(SessionCreateParams {
                project_id: project.id.clone(),
                title: None,
                worktree: false,
                from: None,
                more_issues: Vec::new(),
            })
            .await
            .unwrap()
    }

    async fn link(&self, session: &Session, issue: Option<GithubLink>, pull: Option<GithubLink>) {
        let id = session.id.clone();
        self.running
            .core
            .store
            .call(move |db| {
                feresa_core::store::sessions::set_links(db, &id, issue.as_ref(), pull.as_ref())
            })
            .await
            .unwrap()
            .unwrap();
    }

    async fn list(
        &mut self,
        project: &Project,
        kind: GithubKind,
        closed: bool,
        query: &str,
    ) -> Result<GithubPage, RpcError> {
        self.client
            .call::<GithubList>(GithubListParams {
                project_id: project.id.clone(),
                kind,
                closed,
                query: query.into(),
                cursor: None,
                priority_first: None,
                cached: None,
            })
            .await
    }

    /// A clone of a local `origin` standing in for `cli/cli`: see `Repos`.
    async fn cloned_project(&mut self) -> Cloned {
        let repos = repos().await;
        let parent = self.folder("repos");
        let origin = parent.join("origin.git");
        let app = parent.join("app");
        copy_folder(&repos.dir.path().join("repos").join("origin.git"), &origin);
        copy_folder(&repos.dir.path().join("repos").join("app"), &app);
        git(
            &app,
            &["remote", "set-url", "origin", origin.to_str().unwrap()],
        )
        .await;
        let same_repo_head = repos.same_repo_head.clone();
        let fork_head = repos.fork_head.clone();
        let project = self.add_project(&app).await;
        let id = project.id.0.clone();
        self.running
            .core
            .store
            .call(move |db| {
                db.execute(
                    "UPDATE projects SET github_owner = 'cli', github_repo = 'cli' WHERE id = ?1",
                    [id],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        Cloned {
            project,
            origin,
            app,
            same_repo_head,
            fork_head,
            _repos: repos,
        }
    }

    async fn session_from(
        &mut self,
        project: &Project,
        from: GithubLink,
    ) -> Result<Session, RpcError> {
        self.client
            .call::<SessionCreate>(SessionCreateParams {
                project_id: project.id.clone(),
                title: None,
                worktree: false,
                from: Some(from),
                more_issues: Vec::new(),
            })
            .await
    }

    async fn session_from_issues(
        &mut self,
        project: &Project,
        from: Option<GithubLink>,
        more_issues: Vec<GithubLink>,
    ) -> Result<Session, RpcError> {
        self.client
            .call::<SessionCreate>(SessionCreateParams {
                project_id: project.id.clone(),
                title: None,
                worktree: false,
                from,
                more_issues,
            })
            .await
    }

    async fn preview(&mut self, session: &Session) -> Result<PrPreview, RpcError> {
        self.client
            .call::<GithubPrPreview>(GithubPrPreviewParams {
                session_id: session.id.clone(),
            })
            .await
    }

    async fn create_pr(&mut self, session: &Session, title: &str) -> Result<GithubLink, RpcError> {
        self.client
            .call::<GithubCreatePr>(GithubCreatePrParams {
                session_id: session.id.clone(),
                base: "trunk".into(),
                title: title.into(),
                body: "Fixes #58.".into(),
                draft: true,
            })
            .await
    }

    async fn stop(self) {
        self.running.stop(Stop::Quit).await;
    }
}

struct Cloned {
    project: Project,
    origin: PathBuf,
    app: PathBuf,
    same_repo_head: String,
    fork_head: String,
    _repos: Arc<Repos>,
}

/// `origin.git` with `trunk`, the same-repository head of pull request 15178 and a fork's head of
/// 15381 under `refs/pull`; and `app`, a clone of it.
struct Repos {
    dir: feresa_testing::TempDir,
    same_repo_head: String,
    fork_head: String,
}

/// Git makes these once for all the tests running, which copy them: they take it about 40
/// programs. The last test to let go deletes them.
async fn repos() -> Arc<Repos> {
    static MADE: tokio::sync::Mutex<Weak<Repos>> = tokio::sync::Mutex::const_new(Weak::new());
    let mut made = MADE.lock().await;
    if let Some(repos) = made.upgrade() {
        return repos;
    }
    let repos = Arc::new(Repos::make().await);
    *made = Arc::downgrade(&repos);
    repos
}

impl Repos {
    async fn make() -> Repos {
        let dir = feresa_testing::tempdir().unwrap();
        // `git` writes a file beside the folder it runs in.
        let parent = &dir.path().join("repos");
        let origin = parent.join("origin.git");
        std::fs::create_dir_all(&origin).unwrap();
        git(
            &origin,
            &["-c", "init.defaultBranch=trunk", "init", "-q", "--bare"],
        )
        .await;
        let origin_url = origin.to_str().unwrap().to_owned();
        git(parent, &["clone", "-q", &origin_url, "seed"]).await;
        let seed = parent.join("seed");
        git(&seed, &["checkout", "-q", "-b", "trunk"]).await;
        git(&seed, &["commit", "-q", "--allow-empty", "-m", "first"]).await;
        git(&seed, &["push", "-q", "origin", "trunk"]).await;
        git(
            &seed,
            &["checkout", "-q", "-b", "babakks/refresh-storage-errors"],
        )
        .await;
        git(&seed, &["commit", "-q", "--allow-empty", "-m", "refresh"]).await;
        git(
            &seed,
            &["push", "-q", "origin", "babakks/refresh-storage-errors"],
        )
        .await;
        let same_repo_head = git(&seed, &["rev-parse", "HEAD"]).await;
        git(&seed, &["checkout", "-q", "--detach", "trunk"]).await;
        git(
            &seed,
            &["commit", "-q", "--allow-empty", "-m", "from a fork"],
        )
        .await;
        git(
            &seed,
            &["push", "-q", "origin", "HEAD:refs/pull/15381/head"],
        )
        .await;
        let fork_head = git(&seed, &["rev-parse", "HEAD"]).await;
        git(parent, &["clone", "-q", &origin_url, "app"]).await;
        Repos {
            dir,
            same_repo_head,
            fork_head,
        }
    }
}

fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_folder(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn issue_link(number: u32) -> GithubLink {
    GithubLink {
        kind: GithubKind::Issue,
        number,
        title: "Crash on start".into(),
        url: format!("https://github.com/cli/cli/issues/{number}"),
        state: None,
        head: None,
    }
}

fn pull_link(number: u32) -> GithubLink {
    GithubLink {
        kind: GithubKind::Pull,
        number,
        title: "A pull request".into(),
        url: format!("https://github.com/cli/cli/pull/{number}"),
        state: None,
        head: None,
    }
}

/// What the core asked `gh` besides the pull request lookups a session list starts.
fn asked_besides_lookups(gh: &FakeGh) -> Vec<String> {
    let mut asked = asked_besides_authors(gh);
    asked.retain(|line| !line.contains("query BranchPulls("));
    asked
}

/// Without what a start asks first: who wrote the issue.
fn asked_besides_authors(gh: &FakeGh) -> Vec<String> {
    let lines = gh.calls().into_iter().map(|call| call.line());
    lines
        .filter(|line| !line.contains("query Summary("))
        .collect()
}

fn posts(gh: &FakeGh) -> Vec<feresa_core::github::GhCall> {
    gh.calls()
        .into_iter()
        .filter(|call| call.line().contains("--method POST"))
        .collect()
}

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Client {
    ws: Ws,
    next_id: u64,
    events: VecDeque<(String, Value)>,
}

impl Client {
    async fn connect(port: u16, token: &str) -> Client {
        let mut request = format!("ws://127.0.0.1:{port}/")
            .into_client_request()
            .unwrap();
        request.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_str(&format!("feresa.v1, feresa.token.{token}")).unwrap(),
        );
        let (ws, _) = tokio::time::timeout(TIMEOUT, connect_async(request))
            .await
            .expect("the handshake timed out")
            .unwrap();
        let mut client = Client {
            ws,
            next_id: 1,
            events: VecDeque::new(),
        };
        client
            .call::<Hello>(HelloParams {
                protocol_version: PROTOCOL_VERSION,
                client: "github tests".into(),
            })
            .await
            .unwrap();
        client
    }

    async fn call<M: Method>(&mut self, params: M::Params) -> Result<M::Result, RpcError> {
        let id = self.next_id;
        self.next_id += 1;
        let frame = ClientFrame::Request {
            id,
            once: None,
            method: M::NAME.into(),
            params: serde_json::to_value(params).unwrap(),
        };
        self.ws
            .send(Message::text(serde_json::to_string(&frame).unwrap()))
            .await
            .unwrap();
        loop {
            match self.read_frame().await {
                ServerFrame::Result { id: got, result } if got == id => {
                    return Ok(serde_json::from_value::<M::Result>(result).unwrap());
                }
                ServerFrame::Error { id: got, error } if got == id => return Err(error),
                ServerFrame::Event { event, data } => self.events.push_back((event, data)),
                other => panic!("unexpected frame {other:?}"),
            }
        }
    }

    async fn read_frame(&mut self) -> ServerFrame {
        loop {
            let message = tokio::time::timeout(TIMEOUT, self.ws.next())
                .await
                .expect("timed out waiting for a frame")
                .expect("the connection closed")
                .expect("reading a frame failed");
            match message {
                Message::Text(text) => return serde_json::from_str(&text).unwrap(),
                Message::Ping(_) | Message::Pong(_) => {}
                other => panic!("unexpected message {other:?}"),
            }
        }
    }
}

impl Client {
    /// The next event named `E`, skipping others.
    async fn next_event<E: EventKind>(&mut self) -> E::Data {
        loop {
            let (name, data) = match self.events.pop_front() {
                Some(event) => event,
                None => match self.read_frame().await {
                    ServerFrame::Event { event, data } => (event, data),
                    other => panic!("expected {}, got {other:?}", E::NAME),
                },
            };
            if name == E::NAME {
                return serde_json::from_value(data).unwrap();
            }
        }
    }
}

/// Runs git with an empty global config and no system config, so the owner's settings do not
/// matter.
async fn git(folder: &Path, args: &[&str]) -> String {
    let empty_config = folder.parent().unwrap().join("empty.gitconfig");
    if !empty_config.exists() {
        std::fs::write(&empty_config, "").unwrap();
    }
    let mut command = tokio::process::Command::new("git");
    command
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        // Its check for upkeep after each commit starts two more programs.
        .args(["-c", "maintenance.auto=false"])
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", &empty_config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    let output = command.output().await.unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn assert_code<T: std::fmt::Debug>(result: Result<T, RpcError>, code: ErrorCode) -> RpcError {
    match result {
        Err(err) => {
            assert_eq!(err.code, code, "{err:?}");
            err
        }
        Ok(value) => panic!("expected {code:?}, got {value:?}"),
    }
}

fn label(name: &str, color: &str) -> GithubLabel {
    GithubLabel {
        name: name.into(),
        color: color.into(),
    }
}

fn numbers(page: &GithubPage) -> Vec<u32> {
    page.items.iter().map(|item| item.number).collect()
}

fn entry_at(entry: &TimelineEntry) -> i64 {
    match entry {
        TimelineEntry::Comment(comment) => comment.created_ms,
        TimelineEntry::Event(event) => event.at_ms,
        TimelineEntry::Review(review) => review.submitted_ms,
    }
}

fn events(timeline: &[TimelineEntry]) -> Vec<&GithubEvent> {
    timeline
        .iter()
        .filter_map(|entry| match entry {
            TimelineEntry::Event(event) => Some(event),
            _ => None,
        })
        .collect()
}

fn assert_in_time_order(timeline: &[TimelineEntry]) {
    let times: Vec<i64> = timeline.iter().map(entry_at).collect();
    assert!(
        times.windows(2).all(|pair| pair[0] <= pair[1]),
        "out of order: {times:?}"
    );
}

#[tokio::test]
async fn list_issues_maps_rows() {
    let gh = FakeGh::new();
    gh.reply("query List(", fixture("list-issues-open.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;

    let page = core
        .list(&project, GithubKind::Issue, false, "")
        .await
        .unwrap();
    assert_eq!(page.total, 1103);
    assert_eq!(page.cursor.as_deref(), Some("Y3Vyc29yOjMw"));
    assert_eq!(numbers(&page), [15394, 15393, 15383, 15378]);
    assert_eq!(
        page.items[0],
        GithubSummary {
            kind: GithubKind::Issue,
            number: 15394,
            title: "Regression in 2.106.0: `gh auth logout --user X` wipes the Git credentials \
                    of your other accounts"
                .into(),
            state: GithubState::Open,
            draft: false,
            author: "ThiagoRangel7".into(),
            avatar_url: None,
            created_ms: 1_797_734_840_000,
            updated_ms: 1_797_737_479_000,
            comments: 2,
            labels: vec![
                label("bug", "d73a4a"),
                label("priority-2", "FFA501"),
                label("gh-auth", "9A3D69"),
            ],
            url: "https://github.com/cli/cli/issues/15394".into(),
            checks: None,
            review: None,
            session_id: None,
            outside: Some(OutsideRow {
                description: true,
                comments: 0,
                shady: false,
            }),
        }
    );

    // The next page asks GitHub from the cursor; the last one has none.
    let mut last = fixture_json("list-issues-open.json");
    last["data"]["search"]["pageInfo"]["hasNextPage"] = false.into();
    gh.reply("after=Y3Vyc29yOjMw", last.to_string());
    let next = core
        .client
        .call::<GithubList>(GithubListParams {
            project_id: project.id.clone(),
            kind: GithubKind::Issue,
            closed: false,
            query: String::new(),
            cursor: Some("Y3Vyc29yOjMw".into()),
            priority_first: None,
            cached: None,
        })
        .await
        .unwrap();
    assert_eq!(next.cursor, None);
    let calls = gh.calls();
    assert!(!calls[0].line().contains("after="), "{}", calls[0].line());
    assert!(calls[1].line().contains("after=Y3Vyc29yOjMw"));
    core.stop().await;
}

/// GitHub cannot sort by label, so the priorities are searched side by side and shown in order.
#[tokio::test]
async fn a_list_by_priority_goes_through_the_priorities_in_order() {
    let nodes = fixture_json("list-issues-open.json")["data"]["search"]["nodes"].clone();
    let group = |items: &[usize], next: Option<&str>| {
        json!({
            "issueCount": items.len(),
            "pageInfo": {"hasNextPage": next.is_some(), "endCursor": next},
            "nodes": items.iter().map(|&at| nodes[at].clone()).collect::<Vec<_>>(),
        })
    };
    let number = |at: usize| u32::try_from(nodes[at]["number"].as_u64().unwrap()).unwrap();
    let gh = FakeGh::new();
    let first = json!({"data": {
        "high": group(&[3], None),
        "medium": group(&[1], Some("MED")),
        "low": group(&[2], None),
        "rest": group(&[0], None),
    }});
    gh.reply("query ListByPriority(", first.to_string());
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;
    let ask = |cursor: Option<&str>, cached: Option<bool>| GithubListParams {
        project_id: project.id.clone(),
        kind: GithubKind::Issue,
        closed: false,
        query: "crash".into(),
        cursor: cursor.map(str::to_owned),
        priority_first: Some(true),
        cached,
    };

    // Medium has more, so low and the rest wait for a later page.
    let page = core
        .client
        .call::<GithubList>(ask(None, None))
        .await
        .unwrap();
    assert_eq!(numbers(&page), [number(3), number(1)]);
    assert_eq!((page.total, page.cursor.as_deref()), (4, Some("1:MED")));
    let line = gh.calls()[0].line();
    let scope = "repo:cli/cli is:issue is:open";
    for asked in [
        format!(r#"high={scope} label:"priority: high" crash sort:created-desc"#),
        format!(
            r#"medium={scope} -label:"priority: high" label:"priority: medium" crash sort:created-desc"#
        ),
        "withHigh=true".into(),
    ] {
        assert!(line.contains(&asked), "{asked} is not in {line}");
    }
    for name in ["afterHigh=", "afterMedium=", "afterLow=", "afterRest="] {
        assert!(!line.contains(name), "{line}");
    }

    let mut skipped = group(&[3], None);
    skipped.as_object_mut().unwrap().remove("nodes");
    let last = json!({"data": {
        "high": skipped,
        "medium": group(&[], None),
        "low": group(&[2], None),
        "rest": group(&[0], None),
    }});
    gh.reply("afterMedium=MED", last.to_string());
    let page = core
        .client
        .call::<GithubList>(ask(page.cursor.as_deref(), None))
        .await
        .unwrap();
    assert_eq!(numbers(&page), [number(2), number(0)]);
    assert_eq!(page.cursor, None);
    let line = gh.calls()[1].line();
    assert!(line.contains("withHigh=false") && line.contains("withMedium=true"));

    // The kept copy is the newest-first list's, so this one neither reads nor replaces it.
    let plain = |cached| GithubListParams {
        query: String::new(),
        ..ask(None, cached)
    };
    core.client.call::<GithubList>(plain(None)).await.unwrap();
    assert_code(
        core.client.call::<GithubList>(plain(Some(true))).await,
        ErrorCode::NotFound,
    );
    assert!(kept_files(&core).is_empty());
    assert_code(
        core.client
            .call::<GithubList>(ask(Some("Y3Vyc29yOjMw"), None))
            .await,
        ErrorCode::BadRequest,
    );
    core.stop().await;
}

#[tokio::test]
async fn list_pulls_has_checks_and_review() {
    let gh = FakeGh::new();
    gh.reply("query List(", fixture("list-pulls-open.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;

    let page = core
        .list(&project, GithubKind::Pull, false, "")
        .await
        .unwrap();
    assert_eq!(numbers(&page), [15386, 15293, 15267, 15251, 14927]);
    assert!(page.items.iter().all(|item| item.kind == GithubKind::Pull));
    let checks = |state, passed, failed| {
        Some(ChecksSummary {
            state,
            passed,
            failed,
            pending: 0,
        })
    };
    let rows: Vec<_> = page
        .items
        .iter()
        .map(|item| (item.checks.clone(), item.review, item.draft))
        .collect();
    assert_eq!(
        rows,
        [
            (
                checks(CheckState::Success, 10, 0),
                Some(ReviewDecision::ReviewRequired),
                false
            ),
            (
                checks(CheckState::Failure, 8, 1),
                Some(ReviewDecision::ChangesRequested),
                false
            ),
            (
                checks(CheckState::Success, 11, 0),
                Some(ReviewDecision::Approved),
                false
            ),
            (None, Some(ReviewDecision::ReviewRequired), false),
            (
                checks(CheckState::Failure, 11, 1),
                Some(ReviewDecision::ReviewRequired),
                true
            ),
        ]
    );
    assert_eq!(page.items[0].author, "dependabot");
    assert!(gh.calls()[0].line().contains("is:pr is:open"));
    core.stop().await;
}

#[tokio::test]
async fn closed_completed_is_completed_and_merged_is_merged() {
    let gh = FakeGh::new();
    gh.reply("is:issue is:closed", fixture("list-issues-closed.json"));
    gh.reply("is:pr is:closed", fixture("list-pulls-closed.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;

    let issues = core
        .list(&project, GithubKind::Issue, true, "")
        .await
        .unwrap();
    let states: Vec<_> = issues
        .items
        .iter()
        .map(|item| (item.number, item.state))
        .collect();
    assert_eq!(
        states,
        [
            (15387, GithubState::Completed),
            (15374, GithubState::Closed),
            (15311, GithubState::Closed),
            (15305, GithubState::Closed),
        ]
    );

    let pulls = core
        .list(&project, GithubKind::Pull, true, "")
        .await
        .unwrap();
    let states: Vec<_> = pulls
        .items
        .iter()
        .map(|item| (item.number, item.state))
        .collect();
    assert_eq!(
        states,
        [
            (15389, GithubState::Merged),
            (15381, GithubState::Closed),
            (15377, GithubState::Merged),
        ]
    );
    core.stop().await;
}

#[tokio::test]
async fn query_goes_into_the_search() {
    let gh = FakeGh::new();
    gh.reply("query List(", fixture("list-issues-open.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;

    core.list(&project, GithubKind::Issue, false, "  label:bug crash ")
        .await
        .unwrap();
    core.list(
        &project,
        GithubKind::Pull,
        true,
        "sort:updated-desc author:x",
    )
    .await
    .unwrap();
    let calls = gh.calls();
    assert_eq!(calls.len(), 2);
    let search = |call: &feresa_core::github::GhCall| {
        call.args
            .iter()
            .find_map(|arg| arg.strip_prefix("q="))
            .map(str::to_owned)
            .unwrap_or_else(|| panic!("no search in {:?}", call.args))
    };
    assert_eq!(
        search(&calls[0]),
        "repo:cli/cli is:issue is:open label:bug crash sort:created-desc"
    );
    // The owner's own sort wins.
    assert_eq!(
        search(&calls[1]),
        "repo:cli/cli is:pr is:closed sort:updated-desc author:x"
    );
    // A raw field, so a query starting with `@` is never read as a file name.
    let flag = calls[0].args.iter().position(|arg| arg.starts_with("q="));
    assert_eq!(calls[0].args[flag.unwrap() - 1], "-f");
    core.stop().await;
}

#[tokio::test]
async fn issue_timeline_is_in_time_order() {
    let mut recorded = fixture_json("issue-14053.json");
    let body = recorded["data"]["repository"]["issue"]["bodyHTML"]
        .as_str()
        .unwrap()
        .to_owned();
    // Shuffled, so the order comes from the times and not from how GitHub sent them.
    let nodes = recorded["data"]["repository"]["issue"]["timelineItems"]["nodes"]
        .as_array_mut()
        .unwrap();
    nodes.reverse();
    let gh = FakeGh::new();
    gh.reply("query Issue(", recorded.to_string());
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;

    let issue = core
        .client
        .call::<GithubIssueGet>(GithubItemParams {
            project_id: project.id.clone(),
            number: 14053,
            cached: None,
        })
        .await
        .unwrap();
    assert!(gh.calls()[0].line().contains("number=14053"));
    assert_eq!(issue.summary.number, 14053);
    assert_eq!(issue.summary.state, GithubState::Completed);
    assert_eq!(issue.summary.comments, 6);
    assert_eq!(issue.body_html, body);
    assert_eq!(issue.assignees, ["babakks", "Copilot"]);
    assert_eq!(
        issue.linked,
        [
            GithubLink {
                kind: GithubKind::Pull,
                number: 14961,
                title: "Report the actual verification error in `gh auth status`".into(),
                url: "https://github.com/cli/cli/pull/14961".into(),
                state: None,
                head: None,
            },
            GithubLink {
                kind: GithubKind::Pull,
                number: 15009,
                title: "Surface underlying errors in gh auth status terminal output".into(),
                url: "https://github.com/cli/cli/pull/15009".into(),
                state: None,
                head: None,
            },
        ]
    );
    assert!(!issue.more_on_github);

    assert_eq!(issue.timeline.len(), 23);
    assert_in_time_order(&issue.timeline);
    let comments: Vec<&GithubComment> = issue
        .timeline
        .iter()
        .filter_map(|entry| match entry {
            TimelineEntry::Comment(comment) => Some(comment),
            _ => None,
        })
        .collect();
    assert_eq!(comments.len(), 6);
    assert!(comments.iter().all(|comment| comment.body_html != body));
    assert_eq!(comments[0].author, "cli-triage");
    assert_eq!(comments[0].association.as_deref(), Some("NONE"));
    assert!(comments[0].id.starts_with("IC_"));
    // Comments and events interleave: the first comment comes after the first label.
    assert!(matches!(
        &issue.timeline[0],
        TimelineEntry::Event(GithubEvent {
            kind: GithubEventKind::Labeled,
            ..
        })
    ));
    assert!(matches!(&issue.timeline[1], TimelineEntry::Comment(_)));

    let events = events(&issue.timeline);
    let first = events[0];
    assert_eq!(first.actor.as_deref(), Some("github-actions"));
    assert_eq!(first.subject.as_deref(), Some("needs-triage"));
    assert_eq!(first.color.as_deref(), Some("D6393F"));
    let subjects = |kind| {
        events
            .iter()
            .filter(|event| event.kind == kind)
            .map(|event| event.subject.clone().unwrap_or_default())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        subjects(GithubEventKind::Referenced),
        [
            "#14054 fix: report actual error when auth status token check fails for non-401",
            "arran4/dotfiles#465 Document reusable GitHub CLI authentication across development \
             sandboxes",
            "#14961 Report the actual verification error in `gh auth status`",
            "#15009 Surface underlying errors in gh auth status terminal output",
            "ned2/dashpot#816 Read a GitHub refusal of a tokenless request as an authentication failure (#812)",
            "ned2/dashpot#823 Read a GraphQL error typed `RATE_LIMIT` as a rate limit",
        ]
    );
    assert_eq!(
        subjects(GithubEventKind::Assigned),
        ["copilot-swe-agent", "babakks"]
    );
    assert_eq!(
        subjects(GithubEventKind::Connected),
        ["#15009 Surface underlying errors in gh auth status terminal output"]
    );
    assert_eq!(
        subjects(GithubEventKind::Unlabeled),
        ["more-info-needed", "needs-triage"]
    );
    let closed = events
        .iter()
        .find(|event| event.kind == GithubEventKind::Closed)
        .unwrap();
    assert_eq!(closed.actor.as_deref(), Some("babakks"));

    // A longer timeline says how much of it is only on GitHub.
    let mut longer = fixture_json("issue-14053.json");
    let timeline = &mut longer["data"]["repository"]["issue"]["timelineItems"];
    let oldest = timeline["nodes"].as_array().unwrap().len();
    timeline["pageInfo"] = json!({"hasNextPage": true, "endCursor": "oldest"});
    timeline["totalCount"] = 700.into();
    gh.reply("query Issue(", longer.to_string());
    let newest = json!({"data": {"repository": {"issue": {"timelineItems": {
        "totalCount": 700,
        "pageInfo": {"hasPreviousPage": true, "startCursor": "newest"},
        "nodes": [],
    }}}}});
    gh.reply("query MoreIssueTimeline(", newest.to_string());
    let issue = core
        .client
        .call::<GithubIssueGet>(GithubItemParams {
            project_id: project.id.clone(),
            number: 14053,
            cached: None,
        })
        .await
        .unwrap();
    assert!(issue.more_on_github);
    assert_eq!(issue.left_out.unwrap().count, 700 - oldest as u32);
    core.stop().await;
}

#[tokio::test]
async fn pull_has_commits_checks_and_review_comments_with_hunks() {
    // GitHub answers in two halves; the core puts the commits and checks back in.
    let mut recorded = fixture_json("pull-15178.json");
    let node = recorded["data"]["repository"]["pullRequest"]
        .as_object_mut()
        .unwrap();
    let commits = json!({ "data": { "repository": { "pullRequest": {
        "allCommits": node.remove("allCommits").unwrap(),
        "lastCommit": node.remove("lastCommit").unwrap(),
    } } } });
    let gh = FakeGh::new();
    gh.reply("query Pull(", recorded.to_string());
    gh.reply("query PullCommits(", commits.to_string());
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;

    let pull = core
        .client
        .call::<GithubPullGet>(GithubItemParams {
            project_id: project.id.clone(),
            number: 15178,
            cached: None,
        })
        .await
        .unwrap();
    let calls = gh.calls();
    assert_eq!(calls.len(), 2);
    assert!(
        calls
            .iter()
            .all(|call| call.line().contains("number=15178"))
    );
    let summary = &pull.summary;
    assert_eq!(
        (summary.kind, summary.number, summary.state),
        (GithubKind::Pull, 15178, GithubState::Merged)
    );
    assert_eq!(summary.review, Some(ReviewDecision::Approved));
    assert_eq!(
        summary.checks,
        Some(ChecksSummary {
            state: CheckState::Success,
            passed: 11,
            failed: 0,
            pending: 0
        })
    );
    assert_eq!(
        (
            pull.base.as_str(),
            pull.head.as_str(),
            pull.head_owner.as_deref()
        ),
        ("trunk", "babakks/refresh-storage-errors", None)
    );
    assert_eq!(
        (pull.additions, pull.deletions, pull.changed_files),
        (257, 34, 4)
    );
    assert!(!pull.more_on_github);

    assert_eq!(pull.commits.len(), 3);
    assert_eq!(
        pull.commits[0].headline,
        "fix(keyring): return ErrNotFound when deleting a missing secret"
    );
    assert!(pull.commits[0].sha.starts_with("a058a31c0d") && pull.commits[0].sha.len() == 40);
    assert_eq!(pull.commits[0].author, "babakks");
    assert!(pull.commits[0].committed_ms < pull.commits[2].committed_ms);

    let checks: Vec<_> = pull
        .checks
        .iter()
        .map(|check| (check.name.as_str(), check.state))
        .collect();
    assert_eq!(
        checks,
        [
            ("CodeQL", CheckState::Success),
            (
                "Unit and Integration Tests / build (windows-latest)",
                CheckState::Success
            ),
            ("Lint / govulncheck", CheckState::Success),
            ("PR Triaging / label-external", CheckState::Neutral),
            ("Lint / lint", CheckState::Success),
        ]
    );
    let lint = &pull.checks[4];
    assert_eq!(
        lint.url.as_deref(),
        Some("https://github.com/cli/cli/actions/runs/45997977762/job/140502090596")
    );
    assert!(lint.started_ms.unwrap() < lint.completed_ms.unwrap());

    assert_in_time_order(&pull.timeline);
    let reviews: Vec<&GithubReview> = pull
        .timeline
        .iter()
        .filter_map(|entry| match entry {
            TimelineEntry::Review(review) => Some(review),
            _ => None,
        })
        .collect();
    assert_eq!(reviews.len(), 2);
    let copilot = reviews[0];
    assert_eq!(
        (copilot.author.as_str(), copilot.state),
        ("copilot-pull-request-reviewer", ReviewState::Commented)
    );
    // Each thread's replies follow its first comment, even when they were sent in reviews of
    // their own.
    let comments: Vec<_> = copilot
        .comments
        .iter()
        .map(|comment| (comment.author.as_str(), comment.line))
        .collect();
    assert_eq!(
        comments,
        [
            ("copilot-pull-request-reviewer", Some(558)),
            ("babakks", Some(558)),
            ("copilot-pull-request-reviewer", None),
            ("babakks", None),
        ]
    );
    let first = &copilot.comments[0];
    assert_eq!(first.path, "internal/config/refreshable.go");
    assert!(first.diff_hunk.starts_with("@@ -547,17 +544,21 @@"));
    assert!(!first.body_html.is_empty());
    let approved = reviews[1];
    assert_eq!(
        (approved.author.as_str(), approved.state),
        ("tidy-dev", ReviewState::Approved)
    );
    assert!(approved.body_html.contains("Yay for errors!"));
    assert!(approved.comments.is_empty());

    let events = events(&pull.timeline);
    let requested: Vec<_> = events
        .iter()
        .filter(|event| event.kind == GithubEventKind::ReviewRequested)
        .map(|event| event.subject.as_deref())
        .collect();
    assert_eq!(
        requested,
        [
            None,
            Some("tidy-dev"),
            Some("copilot-pull-request-reviewer"),
            Some("BagToad")
        ]
    );
    let merged = events
        .iter()
        .find(|event| event.kind == GithubEventKind::Merged)
        .unwrap();
    assert_eq!(
        (merged.actor.as_deref(), merged.subject.as_deref()),
        (Some("babakks"), Some("b477146"))
    );
    core.stop().await;
}

#[tokio::test]
async fn pull_files_become_file_diffs() {
    let gh = FakeGh::new();
    gh.reply("pulls/31843/files", fixture("pull-files-31843.json"));
    gh.reply("pulls/13612/files", fixture("pull-files-13612.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;
    let files = |number| GithubItemParams {
        project_id: project.id.clone(),
        number,
        cached: None,
    };

    let diffs = core
        .client
        .call::<GithubPullFiles>(files(31843))
        .await
        .unwrap();
    let call = gh
        .calls()
        .into_iter()
        .find(|call| call.line().contains("/files"))
        .unwrap();
    assert!(
        call.line()
            .contains("repos/cli/cli/pulls/31843/files?per_page=100&page=1"),
        "{}",
        call.line()
    );
    let shapes: Vec<_> = diffs
        .iter()
        .map(|diff| {
            (
                diff.path.as_str(),
                diff.old_path.as_deref(),
                diff.change,
                diff.added,
                diff.removed,
                diff.hunks.len(),
                diff.truncated,
            )
        })
        .collect();
    assert_eq!(
        shapes,
        [
            // GitHub sends no patch for a binary file.
            (
                "assets/images/help/pull_requests/development-menu.png",
                None,
                FileChange::Added,
                0,
                0,
                0,
                false
            ),
            (
                "content/issues/tracking-your-work-with-issues/linking-a-pull-request-to-an-issue.md",
                None,
                FileChange::Modified,
                2,
                2,
                2,
                false
            ),
            (
                "data/reusables/pull_requests/click-development-in-issue.md",
                Some("data/reusables/pull_requests/click-development.md"),
                FileChange::Renamed,
                0,
                0,
                0,
                false
            ),
            (
                "data/reusables/pull_requests/click-development-in-pull-request.md",
                None,
                FileChange::Added,
                3,
                0,
                1,
                false
            ),
        ]
    );
    let modified = &diffs[1].hunks;
    assert_eq!((modified[0].old_start, modified[0].new_start), (68, 68));
    let kinds: Vec<LineKind> = modified
        .iter()
        .flat_map(|hunk| &hunk.lines)
        .map(|line| line.kind)
        .collect();
    assert_eq!(
        kinds.iter().filter(|&&kind| kind == LineKind::Add).count(),
        2
    );
    assert_eq!(
        kinds.iter().filter(|&&kind| kind == LineKind::Del).count(),
        2
    );
    assert!(
        diffs[3].hunks[0]
            .lines
            .iter()
            .all(|line| line.kind == LineKind::Add)
    );

    // Too large for GitHub to send: the counts stay, the patch is marked cut.
    let large = core
        .client
        .call::<GithubPullFiles>(files(13612))
        .await
        .unwrap();
    assert_eq!(large.len(), 1);
    assert_eq!(
        (large[0].added, large[0].hunks.len(), large[0].truncated),
        (20, 0, true)
    );

    core.stop().await;
}

fn file_page(numbers: std::ops::Range<u32>) -> String {
    let files: Vec<Value> = numbers
        .map(|n| {
            json!({
                "filename": format!("src/f{n:03}.rs"),
                "status": "added",
                "additions": 1,
                "deletions": 0,
                "patch": "@@ -0,0 +1 @@
            +x",
            })
        })
        .collect();
    Value::Array(files).to_string()
}

fn size_reply(changed_files: u32) -> String {
    json!({ "data": { "repository": { "pullRequest": { "changedFiles": changed_files } } } })
        .to_string()
}

#[tokio::test]
async fn file_pages_are_asked_together_and_keep_their_order() {
    let gh = FakeGh::new();
    gh.reply("query PullSize(", size_reply(250));
    gh.hang("pulls/7/files?per_page=100&page=1");
    gh.reply("pulls/7/files?per_page=100&page=2", file_page(100..200));
    gh.reply("pulls/7/files?per_page=100&page=3", file_page(200..250));
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;
    let params = GithubItemParams {
        project_id: project.id.clone(),
        number: 7,
        cached: None,
    };

    // Pages 2 and 3 go out while page 1 is still on its way.
    let running = core.running.core.clone();
    let asked = params.clone();
    let waiting =
        tokio::spawn(async move { feresa_core::github::pull_files(&running, &asked).await });
    let pages_asked = || {
        let calls = gh.calls();
        (2..=3).all(|page| {
            calls
                .iter()
                .any(|call| call.line().ends_with(&format!("&page={page}")))
        })
    };
    tokio::time::timeout(TIMEOUT, async {
        while !pages_asked() {
            feresa_testing::look_again().await;
        }
    })
    .await
    .expect("pages 2 and 3 were not asked beside page 1");
    assert!(!gh.calls().iter().any(|call| call.line().contains("page=4")));
    waiting.abort();

    gh.reply("pulls/7/files?per_page=100&page=1", file_page(0..100));
    let files = core
        .client
        .call::<GithubPullFiles>(params.clone())
        .await
        .unwrap();
    let names: Vec<String> = files.iter().map(|file| file.path.clone()).collect();
    let wanted: Vec<String> = (0..250).map(|n| format!("src/f{n:03}.rs")).collect();
    assert_eq!(names, wanted);

    // Kept, so the page opened again shows them at once.
    let kept = core
        .client
        .call::<GithubPullFiles>(GithubItemParams {
            cached: Some(true),
            ..params
        })
        .await
        .unwrap();
    assert_eq!(kept, files);
    assert!(
        kept_files(&core)
            .iter()
            .any(|name| name.ends_with("-pull-7-files.json"))
    );
    core.stop().await;
}

#[tokio::test]
async fn file_pages_go_on_while_they_come_back_full() {
    // GitHub could not say how many: page 1 comes alone, then each full page asks for the next.
    let gh = FakeGh::new();
    gh.reply("pulls/8/files?per_page=100&page=1", file_page(0..100));
    gh.reply("pulls/8/files?per_page=100&page=2", file_page(100..200));
    gh.reply("pulls/8/files?per_page=100&page=3", file_page(200..230));
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;
    let files = core
        .client
        .call::<GithubPullFiles>(GithubItemParams {
            project_id: project.id.clone(),
            number: 8,
            cached: None,
        })
        .await
        .unwrap();
    assert_eq!(files.len(), 230);
    assert_eq!(files[229].path, "src/f229.rs");
    assert!(!gh.calls().iter().any(|call| call.line().contains("page=4")));

    // GitHub's own cap: never past page 30.
    gh.reply("query PullSize(", size_reply(5000));
    gh.reply("pulls/8/files", file_page(0..100));
    let files = core
        .client
        .call::<GithubPullFiles>(GithubItemParams {
            project_id: project.id.clone(),
            number: 8,
            cached: None,
        })
        .await
        .unwrap();
    assert_eq!(files.len(), 3000);
    assert!(
        !gh.calls()
            .iter()
            .any(|call| call.line().contains("page=31"))
    );
    core.stop().await;
}

#[tokio::test]
async fn summary_marks_a_linked_session() {
    let gh = FakeGh::new();
    gh.reply("query Summary(", fixture("summary-issue-14053.json"));
    gh.reply("query List(", fixture("list-issues-open.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;
    let session = core.folder_session(&project).await;
    let link = |number: u32| GithubLink {
        kind: GithubKind::Issue,
        number,
        title: "An issue".into(),
        url: format!("https://github.com/cli/cli/issues/{number}"),
        state: None,
        head: None,
    };
    let summary = |kind, number| GithubSummaryParams {
        project_id: project.id.clone(),
        kind,
        number,
    };

    let unlinked = core
        .client
        .call::<GithubSummaryGet>(summary(GithubKind::Issue, 14053))
        .await
        .unwrap();
    assert_eq!(unlinked.session_id, None);
    assert_eq!(unlinked.state, GithubState::Completed);
    assert!(gh.calls()[0].line().contains("number=14053"));

    core.link(&session, Some(link(14053)), None).await;
    let linked = core
        .client
        .call::<GithubSummaryGet>(summary(GithubKind::Issue, 14053))
        .await
        .unwrap();
    assert_eq!(linked.session_id, Some(session.id.clone()));

    // A pull request with the same number is not the session's.
    assert_code(
        core.client
            .call::<GithubSummaryGet>(summary(GithubKind::Pull, 14053))
            .await,
        ErrorCode::NotFound,
    );

    // Rows of the list show it too.
    core.link(&session, Some(link(15393)), None).await;
    let page = core
        .list(&project, GithubKind::Issue, false, "")
        .await
        .unwrap();
    let marked: Vec<_> = page
        .items
        .iter()
        .map(|item| (item.number, item.session_id.is_some()))
        .collect();
    assert_eq!(
        marked,
        [
            (15394, false),
            (15393, true),
            (15383, false),
            (15378, false)
        ]
    );
    core.stop().await;
}

#[tokio::test]
async fn rows_are_marked_for_every_issue_a_session_holds() {
    let gh = FakeGh::new();
    gh.reply("query List(", fixture("list-issues-open.json"));
    gh.reply("query Summary(", fixture("summary-issue-14053.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;
    let session = core.folder_session(&project).await;
    core.link(&session, Some(issue_link(15394)), None).await;
    let id = session.id.clone();
    core.running
        .core
        .store
        .call(move |db| {
            feresa_core::store::sessions::set_more_issues(
                db,
                &id,
                &[issue_link(15383), issue_link(14053)],
            )
        })
        .await
        .unwrap()
        .unwrap();

    let page = core
        .list(&project, GithubKind::Issue, false, "")
        .await
        .unwrap();
    let marked: Vec<_> = page
        .items
        .iter()
        .map(|item| (item.number, item.session_id.as_ref()))
        .collect();
    assert_eq!(
        marked,
        [
            (15394, Some(&session.id)),
            (15393, None),
            (15383, Some(&session.id)),
            (15378, None)
        ]
    );
    let summary = core
        .client
        .call::<GithubSummaryGet>(GithubSummaryParams {
            project_id: project.id.clone(),
            kind: GithubKind::Issue,
            number: 14053,
        })
        .await
        .unwrap();
    assert_eq!(summary.session_id, Some(session.id.clone()));
    core.stop().await;
}

#[tokio::test]
async fn counts_and_meta_read_the_repository() {
    let gh = FakeGh::new();
    gh.reply("query Counts(", fixture("counts.json"));
    gh.reply("query Meta(", fixture("meta.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;
    let params = GithubProjectParams {
        project_id: project.id.clone(),
    };

    let counts = core
        .client
        .call::<GithubCountsGet>(params.clone())
        .await
        .unwrap();
    assert_eq!(
        counts,
        GithubCounts {
            issues: 1103,
            pulls: 75
        }
    );
    let meta = core.client.call::<GithubMetaGet>(params).await.unwrap();
    assert_eq!(meta.default_branch, "trunk");
    assert_eq!(meta.viewer, "octocat");
    assert_eq!(meta.labels.len(), 8);
    assert_eq!(meta.assignees.len(), 5);
    assert!(meta.labels.iter().all(|label| label.color.len() == 6));
    for call in gh.calls() {
        assert!(
            call.line().contains("owner=cli") && call.line().contains("name=cli"),
            "{}",
            call.line()
        );
    }
    core.stop().await;
}

const AVATAR: &str = "https://avatars.githubusercontent.com/u/583231?s=64&v=4";

fn kept_files(core: &TestCore) -> Vec<String> {
    let dir = core.dir.path().join("data").join("cache").join("github");
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

#[tokio::test]
async fn a_list_is_kept_and_a_fresh_answer_replaces_it() {
    let gh = FakeGh::new();
    let mut recorded = fixture_json("list-issues-open.json");
    recorded["data"]["search"]["nodes"][0]["author"]["avatarUrl"] = AVATAR.into();
    gh.reply("query List(", recorded.to_string());
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;
    let ask = |cached: Option<bool>, query: &str| GithubListParams {
        project_id: project.id.clone(),
        kind: GithubKind::Issue,
        closed: false,
        query: query.into(),
        cursor: None,
        priority_first: None,
        cached,
    };

    assert_code(
        core.client.call::<GithubList>(ask(Some(true), "")).await,
        ErrorCode::NotFound,
    );
    assert!(gh.calls().is_empty(), "a kept copy never asks GitHub");

    let fresh = core.client.call::<GithubList>(ask(None, "")).await.unwrap();
    assert!(gh.calls()[0].line().contains("avatarUrl(size: 64)"));
    assert_eq!(fresh.items[0].avatar_url.as_deref(), Some(AVATAR));
    assert_eq!(fresh.items[1].avatar_url, None);
    assert_eq!(kept_files(&core).len(), 1);
    assert!(kept_files(&core)[0].starts_with("list-"));
    let kept = core
        .client
        .call::<GithubList>(ask(Some(true), ""))
        .await
        .unwrap();
    assert_eq!(kept, fresh);
    assert_eq!(gh.calls().len(), 1);

    recorded["data"]["search"]["nodes"][0]["title"] = "Renamed on GitHub".into();
    gh.reply("query List(", recorded.to_string());
    core.client.call::<GithubList>(ask(None, "")).await.unwrap();
    let kept = core
        .client
        .call::<GithubList>(ask(Some(true), ""))
        .await
        .unwrap();
    assert_eq!(kept.items[0].title, "Renamed on GitHub");

    // A session linked since the copy was kept shows on it, as on a fresh answer.
    let session = core.folder_session(&project).await;
    core.link(&session, Some(issue_link(15394)), None).await;
    let kept = core
        .client
        .call::<GithubList>(ask(Some(true), ""))
        .await
        .unwrap();
    assert_eq!(kept.items[0].session_id, Some(session.id.clone()));

    // Searches and later pages are not kept, and do not touch the list's copy.
    let mut searched = fixture_json("list-issues-open.json");
    searched["data"]["search"]["nodes"][0]["title"] = "A search result".into();
    gh.reply("label:bug", searched.to_string());
    core.client
        .call::<GithubList>(ask(None, "label:bug"))
        .await
        .unwrap();
    assert_code(
        core.client
            .call::<GithubList>(ask(Some(true), "label:bug"))
            .await,
        ErrorCode::NotFound,
    );
    let later = GithubListParams {
        cursor: Some("Y3Vyc29yOjMw".into()),
        ..ask(Some(true), "")
    };
    assert_code(
        core.client.call::<GithubList>(later).await,
        ErrorCode::NotFound,
    );
    let closed = GithubListParams {
        closed: true,
        ..ask(Some(true), "")
    };
    assert_code(
        core.client.call::<GithubList>(closed).await,
        ErrorCode::NotFound,
    );
    let kept = core
        .client
        .call::<GithubList>(ask(Some(true), ""))
        .await
        .unwrap();
    assert_eq!(kept.items[0].title, "Renamed on GitHub");
    core.stop().await;
}

#[tokio::test]
async fn an_issue_and_a_pull_are_kept_and_fresh_answers_replace_them() {
    let mut recorded = fixture_json("issue-14053.json");
    let issue_node = &mut recorded["data"]["repository"]["issue"];
    issue_node["author"]["avatarUrl"] = AVATAR.into();
    let nodes = &mut issue_node["timelineItems"]["nodes"];
    assert_eq!(nodes[0]["__typename"], "LabeledEvent");
    nodes[0]["actor"]["avatarUrl"] = AVATAR.into();
    assert_eq!(nodes[1]["__typename"], "IssueComment");
    nodes[1]["author"]["avatarUrl"] = AVATAR.into();
    let gh = FakeGh::new();
    gh.reply("query Issue(", recorded.to_string());
    gh.reply("query Pull(", fixture("pull-15178.json"));
    gh.reply("query PullCommits(", fixture("pull-15178.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;
    let item = |number: u32, cached: Option<bool>| GithubItemParams {
        project_id: project.id.clone(),
        number,
        cached,
    };

    assert_code(
        core.client
            .call::<GithubIssueGet>(item(14053, Some(true)))
            .await,
        ErrorCode::NotFound,
    );
    let fresh = core
        .client
        .call::<GithubIssueGet>(item(14053, None))
        .await
        .unwrap();
    assert!(gh.calls()[0].line().contains("avatarUrl(size: 64)"));
    assert_eq!(fresh.summary.avatar_url.as_deref(), Some(AVATAR));
    let TimelineEntry::Event(labeled) = &fresh.timeline[0] else {
        panic!("not an event: {:?}", fresh.timeline[0]);
    };
    assert_eq!(labeled.avatar_url.as_deref(), Some(AVATAR));
    let TimelineEntry::Comment(comment) = &fresh.timeline[1] else {
        panic!("not a comment: {:?}", fresh.timeline[1]);
    };
    assert_eq!(comment.avatar_url.as_deref(), Some(AVATAR));
    let kept = core
        .client
        .call::<GithubIssueGet>(item(14053, Some(true)))
        .await
        .unwrap();
    assert_eq!(kept, fresh);
    assert_eq!(gh.calls().len(), 1);

    recorded["data"]["repository"]["issue"]["bodyHTML"] = "<p>Edited on GitHub</p>".into();
    gh.reply("query Issue(", recorded.to_string());
    core.client
        .call::<GithubIssueGet>(item(14053, None))
        .await
        .unwrap();
    let kept = core
        .client
        .call::<GithubIssueGet>(item(14053, Some(true)))
        .await
        .unwrap();
    assert_eq!(kept.body_html, "<p>Edited on GitHub</p>");

    // A fresh ask that fails leaves the kept copy as it was.
    gh.fail("query Issue(", GhError::TimedOut);
    assert_code(
        core.client.call::<GithubIssueGet>(item(14053, None)).await,
        ErrorCode::GithubUnavailable,
    );
    let kept = core
        .client
        .call::<GithubIssueGet>(item(14053, Some(true)))
        .await
        .unwrap();
    assert_eq!(kept.body_html, "<p>Edited on GitHub</p>");

    let pull = core
        .client
        .call::<GithubPullGet>(item(15178, None))
        .await
        .unwrap();
    let kept = core
        .client
        .call::<GithubPullGet>(item(15178, Some(true)))
        .await
        .unwrap();
    assert_eq!(kept, pull);
    // An issue's copy is not a pull request's of the same number.
    assert_code(
        core.client
            .call::<GithubPullGet>(item(14053, Some(true)))
            .await,
        ErrorCode::NotFound,
    );
    assert_code(
        core.client
            .call::<GithubPullFiles>(item(15178, Some(true)))
            .await,
        ErrorCode::NotFound,
    );
    assert_eq!(kept_files(&core).len(), 2);
    core.stop().await;
}

#[tokio::test]
async fn pull_checks_are_asked_alone() {
    let gh = FakeGh::new();
    let answer = json!({ "data": { "repository": { "pullRequest": { "lastCommit": { "nodes": [
        { "commit": { "statusCheckRollup": { "contexts": {
            "checkRunCountsByState": [
                { "state": "SUCCESS", "count": 1 },
                { "state": "IN_PROGRESS", "count": 1 },
            ],
            "statusContextCountsByState": [],
            "pageInfo": { "hasNextPage": false },
            "nodes": [
                {
                    "__typename": "CheckRun",
                    "name": "lint",
                    "status": "COMPLETED",
                    "conclusion": "SUCCESS",
                    "startedAt": "2026-12-01T10:00:00Z",
                    "completedAt": "2026-12-01T10:01:00Z",
                },
                {
                    "__typename": "CheckRun",
                    "name": "test",
                    "status": "IN_PROGRESS",
                    "startedAt": "2026-12-01T10:00:00Z",
                },
            ],
        } } } },
    ] } } } } });
    gh.reply("query PullChecks(", answer.to_string());
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;
    let params = GithubItemParams {
        project_id: project.id.clone(),
        number: 7,
        cached: None,
    };

    let answer = core
        .client
        .call::<GithubPullChecksGet>(params.clone())
        .await
        .unwrap();
    assert_eq!(gh.calls().len(), 1);
    assert_eq!(
        answer.summary,
        Some(ChecksSummary {
            state: CheckState::Pending,
            passed: 1,
            failed: 0,
            pending: 1
        })
    );
    let checks: Vec<_> = answer
        .checks
        .iter()
        .map(|check| {
            (
                check.name.as_str(),
                check.state,
                check.completed_ms.is_some(),
            )
        })
        .collect();
    assert_eq!(
        checks,
        [
            ("lint", CheckState::Success, true),
            ("test", CheckState::Pending, false),
        ]
    );

    let none = json!({ "data": { "repository": { "pullRequest": null } } });
    gh.reply("query PullChecks(", none.to_string());
    assert_code(
        core.client.call::<GithubPullChecksGet>(params).await,
        ErrorCode::NotFound,
    );
    core.stop().await;
}

#[tokio::test]
async fn gh_missing_reports_missing() {
    let gh = FakeGh::new();
    gh.fail("", GhError::Missing);
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;

    let status = core.client.call::<GithubStatusGet>(Empty {}).await.unwrap();
    assert_eq!(status.state, GhState::Missing);
    assert_eq!(
        status.message.as_deref(),
        Some("gh is not installed. Install it with winget install GitHub.cli.")
    );
    let err = assert_code(
        core.list(&project, GithubKind::Issue, false, "").await,
        ErrorCode::GithubUnavailable,
    );
    assert_eq!(
        err.message,
        "gh is not installed. Install it with winget install GitHub.cli."
    );
    core.stop().await;
}

#[tokio::test]
async fn gh_signed_out_reports_signed_out() {
    let gh = FakeGh::new();
    gh.reply_with(
        "auth status",
        GhOutput {
            status: 1,
            stdout: Vec::new(),
            stderr: fixture("auth-status-signed-out.txt"),
        },
    );
    // `gh api` exits with 4 when it needs a login.
    gh.reply_with(
        "api graphql",
        GhOutput {
            status: 4,
            stdout: Vec::new(),
            stderr: b"To get started with GitHub CLI, please run:  gh auth login\n\
                      Alternatively, populate the GH_TOKEN environment variable with a GitHub \
                      API authentication token.\n"
                .to_vec(),
        },
    );
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;

    let status = core.client.call::<GithubStatusGet>(Empty {}).await.unwrap();
    assert_eq!(status.state, GhState::SignedOut);
    assert_eq!(
        status.message.as_deref(),
        Some("gh is signed out. Run gh auth login.")
    );
    assert_eq!(status.login, None);
    assert_eq!(gh.calls()[0].line(), "auth status --hostname github.com");
    let err = assert_code(
        core.list(&project, GithubKind::Issue, false, "").await,
        ErrorCode::GithubUnavailable,
    );
    assert_eq!(err.message, "gh is signed out. Run gh auth login.");

    // Signed in, it names the account.
    gh.reply("auth status", fixture("auth-status-signed-in.txt"));
    let status = core.client.call::<GithubStatusGet>(Empty {}).await.unwrap();
    assert_eq!(
        status,
        GithubStatus {
            state: GhState::Ready,
            login: Some("octocat".into()),
            message: None
        }
    );
    core.stop().await;
}

#[tokio::test]
async fn a_slow_gh_times_out() {
    let gh = FakeGh::new();
    gh.hang("");
    let core = TestCore::start(gh.clone()).await;
    // Called straight on the core with the clock paused, so the 30 s pass at once and the test
    // client's own time limit is not in the way.
    tokio::time::pause();
    let started = tokio::time::Instant::now();
    let err = assert_code(
        feresa_core::github::status(&core.running.core).await,
        ErrorCode::GithubUnavailable,
    );
    assert!(started.elapsed() >= Duration::from_secs(30));
    assert_eq!(err.message, "gh did not answer within 30 s.");
    tokio::time::resume();
    core.stop().await;
}

#[tokio::test]
async fn project_without_remote_has_no_pull_requests() {
    let mut core = TestCore::start(FakeGh::new()).await;
    let folder = core.folder("local");
    git(&folder, &["-c", "init.defaultBranch=main", "init", "-q"]).await;
    let project = core.add_project(&folder).await;
    assert_eq!(project.github, None);

    let err = assert_code(
        core.list(&project, GithubKind::Pull, false, "").await,
        ErrorCode::GithubUnavailable,
    );
    assert_eq!(err.message, "This project has no GitHub remote.");
    assert_code(
        core.client
            .call::<GithubPullGet>(GithubItemParams {
                project_id: project.id.clone(),
                number: 1,
                cached: None,
            })
            .await,
        ErrorCode::GithubUnavailable,
    );
    assert!(core.gh.calls().is_empty());

    assert_code(
        core.client
            .call::<GithubCountsGet>(GithubProjectParams {
                project_id: ProjectId("nope".into()),
            })
            .await,
        ErrorCode::NotFound,
    );
    core.stop().await;
}

#[tokio::test]
async fn image_from_another_host_is_refused() {
    let mut core = TestCore::start(FakeGh::new()).await;
    for url in [
        "https://example.com/a.png",
        "http://github.com/a.png",
        "https://github.com.example.com/a.png",
        "https://githubusercontent.com.example.com/a.png",
        "https://github.com@example.com/a.png",
        "https://example.com/?https://github.com/a.png",
        "https://github.com:8443/a.png",
        "file:///C:/Windows/win.ini",
        "not a link",
    ] {
        let err = assert_code(
            core.client
                .call::<GithubImage>(GithubImageParams {
                    url: url.into(),
                    full: false,
                })
                .await,
            ErrorCode::BadRequest,
        );
        assert_eq!(
            err.message, "Feresa loads images only from GitHub.",
            "{url}"
        );
    }
    core.stop().await;
}

#[tokio::test]
async fn create_issue_posts_json_and_returns_the_link() {
    let gh = FakeGh::new();
    gh.reply("repos/cli/cli/issues", fixture("rest-issue.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;
    let create = |title: &str| GithubCreateIssueParams {
        project_id: project.id.clone(),
        title: title.into(),
        body: "It crashes.".into(),
        labels: vec!["bug".into()],
        assignees: vec!["octocat".into()],
    };

    let link = core
        .client
        .call::<GithubCreateIssue>(create(" [DESIGN] Crash on start "))
        .await
        .unwrap();
    assert_eq!(
        link,
        GithubLink {
            kind: GithubKind::Issue,
            number: 14053,
            title:
                "`gh auth status` reports rate limit / network failures as \"token is invalid\" \
                    with misleading re-auth advice"
                    .into(),
            url: "https://github.com/cli/cli/issues/14053".into(),
            state: None,
            head: None,
        }
    );
    let calls = gh.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].line(),
        "api --method POST -H Accept: application/vnd.github.full+json repos/cli/cli/issues \
         --input -"
    );
    assert_eq!(
        calls[0].stdin_json(),
        json!({
            "title": "[DESIGN] Crash on start",
            "body": "It crashes.",
            "labels": ["design"],
            "assignees": ["octocat"],
        })
    );

    assert_code(
        core.client.call::<GithubCreateIssue>(create("  ")).await,
        ErrorCode::BadRequest,
    );
    assert_eq!(gh.calls().len(), 1);
    core.stop().await;
}

fn write(project: &Project, run: &str, text: &str) -> GithubWriteIssueParams {
    GithubWriteIssueParams {
        project_id: project.id.clone(),
        run: run.into(),
        text: text.into(),
        files: Vec::new(),
    }
}

fn stop(project: &Project, run: &str) -> GithubWriteIssueStopParams {
    GithubWriteIssueStopParams {
        project_id: project.id.clone(),
        run: run.into(),
    }
}

/// Waits until the core has asked for the project's labels `count` times in all, which each
/// write does once its run is on.
async fn labels_asked(gh: &FakeGh, count: usize) {
    let asked = || {
        gh.calls()
            .iter()
            .filter(|call| call.line().contains("query Meta("))
            .count()
    };
    let deadline = Instant::now() + TIMEOUT;
    while asked() < count {
        assert!(Instant::now() < deadline, "the labels were never asked for");
        feresa_testing::look_again().await;
    }
}

#[tokio::test]
async fn write_issue_runs_claude_in_the_project_and_keeps_only_its_labels() {
    let gh = FakeGh::new();
    gh.reply("query Meta(", fixture("meta.json"));
    let mut core = TestCore::start_writing(gh.clone()).await;
    let project = core.github_project().await;

    let written = core
        .client
        .call::<GithubWriteIssue>(write(&project, "a", "  The list jumps to the top \n"))
        .await
        .unwrap();
    assert_eq!(written.title, "[BUG] Fake issue from a description");
    assert_eq!(
        written.body,
        format!(
            "Written by the fake claude at medium effort in {} from: The list jumps to the top",
            project.path
        )
    );
    // It came piece by piece before that: the title first, then the text up to its end.
    let first = core.client.next_event::<OnIssueSoFar>().await;
    assert_eq!(first.run, "a");
    assert!(
        written.title.starts_with(&first.title) && first.title != written.title,
        "{first:?}"
    );
    assert_eq!(first.body, "");
    let mut last = first;
    while last.body != written.body {
        let next = core.client.next_event::<OnIssueSoFar>().await;
        assert!(next.body.starts_with(&last.body), "{next:?} after {last:?}");
        last = next;
    }
    assert_eq!(last.title, written.title);
    // The fake answers `bug`, `auth` and a made-up label; cli/cli has only `auth`, and neither the
    // category's label nor the priorities.
    assert_eq!(written.labels, ["bug", "auth", "priority: medium"]);
    assert!(posts(&gh).is_empty());
    core.stop().await;
}

#[tokio::test]
async fn write_issue_gives_claude_the_files_and_deletes_them_after() {
    let gh = FakeGh::new();
    gh.reply("query Meta(", fixture("meta.json"));
    let mut core = TestCore::start_writing(gh.clone()).await;
    let project = core.github_project().await;
    let file = |name: &str, data_base64: &str| IssueFile {
        name: name.into(),
        data_base64: data_base64.into(),
    };
    let kept = core.dir.path().join("data").join("issue-files");
    let left = || std::fs::read_dir(&kept).unwrap().count();

    let mut ask = write(&project, "a", "");
    ask.files = vec![file("log.txt", "b25l"), file(r"..\..\log.txt", "dHdv")];
    let written = core.client.call::<GithubWriteIssue>(ask).await.unwrap();
    let (asked, read) = written.body.split_once("\n1-log.txt says: ").unwrap();
    assert_eq!(read, "one\n2-.._.._log.txt says: two");
    let named: Vec<&str> = asked
        .lines()
        .filter_map(|line| line.strip_prefix("- "))
        .collect();
    assert_eq!(named.len(), 2, "{asked}");
    assert!(named[0].starts_with(kept.to_str().unwrap()), "{asked}");
    assert!(named[1].ends_with(r"\2-.._.._log.txt"), "{asked}");
    assert_eq!(left(), 0);

    let mut ask = write(&project, "b", "The list jumps");
    ask.files = vec![file("log.txt", "b25l"), file("cut.png", "not base64")];
    let err = assert_code(
        core.client.call::<GithubWriteIssue>(ask).await,
        ErrorCode::BadRequest,
    );
    assert_eq!(err.message, "A file is not valid base64.");
    assert_eq!(left(), 0);
    core.stop().await;
}

#[tokio::test]
async fn a_stopped_write_leaves_none_of_its_files() {
    let gh = FakeGh::new();
    gh.reply("query Meta(", fixture("meta.json"));
    let mut core = TestCore::start_writing(gh.clone()).await;
    let project = core.github_project().await;
    let kept = core.dir.path().join("data").join("issue-files");
    let left = || std::fs::read_dir(&kept).map_or(0, |folders| folders.count());
    let mut writer = Client::connect(core.running.port, &core.running.token).await;
    let mut slow = write(&project, "a", "Something is off, take your time");
    slow.files = vec![IssueFile {
        name: "log.txt".into(),
        data_base64: "b25l".into(),
    }];
    let running = tokio::spawn(async move { writer.call::<GithubWriteIssue>(slow).await });
    feresa_testing::until("the file is kept for Claude", || left() == 1).await;

    core.client
        .call::<GithubWriteIssueStop>(stop(&project, "a"))
        .await
        .unwrap();
    assert_code(running.await.unwrap(), ErrorCode::Conflict);
    feresa_testing::until("the file is gone", || left() == 0).await;
    core.stop().await;
}

#[tokio::test]
async fn a_starting_core_deletes_files_an_earlier_one_left_and_nothing_else() {
    let core = TestCore::start_with(FakeGh::new(), |config| {
        for folder in ["issue-files/x", "images/x"] {
            let folder = config.data_dir.join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("1-shot.png"), "shot").unwrap();
        }
    })
    .await;
    let data = core.dir.path().join("data");
    assert!(!data.join("issue-files").exists());
    assert!(data.join("images/x/1-shot.png").exists());
    core.stop().await;
}

#[tokio::test]
async fn write_issue_stop_ends_the_run() {
    let gh = FakeGh::new();
    gh.reply("query Meta(", fixture("meta.json"));
    let mut core = TestCore::start_writing(gh.clone()).await;
    let project = core.github_project().await;
    let mut writer = Client::connect(core.running.port, &core.running.token).await;
    let slow = write(&project, "a", "Something is off, take your time");
    let started = Instant::now();
    let running = tokio::spawn(async move { writer.call::<GithubWriteIssue>(slow).await });
    labels_asked(&gh, 1).await;

    // A stop for another run, an earlier one of this window's say, leaves this one be.
    core.client
        .call::<GithubWriteIssueStop>(stop(&project, "b"))
        .await
        .unwrap();
    feresa_testing::pause(
        Duration::from_millis(300),
        "the other one may not end in this time",
    )
    .await;
    assert!(!running.is_finished());

    core.client
        .call::<GithubWriteIssueStop>(stop(&project, "a"))
        .await
        .unwrap();
    let err = assert_code(running.await.unwrap(), ErrorCode::Conflict);
    assert_eq!(err.message, "Stopped before Claude finished.");
    // The fake waits a minute unless its process is ended.
    assert!(
        started.elapsed() < Duration::from_secs(45),
        "{:?}",
        started.elapsed()
    );
    // Nothing runs now, so stopping again does nothing.
    core.client
        .call::<GithubWriteIssueStop>(stop(&project, "a"))
        .await
        .unwrap();
    core.stop().await;
}

#[tokio::test]
async fn a_write_stopped_before_it_began_stops_as_it_begins() {
    let gh = FakeGh::new();
    gh.reply("query Meta(", fixture("meta.json"));
    let mut core = TestCore::start_writing(gh.clone()).await;
    let project = core.github_project().await;

    core.client
        .call::<GithubWriteIssueStop>(stop(&project, "a"))
        .await
        .unwrap();
    let started = Instant::now();
    let err = assert_code(
        core.client
            .call::<GithubWriteIssue>(write(&project, "a", "Something is off, take your time"))
            .await,
        ErrorCode::Conflict,
    );
    assert_eq!(err.message, "Stopped before Claude finished.");
    assert!(
        started.elapsed() < Duration::from_secs(45),
        "{:?}",
        started.elapsed()
    );
    let written = core
        .client
        .call::<GithubWriteIssue>(write(&project, "b", "The list jumps"))
        .await
        .unwrap();
    assert_eq!(written.title, "[BUG] Fake issue from a description");
    core.stop().await;
}

#[tokio::test]
async fn a_write_that_would_bill_an_api_key_is_ended_at_once() {
    let gh = FakeGh::new();
    gh.reply("query Meta(", fixture("meta.json"));
    let mut core = TestCore::start_writing(gh.clone()).await;
    let project = core.github_project().await;

    let started = Instant::now();
    let err = assert_code(
        core.client
            .call::<GithubWriteIssue>(write(&project, "a", "The list jumps, bill an api key"))
            .await,
        ErrorCode::Unavailable,
    );
    assert_eq!(
        err.message,
        "Claude Code would use an API key (ANTHROPIC_API_KEY), not the subscription, so Feresa \
         stopped it."
    );
    // The fake waits a minute after saying so unless its process is ended.
    assert!(
        started.elapsed() < Duration::from_secs(45),
        "{:?}",
        started.elapsed()
    );
    core.stop().await;
}

#[tokio::test]
async fn a_stopping_core_ends_a_write_rather_than_waiting_for_it() {
    let gh = FakeGh::new();
    gh.reply("query Meta(", fixture("meta.json"));
    let mut core = TestCore::start_writing(gh.clone()).await;
    let project = core.github_project().await;
    let mut writer = Client::connect(core.running.port, &core.running.token).await;
    let slow = write(&project, "a", "Something is off, take your time");
    let running = tokio::spawn(async move { writer.call::<GithubWriteIssue>(slow).await });
    labels_asked(&gh, 1).await;

    let stopping = Instant::now();
    core.stop().await;
    assert!(
        stopping.elapsed() < Duration::from_secs(45),
        "{:?}",
        stopping.elapsed()
    );
    // The connection may close before the answer goes out.
    let _ = running.await;
}

#[tokio::test]
async fn a_second_write_for_the_project_stops_the_first() {
    let gh = FakeGh::new();
    gh.reply("query Meta(", fixture("meta.json"));
    let mut core = TestCore::start_writing(gh.clone()).await;
    let project = core.github_project().await;
    let mut writer = Client::connect(core.running.port, &core.running.token).await;
    let slow = write(&project, "a", "Something is off, take your time");
    let running = tokio::spawn(async move { writer.call::<GithubWriteIssue>(slow).await });
    labels_asked(&gh, 1).await;

    let written = core
        .client
        .call::<GithubWriteIssue>(write(&project, "b", "The list jumps"))
        .await
        .unwrap();
    assert_eq!(written.title, "[BUG] Fake issue from a description");
    assert_code(running.await.unwrap(), ErrorCode::Conflict);
    core.stop().await;
}

#[tokio::test]
async fn write_issue_says_why_it_could_not() {
    let gh = FakeGh::new();
    gh.fail("query Meta(", GhError::Missing);
    let mut core = TestCore::start_writing(gh.clone()).await;
    let project = core.github_project().await;

    assert_code(
        core.client
            .call::<GithubWriteIssue>(write(&project, "a", " \n "))
            .await,
        ErrorCode::BadRequest,
    );
    let err = assert_code(
        core.client
            .call::<GithubWriteIssue>(write(&project, "b", "fail to write"))
            .await,
        ErrorCode::Unavailable,
    );
    assert_eq!(err.message, "Claude Code said: The fake was asked to fail.");
    // Without the project's labels Claude still writes, and only the category's and the priority stay.
    let written = core
        .client
        .call::<GithubWriteIssue>(write(&project, "c", "The list jumps"))
        .await
        .unwrap();
    assert_eq!(written.labels, ["bug", "priority: medium"]);
    core.stop().await;

    let mut core = TestCore::start(FakeGh::new()).await;
    let project = core.github_project().await;
    assert_code(
        core.client
            .call::<GithubWriteIssue>(write(&project, "a", "The list jumps"))
            .await,
        ErrorCode::AgentMissing,
    );
    core.stop().await;
}

#[tokio::test]
async fn comment_returns_the_comment() {
    let gh = FakeGh::new();
    gh.reply("issues/14053/comments", fixture("rest-comment.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;

    let comment = core
        .client
        .call::<GithubCommentAdd>(GithubCommentParams {
            project_id: project.id.clone(),
            number: 14053,
            body: "Thanks!".into(),
        })
        .await
        .unwrap();
    assert_eq!(comment.id, "IC_kwDODKw3uc8AAAABNB7qBQ");
    assert_eq!(comment.author, "cli-triage[bot]");
    assert_eq!(comment.association.as_deref(), Some("NONE"));
    assert!(comment.created_ms > 0);
    assert!(comment.body_html.starts_with('<'), "{}", comment.body_html);
    let call = &gh.calls()[0];
    assert!(call.line().contains("--method POST"));
    assert!(call.line().contains("repos/cli/cli/issues/14053/comments"));
    assert_eq!(call.stdin_json(), json!({ "body": "Thanks!" }));

    assert_code(
        core.client
            .call::<GithubCommentAdd>(GithubCommentParams {
                project_id: project.id.clone(),
                number: 14053,
                body: " \n".into(),
            })
            .await,
        ErrorCode::BadRequest,
    );
    core.stop().await;
}

#[tokio::test]
async fn set_state_closes_and_reopens() {
    let gh = FakeGh::new();
    gh.reply("--method PATCH", fixture("rest-issue.json"));
    gh.reply("query Summary(", fixture("summary-issue-14053.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;
    let set = |kind, number, open| GithubSetStateParams {
        project_id: project.id.clone(),
        kind,
        number,
        open,
        closed_as: None,
        duplicate_of: None,
    };

    let closed = core
        .client
        .call::<GithubSetState>(set(GithubKind::Issue, 14053, false))
        .await
        .unwrap();
    assert_eq!(closed.state, GithubState::Completed);
    let patch = &gh.calls()[0];
    assert!(patch.line().contains("repos/cli/cli/issues/14053"));
    assert_eq!(patch.stdin_json(), json!({ "state": "closed" }));

    let mut open = fixture_json("summary-issue-14053.json");
    open["data"]["repository"]["issueOrPullRequest"]["state"] = "OPEN".into();
    open["data"]["repository"]["issueOrPullRequest"]["stateReason"] = "REOPENED".into();
    gh.reply("query Summary(", open.to_string());
    let reopened = core
        .client
        .call::<GithubSetState>(set(GithubKind::Issue, 14053, true))
        .await
        .unwrap();
    assert_eq!(reopened.state, GithubState::Open);
    assert_eq!(gh.calls()[2].stdin_json(), json!({ "state": "open" }));

    gh.reply("query Summary(", fixture("summary-pull-15381.json"));
    let pull = core
        .client
        .call::<GithubSetState>(set(GithubKind::Pull, 15381, false))
        .await
        .unwrap();
    assert_eq!(
        (pull.kind, pull.state),
        (GithubKind::Pull, GithubState::Closed)
    );
    let patch = &gh.calls()[4];
    assert!(
        patch.line().contains("repos/cli/cli/pulls/15381"),
        "{}",
        patch.line()
    );
    assert_eq!(patch.stdin_json(), json!({ "state": "closed" }));
    core.stop().await;
}

#[tokio::test]
async fn session_from_issue_makes_issue_branch() {
    let gh = FakeGh::new();
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;

    let session = core
        .session_from(&cloned.project, issue_link(58))
        .await
        .unwrap();
    let worktree = session.worktree.clone().unwrap();
    assert_eq!(
        (worktree.branch.as_str(), worktree.base.as_str()),
        ("issue-58", "origin/trunk")
    );
    assert!(worktree.made_by_feresa);
    assert_eq!(session.issue, Some(issue_link(58)));
    assert_eq!(session.pull, None);
    let workdir = Path::new(&session.workdir);
    assert_eq!(
        git(workdir, &["symbolic-ref", "--short", "HEAD"]).await,
        "issue-58"
    );
    assert_eq!(
        git(workdir, &["rev-parse", "HEAD"]).await,
        git(&cloned.app, &["rev-parse", "origin/trunk"]).await
    );

    // Taken, the next number.
    let second = core
        .session_from(&cloned.project, issue_link(58))
        .await
        .unwrap();
    assert_eq!(second.worktree.unwrap().branch, "issue-58-2");
    // The list says so too.
    let listed = core
        .client
        .call::<SessionList>(SessionListParams { project_id: None })
        .await
        .unwrap();
    assert!(
        listed
            .iter()
            .all(|session| session.issue == Some(issue_link(58)))
    );
    assert!(asked_besides_lookups(&gh).is_empty());
    core.stop().await;
}

#[tokio::test]
async fn session_from_several_issues_makes_one_issues_branch() {
    let gh = FakeGh::new();
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;

    let more = vec![issue_link(2), issue_link(3)];
    let session = core
        .session_from_issues(&cloned.project, Some(issue_link(4)), more.clone())
        .await
        .unwrap();
    let worktree = session.worktree.clone().unwrap();
    assert_eq!(
        (worktree.branch.as_str(), worktree.base.as_str()),
        ("issues-2-3-4", "origin/trunk")
    );
    assert!(worktree.made_by_feresa);
    assert_eq!(session.issue, Some(issue_link(4)));
    assert_eq!(session.more_issues, more);
    assert_eq!(session.pull, None);
    let workdir = Path::new(&session.workdir);
    assert_eq!(
        git(workdir, &["symbolic-ref", "--short", "HEAD"]).await,
        "issues-2-3-4"
    );
    assert_eq!(
        git(workdir, &["rev-parse", "HEAD"]).await,
        git(&cloned.app, &["rev-parse", "origin/trunk"]).await
    );

    let second = core
        .session_from_issues(
            &cloned.project,
            Some(issue_link(2)),
            vec![issue_link(4), issue_link(3)],
        )
        .await
        .unwrap();
    assert_eq!(second.worktree.unwrap().branch, "issues-2-3-4-2");
    let listed = core
        .client
        .call::<SessionList>(SessionListParams { project_id: None })
        .await
        .unwrap();
    let held = |session: &Session| {
        session
            .issue
            .iter()
            .chain(&session.more_issues)
            .map(|issue| issue.number)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        listed.iter().map(held).collect::<Vec<_>>(),
        [vec![2, 4, 3], vec![4, 2, 3]]
    );
    assert!(asked_besides_lookups(&gh).is_empty());
    core.stop().await;
}

#[tokio::test]
async fn more_issues_need_an_issue_to_start_from_and_no_number_twice() {
    let gh = FakeGh::new();
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let refused = [
        (
            Some(pull_link(15178)),
            vec![issue_link(2)],
            "Only a session started from an issue can take more issues.",
        ),
        (
            None,
            vec![issue_link(2)],
            "Only a session started from an issue can take more issues.",
        ),
        (
            Some(issue_link(2)),
            vec![issue_link(3), pull_link(4)],
            "Pull request #4 cannot be one of a session's issues.",
        ),
        (
            Some(issue_link(2)),
            vec![issue_link(3), issue_link(2)],
            "Issue #2 is given twice.",
        ),
        (
            Some(issue_link(2)),
            vec![issue_link(3), issue_link(3)],
            "Issue #3 is given twice.",
        ),
    ];
    for (from, more, said) in refused {
        let err = assert_code(
            core.session_from_issues(&cloned.project, from, more).await,
            ErrorCode::BadRequest,
        );
        assert_eq!(err.message, said);
    }
    let listed = core
        .client
        .call::<SessionList>(SessionListParams { project_id: None })
        .await
        .unwrap();
    assert!(listed.is_empty(), "{listed:?}");
    assert!(gh.calls().is_empty());
    assert!(
        !cloned
            .app
            .parent()
            .unwrap()
            .join(".feresa-worktrees")
            .exists()
    );
    core.stop().await;
}

#[tokio::test]
async fn preview_lists_unpushed_commits_and_uncommitted_files() {
    let gh = FakeGh::new();
    gh.reply("query Preview(", fixture("preview-none.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    // Copied into the worktree, where it stays as it was.
    let rules = Path::new(&cloned.project.path).join("CLAUDE.md");
    std::fs::write(rules, "the rules").unwrap();
    let session = core
        .session_from(&cloned.project, issue_link(58))
        .await
        .unwrap();
    let workdir = Path::new(&session.workdir);
    git(workdir, &["commit", "-q", "--allow-empty", "-m", "one"]).await;
    git(workdir, &["commit", "-q", "--allow-empty", "-m", "two"]).await;
    assert!(workdir.join("CLAUDE.md").exists());
    std::fs::write(workdir.join("new.txt"), "new").unwrap();
    std::fs::write(workdir.join("other.txt"), "other").unwrap();

    let preview = core.preview(&session).await.unwrap();
    assert_eq!(
        (preview.branch.as_str(), preview.base.as_str()),
        ("issue-58", "trunk")
    );
    let headlines: Vec<_> = preview
        .to_push
        .iter()
        .map(|commit| commit.headline.as_str())
        .collect();
    assert_eq!(headlines, ["two", "one"]);
    assert_eq!(preview.to_push[0].author, "Test");
    assert_eq!((preview.ahead, preview.uncommitted), (2, 2));
    assert_eq!(preview.existing, None);
    assert!(asked_besides_authors(&gh)[0].contains("branch=issue-58"));
    core.stop().await;
}

#[tokio::test]
async fn preview_with_an_open_pull_request_names_it() {
    let gh = FakeGh::new();
    gh.reply("query Preview(", fixture("preview-existing.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let session = core
        .session_from(&cloned.project, issue_link(58))
        .await
        .unwrap();

    let preview = core.preview(&session).await.unwrap();
    assert_eq!(
        preview.existing,
        Some(GithubLink {
            kind: GithubKind::Pull,
            number: 15386,
            title: "chore(deps): Bump the codeql-actions group with 3 updates".into(),
            url: "https://github.com/cli/cli/pull/15386".into(),
            state: Some(GithubState::Open),
            head: None,
        })
    );
    core.stop().await;
}

#[tokio::test]
async fn preview_title_and_body_from_the_issue() {
    let gh = FakeGh::new();
    gh.reply("query Preview(", fixture("preview-none.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let link = GithubLink {
        title: "[BUG] Crash on start".into(),
        ..issue_link(58)
    };
    let from_issue = core.session_from(&cloned.project, link).await.unwrap();
    let preview = core.preview(&from_issue).await.unwrap();
    assert_eq!(
        (preview.title.as_str(), preview.body.as_str()),
        ("Fix #58: Crash on start", "Fixes #58.")
    );

    let plain = core.folder_session(&cloned.project).await;
    let preview = core.preview(&plain).await.unwrap();
    assert_eq!(
        (preview.title.as_str(), preview.body.as_str()),
        ("New session", "")
    );
    core.stop().await;
}

#[tokio::test]
async fn preview_of_several_issues_closes_every_one() {
    let gh = FakeGh::new();
    gh.reply("query Preview(", fixture("preview-none.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let session = core
        .client
        .call::<SessionCreate>(SessionCreateParams {
            project_id: cloned.project.id.clone(),
            title: Some("Menu fixes".into()),
            worktree: false,
            from: Some(issue_link(2)),
            more_issues: vec![issue_link(3), issue_link(4)],
        })
        .await
        .unwrap();
    let preview = core.preview(&session).await.unwrap();
    assert_eq!(
        (preview.title.as_str(), preview.body.as_str()),
        ("Menu fixes", "Fixes #2.\nFixes #3.\nFixes #4.")
    );
    assert!(asked_besides_authors(&gh)[0].contains("branch=issues-2-3-4"));
    core.stop().await;
}

#[tokio::test]
async fn nothing_ahead_refuses() {
    let gh = FakeGh::new();
    gh.reply("repos/cli/cli/pulls", fixture("rest-pull.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let session = core
        .session_from(&cloned.project, issue_link(58))
        .await
        .unwrap();

    let err = assert_code(
        core.create_pr(&session, "Fix #58: Crash on start").await,
        ErrorCode::Conflict,
    );
    assert_eq!(err.message, "This branch has nothing that trunk does not.");
    assert!(posts(&gh).is_empty());
    core.stop().await;
}

#[tokio::test]
async fn create_pr_pushes_then_creates_and_links_the_session() {
    let gh = FakeGh::new();
    gh.reply("repos/cli/cli/pulls", fixture("rest-pull.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let session = core
        .session_from(&cloned.project, issue_link(58))
        .await
        .unwrap();
    let workdir = PathBuf::from(&session.workdir);
    git(&workdir, &["commit", "-q", "--allow-empty", "-m", "fix"]).await;

    let link = core
        .create_pr(&session, "Fix #58: Crash on start")
        .await
        .unwrap();
    assert_eq!(
        link,
        GithubLink {
            kind: GithubKind::Pull,
            number: 15178,
            title: "Report credential storage failures during token refresh".into(),
            url: "https://github.com/cli/cli/pull/15178".into(),
            state: Some(GithubState::Open),
            head: Some("issue-58".into()),
        }
    );
    // Pushed with its upstream before GitHub was asked.
    assert_eq!(
        git(&cloned.origin, &["rev-parse", "refs/heads/issue-58"]).await,
        git(&workdir, &["rev-parse", "HEAD"]).await
    );
    assert_eq!(
        git(
            &workdir,
            &["rev-parse", "--abbrev-ref", "issue-58@{upstream}"]
        )
        .await,
        "origin/issue-58"
    );
    let posted = posts(&gh);
    assert_eq!(posted.len(), 1);
    assert!(posted[0].line().contains("repos/cli/cli/pulls"));
    assert_eq!(
        posted[0].stdin_json(),
        json!({
            "title": "Fix #58: Crash on start",
            "body": "Fixes #58.",
            "head": "issue-58",
            "base": "trunk",
            "draft": true,
        })
    );
    // Past the broadcast of the session being made.
    let changed = loop {
        let changed = core.client.next_event::<OnSessionChanged>().await;
        if changed.id == session.id && changed.pull.is_some() {
            break changed;
        }
    };
    assert_eq!(changed.pull, Some(link.clone()));
    assert_eq!(changed.issue, Some(issue_link(58)));

    // A push that fails asks GitHub for nothing.
    let other = core
        .session_from(&cloned.project, issue_link(77))
        .await
        .unwrap();
    git(
        Path::new(&other.workdir),
        &["commit", "-q", "--allow-empty", "-m", "fix"],
    )
    .await;
    let nowhere = cloned.app.parent().unwrap().join("nowhere.git");
    git(
        &cloned.app,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            nowhere.to_str().unwrap(),
        ],
    )
    .await;
    let err = assert_code(
        core.create_pr(&other, "Fix #77").await,
        ErrorCode::Unavailable,
    );
    assert!(
        err.message.starts_with("git push failed: "),
        "{}",
        err.message
    );
    assert_eq!(posts(&gh).len(), 1);
    core.stop().await;
}

#[tokio::test]
async fn session_from_same_repo_pull_checks_out_its_branch() {
    let gh = FakeGh::new();
    gh.reply("query Head(", fixture("head-15178.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;

    let session = core
        .session_from(&cloned.project, pull_link(15178))
        .await
        .unwrap();
    let worktree = session.worktree.clone().unwrap();
    assert_eq!(
        (worktree.branch.as_str(), worktree.base.as_str()),
        ("babakks/refresh-storage-errors", "origin/trunk")
    );
    assert_eq!(session.pull, Some(pull_link(15178)));
    assert_eq!(session.issue, None);
    let workdir = Path::new(&session.workdir);
    assert_eq!(
        git(workdir, &["rev-parse", "HEAD"]).await,
        cloned.same_repo_head
    );
    assert_eq!(
        git(workdir, &["rev-parse", "--abbrev-ref", "HEAD@{upstream}"]).await,
        "origin/babakks/refresh-storage-errors"
    );
    assert!(gh.calls()[0].line().contains("number=15178"));
    core.stop().await;
}

#[tokio::test]
async fn session_from_fork_pull_fetches_refs_pull() {
    let gh = FakeGh::new();
    gh.reply("query Head(", fixture("head-15381.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;

    let session = core
        .session_from(&cloned.project, pull_link(15381))
        .await
        .unwrap();
    assert_eq!(session.worktree.clone().unwrap().branch, "pr-15381");
    let workdir = Path::new(&session.workdir);
    assert_eq!(git(workdir, &["rev-parse", "HEAD"]).await, cloned.fork_head);
    assert_eq!(
        git(workdir, &["symbolic-ref", "--short", "HEAD"]).await,
        "pr-15381"
    );
    core.stop().await;
}

#[tokio::test]
async fn session_from_pull_whose_branch_is_checked_out_elsewhere_uses_pr_n() {
    let gh = FakeGh::new();
    gh.reply("query Head(", fixture("head-15178.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;

    let first = core
        .session_from(&cloned.project, pull_link(15178))
        .await
        .unwrap();
    assert_eq!(
        first.worktree.unwrap().branch,
        "babakks/refresh-storage-errors"
    );
    let second = core
        .session_from(&cloned.project, pull_link(15178))
        .await
        .unwrap();
    assert_eq!(second.worktree.unwrap().branch, "pr-15178");
    let workdir = Path::new(&second.workdir);
    assert_eq!(
        git(workdir, &["rev-parse", "HEAD"]).await,
        cloned.same_repo_head
    );
    assert_eq!(second.pull, Some(pull_link(15178)));
    core.stop().await;
}

/// Drafting through the core and posting through `gh`: what is posted is the draft as edited.
#[tokio::test]
async fn a_posted_draft_goes_to_github_as_edited() {
    let gh = FakeGh::new();
    gh.reply("repos/cli/cli/issues", fixture("rest-issue.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;
    let session = core
        .client
        .call::<SessionCreate>(SessionCreateParams {
            project_id: project.id.clone(),
            title: None,
            worktree: false,
            from: None,
            more_issues: Vec::new(),
        })
        .await
        .unwrap();
    let thread = core
        .client
        .call::<ThreadCreate>(ThreadCreateParams {
            session_id: session.id,
            agent: AgentKind::Claude,
        })
        .await
        .unwrap();
    let draft = core
        .client
        .call::<DraftCreate>(DraftCreateParams {
            thread_id: thread.id,
            title: "[BUG] Crash".into(),
            body: "It crashes.".into(),
            labels: vec!["bug".into(), "priority: high".into()],
            assignees: vec![],
        })
        .await
        .unwrap();
    core.client
        .call::<DraftUpdate>(DraftUpdateParams {
            draft_id: draft.id.clone(),
            title: Some("Crash on start".into()),
            body: None,
            labels: None,
            assignees: None,
        })
        .await
        .unwrap();

    let posted = core
        .client
        .call::<DraftPost>(DraftIdParams {
            draft_id: draft.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(posted.state, DraftState::Posted);
    assert_eq!(posted.posted.map(|link| link.number), Some(14053));
    let calls = gh.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].stdin_json(),
        json!({ "title": "Crash on start", "body": "It crashes.", "labels": ["bug", "priority: high"], "assignees": [] })
    );
    core.stop().await;
}

const PR_BRANCH: &str = "babakks/refresh-storage-errors";

impl TestCore {
    async fn delete(&mut self, session: &Session, delete_branch: bool, force: bool) {
        self.client
            .call::<SessionDelete>(SessionDeleteParams {
                session_id: session.id.clone(),
                delete_branch,
                force,
                agreed: None,
            })
            .await
            .unwrap();
    }
}

async fn branch_at(repo: &Path, branch: &str) -> Option<String> {
    let reference = format!("refs/heads/{branch}");
    let output = std::process::Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", &reference])
        .current_dir(repo)
        .output()
        .unwrap();
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// The owner's own copy of the pull request's branch, ahead of `origin` with a commit of theirs,
/// and not checked out.
async fn owners_branch_ahead(cloned: &Cloned) -> String {
    git(
        &cloned.app,
        &[
            "branch",
            "--track",
            PR_BRANCH,
            &format!("origin/{PR_BRANCH}"),
        ],
    )
    .await;
    git(&cloned.app, &["checkout", "-q", PR_BRANCH]).await;
    git(
        &cloned.app,
        &["commit", "-q", "--allow-empty", "-m", "mine"],
    )
    .await;
    let mine = git(&cloned.app, &["rev-parse", "HEAD"]).await;
    git(&cloned.app, &["checkout", "-q", "trunk"]).await;
    mine
}

#[tokio::test]
async fn deleting_a_pull_session_on_the_owners_branch_keeps_the_branch() {
    let gh = FakeGh::new();
    gh.reply("query Head(", fixture("head-15178.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let mine = owners_branch_ahead(&cloned).await;

    let session = core
        .session_from(&cloned.project, pull_link(15178))
        .await
        .unwrap();
    let worktree = session.worktree.clone().unwrap();
    assert_eq!(worktree.branch, PR_BRANCH);
    // Ahead of `origin`, the owner's branch is checked out as it is.
    let workdir = PathBuf::from(&session.workdir);
    assert_eq!(git(&workdir, &["rev-parse", "HEAD"]).await, mine);
    // Feresa made the folder, so deleting the session still removes it.
    assert!(worktree.made_by_feresa);

    core.delete(&session, true, true).await;
    assert!(!workdir.exists());
    assert_eq!(branch_at(&cloned.app, PR_BRANCH).await, Some(mine));
    core.stop().await;
}

#[tokio::test]
async fn a_stale_local_pull_branch_is_fast_forwarded() {
    let gh = FakeGh::new();
    gh.reply("query Head(", fixture("head-15178.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    // Behind `origin`: where trunk is, which the pull request's head builds on.
    git(&cloned.app, &["branch", PR_BRANCH, "origin/trunk"]).await;

    let session = core
        .session_from(&cloned.project, pull_link(15178))
        .await
        .unwrap();
    assert_eq!(session.worktree.clone().unwrap().branch, PR_BRANCH);
    let workdir = PathBuf::from(&session.workdir);
    assert_eq!(
        git(&workdir, &["rev-parse", "HEAD"]).await,
        cloned.same_repo_head
    );
    assert_eq!(
        branch_at(&cloned.app, PR_BRANCH).await.as_deref(),
        Some(cloned.same_repo_head.as_str())
    );
    // Still the owner's branch: the session goes, the branch stays, and the check says so.
    let check = core
        .client
        .call::<SessionDeleteCheck>(SessionDeleteCheckParams {
            session_id: session.id.clone(),
        })
        .await
        .unwrap();
    assert!(check.worktree.expect("a worktree").branch_kept);
    core.delete(&session, true, true).await;
    assert!(!workdir.exists());
    assert!(branch_at(&cloned.app, PR_BRANCH).await.is_some());
    core.stop().await;
}

#[tokio::test]
async fn a_local_pull_branch_that_diverged_is_left_alone_for_pr_n() {
    let gh = FakeGh::new();
    gh.reply("query Head(", fixture("head-15178.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    git(
        &cloned.app,
        &["checkout", "-q", "-b", PR_BRANCH, "origin/trunk"],
    )
    .await;
    git(
        &cloned.app,
        &["commit", "-q", "--allow-empty", "-m", "mine"],
    )
    .await;
    let mine = git(&cloned.app, &["rev-parse", "HEAD"]).await;
    git(&cloned.app, &["checkout", "-q", "trunk"]).await;

    let session = core
        .session_from(&cloned.project, pull_link(15178))
        .await
        .unwrap();
    assert_eq!(session.worktree.clone().unwrap().branch, "pr-15178");
    let workdir = PathBuf::from(&session.workdir);
    assert_eq!(
        git(&workdir, &["rev-parse", "HEAD"]).await,
        cloned.same_repo_head
    );
    assert_eq!(branch_at(&cloned.app, PR_BRANCH).await, Some(mine.clone()));
    // `pr-15178` is Feresa's own, so it goes with the session.
    core.delete(&session, true, true).await;
    assert_eq!(branch_at(&cloned.app, "pr-15178").await, None);
    assert_eq!(branch_at(&cloned.app, PR_BRANCH).await, Some(mine));
    core.stop().await;
}

#[tokio::test]
async fn a_merged_pull_whose_branch_was_deleted_starts_from_refs_pull() {
    let gh = FakeGh::new();
    gh.reply("query Head(", fixture("head-15178.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    git(
        &cloned.origin,
        &[
            "update-ref",
            "refs/pull/15178/head",
            &format!("refs/heads/{PR_BRANCH}"),
        ],
    )
    .await;
    git(
        &cloned.origin,
        &["update-ref", "-d", &format!("refs/heads/{PR_BRANCH}")],
    )
    .await;

    let session = core
        .session_from(&cloned.project, pull_link(15178))
        .await
        .unwrap();
    assert_eq!(session.worktree.clone().unwrap().branch, "pr-15178");
    let workdir = PathBuf::from(&session.workdir);
    assert_eq!(
        git(&workdir, &["rev-parse", "HEAD"]).await,
        cloned.same_repo_head
    );
    assert_eq!(branch_at(&cloned.app, PR_BRANCH).await, None);
    core.stop().await;
}

/// A head branch that still exists is never swapped for `pr-<n>` when the fetch is refused for
/// another reason: the start fails rather than working on a branch whose pushes miss the PR.
#[tokio::test]
async fn a_fetch_refused_for_another_reason_does_not_fall_back_to_pr_n() {
    let gh = FakeGh::new();
    gh.reply("query Head(", fixture("head-15178.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    git(
        &cloned.origin,
        &["update-ref", "refs/pull/15178/head", &cloned.same_repo_head],
    )
    .await;
    // The pull request moved on, so the fetch has to update the head's tracking ref.
    let tree = format!("{}^{{tree}}", cloned.same_repo_head);
    let next = git(
        &cloned.origin,
        &[
            "commit-tree",
            &tree,
            "-p",
            &cloned.same_repo_head,
            "-m",
            "next",
        ],
    )
    .await;
    git(
        &cloned.origin,
        &["update-ref", &format!("refs/heads/{PR_BRANCH}"), &next],
    )
    .await;
    // A lock on the head's tracking ref, as an editor's background fetch leaves for a moment:
    // the fetch is refused while `origin` still has the branch.
    let lock = cloned
        .app
        .join(".git/refs/remotes/origin")
        .join(format!("{PR_BRANCH}.lock"));
    std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
    std::fs::write(&lock, "").unwrap();

    assert!(
        core.session_from(&cloned.project, pull_link(15178))
            .await
            .is_err()
    );
    assert_eq!(branch_at(&cloned.app, "pr-15178").await, None);
    core.stop().await;
}

/// When `origin` cannot even be asked whether the branch is there, the start says why the fetch
/// failed, in git's last line, not whatever `ls-remote` printed.
#[tokio::test]
async fn an_unreachable_origin_reports_the_fetchs_own_reason() {
    let gh = FakeGh::new();
    gh.reply("query Head(", fixture("head-15178.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let gone = cloned.app.with_file_name("origin-gone");
    git(
        &cloned.app,
        &["remote", "set-url", "origin", gone.to_str().unwrap()],
    )
    .await;

    let err = core
        .session_from(&cloned.project, pull_link(15178))
        .await
        .unwrap_err();
    let said = err
        .message
        .strip_prefix("Fetching pull request #15178 failed: ")
        .unwrap_or_else(|| panic!("{}", err.message));
    assert!(!said.trim().is_empty(), "{}", err.message);
    assert!(!said.contains('\n'), "{}", err.message);
    core.stop().await;
}

/// GitHub's answer for the pull requests from a branch of `cli/cli`, newest first, each as
/// `(number, state, from a fork)`.
fn branch_pulls(pulls: &[(u32, &str, bool)]) -> String {
    let nodes: Vec<Value> = pulls
        .iter()
        .map(|&(number, state, fork)| {
            json!({
                "number": number,
                "title": format!("Pull request {number}"),
                "url": format!("https://github.com/cli/cli/pull/{number}"),
                "state": state,
                "isCrossRepository": fork,
            })
        })
        .collect();
    json!({ "data": { "repository": {
        "defaultBranchRef": { "name": "trunk" },
        "pullRequests": { "nodes": nodes },
    } } })
    .to_string()
}

fn found_pull(number: u32, state: GithubState, head: &str) -> GithubLink {
    GithubLink {
        kind: GithubKind::Pull,
        number,
        title: format!("Pull request {number}"),
        url: format!("https://github.com/cli/cli/pull/{number}"),
        state: Some(state),
        head: Some(head.into()),
    }
}

impl TestCore {
    async fn link_pull(&self, session: &Session) {
        feresa_core::github::link_session_pull(&self.running.core, &session.id)
            .await
            .unwrap();
    }

    /// Waits for `session` to be broadcast with `pull` linked, skipping every other event.
    async fn broadcast_with(&mut self, session: &Session, pull: &GithubLink) -> Session {
        loop {
            let changed = self.client.next_event::<OnSessionChanged>().await;
            if changed.id == session.id && changed.pull.as_ref() == Some(pull) {
                return changed;
            }
        }
    }

    /// The sessions broadcast since the last look. A request goes first: a connection's
    /// events and replies share one queue, so every broadcast made before it is in by then.
    async fn changed_sessions(&mut self) -> Vec<Session> {
        self.client
            .call::<ProjectList>(ProjectListParams {})
            .await
            .unwrap();
        self.client
            .events
            .drain(..)
            .filter(|(name, _)| name == OnSessionChanged::NAME)
            .map(|(_, data)| serde_json::from_value(data).unwrap())
            .collect()
    }
}

#[tokio::test]
async fn a_pull_request_made_outside_feresa_is_linked_by_the_sessions_branch() {
    let gh = FakeGh::new();
    gh.reply(
        "query BranchPulls(",
        branch_pulls(&[(15400, "OPEN", false)]),
    );
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let session = core
        .session_from(&cloned.project, issue_link(58))
        .await
        .unwrap();

    core.link_pull(&session).await;
    let changed = core
        .broadcast_with(&session, &found_pull(15400, GithubState::Open, "issue-58"))
        .await;
    assert_eq!(changed.issue, Some(issue_link(58)));
    let asked = asked_besides_authors(&gh).remove(0);
    assert!(asked.contains("query BranchPulls("), "{asked}");
    for var in ["owner=cli", "name=cli", "branch=issue-58"] {
        assert!(asked.contains(var), "{asked}");
    }

    // Merged on github.com: the link follows.
    gh.reply(
        "query BranchPulls(",
        branch_pulls(&[(15400, "MERGED", false)]),
    );
    core.link_pull(&session).await;
    core.broadcast_with(
        &session,
        &found_pull(15400, GithubState::Merged, "issue-58"),
    )
    .await;

    // Nothing new: nothing written, nothing broadcast.
    core.link_pull(&session).await;
    assert!(core.changed_sessions().await.is_empty());

    core.stop().await;
}

/// Each turn's end looks the session's pull request up; on the default branch only the first
/// asks GitHub, whose answer names that branch.
#[tokio::test]
async fn a_session_on_the_default_branch_asks_github_once() {
    let gh = FakeGh::new();
    gh.reply(
        "query BranchPulls(",
        branch_pulls(&[(15400, "OPEN", false)]),
    );
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let on_trunk = core.folder_session(&cloned.project).await;
    assert_eq!(on_trunk.branch.as_deref(), Some("trunk"));
    core.changed_sessions().await;

    core.link_pull(&on_trunk).await;
    let asked = gh.calls();
    assert_eq!(asked.len(), 1);
    assert!(
        asked[0].line().contains("branch=trunk"),
        "{}",
        asked[0].line()
    );
    core.link_pull(&on_trunk).await;
    assert_eq!(gh.calls().len(), 1);
    assert!(core.changed_sessions().await.is_empty());

    // Another branch of the project still asks.
    let session = core
        .session_from(&cloned.project, issue_link(58))
        .await
        .unwrap();
    core.link_pull(&session).await;
    assert_eq!(asked_besides_authors(&gh).len(), 2);
    core.broadcast_with(&session, &found_pull(15400, GithubState::Open, "issue-58"))
        .await;
    core.stop().await;
}

/// The session shows the pull request of the worktree its chats work in, and keeps it once they
/// left, until the project's folder is on a branch with one of its own.
#[tokio::test]
async fn a_pull_request_stays_when_the_worktree_it_came_from_is_left() {
    use feresa_core::store::sessions::{enter_worktree, leave_worktree};

    let gh = FakeGh::new();
    let answer = |state| branch_pulls(&[(15400, state, false)]);
    gh.reply("branch=trunk", branch_pulls(&[]));
    gh.reply("branch=topic", answer("OPEN"));
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let session = core.folder_session(&cloned.project).await;
    let plain = core.folder_session(&cloned.project).await;
    git(
        &cloned.app,
        &["worktree", "add", "-q", "../w", "-b", "topic"],
    )
    .await;
    let folder = cloned.app.with_file_name("w").to_str().unwrap().to_owned();
    let store = &core.running.core.store;
    let (id, path) = (session.id.clone(), folder.clone());
    let entered = store.call(move |db| enter_worktree(db, &id, &path, Some("topic")));
    assert_eq!(entered.await.unwrap().unwrap().folder(), folder);
    core.link_pull(&session).await;
    core.broadcast_with(&session, &found_pull(15400, GithubState::Open, "topic"))
        .await;

    let store = &core.running.core.store;
    let id = session.id.clone();
    let left = store.call(move |db| leave_worktree(db, &id, &folder, Some("topic"), Some("trunk")));
    assert_eq!(left.await.unwrap().unwrap().works_in, None);
    core.link_pull(&session).await;
    assert!(core.changed_sessions().await.is_empty(), "it stays");
    gh.reply("branch=topic", answer("MERGED"));
    core.link_pull(&session).await;
    core.broadcast_with(&session, &found_pull(15400, GithubState::Merged, "topic"))
        .await;
    let asked = gh.calls().len();
    core.link_pull(&session).await;
    assert_eq!(gh.calls().len(), asked, "a merged one is not asked about");
    assert!(
        core.changed_sessions().await.is_empty(),
        "nor is the other session linked"
    );

    git(&cloned.app, &["switch", "-q", "-c", "next"]).await;
    gh.reply("branch=next", branch_pulls(&[(15500, "OPEN", false)]));
    core.link_pull(&plain).await;
    core.broadcast_with(&session, &found_pull(15500, GithubState::Open, "next"))
        .await;
    core.stop().await;
}

/// A second worktree shows only its own pull request, and leaves the first one's as it was.
#[tokio::test]
async fn a_second_worktree_neither_shows_nor_loses_the_first_ones_pull_request() {
    use feresa_core::store::sessions::{enter_worktree, leave_worktree};

    let gh = FakeGh::new();
    gh.reply("query BranchPulls(", branch_pulls(&[]));
    gh.reply("branch=one", branch_pulls(&[(15400, "OPEN", false)]));
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let session = core.folder_session(&cloned.project).await;
    let mut folders = Vec::new();
    for name in ["one", "two"] {
        let path = format!("../{name}");
        git(&cloned.app, &["worktree", "add", "-q", &path, "-b", name]).await;
        let folder = cloned.app.with_file_name(name);
        folders.push(folder.to_str().unwrap().to_owned());
    }
    let running = core.running.core.clone();
    let enter = async |at: usize, name: &'static str| {
        let (id, folder) = (session.id.clone(), folders[at].clone());
        let entered = running
            .store
            .call(move |db| enter_worktree(db, &id, &folder, Some(name)));
        entered.await.unwrap().unwrap().pull
    };
    let leave = async |at: usize, name: &'static str| {
        let (id, folder) = (session.id.clone(), folders[at].clone());
        let left = running
            .store
            .call(move |db| leave_worktree(db, &id, &folder, Some(name), Some("trunk")));
        left.await.unwrap().unwrap().pull
    };
    let ones = found_pull(15400, GithubState::Open, "one");
    assert_eq!(enter(0, "one").await, None);
    core.link_pull(&session).await;
    core.broadcast_with(&session, &ones).await;

    assert_eq!(enter(1, "two").await, None);
    core.link_pull(&session).await;
    assert!(core.changed_sessions().await.is_empty());
    assert_eq!(leave(1, "two").await, Some(ones.clone()));
    core.link_pull(&session).await;
    assert!(core.changed_sessions().await.is_empty());

    assert_eq!(enter(0, "one").await, Some(ones.clone()), "back in its own");
    assert_eq!(enter(1, "two").await, None);
    gh.reply("branch=two", branch_pulls(&[(15500, "OPEN", false)]));
    assert_eq!(leave(1, "two").await, Some(ones));
    core.link_pull(&session).await;
    let twos = found_pull(15500, GithubState::Open, "two");
    core.broadcast_with(&session, &twos).await;
    core.stop().await;
}

#[tokio::test]
async fn a_left_worktrees_branch_without_a_pull_request_is_asked_about_once() {
    use feresa_core::store::sessions::{enter_worktree, leave_worktree};

    let gh = FakeGh::new();
    gh.reply("query BranchPulls(", branch_pulls(&[]));
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let session = core.folder_session(&cloned.project).await;
    let id = session.id.clone();
    let left = core.running.core.store.call(move |db| {
        enter_worktree(db, &id, "w", Some("topic"))?;
        leave_worktree(db, &id, "w", Some("topic"), Some("trunk"))
    });
    left.await.unwrap().unwrap();

    core.link_pull(&session).await;
    let asked: Vec<String> = gh.calls().iter().map(|call| call.line()).collect();
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert!(asked[1].contains("branch=topic"), "{asked:?}");
    core.link_pull(&session).await;
    core.link_pull(&session).await;
    assert_eq!(gh.calls().len(), 2);
    core.stop().await;
}

#[tokio::test]
async fn listing_sessions_links_their_pull_requests() {
    let gh = FakeGh::new();
    gh.reply(
        "query BranchPulls(",
        branch_pulls(&[(15400, "OPEN", false)]),
    );
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let session = core
        .session_from(&cloned.project, issue_link(58))
        .await
        .unwrap();

    let listed = core
        .client
        .call::<SessionList>(SessionListParams { project_id: None })
        .await
        .unwrap();
    assert_eq!(listed[0].pull, None);
    let changed = core
        .broadcast_with(&session, &found_pull(15400, GithubState::Open, "issue-58"))
        .await;
    assert_eq!(changed.issue, Some(issue_link(58)));
    core.stop().await;
}

#[tokio::test]
async fn a_pull_request_card_keeps_the_sessions_link_current() {
    let gh = FakeGh::new();
    gh.reply("query Summary(", fixture("summary-pull-15381.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;
    let session = core.folder_session(&project).await;
    core.link(&session, None, Some(pull_link(15381))).await;
    let params = || GithubSummaryParams {
        project_id: project.id.clone(),
        kind: GithubKind::Pull,
        number: 15381,
    };

    let summary = core
        .client
        .call::<GithubSummaryGet>(params())
        .await
        .unwrap();
    assert_eq!(summary.session_id, Some(session.id.clone()));
    let fresh = GithubLink {
        kind: GithubKind::Pull,
        number: 15381,
        title: summary.title.clone(),
        url: summary.url.clone(),
        state: Some(GithubState::Closed),
        head: None,
    };
    core.broadcast_with(&session, &fresh).await;

    core.client
        .call::<GithubSummaryGet>(params())
        .await
        .unwrap();
    assert!(core.changed_sessions().await.is_empty());
    core.stop().await;
}

#[tokio::test]
async fn a_pull_link_stored_without_a_state_still_loads() {
    let mut core = TestCore::start(FakeGh::new()).await;
    let project = core.github_project().await;
    let session = core.folder_session(&project).await;
    let id = session.id.clone();
    let loaded = core
        .running
        .core
        .store
        .call(move |db| {
            db.execute(
                "UPDATE sessions SET pull_json = ?2 WHERE id = ?1",
                [
                    id.0.as_str(),
                    r#"{"kind":"pull","number":7,"title":"Old","url":"https://github.com/cli/cli/pull/7"}"#,
                ],
            )?;
            feresa_core::store::sessions::get(db, &id)
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        loaded.pull,
        Some(GithubLink {
            kind: GithubKind::Pull,
            number: 7,
            title: "Old".into(),
            url: "https://github.com/cli/cli/pull/7".into(),
            state: None,
            head: None,
        })
    );
    let sent = serde_json::to_value(&loaded).unwrap();
    assert_eq!(sent["pull"].get("state"), None);
    assert_eq!(sent["pull"].get("head"), None);
    core.stop().await;
}

fn pulls_of(changed: Vec<Session>) -> HashMap<SessionId, Option<GithubLink>> {
    changed
        .into_iter()
        .map(|session| (session.id, session.pull))
        .collect()
}

fn branch_pulls_asked(gh: &FakeGh) -> usize {
    gh.calls()
        .iter()
        .filter(|call| call.line().contains("query BranchPulls("))
        .count()
}

/// Folder sessions share the project's folder: a pull request from the branch checked out there
/// is each one's while the folder stays on it, and goes once it is on a branch without one.
#[tokio::test]
async fn a_pull_request_goes_when_the_folder_leaves_its_branch() {
    let gh = FakeGh::new();
    gh.reply(
        "query BranchPulls(",
        branch_pulls(&[(15400, "OPEN", false)]),
    );
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let one = core.folder_session(&cloned.project).await;
    let two = core.folder_session(&cloned.project).await;
    git(&cloned.app, &["checkout", "-q", "-b", "fix"]).await;
    core.changed_sessions().await;
    let both = |pull: Option<GithubLink>| {
        HashMap::from([(one.id.clone(), pull.clone()), (two.id.clone(), pull)])
    };
    let linked = Some(found_pull(15400, GithubState::Open, "fix"));

    core.link_pull(&one).await;
    assert_eq!(
        pulls_of(core.changed_sessions().await),
        both(linked.clone())
    );
    assert_eq!(branch_pulls_asked(&gh), 1);

    // Back on the default branch, which GitHub named: nothing is asked and both links go.
    git(&cloned.app, &["checkout", "-q", "trunk"]).await;
    core.link_pull(&two).await;
    assert_eq!(branch_pulls_asked(&gh), 1);
    assert_eq!(pulls_of(core.changed_sessions().await), both(None));

    // On another branch with no pull request of its own, the same.
    git(&cloned.app, &["checkout", "-q", "fix"]).await;
    core.link_pull(&one).await;
    assert_eq!(pulls_of(core.changed_sessions().await), both(linked));
    gh.reply("query BranchPulls(", branch_pulls(&[]));
    git(&cloned.app, &["checkout", "-q", "-b", "other"]).await;
    core.link_pull(&one).await;
    let asked = gh.calls().last().unwrap().line();
    assert!(asked.contains("branch=other"), "{asked}");
    assert_eq!(pulls_of(core.changed_sessions().await), both(None));

    core.link_pull(&one).await;
    assert!(core.changed_sessions().await.is_empty());
    core.stop().await;
}

/// A session started from a pull request holds it by number. Its worktree is on the pull
/// request's own branch, which answers with it; a rebase, a detached HEAD or a new branch after
/// that still keep it.
#[tokio::test]
async fn a_session_started_from_a_pull_request_keeps_it() {
    let gh = FakeGh::new();
    gh.reply("query Head(", fixture("head-15178.json"));
    gh.reply(
        "query BranchPulls(",
        branch_pulls(&[(15178, "OPEN", false)]),
    );
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let session = core
        .session_from(&cloned.project, pull_link(15178))
        .await
        .unwrap();
    assert_eq!(session.pull, Some(pull_link(15178)));
    let workdir = PathBuf::from(&session.workdir);
    assert_eq!(
        git(&workdir, &["symbolic-ref", "--short", "HEAD"]).await,
        "babakks/refresh-storage-errors"
    );
    core.changed_sessions().await;

    // Its title and state follow GitHub, and it is given no head.
    core.link_pull(&session).await;
    let current = GithubLink {
        head: None,
        ..found_pull(15178, GithubState::Open, "babakks/refresh-storage-errors")
    };
    assert_eq!(
        pulls_of(core.changed_sessions().await),
        HashMap::from([(session.id.clone(), Some(current))])
    );

    // A rebase stopped on a conflict, then a plain detached HEAD.
    git(&workdir, &["checkout", "-q", "--detach"]).await;
    let git_dir = workdir.join(git(&workdir, &["rev-parse", "--git-dir"]).await);
    std::fs::create_dir_all(git_dir.join("rebase-merge")).unwrap();
    core.link_pull(&session).await;
    std::fs::remove_dir_all(git_dir.join("rebase-merge")).unwrap();
    core.link_pull(&session).await;
    // A new branch, with no pull request of its own.
    gh.reply("query BranchPulls(", branch_pulls(&[]));
    git(&workdir, &["switch", "-q", "-c", "follow-up"]).await;
    core.link_pull(&session).await;
    assert!(core.changed_sessions().await.is_empty());
    core.stop().await;
}

/// A rebase detaches HEAD until it ends: the link from the branch stays through it, and goes
/// once HEAD is detached with no rebase under way.
#[tokio::test]
async fn a_rebase_keeps_the_branchs_link_until_it_ends() {
    let gh = FakeGh::new();
    gh.reply(
        "query BranchPulls(",
        branch_pulls(&[(15400, "OPEN", false)]),
    );
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let session = core.folder_session(&cloned.project).await;
    git(&cloned.app, &["checkout", "-q", "-b", "fix"]).await;
    core.link_pull(&session).await;
    core.broadcast_with(&session, &found_pull(15400, GithubState::Open, "fix"))
        .await;

    git(&cloned.app, &["checkout", "-q", "--detach"]).await;
    let rebase = cloned.app.join(".git/rebase-apply");
    std::fs::create_dir_all(&rebase).unwrap();
    core.link_pull(&session).await;
    assert!(core.changed_sessions().await.is_empty());

    std::fs::remove_dir_all(&rebase).unwrap();
    core.link_pull(&session).await;
    assert_eq!(
        pulls_of(core.changed_sessions().await),
        HashMap::from([(session.id.clone(), None)])
    );
    core.stop().await;
}

/// git failing in a folder, say over who owns it, tells nothing of its branch: every link there
/// stays, and GitHub is not asked.
#[tokio::test]
async fn a_git_failure_leaves_links_alone() {
    let gh = FakeGh::new();
    gh.reply(
        "query BranchPulls(",
        branch_pulls(&[(15400, "OPEN", false)]),
    );
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let by_branch = core.folder_session(&cloned.project).await;
    let older = core.folder_session(&cloned.project).await;
    git(&cloned.app, &["checkout", "-q", "-b", "fix"]).await;
    core.link_pull(&by_branch).await;
    core.link(&older, None, Some(pull_link(12))).await;
    core.changed_sessions().await;

    // A `.git` file naming a git folder that is not there: git fails without looking further up.
    std::fs::rename(cloned.app.join(".git"), cloned.app.join(".git-away")).unwrap();
    std::fs::write(cloned.app.join(".git"), "gitdir: missing\n").unwrap();
    core.link_pull(&by_branch).await;
    assert!(core.changed_sessions().await.is_empty());
    assert_eq!(branch_pulls_asked(&gh), 1);
    core.stop().await;
}

/// A turn that ends while its folder's lookup is out gets one more lookup after it, and that
/// one's answer lands.
#[tokio::test]
async fn a_turn_ending_during_a_lookup_gets_one_more() {
    let gh = FakeGh::new();
    let gate = Arc::new(Semaphore::new(0));
    gh.reply_after("query BranchPulls(", gate.clone(), branch_pulls(&[]));
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let session = core
        .session_from(&cloned.project, issue_link(58))
        .await
        .unwrap();
    core.changed_sessions().await;

    let running = core.running.core.clone();
    let id = session.id.clone();
    let first =
        tokio::spawn(async move { feresa_core::github::link_session_pull(&running, &id).await });
    tokio::time::timeout(TIMEOUT, async {
        while branch_pulls_asked(&gh) == 0 {
            feresa_testing::look_again().await;
        }
    })
    .await
    .expect("the first lookup asked nothing");
    // The turn ends while GitHub has not answered, having opened a pull request meanwhile.
    core.link_pull(&session).await;
    assert_eq!(branch_pulls_asked(&gh), 1);
    gh.reply(
        "query BranchPulls(",
        branch_pulls(&[(15400, "OPEN", false)]),
    );
    gate.add_permits(1);
    tokio::time::timeout(TIMEOUT, first)
        .await
        .expect("the lookups did not end")
        .unwrap()
        .unwrap();
    assert_eq!(branch_pulls_asked(&gh), 2);
    assert_eq!(
        pulls_of(core.changed_sessions().await),
        HashMap::from([(
            session.id.clone(),
            Some(found_pull(15400, GithubState::Open, "issue-58"))
        )])
    );
    core.stop().await;
}

/// Only a lookup by branch or Create pull request writes a pull link in the project's folder,
/// so one there without a head came from a branch, and goes once the folder is on the default
/// branch.
#[tokio::test]
async fn a_link_without_its_branch_goes_from_the_folder_on_the_default_branch() {
    let gh = FakeGh::new();
    gh.reply("query BranchPulls(", branch_pulls(&[]));
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let session = core.folder_session(&cloned.project).await;
    core.link(&session, None, Some(pull_link(12))).await;
    core.changed_sessions().await;

    core.link_pull(&session).await;
    assert_eq!(
        pulls_of(core.changed_sessions().await),
        HashMap::from([(session.id.clone(), None)])
    );
    core.stop().await;
}

#[tokio::test]
async fn a_pull_request_card_brings_every_link_to_it_current() {
    let gh = FakeGh::new();
    gh.reply("query Summary(", fixture("summary-pull-15381.json"));
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;
    let by_branch = core.folder_session(&project).await;
    let started = core.folder_session(&project).await;
    let other = core.folder_session(&project).await;
    let from_fix = GithubLink {
        head: Some("fix".into()),
        ..pull_link(15381)
    };
    core.link(&by_branch, None, Some(from_fix)).await;
    core.link(&started, Some(issue_link(58)), Some(pull_link(15381)))
        .await;
    core.link(&other, None, Some(pull_link(7))).await;
    core.changed_sessions().await;

    let summary = core
        .client
        .call::<GithubSummaryGet>(GithubSummaryParams {
            project_id: project.id.clone(),
            kind: GithubKind::Pull,
            number: 15381,
        })
        .await
        .unwrap();
    let fresh = |head: Option<&str>| GithubLink {
        kind: GithubKind::Pull,
        number: 15381,
        title: summary.title.clone(),
        url: summary.url.clone(),
        state: Some(GithubState::Closed),
        head: head.map(str::to_owned),
    };
    let changed = core.changed_sessions().await;
    assert_eq!(
        pulls_of(changed.clone()),
        HashMap::from([
            (by_branch.id.clone(), Some(fresh(Some("fix")))),
            (started.id.clone(), Some(fresh(None))),
        ])
    );
    let started_now = changed.iter().find(|s| s.id == started.id).unwrap();
    assert_eq!(started_now.issue, Some(issue_link(58)));
    core.stop().await;
}

/// The folder sessions of a project share its folder, so a list asks GitHub once for them all,
/// and a list within the minute asks nothing.
#[tokio::test]
async fn listing_sessions_asks_once_per_folder_and_minute() {
    let gh = FakeGh::new();
    gh.reply(
        "query BranchPulls(",
        branch_pulls(&[(15400, "OPEN", false)]),
    );
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let one = core.folder_session(&cloned.project).await;
    let two = core.folder_session(&cloned.project).await;
    git(&cloned.app, &["checkout", "-q", "-b", "fix"]).await;
    let list = SessionListParams { project_id: None };

    core.client.call::<SessionList>(list.clone()).await.unwrap();
    let linked = found_pull(15400, GithubState::Open, "fix");
    let mut waiting = vec![one.id.clone(), two.id.clone()];
    while !waiting.is_empty() {
        let changed = core.client.next_event::<OnSessionChanged>().await;
        if changed.pull.as_ref() == Some(&linked) {
            waiting.retain(|id| *id != changed.id);
        }
    }
    assert_eq!(branch_pulls_asked(&gh), 1);

    // GitHub has news, but the minute is not up.
    gh.reply(
        "query BranchPulls(",
        branch_pulls(&[(15400, "MERGED", false)]),
    );
    core.client.call::<SessionList>(list).await.unwrap();
    feresa_testing::pause(
        Duration::from_millis(300),
        "nothing may be asked in this time",
    )
    .await;
    assert_eq!(branch_pulls_asked(&gh), 1);
    assert!(core.changed_sessions().await.is_empty());
    core.stop().await;
}

/// While `gh` has not answered for a folder, a turn's end there starts no second lookup beside
/// the first.
#[tokio::test]
async fn a_lookup_under_way_is_not_started_again() {
    let gh = FakeGh::new();
    gh.hang("query BranchPulls(");
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let session = core
        .session_from(&cloned.project, issue_link(58))
        .await
        .unwrap();

    core.client
        .call::<SessionList>(SessionListParams { project_id: None })
        .await
        .unwrap();
    tokio::time::timeout(TIMEOUT, async {
        while branch_pulls_asked(&gh) == 0 {
            feresa_testing::look_again().await;
        }
    })
    .await
    .expect("the list looked nothing up");
    tokio::time::timeout(TIMEOUT, core.link_pull(&session))
        .await
        .expect("the turn's end waited on the lookup under way");
    assert_eq!(branch_pulls_asked(&gh), 1);
    core.stop().await;
}

fn changed(project: &Project, kind: GithubKind, change: GithubChange) -> GithubChangeParams {
    GithubChangeParams {
        project_id: project.id.clone(),
        kind,
        number: 58,
        change,
    }
}

fn issue_at_github(title: &str, body: &str, labels: &[&str]) -> String {
    let labels: Vec<Value> = labels.iter().map(|name| json!({ "name": name })).collect();
    json!({ "title": title, "body": body, "labels": labels }).to_string()
}

#[tokio::test]
async fn an_issue_says_what_stands_around_its_texts() {
    let mut recorded = fixture_json("issue-14053.json");
    let issue = &mut recorded["data"]["repository"]["issue"];
    let other = |number: u32, state: &str, reason: Value| {
        json!({
            "number": number,
            "title": format!("Issue {number}"),
            "url": format!("https://github.com/cli/cli/issues/{number}"),
            "state": state,
            "stateReason": reason,
        })
    };
    issue["stateReason"] = "DUPLICATE".into();
    issue["duplicateOf"] = other(7, "OPEN", Value::Null);
    issue["parent"] = other(6, "OPEN", Value::Null);
    issue["subIssues"] = json!({ "nodes": [
        other(8, "CLOSED", "COMPLETED".into()),
        other(9, "CLOSED", "NOT_PLANNED".into()),
    ] });
    issue["isPinned"] = true.into();
    issue["locked"] = true.into();
    issue["viewerSubscription"] = "SUBSCRIBED".into();
    issue["viewerCanLabel"] = true.into();
    issue["viewerCanUpdate"] = true.into();
    issue["lastEditedAt"] = "2026-09-01T10:00:00Z".into();
    issue["milestone"] = json!({ "number": 3, "title": "v3", "progressPercentage": 62.5 });
    issue["reactionGroups"] = json!([
        { "content": "THUMBS_UP", "viewerHasReacted": true, "reactors": { "totalCount": 4 } },
        { "content": "HEART", "viewerHasReacted": false, "reactors": { "totalCount": 0 } },
    ]);
    issue["timelineItems"]["nodes"] = json!([
        { "__typename": "ClosedEvent", "actor": null, "createdAt": "2026-09-01T10:00:00Z",
          "stateReason": "DUPLICATE",
          "duplicateOf": { "number": 7, "title": "Issue 7", "repository": { "nameWithOwner": "cli/cli" } } },
        { "__typename": "ClosedEvent", "actor": null, "createdAt": "2026-09-01T10:00:01Z",
          "stateReason": "NOT_PLANNED", "duplicateOf": null },
        { "__typename": "RenamedTitleEvent", "actor": null, "createdAt": "2026-09-01T10:00:02Z",
          "currentTitle": "New" },
        { "__typename": "MilestonedEvent", "actor": null, "createdAt": "2026-09-01T10:00:03Z",
          "milestoneTitle": "v3" },
        { "__typename": "SubIssueAddedEvent", "actor": null, "createdAt": "2026-09-01T10:00:04Z",
          "subIssue": { "number": 8, "title": "Issue 8", "repository": { "nameWithOwner": "cli/cli" } } },
        { "__typename": "LockedEvent", "actor": null, "createdAt": "2026-09-01T10:00:05Z" },
        comment_by_viewer("Mine", true),
        comment_by_viewer("Not mine", false),
    ]);
    let gh = FakeGh::new();
    gh.reply("query Issue(", recorded.to_string());
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;
    let issue = core
        .client
        .call::<GithubIssueGet>(GithubItemParams {
            project_id: project.id.clone(),
            number: 14053,
            cached: None,
        })
        .await
        .unwrap();

    assert_eq!(issue.closed_as, Some(GithubClosedAs::Duplicate));
    assert_eq!(issue.summary.state, GithubState::Closed);
    assert_eq!(issue.duplicate_of.unwrap().number, 7);
    let parent = issue.parent.unwrap();
    assert_eq!((parent.number, parent.state), (6, Some(GithubState::Open)));
    let under: Vec<_> = issue
        .sub_issues
        .iter()
        .map(|it| (it.number, it.state))
        .collect();
    assert_eq!(
        under,
        [
            (8, Some(GithubState::Completed)),
            (9, Some(GithubState::Closed))
        ]
    );
    assert!(issue.pinned);
    assert_eq!(
        issue.details,
        GithubDetails {
            milestone: Some(GithubMilestone {
                number: 3,
                title: "v3".into(),
                done_percent: 62,
            }),
            locked: true,
            subscribed: true,
            can_manage: true,
        }
    );
    assert_eq!(
        issue.around.reactions,
        [GithubReaction {
            kind: GithubReactionKind::ThumbsUp,
            count: 4,
            mine: true,
        }]
    );
    assert!(issue.around.edited && issue.around.can_edit && !issue.around.can_delete);
    assert_eq!(
        issue.around.url.as_deref(),
        Some("https://github.com/cli/cli/issues/14053")
    );
    assert!(issue.markdown.is_some_and(|text| !text.is_empty()));

    let said: Vec<_> = events(&issue.timeline)
        .iter()
        .map(|event| (event.kind, event.subject.clone().unwrap_or_default()))
        .collect();
    let is = |kind, subject: &str| (kind, subject.to_owned());
    assert_eq!(
        said,
        [
            is(GithubEventKind::Closed, "a duplicate of #7 Issue 7"),
            is(GithubEventKind::Closed, "not planned"),
            is(GithubEventKind::Renamed, "New"),
            is(GithubEventKind::Milestoned, "v3"),
            is(GithubEventKind::SubIssueAdded, "#8 Issue 8"),
            is(GithubEventKind::Locked, ""),
        ]
    );
    let comments = issue.timeline.iter().filter_map(|entry| match entry {
        TimelineEntry::Comment(it) => Some((it.markdown.clone()?, it.around.can_edit)),
        _ => None,
    });
    assert_eq!(
        comments.collect::<Vec<_>>(),
        [("Mine".to_owned(), true), ("Not mine".to_owned(), false)]
    );
    core.stop().await;
}

/// GitHub lets the repository's owner change both.
fn comment_by_viewer(body: &str, own: bool) -> Value {
    json!({
        "__typename": "IssueComment", "id": format!("IC_{body}"), "author": null,
        "authorAssociation": "NONE", "createdAt": "2026-09-02T10:00:00Z",
        "bodyHTML": format!("<p>{body}</p>"), "body": body, "url": "https://github.com/x",
        "lastEditedAt": null, "viewerDidAuthor": own, "viewerCanUpdate": true,
        "viewerCanDelete": true, "viewerCanReact": true, "reactionGroups": [],
    })
}

#[tokio::test]
async fn a_new_title_and_label_go_together_and_reach_the_session() {
    let gh = FakeGh::new();
    let path = "repos/cli/cli/issues/58";
    gh.reply("--method PATCH", "{}");
    let labels = ["bug", "priority: low", "rare", "ui"];
    gh.reply(
        "--method GET",
        issue_at_github("[BUG] The list jumps", "", &labels),
    );
    let mut core = TestCore::start(gh.clone()).await;
    let cloned = core.cloned_project().await;
    let project = &cloned.project;
    let link = GithubLink {
        url: "https://github.com/cli/cli/issues/58".into(),
        ..issue_link(58)
    };
    let session = core.session_from(project, link.clone()).await.unwrap();

    let sent = |gh: &FakeGh| {
        let calls = gh.calls();
        let call = calls.iter().rev().find(|it| it.line().contains("PATCH"));
        let call = call.unwrap();
        assert!(call.line().contains(path), "{}", call.line());
        call.stdin_json()
    };
    let title = |was: &str| GithubChange::Title {
        was: was.into(),
        title: " [FEATURE] The list glides ".into(),
    };
    assert_code(
        core.client
            .call::<GithubChangeItem>(changed(project, GithubKind::Issue, title("[BUG] It jumps")))
            .await,
        ErrorCode::Conflict,
    );
    let title = title("[BUG] The list jumps");
    core.client
        .call::<GithubChangeItem>(changed(project, GithubKind::Issue, title))
        .await
        .unwrap();
    assert_eq!(
        sent(&gh),
        json!({
            "title": "[FEATURE] The list glides",
            "labels": ["feature", "priority: low", "rare", "ui"],
        })
    );
    let listed = core
        .client
        .call::<SessionList>(SessionListParams { project_id: None })
        .await
        .unwrap();
    let held = listed.iter().find(|it| it.id == session.id).unwrap();
    assert_eq!(
        held.issue,
        Some(GithubLink {
            title: "[FEATURE] The list glides".into(),
            ..link
        })
    );

    let label = |name: &str| GithubChange::Label {
        name: name.into(),
        on: true,
    };
    core.client
        .call::<GithubChangeItem>(changed(project, GithubKind::Issue, label("priority: high")))
        .await
        .unwrap();
    assert_eq!(
        sent(&gh),
        json!({ "labels": ["bug", "ui", "priority: high"] })
    );
    // A pull request's title says no category, whatever it starts with.
    core.client
        .call::<GithubChangeItem>(changed(project, GithubKind::Pull, label("feature")))
        .await
        .unwrap();
    assert_eq!(
        sent(&gh),
        json!({ "labels": ["bug", "priority: low", "rare", "ui", "feature"] })
    );
    let empty = GithubChange::Title {
        was: "[BUG] The list jumps".into(),
        title: " ".into(),
    };
    assert_code(
        core.client
            .call::<GithubChangeItem>(changed(project, GithubKind::Issue, empty))
            .await,
        ErrorCode::BadRequest,
    );
    core.stop().await;
}

#[tokio::test]
async fn a_text_changed_meanwhile_is_not_overwritten() {
    let gh = FakeGh::new();
    gh.reply("--method PATCH", "{}");
    gh.reply("--method GET", issue_at_github("A", "One\r\nTwo", &[]));
    let node = json!({ "data": { "node": { "__typename": "IssueComment", "body": "Said" } } });
    gh.reply("query Said(", node.to_string());
    gh.reply("mutation(", r#"{"data":{}}"#);
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;
    let long = "@ long ".repeat(9000);
    let body = |was: &str| GithubChange::Body {
        was: was.into(),
        body: long.clone(),
    };
    let comment = |was: &str| GithubChange::EditComment {
        id: "IC_1".into(),
        was: was.into(),
        body: long.clone(),
    };
    for stale in [body("One"), comment("Say")] {
        assert_code(
            core.client
                .call::<GithubChangeItem>(changed(&project, GithubKind::Issue, stale))
                .await,
            ErrorCode::Conflict,
        );
    }
    let wrote = |call: &feresa_core::github::GhCall| {
        call.line().contains("PATCH") || call.line().contains("mutation(")
    };
    assert!(!gh.calls().iter().any(wrote), "{:?}", gh.calls());

    for fresh in [body("One\nTwo"), comment("Said")] {
        core.client
            .call::<GithubChangeItem>(changed(&project, GithubKind::Issue, fresh))
            .await
            .unwrap();
    }
    let calls = gh.calls();
    let writes: Vec<_> = calls.iter().filter(|call| wrote(call)).collect();
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[0].stdin_json(), json!({ "body": long }));
    // On stdin, as Windows takes no command line that long.
    assert!(writes[1].line().contains("updateIssueComment"));
    assert!(writes[1].line().ends_with("-F body=@-"));
    assert_eq!(writes[1].stdin.as_deref(), Some(long.as_bytes()));
    core.stop().await;
}

#[tokio::test]
async fn each_change_asks_github_for_the_right_thing() {
    let gh = FakeGh::new();
    gh.reply("--method", "{}");
    gh.reply("mutation(", r#"{"data":{}}"#);
    let ids =
        json!({ "data": { "repository": { "item": { "id": "I_58" }, "other": { "id": "I_9" } } } });
    gh.reply("query NodeIds(", ids.to_string());
    let node = json!({ "data": { "node": { "__typename": "IssueComment", "body": "Said" } } });
    gh.reply("query Said(", node.to_string());
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;
    let react = |id: Option<&str>, on| GithubChange::Reaction {
        id: id.map(str::to_owned),
        kind: GithubReactionKind::Heart,
        on,
    };
    let login = || "octocat".to_owned();
    for (change, asked) in [
        (
            react(None, true),
            &["addReaction(", "id=I_58", "content=HEART"][..],
        ),
        (react(Some("IC_1"), false), &["removeReaction(", "id=IC_1"]),
        (
            GithubChange::Pinned { on: true },
            &[" pinIssue(", "id=I_58"],
        ),
        (GithubChange::Pinned { on: false }, &["unpinIssue("]),
        (GithubChange::Locked { on: true }, &[" lockLockable("]),
        (GithubChange::Locked { on: false }, &["unlockLockable("]),
        (
            GithubChange::Subscribed { on: true },
            &["state: SUBSCRIBED"],
        ),
        (
            GithubChange::Subscribed { on: false },
            &["state: UNSUBSCRIBED"],
        ),
        (
            GithubChange::SubIssue {
                number: 9,
                on: true,
            },
            &["addSubIssue(", "id=I_58", "other=I_9"],
        ),
        (
            GithubChange::SubIssue {
                number: 9,
                on: false,
            },
            &["removeSubIssue("],
        ),
        (
            GithubChange::DeleteComment { id: "IC_1".into() },
            &["deleteIssueComment(", "id=IC_1"],
        ),
        (
            GithubChange::Assignee {
                login: login(),
                on: true,
            },
            &["POST", "issues/58/assignees"],
        ),
        (
            GithubChange::Assignee {
                login: login(),
                on: false,
            },
            &["DELETE", "issues/58/assignees"],
        ),
        (
            GithubChange::Milestone { number: Some(3) },
            &["PATCH", "issues/58"],
        ),
        (
            GithubChange::Milestone { number: None },
            &["PATCH", "issues/58"],
        ),
    ] {
        core.client
            .call::<GithubChangeItem>(changed(&project, GithubKind::Issue, change))
            .await
            .unwrap();
        let calls = gh.calls();
        let line = calls.last().unwrap().line();
        for part in asked {
            assert!(line.contains(part), "{part} in {line}");
        }
    }
    let bodies: Vec<Value> = gh
        .calls()
        .iter()
        .filter(|call| call.stdin.is_some())
        .map(|call| call.stdin_json())
        .collect();
    assert_eq!(
        bodies,
        [
            json!({ "assignees": ["octocat"] }),
            json!({ "assignees": ["octocat"] }),
            json!({ "milestone": 3 }),
            json!({ "milestone": null }),
        ]
    );
    let itself = GithubChange::SubIssue {
        number: 58,
        on: true,
    };
    assert_code(
        core.client
            .call::<GithubChangeItem>(changed(&project, GithubKind::Issue, itself))
            .await,
        ErrorCode::BadRequest,
    );
    core.stop().await;
}

#[tokio::test]
async fn an_issue_closes_for_a_reason() {
    let gh = FakeGh::new();
    gh.reply("--method PATCH", fixture("rest-issue.json"));
    gh.reply("query Summary(", fixture("summary-issue-14053.json"));
    gh.reply("mutation(", r#"{"data":{}}"#);
    let ids =
        json!({ "data": { "repository": { "item": { "id": "I_1" }, "other": { "id": "I_9" } } } });
    gh.reply("query NodeIds(", ids.to_string());
    let mut core = TestCore::start(gh.clone()).await;
    let project = core.github_project().await;
    let close = |closed_as, duplicate_of| GithubSetStateParams {
        project_id: project.id.clone(),
        kind: GithubKind::Issue,
        number: 14053,
        open: false,
        closed_as: Some(closed_as),
        duplicate_of,
    };
    core.client
        .call::<GithubSetState>(close(GithubClosedAs::NotPlanned, None))
        .await
        .unwrap();
    assert_eq!(
        gh.calls()[0].stdin_json(),
        json!({ "state": "closed", "state_reason": "not_planned" })
    );
    let nothing = close(GithubClosedAs::Duplicate, None);
    assert_code(
        core.client.call::<GithubSetState>(nothing).await,
        ErrorCode::BadRequest,
    );
    core.client
        .call::<GithubSetState>(close(GithubClosedAs::Duplicate, Some(9)))
        .await
        .unwrap();
    let calls = gh.calls();
    let closing = calls.iter().find(|it| it.line().contains("closeIssue("));
    let line = closing.unwrap().line();
    assert!(
        line.contains("stateReason: DUPLICATE") && line.contains("other=I_9"),
        "{line}"
    );
    core.stop().await;
}
