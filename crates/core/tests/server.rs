#![expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use feresa_agents::ThreadStart;
use feresa_agents::claude::SpawnTag;
use feresa_agents::host::{
    ChildKey, HelperOptions, HostKind, LocalHost, ProcessHost, SpawnSpec, connect_or_start,
};
use feresa_core::instance::{INSTANCE_FILE, InstanceFile};
use feresa_core::live::terminal_tag;
use feresa_core::router::Router;
use feresa_core::store::Store;
use feresa_core::{
    CoreConfig, RunningCore, StartError, Stop, base_router, lock_data_dir, open_host, start,
};
use feresa_protocol::*;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::handshake::client::Request;
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async_with_config};

const TIMEOUT: Duration = Duration::from_secs(60);

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct TestCore {
    dir: feresa_testing::TempDir,
    running: RunningCore,
}

impl TestCore {
    async fn start() -> Self {
        let dir = feresa_testing::tempdir().unwrap();
        let running = start_in(dir.path(), base_router()).await;
        TestCore { dir, running }
    }

    fn port(&self) -> u16 {
        self.running.port
    }

    fn token(&self) -> String {
        self.running.token.clone()
    }

    async fn client(&self) -> Client {
        client(self.port(), &self.token()).await
    }

    async fn stop(self) -> feresa_testing::TempDir {
        self.running.stop(Stop::Quit).await;
        self.dir
    }
}

async fn start_in(dir: &Path, router: Router) -> RunningCore {
    match start(CoreConfig::new(dir.to_path_buf(), true), router).await {
        Ok(running) => running,
        Err(StartError::AlreadyRunning) => panic!("a core is already running in {}", dir.display()),
        Err(StartError::Other(err)) => panic!("the core failed to start: {err:#}"),
    }
}

fn request(port: u16, protocols: Option<&str>, origin: Option<&str>) -> Request {
    let mut request = format!("ws://127.0.0.1:{port}/")
        .into_client_request()
        .unwrap();
    if let Some(protocols) = protocols {
        request.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_str(protocols).unwrap(),
        );
    }
    if let Some(origin) = origin {
        request
            .headers_mut()
            .insert("Origin", HeaderValue::from_str(origin).unwrap());
    }
    request
}

fn protocols(token: &str) -> String {
    format!("feresa.v1, feresa.token.{token}")
}

async fn connect(request: Request) -> Result<Ws, tungstenite::Error> {
    let config = WebSocketConfig::default()
        .max_message_size(None)
        .max_frame_size(None);
    let (ws, response) = tokio::time::timeout(
        TIMEOUT,
        connect_async_with_config(request, Some(config), false),
    )
    .await
    .expect("the handshake timed out")?;
    assert_eq!(
        response
            .headers()
            .get("Sec-WebSocket-Protocol")
            .map(|v| v.to_str().unwrap()),
        Some("feresa.v1")
    );
    Ok(ws)
}

fn refused_status(result: Result<Ws, tungstenite::Error>) -> StatusCode {
    match result {
        Err(tungstenite::Error::Http(response)) => response.status(),
        Err(err) => panic!("expected an HTTP refusal, got {err}"),
        Ok(_) => panic!("expected the handshake to fail, but it connected"),
    }
}

/// Connects and says hello.
async fn client(port: u16, token: &str) -> Client {
    let mut client = Client::connect(port, token).await;
    client.hello().await;
    client
}

struct Client {
    ws: Ws,
    next_id: u64,
    events: VecDeque<(String, Value)>,
}

impl Client {
    async fn connect(port: u16, token: &str) -> Client {
        let ws = connect(request(port, Some(&protocols(token)), None))
            .await
            .unwrap();
        Client::from_ws(ws)
    }

    fn from_ws(ws: Ws) -> Client {
        Client {
            ws,
            next_id: 1,
            events: VecDeque::new(),
        }
    }

    async fn hello(&mut self) -> HelloResult {
        self.call::<Hello>(HelloParams {
            protocol_version: PROTOCOL_VERSION,
            client: "server tests".into(),
        })
        .await
        .unwrap()
    }

    async fn call<M: Method>(&mut self, params: M::Params) -> Result<M::Result, RpcError> {
        let result = self
            .call_raw(M::NAME, serde_json::to_value(params).unwrap())
            .await?;
        Ok(serde_json::from_value(result).unwrap())
    }

    async fn call_raw(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
        let id = self.next_id;
        self.next_id += 1;
        let frame = ClientFrame::Request {
            id,
            once: None,
            method: method.into(),
            params,
        };
        self.ws
            .send(Message::text(serde_json::to_string(&frame).unwrap()))
            .await
            .unwrap();
        loop {
            match self.read_frame().await {
                ServerFrame::Result { id: got, result } if got == id => return Ok(result),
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

    /// The next event in arrival order, which must be an `E`.
    async fn next_event<E: EventKind>(&mut self) -> E::Data {
        let (name, data) = match self.events.pop_front() {
            Some(event) => event,
            None => match self.read_frame().await {
                ServerFrame::Event { event, data } => (event, data),
                other => panic!("expected {}, got {other:?}", E::NAME),
            },
        };
        assert_eq!(name, E::NAME, "events arrive in order: data {data}");
        serde_json::from_value(data).unwrap()
    }

    /// Makes one round trip, then requires that no event is waiting.
    async fn assert_no_events(&mut self) {
        self.call::<ProjectList>(ProjectListParams {})
            .await
            .unwrap();
        assert!(
            self.events.is_empty(),
            "unexpected events: {:?}",
            self.events
        );
    }

    async fn add_project(&mut self, path: &Path) -> Result<Project, RpcError> {
        self.call::<ProjectAdd>(ProjectAddParams {
            path: path.to_str().unwrap().into(),
        })
        .await
    }

    /// Waits for the server to close the connection, returning the close code if it sent one.
    async fn closed(&mut self) -> Option<CloseCode> {
        loop {
            match tokio::time::timeout(TIMEOUT, self.ws.next())
                .await
                .expect("the core did not close the connection")
            {
                Some(Ok(Message::Close(frame))) => return frame.map(|f| f.code),
                Some(Ok(_)) => {}
                Some(Err(_)) | None => return None,
            }
        }
    }
}

fn make_dir(parent: &Path, name: &str) -> PathBuf {
    let dir = parent.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn same_folder(a: impl AsRef<Path>, b: impl AsRef<Path>) -> bool {
    dunce::canonicalize(a).unwrap() == dunce::canonicalize(b).unwrap()
}

fn assert_code(result: Result<impl std::fmt::Debug, RpcError>, code: ErrorCode) -> RpcError {
    match result {
        Err(err) => {
            assert_eq!(err.code, code, "{err:?}");
            assert!(!err.message.is_empty());
            err
        }
        Ok(value) => panic!("expected {code:?}, got {value:?}"),
    }
}

/// Runs git with an empty global config and no system config, so the owner's settings do not matter.
async fn git(folder: &Path, args: &[&str]) {
    let empty_config = folder.parent().unwrap().join("empty.gitconfig");
    std::fs::write(&empty_config, "").unwrap();
    let mut command = tokio::process::Command::new("git");
    command
        // Its check for upkeep after each commit starts two more programs.
        .args(["-c", "maintenance.auto=false"])
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", &empty_config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    let output = command.output().await.unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

async fn git_repo(parent: &Path, name: &str, origin: Option<&str>) -> PathBuf {
    let folder = make_dir(parent, name);
    git(&folder, &["-c", "init.defaultBranch=main", "init", "-q"]).await;
    if let Some(url) = origin {
        git(&folder, &["remote", "add", "origin", url]).await;
    }
    folder
}

#[tokio::test]
async fn rejects_a_connection_without_the_token() {
    let core = TestCore::start().await;
    let status = refused_status(connect(request(core.port(), Some("feresa.v1"), None)).await);
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let status = refused_status(connect(request(core.port(), None, None)).await);
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    core.stop().await;
}

#[tokio::test]
async fn rejects_a_wrong_token() {
    let core = TestCore::start().await;
    let wrong = "0".repeat(64);
    assert_ne!(wrong, core.token());
    let status =
        refused_status(connect(request(core.port(), Some(&protocols(&wrong)), None)).await);
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let status =
        refused_status(connect(request(core.port(), Some("feresa.v1, feresa.token."), None)).await);
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    core.stop().await;
}

#[tokio::test]
async fn rejects_a_foreign_origin() {
    let core = TestCore::start().await;
    let token = protocols(&core.token());

    let status = refused_status(
        connect(request(
            core.port(),
            Some(&token),
            Some("https://evil.example"),
        ))
        .await,
    );
    assert_eq!(status, StatusCode::FORBIDDEN);

    let ws = connect(request(
        core.port(),
        Some(&token),
        Some("http://tauri.localhost"),
    ))
    .await
    .unwrap();
    Client::from_ws(ws).hello().await;

    let ws = connect(request(core.port(), Some(&token), None))
        .await
        .unwrap();
    Client::from_ws(ws).hello().await;
    core.stop().await;
}

#[tokio::test]
async fn first_request_must_be_hello() {
    let core = TestCore::start().await;
    let mut client = Client::connect(core.port(), &core.token()).await;

    let err = assert_code(
        client.call::<ProjectList>(ProjectListParams {}).await,
        ErrorCode::BadRequest,
    );
    assert!(
        err.message.to_lowercase().contains("say hello first"),
        "{}",
        err.message
    );

    let hello = client.hello().await;
    assert_eq!(hello.protocol_version, PROTOCOL_VERSION);
    assert!(hello.dev);
    assert!(!hello.core_version.is_empty());
    assert_eq!(
        client
            .call::<ProjectList>(ProjectListParams {})
            .await
            .unwrap(),
        vec![]
    );
    core.stop().await;
}

#[tokio::test]
async fn hello_rejects_a_protocol_mismatch() {
    let core = TestCore::start().await;
    let mut client = Client::connect(core.port(), &core.token()).await;
    let other = PROTOCOL_VERSION + 41;

    let result = client
        .call::<Hello>(HelloParams {
            protocol_version: other,
            client: "old window".into(),
        })
        .await;
    let err = assert_code(result, ErrorCode::BadRequest);
    assert!(
        err.message.contains(&PROTOCOL_VERSION.to_string()),
        "{}",
        err.message
    );
    assert!(err.message.contains(&other.to_string()), "{}", err.message);

    assert_code(
        client.call::<ProjectList>(ProjectListParams {}).await,
        ErrorCode::BadRequest,
    );
    client.hello().await;
    client
        .call::<ProjectList>(ProjectListParams {})
        .await
        .unwrap();
    core.stop().await;
}

#[tokio::test]
async fn project_add_list_remove_round_trip() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let folder = make_dir(folders.path(), "widgets");
    let mut a = core.client().await;
    let mut b = core.client().await;

    let project = a.add_project(&folder).await.unwrap();
    assert_eq!(project.name, "widgets");
    assert!(same_folder(&project.path, &folder));
    assert!(!project.is_git);
    assert_eq!(project.github, None);
    assert!(project.created_ms > 0);
    assert_eq!(b.next_event::<OnProjectChanged>().await, project);

    assert_eq!(
        a.call::<ProjectList>(ProjectListParams {}).await.unwrap(),
        vec![project.clone()]
    );
    assert_eq!(
        b.call::<ProjectList>(ProjectListParams {}).await.unwrap(),
        vec![project.clone()]
    );

    let second = a
        .add_project(&make_dir(folders.path(), "gadgets"))
        .await
        .unwrap();
    assert_eq!(b.next_event::<OnProjectChanged>().await, second);
    assert_eq!(
        a.call::<ProjectList>(ProjectListParams {}).await.unwrap(),
        vec![second.clone(), project.clone()],
        "a new project comes first"
    );

    let removed = a
        .call::<ProjectRemove>(ProjectRemoveParams {
            project_id: project.id.clone(),
            agreed: None,
        })
        .await;
    assert_eq!(removed.unwrap(), Empty {});
    assert_eq!(
        b.next_event::<OnProjectRemoved>().await,
        ProjectRemoved {
            project_id: project.id.clone()
        }
    );
    assert_eq!(
        a.call::<ProjectList>(ProjectListParams {}).await.unwrap(),
        vec![second]
    );

    let again = a
        .call::<ProjectRemove>(ProjectRemoveParams {
            project_id: project.id,
            agreed: None,
        })
        .await;
    assert_code(again, ErrorCode::NotFound);
    core.stop().await;
}

#[tokio::test]
async fn project_add_handles_awkward_paths() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;

    for name in ["my project", "项目 ü"] {
        let folder = make_dir(folders.path(), name);
        let project = client.add_project(&folder).await.unwrap();
        assert_eq!(project.name, name);
        assert!(
            same_folder(&project.path, &folder),
            "{} vs {}",
            project.path,
            folder.display()
        );
    }

    let mut long = dunce::canonicalize(folders.path()).unwrap();
    while long.as_os_str().len() <= 300 {
        long.push("a folder name that makes the path long");
    }
    std::fs::create_dir_all(format!(r"\\?\{}", long.display())).unwrap();
    let project = client.add_project(&long).await.unwrap();
    assert_eq!(project.name, "a folder name that makes the path long");
    assert!(
        same_folder(&project.path, &long),
        "{} vs {}",
        project.path,
        long.display()
    );

    let missing = client.add_project(&folders.path().join("not here")).await;
    assert_code(missing, ErrorCode::NotFound);

    let relative = client
        .call::<ProjectAdd>(ProjectAddParams {
            path: "my project".into(),
        })
        .await;
    assert_code(relative, ErrorCode::BadRequest);

    let file = folders.path().join("notes.txt");
    std::fs::write(&file, "not a folder").unwrap();
    assert_code(client.add_project(&file).await, ErrorCode::BadRequest);

    let shouted = folders.path().join("MY PROJECT");
    assert_code(client.add_project(&shouted).await, ErrorCode::Conflict);

    assert_eq!(
        client
            .call::<ProjectList>(ProjectListParams {})
            .await
            .unwrap()
            .len(),
        3
    );
    core.stop().await;
}

#[tokio::test]
async fn project_add_detects_git_and_github() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let widgets = Some(GithubRepo {
        owner: "acme".into(),
        repo: "widgets".into(),
    });

    let ssh = git_repo(
        folders.path(),
        "ssh",
        Some("git@github.com:acme/widgets.git"),
    )
    .await;
    let project = client.add_project(&ssh).await.unwrap();
    assert!(project.is_git);
    assert_eq!(project.github, widgets);

    let https = git_repo(
        folders.path(),
        "https",
        Some("https://github.com/acme/widgets.git"),
    )
    .await;
    let project = client.add_project(&https).await.unwrap();
    assert!(project.is_git);
    assert_eq!(project.github, widgets);

    let gitlab = git_repo(
        folders.path(),
        "gitlab",
        Some("https://gitlab.com/acme/widgets.git"),
    )
    .await;
    let project = client.add_project(&gitlab).await.unwrap();
    assert!(project.is_git);
    assert_eq!(project.github, None);

    let no_origin = git_repo(folders.path(), "no origin", None).await;
    let project = client.add_project(&no_origin).await.unwrap();
    assert!(project.is_git);
    assert_eq!(project.github, None);

    let plain = make_dir(folders.path(), "plain");
    let project = client.add_project(&plain).await.unwrap();
    assert!(!project.is_git);
    assert_eq!(project.github, None);
    core.stop().await;
}

async fn new_session(client: &mut Client, folder: &Path) -> Session {
    let project = client.add_project(folder).await.unwrap();
    client
        .call::<SessionCreate>(SessionCreateParams {
            project_id: project.id,
            title: None,
            worktree: false,
            from: None,
            more_issues: Vec::new(),
        })
        .await
        .unwrap()
}

async fn listed(client: &mut Client, id: &SessionId) -> Session {
    let sessions = client
        .call::<SessionList>(SessionListParams { project_id: None })
        .await
        .unwrap();
    sessions.into_iter().find(|s| &s.id == id).unwrap()
}

#[tokio::test]
async fn a_folder_session_reports_its_current_branch() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let repo = git_repo(folders.path(), "app", None).await;
    let identity = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
    git(
        &repo,
        &[
            &identity[..],
            &["commit", "-q", "--allow-empty", "-m", "first"],
        ]
        .concat(),
    )
    .await;
    git(&repo, &["checkout", "-q", "-b", "feature/login"]).await;

    let session = new_session(&mut client, &repo).await;
    assert_eq!(session.branch.as_deref(), Some("feature/login"));
    assert_eq!(
        listed(&mut client, &session.id).await.branch.as_deref(),
        Some("feature/login")
    );

    git(&repo, &["checkout", "-q", "--detach"]).await;
    let short_id = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(&repo)
        .output()
        .unwrap()
        .stdout;
    let short_id = String::from_utf8(short_id).unwrap().trim().to_owned();
    assert_eq!(
        listed(&mut client, &session.id).await.branch,
        Some(short_id)
    );
    core.stop().await;
}

#[tokio::test]
async fn a_folder_that_is_not_a_repository_has_no_branch() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let session = new_session(&mut client, &make_dir(folders.path(), "plain")).await;
    assert_eq!(session.branch, None);
    assert_eq!(listed(&mut client, &session.id).await.branch, None);

    // Nor does a plain folder inside one: the branch is the repository's, not the folder's.
    let repo = repo_with_a_commit(folders.path(), "app").await;
    let inside = new_session(&mut client, &make_dir(&repo, "docs")).await;
    assert_eq!(inside.branch, None);
    assert_eq!(listed(&mut client, &inside.id).await.branch, None);
    core.stop().await;
}

/// What git prints in `folder`, with the owner's settings left out.
fn git_says(folder: &Path, args: &[&str]) -> Option<String> {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

async fn commit(folder: &Path, message: &str) {
    let identity = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
    let args = [
        &identity[..],
        &["commit", "-q", "--allow-empty", "-m", message],
    ]
    .concat();
    git(folder, &args).await;
}

/// A repository with one commit on `main`.
async fn repo_with_a_commit(parent: &Path, name: &str) -> PathBuf {
    let repo = git_repo(parent, name, None).await;
    commit(&repo, "first").await;
    repo
}

async fn worktree_session(client: &mut Client, project: &ProjectId) -> Session {
    client
        .call::<SessionCreate>(SessionCreateParams {
            project_id: project.clone(),
            title: None,
            worktree: true,
            from: None,
            more_issues: Vec::new(),
        })
        .await
        .unwrap()
}

async fn delete_check(client: &mut Client, id: &SessionId) -> WorktreeCheck {
    client
        .call::<SessionDeleteCheck>(SessionDeleteCheckParams {
            session_id: id.clone(),
        })
        .await
        .unwrap()
        .worktree
        .expect("a worktree Feresa made")
}

fn assert_dated(branch: &str) {
    let rest = branch
        .strip_prefix("feresa/")
        .unwrap_or_else(|| panic!("{branch}"));
    let stamp = rest.get(..13).unwrap_or_else(|| panic!("{branch}"));
    assert!(
        stamp.as_bytes()[8] == b'-'
            && stamp
                .bytes()
                .enumerate()
                .all(|(i, b)| i == 8 || b.is_ascii_digit()),
        "{branch}"
    );
}

#[tokio::test]
async fn a_worktree_session_works_in_its_own_folder_on_a_new_branch() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let repo = repo_with_a_commit(folders.path(), "app").await;
    let project = client.add_project(&repo).await.unwrap();

    let session = worktree_session(&mut client, &project.id).await;
    let worktree = session.worktree.clone().expect("a worktree session");
    assert_dated(&worktree.branch);
    assert_eq!(worktree.base, "main");
    assert!(worktree.made_by_feresa);
    assert_eq!(session.branch.as_deref(), Some(worktree.branch.as_str()));
    let expected = folders
        .path()
        .join(".feresa-worktrees")
        .join("app")
        .join(worktree.branch.replace('/', "-"));
    assert!(same_folder(&session.workdir, &expected));
    let workdir = Path::new(&session.workdir);
    assert_eq!(
        git_says(workdir, &["symbolic-ref", "--short", "HEAD"]).as_deref(),
        Some(worktree.branch.as_str())
    );
    // The project folder stays on its own branch.
    assert_eq!(
        git_says(&repo, &["symbolic-ref", "--short", "HEAD"]).as_deref(),
        Some("main")
    );
    assert_eq!(listed(&mut client, &session.id).await, session);

    let second = worktree_session(&mut client, &project.id).await;
    let second_branch = second.worktree.unwrap().branch;
    assert_ne!(second_branch, worktree.branch);
    assert_ne!(second.workdir, session.workdir);
    if second_branch.starts_with(&worktree.branch) {
        assert_eq!(second_branch, format!("{}-2", worktree.branch));
    }
    core.stop().await;
}

#[tokio::test]
async fn a_worktree_session_in_a_folder_with_spaces_and_non_latin_letters() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let parent = make_dir(folders.path(), "Мои проекты");
    let mut client = core.client().await;
    let repo = repo_with_a_commit(&parent, "my app 项目").await;
    let project = client.add_project(&repo).await.unwrap();

    let session = worktree_session(&mut client, &project.id).await;
    let branch = session.worktree.unwrap().branch;
    assert_dated(&branch);
    let expected = parent
        .join(".feresa-worktrees")
        .join("my app 项目")
        .join(branch.replace('/', "-"));
    assert!(same_folder(&session.workdir, &expected));
    assert_eq!(
        git_says(
            Path::new(&session.workdir),
            &["symbolic-ref", "--short", "HEAD"]
        ),
        Some(branch)
    );
    core.stop().await;
}

#[tokio::test]
async fn a_worktree_session_needs_a_git_project() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let project = client
        .add_project(&make_dir(folders.path(), "plain"))
        .await
        .unwrap();
    let refused = assert_code(
        client
            .call::<SessionCreate>(SessionCreateParams {
                project_id: project.id,
                title: None,
                worktree: true,
                from: None,
                more_issues: Vec::new(),
            })
            .await,
        ErrorCode::BadRequest,
    );
    assert_eq!(
        refused.message,
        "This project folder is not a git repository."
    );
    assert!(!folders.path().join(".feresa-worktrees").exists());
    core.stop().await;
}

#[tokio::test]
async fn delete_check_counts_uncommitted_and_unpushed_work() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let origin = make_dir(folders.path(), "origin.git");
    git(&origin, &["init", "-q", "--bare"]).await;
    let repo = repo_with_a_commit(folders.path(), "app").await;
    git(
        &repo,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    )
    .await;
    git(&repo, &["push", "-q", "origin", "main"]).await;
    git(&repo, &["remote", "set-head", "origin", "main"]).await;
    let project = client.add_project(&repo).await.unwrap();

    let session = worktree_session(&mut client, &project.id).await;
    let branch = session.worktree.clone().unwrap().branch;
    assert_eq!(session.worktree.as_ref().unwrap().base, "origin/main");
    let fresh = delete_check(&mut client, &session.id).await;
    assert_eq!(fresh.path, session.workdir);
    assert_eq!(fresh.branch, branch);
    assert_eq!(
        (fresh.uncommitted, fresh.unpushed, fresh.merged),
        (0, 0, true)
    );

    let workdir = Path::new(&session.workdir);
    commit(workdir, "one").await;
    commit(workdir, "two").await;
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(workdir.join(name), "new").unwrap();
    }
    let busy = delete_check(&mut client, &session.id).await;
    assert_eq!(
        (busy.uncommitted, busy.unpushed, busy.merged),
        (3, 2, false)
    );

    let folder_session = new_session(&mut client, &make_dir(folders.path(), "plain")).await;
    let none = client
        .call::<SessionDeleteCheck>(SessionDeleteCheckParams {
            session_id: folder_session.id,
        })
        .await
        .unwrap();
    assert_eq!(none.worktree, None);
    core.stop().await;
}

async fn copy_into_worktrees(client: &mut Client, project: &ProjectId, files: &[&str]) {
    client
        .call::<ProjectSetStartSettings>(SetStartSettingsParams {
            project_id: project.clone(),
            skill: None,
            files: files.iter().map(|file| (*file).to_owned()).collect(),
            after_merge: None,
            after_merge_about: None,
            app_install: None,
        })
        .await
        .unwrap();
}

fn write(folder: &Path, name: &str, text: &str) {
    let path = folder.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// `app`, whose `kept/tracked.txt` is in git, with files beside it that are not.
async fn repo_with_untracked_files(parent: &Path) -> PathBuf {
    let repo = git_repo(parent, "app", None).await;
    write(&repo, ".gitignore", ".env\n");
    write(&repo, "kept/tracked.txt", "in git");
    git(&repo, &["add", "."]).await;
    commit(&repo, "first").await;
    write(&repo, "CLAUDE.md", "the rules");
    write(&repo, ".env", "KEY=1");
    write(&repo, "kept/local.txt", "not in git");
    write(&repo, "kept/deep/er.txt", "deep");
    write(&repo, "other.txt", "not asked for");
    let inner = make_dir(&repo.join("kept"), "inner");
    git(&inner, &["init", "-q"]).await;
    // `git` leaves its settings beside the folder it works in.
    std::fs::remove_file(repo.join("kept/empty.gitconfig")).unwrap();
    write(&inner, "own.txt", "a repository of its own");
    repo
}

#[tokio::test]
async fn a_new_worktree_gets_the_projects_untracked_files() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let repo = repo_with_untracked_files(folders.path()).await;
    let project = client.add_project(&repo).await.unwrap().id;
    let has = |session: &Session, name: &str| {
        std::fs::read_to_string(Path::new(&session.workdir).join(name)).ok()
    };

    let usual = worktree_session(&mut client, &project).await;
    assert_eq!(has(&usual, "CLAUDE.md").as_deref(), Some("the rules"));
    assert_eq!(has(&usual, ".env"), None);

    // Changed here and not committed, so the worktree's own is another.
    write(&repo, "kept/tracked.txt", "changed");
    copy_into_worktrees(&mut client, &project, &[".env", "kept", "missing"]).await;
    let picked = worktree_session(&mut client, &project).await;
    assert_eq!(has(&picked, ".env").as_deref(), Some("KEY=1"));
    assert_eq!(
        has(&picked, "kept/local.txt").as_deref(),
        Some("not in git")
    );
    assert_eq!(has(&picked, "kept/deep/er.txt").as_deref(), Some("deep"));
    assert_eq!(has(&picked, "kept/tracked.txt").as_deref(), Some("in git"));
    for left in ["CLAUDE.md", "other.txt", "missing", "kept/inner/own.txt"] {
        assert_eq!(has(&picked, left), None, "{left}");
    }
    core.stop().await;
}

#[tokio::test]
async fn a_session_being_made_tells_its_steps() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let repo = repo_with_untracked_files(folders.path()).await;
    let project = client.add_project(&repo).await.unwrap().id;
    copy_into_worktrees(&mut client, &project, &[".env", "kept"]).await;
    let mut window = core.client().await;
    worktree_session(&mut client, &project).await;
    // It has no remote to fetch from, and the repository in `kept` is not copied.
    for step in [MakingStep::Adding, MakingStep::Copying { files: 3 }] {
        let told = window.next_event::<OnSessionMaking>().await;
        assert_eq!((told.project_id, told.step), (project.clone(), step));
    }
    core.stop().await;
}

#[tokio::test]
async fn sessions_made_at_once_each_get_a_worktree_with_all_files() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let repo = repo_with_untracked_files(folders.path()).await;
    for n in 0..250 {
        write(&repo, &format!("many/{}/{n}.txt", n % 7), &n.to_string());
    }
    let project = client.add_project(&repo).await.unwrap().id;
    copy_into_worktrees(&mut client, &project, &["many"]).await;
    let (mut second, mut third) = (core.client().await, core.client().await);
    let (a, b, c) = tokio::join!(
        worktree_session(&mut client, &project),
        worktree_session(&mut second, &project),
        worktree_session(&mut third, &project),
    );
    let made: HashSet<&str> = [&a, &b, &c].map(|one| one.workdir.as_str()).into();
    assert_eq!(made.len(), 3);
    for folder in made {
        for n in 0..250 {
            let file = Path::new(folder).join(format!("many/{}/{n}.txt", n % 7));
            assert_eq!(std::fs::read_to_string(file).unwrap(), n.to_string());
        }
    }
    core.stop().await;
}

#[tokio::test]
async fn a_copy_never_replaces_what_the_branch_has() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let repo = repo_with_a_commit(folders.path(), "app").await;
    write(&repo, "CLAUDE.md", "from the branch");
    write(&repo, "notes", "a file");
    git(&repo, &["add", "."]).await;
    commit(&repo, "second").await;
    let origin = make_dir(folders.path(), "origin.git");
    git(&origin, &["init", "-q", "--bare"]).await;
    let url = origin.to_str().unwrap();
    git(&repo, &["remote", "add", "origin", url]).await;
    git(&repo, &["push", "-q", "origin", "main"]).await;
    git(&repo, &["remote", "set-head", "origin", "main"]).await;
    // The project's folder is a commit behind, where neither is tracked.
    git(&repo, &["reset", "-q", "--hard", "HEAD~1"]).await;
    write(&repo, "CLAUDE.md", "the owner's");
    write(&repo, "notes/one.txt", "in a folder");
    let project = client.add_project(&repo).await.unwrap().id;
    copy_into_worktrees(&mut client, &project, &["CLAUDE.md", "notes"]).await;

    let session = worktree_session(&mut client, &project).await;
    let read = |name: &str| std::fs::read_to_string(Path::new(&session.workdir).join(name));
    assert_eq!(read("CLAUDE.md").unwrap(), "from the branch");
    assert_eq!(read("notes").unwrap(), "a file");
    assert_eq!(delete_check(&mut client, &session.id).await.uncommitted, 0);
    core.stop().await;
}

#[tokio::test]
async fn a_copied_file_counts_as_unsaved_only_once_changed() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let repo = repo_with_untracked_files(folders.path()).await;
    let project = client.add_project(&repo).await.unwrap().id;
    copy_into_worktrees(&mut client, &project, &["CLAUDE.md", "kept"]).await;
    let session = worktree_session(&mut client, &project).await;
    let workdir = Path::new(&session.workdir);
    let status = git_says(workdir, &["status", "--porcelain"]).unwrap();
    assert!(status.contains("?? CLAUDE.md"), "{status}");
    // The project's own is another by now, which changes nothing about the copy.
    write(&repo, "CLAUDE.md", "newer rules");
    assert_eq!(delete_check(&mut client, &session.id).await.uncommitted, 0);

    write(workdir, "kept/local.txt", "worked on");
    write(workdir, "kept/new.txt", "made here");
    assert_eq!(delete_check(&mut client, &session.id).await.uncommitted, 2);
    let delete = |force: bool| SessionDeleteParams {
        session_id: session.id.clone(),
        delete_branch: true,
        force,
        agreed: None,
    };
    assert_code(
        client.call::<SessionDelete>(delete(false)).await,
        ErrorCode::Conflict,
    );
    write(workdir, "kept/local.txt", "not in git");
    std::fs::remove_file(workdir.join("kept/new.txt")).unwrap();
    client.call::<SessionDelete>(delete(false)).await.unwrap();
    assert!(!workdir.exists());
    core.stop().await;
}

#[cfg(windows)]
#[tokio::test]
async fn a_worktree_whose_files_cannot_be_copied_goes_again() {
    use std::os::windows::fs::OpenOptionsExt;

    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let repo = repo_with_untracked_files(folders.path()).await;
    let project = client.add_project(&repo).await.unwrap().id;
    let mut alone = std::fs::OpenOptions::new();
    let held = alone.read(true).share_mode(0).open(repo.join("CLAUDE.md"));
    let made = client.call::<SessionCreate>(SessionCreateParams {
        project_id: project.clone(),
        title: None,
        worktree: true,
        from: None,
        more_issues: Vec::new(),
    });
    let refused = assert_code(made.await, ErrorCode::Unavailable);
    assert!(refused.message.contains("CLAUDE.md"), "{}", refused.message);
    let branches = git_says(&repo, &["branch", "--format=%(refname:short)"]);
    assert_eq!(branches.as_deref(), Some("main"));
    let worktrees = git_says(&repo, &["worktree", "list"]).unwrap();
    assert_eq!(worktrees.lines().count(), 1, "{worktrees}");
    drop(held);
    worktree_session(&mut client, &project).await;
    core.stop().await;
}

#[tokio::test]
async fn a_project_lists_only_what_git_does_not_track() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let repo = repo_with_untracked_files(folders.path()).await;
    write(&repo, "src/main.rs", "in git");
    write(&repo, "new/one.txt", "new");
    git(&repo, &["add", "src"]).await;
    let project = client.add_project(&repo).await.unwrap().id;
    let untracked = |folder: &str| UntrackedParams {
        project_id: project.clone(),
        folder: folder.into(),
    };
    let mut seen = Vec::new();
    for folder in ["", "kept", "new"] {
        let listed = client.call::<ProjectUntracked>(untracked(folder)).await;
        let mut names: Vec<String> = listed
            .unwrap()
            .into_iter()
            .map(|entry| {
                let slash = if entry.folder { "/" } else { "" };
                let only_leads = if entry.copyable { "" } else { " leads on" };
                format!("{}{slash}{only_leads}", entry.name)
            })
            .collect();
        names.sort();
        seen.push(names);
    }
    assert_eq!(
        seen,
        [
            vec![".env", "CLAUDE.md", "kept/ leads on", "new/", "other.txt"],
            vec!["deep/", "local.txt"],
            vec!["one.txt"],
        ]
    );
    let outside = client.call::<ProjectUntracked>(untracked("../app"));
    assert_code(outside.await, ErrorCode::BadRequest);
    core.stop().await;
}

#[tokio::test]
async fn deleting_refuses_uncommitted_work_unless_forced() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let repo = repo_with_a_commit(folders.path(), "app").await;
    let project = client.add_project(&repo).await.unwrap();
    let delete = |id: &SessionId, delete_branch: bool, force: bool| SessionDeleteParams {
        session_id: id.clone(),
        delete_branch,
        force,
        agreed: None,
    };
    let branch_exists = |branch: &str| {
        git_says(
            &repo,
            &["show-ref", "--verify", &format!("refs/heads/{branch}")],
        )
        .is_some()
    };

    let dirty = worktree_session(&mut client, &project.id).await;
    let dirty_branch = dirty.worktree.clone().unwrap().branch;
    let workdir = PathBuf::from(&dirty.workdir);
    std::fs::write(workdir.join("notes.txt"), "keep me").unwrap();
    let refused = assert_code(
        client
            .call::<SessionDelete>(delete(&dirty.id, false, false))
            .await,
        ErrorCode::Conflict,
    );
    assert_eq!(
        refused.message,
        "This worktree has changes that are not committed."
    );
    assert!(workdir.join("notes.txt").exists());
    assert_eq!(listed(&mut client, &dirty.id).await.id, dirty.id);

    client
        .call::<SessionDelete>(delete(&dirty.id, true, true))
        .await
        .unwrap();
    assert!(!workdir.exists());
    assert!(!branch_exists(&dirty_branch));

    // An unmerged branch is kept unless forced; the worktree itself can still go.
    let unmerged = worktree_session(&mut client, &project.id).await;
    let unmerged_branch = unmerged.worktree.clone().unwrap().branch;
    commit(Path::new(&unmerged.workdir), "work").await;
    assert_code(
        client
            .call::<SessionDelete>(delete(&unmerged.id, true, false))
            .await,
        ErrorCode::Conflict,
    );
    assert!(Path::new(&unmerged.workdir).exists());
    client
        .call::<SessionDelete>(delete(&unmerged.id, false, false))
        .await
        .unwrap();
    assert!(!Path::new(&unmerged.workdir).exists());
    assert!(branch_exists(&unmerged_branch));
    core.stop().await;
}

#[tokio::test]
async fn a_delete_agrees_only_to_what_its_check_told() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let repo = repo_with_a_commit(folders.path(), "app").await;
    let project = client.add_project(&repo).await.unwrap();
    let session = worktree_session(&mut client, &project.id).await;
    let workdir = PathBuf::from(&session.workdir);
    std::fs::write(workdir.join("one.txt"), "new").unwrap();
    let check = async |client: &mut Client| {
        client
            .call::<SessionDeleteCheck>(SessionDeleteCheckParams {
                session_id: session.id.clone(),
            })
            .await
            .unwrap()
    };
    let delete = |agreed: Option<String>| SessionDeleteParams {
        session_id: session.id.clone(),
        delete_branch: true,
        force: false,
        agreed,
    };

    let first = check(&mut client).await;
    std::fs::write(workdir.join("two.txt"), "new").unwrap();
    let refused = client.call::<SessionDelete>(delete(first.id.clone())).await;
    let refused = assert_code(refused, ErrorCode::Conflict);
    assert!(refused.message.contains("files"), "{}", refused.message);
    assert!(workdir.join("two.txt").exists());
    assert_eq!(listed(&mut client, &session.id).await.id, session.id);

    // An older answer still agrees only to what it told, and an unknown one to nothing.
    let second = check(&mut client).await;
    assert_eq!(second.worktree.unwrap().uncommitted, 2);
    let stale = client.call::<SessionDelete>(delete(first.id)).await;
    assert_code(stale, ErrorCode::Conflict);
    let unknown = client
        .call::<SessionDelete>(delete(Some("gone".into())))
        .await;
    let unknown = assert_code(unknown, ErrorCode::Conflict);
    assert!(unknown.message.contains("check it again"));
    client
        .call::<SessionDelete>(delete(second.id))
        .await
        .unwrap();
    assert!(!workdir.exists());
    core.stop().await;
}

#[tokio::test]
async fn a_deleted_sessions_files_go_right_after_it() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let repo = repo_with_a_commit(folders.path(), "app").await;
    let project = client.add_project(&repo).await.unwrap();
    let session = worktree_session(&mut client, &project.id).await;
    let workdir = PathBuf::from(&session.workdir);
    std::fs::write(workdir.join("notes.txt"), "mine").unwrap();
    client
        .call::<SessionDelete>(SessionDeleteParams {
            session_id: session.id,
            delete_branch: true,
            force: true,
            agreed: None,
        })
        .await
        .unwrap();
    assert!(!workdir.exists());
    let beside = workdir.parent().unwrap();
    let empty = || std::fs::read_dir(beside).unwrap().next().is_none();
    feresa_testing::until("the folder beside is empty", empty).await;
    core.stop().await;
}

#[tokio::test]
async fn a_session_whose_branch_was_renamed_deletes() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let repo = repo_with_a_commit(folders.path(), "app").await;
    let project = client.add_project(&repo).await.unwrap();
    let session = worktree_session(&mut client, &project.id).await;
    let workdir = PathBuf::from(&session.workdir);
    git(&workdir, &["branch", "-m", "feat/renamed"]).await;

    let check = delete_check(&mut client, &session.id).await;
    assert_eq!(check.branch, "feat/renamed");
    let known = listed(&mut client, &session.id).await;
    assert_eq!(known.branch.as_deref(), Some("feat/renamed"));
    client
        .call::<SessionDelete>(SessionDeleteParams {
            session_id: session.id.clone(),
            delete_branch: false,
            force: false,
            agreed: None,
        })
        .await
        .unwrap();
    assert!(!workdir.exists());
    assert!(git_says(&repo, &["show-ref", "--verify", "refs/heads/feat/renamed"]).is_some());
    let left = client
        .call::<SessionList>(SessionListParams { project_id: None })
        .await
        .unwrap();
    assert!(left.iter().all(|s| s.id != session.id));
    core.stop().await;
}

#[tokio::test]
async fn a_session_whose_project_folder_is_gone_deletes_once_forced() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let repo = repo_with_a_commit(folders.path(), "app").await;
    let project = client.add_project(&repo).await.unwrap();
    let session = worktree_session(&mut client, &project.id).await;
    std::fs::rename(&repo, folders.path().join("moved")).unwrap();

    let delete = |force| SessionDeleteParams {
        session_id: session.id.clone(),
        delete_branch: false,
        force,
        agreed: None,
    };
    let check = client
        .call::<SessionDeleteCheck>(SessionDeleteCheckParams {
            session_id: session.id.clone(),
        })
        .await
        .unwrap();
    let unreadable = check.unreadable.unwrap();
    assert!(unreadable.contains(&session.workdir), "{unreadable}");
    assert!(unreadable.contains("fatal: "), "{unreadable}");
    let refused = assert_code(
        client.call::<SessionDelete>(delete(false)).await,
        ErrorCode::Unavailable,
    );
    assert!(
        refused.message.contains(&session.workdir),
        "{}",
        refused.message
    );
    client.call::<SessionDelete>(delete(true)).await.unwrap();
    assert!(!Path::new(&session.workdir).exists());
    core.stop().await;
}

#[cfg(windows)]
#[tokio::test]
async fn a_folder_a_program_holds_does_not_keep_the_session_and_goes_later() {
    let dir = feresa_testing::tempdir().unwrap();
    let folders = feresa_testing::tempdir().unwrap();
    let config = || CoreConfig::new(dir.path().to_path_buf(), true);
    let first = start(config(), base_router()).await.unwrap();
    let mut a = client(first.port, &first.token).await;
    let repo = repo_with_a_commit(folders.path(), "app").await;
    let project = a.add_project(&repo).await.unwrap();
    let session = worktree_session(&mut a, &project.id).await;
    let workdir = PathBuf::from(&session.workdir);
    let mut sitter = tokio::process::Command::new("ping")
        .args(["-n", "60", "127.0.0.1"])
        .current_dir(&workdir)
        .stdout(std::process::Stdio::null())
        .creation_flags(0x0800_0000)
        .kill_on_drop(true)
        .spawn()
        .unwrap();

    a.call::<SessionDelete>(SessionDeleteParams {
        session_id: session.id.clone(),
        delete_branch: true,
        force: false,
        agreed: None,
    })
    .await
    .unwrap();
    let left = a
        .call::<SessionList>(SessionListParams { project_id: None })
        .await
        .unwrap();
    assert!(left.is_empty());
    assert!(workdir.exists());
    drop(a);
    first.stop(Stop::Quit).await;
    sitter.kill().await.unwrap();

    let second = start(config(), base_router()).await.unwrap();
    feresa_testing::until("the folder is gone", || !workdir.exists()).await;
    second.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_folder_another_session_works_in_is_never_deleted() {
    let dir = feresa_testing::tempdir().unwrap();
    let folders = feresa_testing::tempdir().unwrap();
    let config = || CoreConfig::new(dir.path().to_path_buf(), true);
    let first = start(config(), base_router()).await.unwrap();
    let mut a = client(first.port, &first.token).await;
    let repo = repo_with_a_commit(folders.path(), "app").await;
    let project = a.add_project(&repo).await.unwrap();
    let old = worktree_session(&mut a, &project.id).await;
    let new = worktree_session(&mut a, &project.id).await;
    let workdir = PathBuf::from(&new.workdir);
    drop(a);
    first.stop(Stop::Quit).await;
    // The new session got the folder the old one had, which is also still waiting to be deleted.
    std::fs::remove_file(workdir.join(".git")).unwrap();
    {
        let db = rusqlite::Connection::open(dir.path().join(feresa_core::DB_FILE)).unwrap();
        db.execute(
            "UPDATE sessions SET workdir = ?1 WHERE id = ?2",
            [&new.workdir, &old.id.0],
        )
        .unwrap();
        let waiting = json!([new.workdir]).to_string();
        db.execute(
            "INSERT INTO prefs (key, json) VALUES ('worktrees.leftover', ?1)",
            [waiting],
        )
        .unwrap();
    }

    let second = start(config(), base_router()).await.unwrap();
    let mut b = client(second.port, &second.token).await;
    let check = b
        .call::<SessionDeleteCheck>(SessionDeleteCheckParams {
            session_id: old.id.clone(),
        })
        .await
        .unwrap();
    assert!(check.shared && check.worktree.is_none());
    b.call::<SessionDelete>(SessionDeleteParams {
        session_id: old.id.clone(),
        delete_branch: true,
        force: true,
        agreed: None,
    })
    .await
    .unwrap();
    let waiting = || {
        let db = rusqlite::Connection::open(dir.path().join(feresa_core::DB_FILE)).unwrap();
        db.query_row(
            "SELECT count(*) FROM prefs WHERE key = 'worktrees.leftover'",
            [],
            |row| row.get::<_, u32>(0),
        )
        .unwrap()
    };
    feresa_testing::until("nothing is left over", || waiting() == 0).await;
    assert!(workdir.exists());
    assert_eq!(listed(&mut b, &new.id).await.id, new.id);
    drop(b);
    second.stop(Stop::Quit).await;
}

#[tokio::test]
async fn the_last_of_two_sessions_deleted_from_one_folder_takes_it() {
    let dir = feresa_testing::tempdir().unwrap();
    let folders = feresa_testing::tempdir().unwrap();
    let config = || CoreConfig::new(dir.path().to_path_buf(), true);
    let first = start(config(), base_router()).await.unwrap();
    let mut a = client(first.port, &first.token).await;
    let repo = repo_with_a_commit(folders.path(), "app").await;
    let project = a.add_project(&repo).await.unwrap();
    let one = worktree_session(&mut a, &project.id).await;
    let two = worktree_session(&mut a, &project.id).await;
    let workdir = PathBuf::from(&two.workdir);
    drop(a);
    first.stop(Stop::Quit).await;
    rusqlite::Connection::open(dir.path().join(feresa_core::DB_FILE))
        .unwrap()
        .execute(
            "UPDATE sessions SET workdir = ?1 WHERE id = ?2",
            [&two.workdir, &one.id.0],
        )
        .unwrap();

    let second = start(config(), base_router()).await.unwrap();
    let mut a = client(second.port, &second.token).await;
    let mut b = client(second.port, &second.token).await;
    let delete = |session: &Session| SessionDeleteParams {
        session_id: session.id.clone(),
        delete_branch: false,
        force: false,
        agreed: None,
    };
    let (one, two) = tokio::join!(
        a.call::<SessionDelete>(delete(&one)),
        b.call::<SessionDelete>(delete(&two)),
    );
    one.unwrap();
    two.unwrap();
    assert!(!workdir.exists());
    drop((a, b));
    second.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_folder_set_aside_by_a_delete_that_was_cut_off_goes_at_the_next_start() {
    let dir = feresa_testing::tempdir().unwrap();
    let folders = feresa_testing::tempdir().unwrap();
    let config = || CoreConfig::new(dir.path().to_path_buf(), true);
    let first = start(config(), base_router()).await.unwrap();
    let mut a = client(first.port, &first.token).await;
    let repo = repo_with_a_commit(folders.path(), "app").await;
    let project = a.add_project(&repo).await.unwrap();
    let cut = worktree_session(&mut a, &project.id).await;
    let other = worktree_session(&mut a, &project.id).await;
    drop(a);
    first.stop(Stop::Quit).await;
    let workdir = PathBuf::from(&cut.workdir);
    let name = workdir.file_name().unwrap().to_str().unwrap();
    let aside = workdir.with_file_name(format!(".deleting-{name}"));
    std::fs::rename(&workdir, &aside).unwrap();

    let second = start(config(), base_router()).await.unwrap();
    feresa_testing::until("the folder set aside is gone", || !aside.exists()).await;
    assert!(Path::new(&other.workdir).join(".git").exists());
    second.stop(Stop::Quit).await;
}

#[tokio::test]
async fn deleting_a_folder_session_never_touches_files() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let repo = repo_with_a_commit(folders.path(), "app").await;
    std::fs::write(repo.join("draft.txt"), "not committed").unwrap();
    let session = new_session(&mut client, &repo).await;

    client
        .call::<SessionDelete>(SessionDeleteParams {
            session_id: session.id,
            delete_branch: true,
            force: true,
            agreed: None,
        })
        .await
        .unwrap();
    assert!(repo.join("draft.txt").exists());
    assert_eq!(
        git_says(&repo, &["symbolic-ref", "--short", "HEAD"]).as_deref(),
        Some("main")
    );
    assert!(git_says(&repo, &["show-ref", "--verify", "refs/heads/main"]).is_some());
    core.stop().await;
}

#[tokio::test]
async fn session_and_thread_records() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut a = core.client().await;
    let mut b = core.client().await;
    let project = a
        .add_project(&make_dir(folders.path(), "app"))
        .await
        .unwrap();
    b.next_event::<OnProjectChanged>().await;

    let first = a
        .call::<SessionCreate>(SessionCreateParams {
            project_id: project.id.clone(),
            title: None,
            worktree: false,
            from: None,
            more_issues: Vec::new(),
        })
        .await
        .unwrap();
    assert_eq!(first.title, "New session");
    assert_eq!(first.project_id, project.id);
    assert_eq!(first.workdir, project.path);
    assert_eq!(first.worktree, None);
    assert!(!first.pinned && !first.archived);
    assert_eq!(first.status, SessionStatus::Idle);
    assert_eq!(b.next_event::<OnSessionChanged>().await, first);

    let second = a
        .call::<SessionCreate>(SessionCreateParams {
            project_id: project.id.clone(),
            title: Some("Fix the login".into()),
            worktree: false,
            from: None,
            more_issues: Vec::new(),
        })
        .await
        .unwrap();
    assert_eq!(second.title, "Fix the login");
    assert_eq!(b.next_event::<OnSessionChanged>().await, second);

    let listed = a
        .call::<SessionList>(SessionListParams {
            project_id: Some(project.id.clone()),
        })
        .await
        .unwrap();
    assert_eq!(
        listed,
        vec![second.clone(), first.clone()],
        "a new session comes first"
    );
    let all = a
        .call::<SessionList>(SessionListParams { project_id: None })
        .await
        .unwrap();
    assert_eq!(all, listed);

    let updated = a
        .call::<SessionUpdate>(SessionUpdateParams {
            session_id: first.id.clone(),
            title: Some("Renamed".into()),
            pinned: Some(true),
            archived: None,
        })
        .await
        .unwrap();
    assert_eq!(updated.title, "Renamed");
    assert!(updated.pinned && !updated.archived);
    assert!(updated.updated_ms >= first.updated_ms);
    assert_eq!(updated.created_ms, first.created_ms);
    assert_eq!(b.next_event::<OnSessionChanged>().await, updated);

    let archived = a
        .call::<SessionUpdate>(SessionUpdateParams {
            session_id: first.id.clone(),
            title: None,
            pinned: None,
            archived: Some(true),
        })
        .await
        .unwrap();
    assert_eq!(archived.title, "Renamed");
    assert!(archived.pinned && archived.archived);
    assert_eq!(b.next_event::<OnSessionChanged>().await, archived);

    let unchanged = a
        .call::<SessionUpdate>(SessionUpdateParams {
            session_id: first.id.clone(),
            title: None,
            pinned: None,
            archived: None,
        })
        .await
        .unwrap();
    assert_eq!(unchanged, archived, "an empty update changes nothing");
    b.assert_no_events().await;

    let missing = a
        .call::<SessionUpdate>(SessionUpdateParams {
            session_id: SessionId("no-such-session".into()),
            title: Some("x".into()),
            pinned: None,
            archived: None,
        })
        .await;
    assert_code(missing, ErrorCode::NotFound);
    let missing = a
        .call::<SessionCreate>(SessionCreateParams {
            project_id: ProjectId("nope".into()),
            title: None,
            worktree: false,
            from: None,
            more_issues: Vec::new(),
        })
        .await;
    assert_code(missing, ErrorCode::NotFound);

    let chat = a
        .call::<ThreadCreate>(ThreadCreateParams {
            session_id: first.id.clone(),
            agent: AgentKind::Claude,
        })
        .await
        .unwrap();
    assert_eq!(
        chat.title, "Renamed",
        "the first chat takes the name its session was given"
    );
    assert_eq!(chat.status, ThreadStatus::Idle);
    assert_eq!(chat.session_id, first.id);
    assert_eq!(chat.agent, AgentKind::Claude);
    assert!(!chat.unread);
    assert_eq!(chat.agent_session_id, None);
    assert_eq!(b.next_event::<OnThreadChanged>().await, chat);

    let codex = a
        .call::<ThreadCreate>(ThreadCreateParams {
            session_id: first.id.clone(),
            agent: AgentKind::Codex,
        })
        .await
        .unwrap();
    assert_eq!(b.next_event::<OnThreadChanged>().await, codex);

    let threads = a
        .call::<ThreadList>(ThreadListParams {
            session_id: first.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(threads, vec![chat.clone(), codex.clone()], "oldest first");

    let renamed = a
        .call::<ThreadRename>(ThreadRenameParams {
            thread_id: chat.id.clone(),
            title: "Plan the API".into(),
        })
        .await
        .unwrap();
    assert_eq!(renamed.title, "Plan the API");
    assert_eq!(renamed.id, chat.id);
    assert_eq!(b.next_event::<OnThreadChanged>().await, renamed);
    assert_eq!(
        b.next_event::<OnSessionChanged>().await.title,
        "Plan the API"
    );

    let missing = a
        .call::<ThreadRename>(ThreadRenameParams {
            thread_id: ThreadId("nope".into()),
            title: "x".into(),
        })
        .await;
    assert_code(missing, ErrorCode::NotFound);
    let missing = a
        .call::<ThreadCreate>(ThreadCreateParams {
            session_id: SessionId("nope".into()),
            agent: AgentKind::Claude,
        })
        .await;
    assert_code(missing, ErrorCode::NotFound);

    let deleted = a
        .call::<SessionDelete>(SessionDeleteParams {
            session_id: second.id.clone(),
            delete_branch: false,
            force: false,
            agreed: None,
        })
        .await;
    assert_eq!(deleted.unwrap(), SessionDeleted::default());
    assert_eq!(
        b.next_event::<OnSessionRemoved>().await,
        SessionRemoved {
            session_id: second.id.clone()
        }
    );

    a.call::<SessionDelete>(SessionDeleteParams {
        session_id: first.id.clone(),
        delete_branch: false,
        force: false,
        agreed: None,
    })
    .await
    .unwrap();
    assert_eq!(
        b.next_event::<OnSessionRemoved>().await,
        SessionRemoved {
            session_id: first.id.clone()
        }
    );
    b.assert_no_events().await;
    let threads = a
        .call::<ThreadList>(ThreadListParams {
            session_id: first.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(threads, vec![]);
    let all = a
        .call::<SessionList>(SessionListParams { project_id: None })
        .await
        .unwrap();
    assert_eq!(all, vec![]);
    let again = a
        .call::<SessionDelete>(SessionDeleteParams {
            session_id: first.id,
            delete_branch: false,
            force: false,
            agreed: None,
        })
        .await;
    assert_code(again, ErrorCode::NotFound);
    core.stop().await;
}

#[tokio::test]
async fn deleting_a_project_removes_its_sessions_and_threads() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut a = core.client().await;
    let mut b = core.client().await;

    let project = a
        .add_project(&make_dir(folders.path(), "doomed"))
        .await
        .unwrap();
    let kept = a
        .add_project(&make_dir(folders.path(), "kept"))
        .await
        .unwrap();
    let session = a
        .call::<SessionCreate>(SessionCreateParams {
            project_id: project.id.clone(),
            title: None,
            worktree: false,
            from: None,
            more_issues: Vec::new(),
        })
        .await
        .unwrap();
    let other = a
        .call::<SessionCreate>(SessionCreateParams {
            project_id: kept.id.clone(),
            title: None,
            worktree: false,
            from: None,
            more_issues: Vec::new(),
        })
        .await
        .unwrap();
    a.call::<ThreadCreate>(ThreadCreateParams {
        session_id: session.id.clone(),
        agent: AgentKind::Claude,
    })
    .await
    .unwrap();
    for _ in 0..2 {
        b.next_event::<OnProjectChanged>().await;
    }
    for _ in 0..2 {
        b.next_event::<OnSessionChanged>().await;
    }
    b.next_event::<OnThreadChanged>().await;

    a.call::<ProjectRemove>(ProjectRemoveParams {
        project_id: project.id.clone(),
        agreed: None,
    })
    .await
    .unwrap();
    assert_eq!(
        b.next_event::<OnProjectRemoved>().await,
        ProjectRemoved {
            project_id: project.id.clone()
        }
    );
    b.assert_no_events().await;

    let sessions = a
        .call::<SessionList>(SessionListParams {
            project_id: Some(project.id.clone()),
        })
        .await
        .unwrap();
    assert_eq!(sessions, vec![]);
    let all = a
        .call::<SessionList>(SessionListParams { project_id: None })
        .await
        .unwrap();
    assert_eq!(all, vec![other]);
    let threads = a
        .call::<ThreadList>(ThreadListParams {
            session_id: session.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(threads, vec![]);
    let orphan = a
        .call::<ThreadCreate>(ThreadCreateParams {
            session_id: session.id,
            agent: AgentKind::Claude,
        })
        .await;
    assert_code(orphan, ErrorCode::NotFound);
    core.stop().await;
}

#[tokio::test]
async fn unknown_method_and_bad_params_keep_the_connection_open() {
    let core = TestCore::start().await;
    let mut client = core.client().await;

    assert_code(
        client.call_raw("project.explode", json!({})).await,
        ErrorCode::BadRequest,
    );
    assert_code(
        client.call_raw("project.add", json!({ "path": 5 })).await,
        ErrorCode::BadRequest,
    );
    assert_code(
        client.call_raw("session.create", json!({})).await,
        ErrorCode::BadRequest,
    );
    assert_code(
        client
            .call_raw("thread.send", json!({ "thread_id": "t", "text": "hi" }))
            .await,
        ErrorCode::BadRequest,
    );

    assert_eq!(
        client
            .call::<ProjectList>(ProjectListParams {})
            .await
            .unwrap(),
        vec![]
    );
    core.stop().await;
}

/// A method only this test knows, since the core registers every protocol method itself.
#[derive(Debug, Clone, Copy)]
struct Explode;

impl Method for Explode {
    const NAME: &'static str = "test.explode";
    type Params = Empty;
    type Result = Empty;
}

#[tokio::test]
async fn a_panicking_handler_is_internal_and_the_connection_stays_open() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut router = base_router();
    router.on::<Explode, _, _>(
        |_ctx, _params| async move { panic!("this handler panics on purpose") },
    );
    let running = start_in(dir.path(), router).await;
    let mut client = client(running.port, &running.token).await;

    let result = client.call::<Explode>(Empty {}).await;
    let err = assert_code(result, ErrorCode::Internal);
    assert!(
        !err.message.contains("on purpose"),
        "the panic message stays in the log"
    );
    assert_eq!(
        client
            .call::<ProjectList>(ProjectListParams {})
            .await
            .unwrap(),
        vec![]
    );
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_binary_frame_is_refused_and_a_huge_frame_does_not_crash_the_core() {
    let core = TestCore::start().await;

    let mut binary = core.client().await;
    binary
        .ws
        .send(Message::binary(vec![1u8, 2, 3]))
        .await
        .unwrap();
    assert_eq!(binary.closed().await, Some(CloseCode::Unsupported));
    core.client()
        .await
        .call::<ProjectList>(ProjectListParams {})
        .await
        .unwrap();

    let mut huge = core.client().await;
    let frame = format!(
        "{{\"id\":9,\"method\":\"project.list\",\"params\":{{}},\"pad\":\"{}\"}}",
        "x".repeat(33 << 20)
    );
    let _ = huge.ws.send(Message::text(frame)).await;
    huge.closed().await;
    core.client()
        .await
        .call::<ProjectList>(ProjectListParams {})
        .await
        .unwrap();
    core.stop().await;
}

/// Requests on one connection run at once, so this lines up many commits close together.
/// `updated_ms` is taken inside each commit, so in commit order it never goes down.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn record_events_arrive_in_commit_order() {
    const UPDATES: u64 = 200;
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut a = core.client().await;
    let mut watcher = core.client().await;
    let project = a
        .add_project(&make_dir(folders.path(), "app"))
        .await
        .unwrap();
    let session = a
        .call::<SessionCreate>(SessionCreateParams {
            project_id: project.id.clone(),
            title: None,
            worktree: false,
            from: None,
            more_issues: Vec::new(),
        })
        .await
        .unwrap();
    watcher.next_event::<OnProjectChanged>().await;
    watcher.next_event::<OnSessionChanged>().await;

    for n in 0..UPDATES {
        let frame = ClientFrame::Request {
            id: a.next_id,
            once: None,
            method: SessionUpdate::NAME.into(),
            params: json!({ "session_id": session.id, "title": format!("Title {n}") }),
        };
        a.next_id += 1;
        let text = serde_json::to_string(&frame).unwrap();
        a.ws.send(Message::text(text)).await.unwrap();
    }
    let mut replies = 0;
    while replies < UPDATES {
        match a.read_frame().await {
            ServerFrame::Result { .. } => replies += 1,
            ServerFrame::Event { .. } => {}
            other => panic!("unexpected frame {other:?}"),
        }
    }
    let stored = a
        .call::<SessionList>(SessionListParams {
            project_id: Some(project.id.clone()),
        })
        .await
        .unwrap();

    let mut seen = Vec::new();
    for _ in 0..UPDATES {
        seen.push(watcher.next_event::<OnSessionChanged>().await);
    }
    for pair in seen.windows(2) {
        assert!(
            pair[0].updated_ms <= pair[1].updated_ms,
            "{} was broadcast before {}",
            pair[0].title,
            pair[1].title
        );
    }
    assert_eq!(
        seen.last(),
        stored.first(),
        "the last event is the stored state"
    );
    core.stop().await;
}

#[tokio::test]
async fn data_survives_a_restart() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let project = core
        .client()
        .await
        .add_project(&make_dir(folders.path(), "keep me"))
        .await
        .unwrap();
    let dir = core.stop().await;

    let running = start_in(dir.path(), base_router()).await;
    let mut client = client(running.port, &running.token).await;
    assert_eq!(
        client
            .call::<ProjectList>(ProjectListParams {})
            .await
            .unwrap(),
        vec![project]
    );
    running.stop(Stop::Quit).await;
}

async fn start_with_backups(dir: &Path, backups: &Path) -> RunningCore {
    let mut config = CoreConfig::new(dir.to_path_buf(), true);
    config.backup_dir = Some(backups.to_path_buf());
    start(config, base_router())
        .await
        .unwrap_or_else(|err| panic!("the core failed to start: {err}"))
}

/// Windows refuses while the stopped core's last handles are still closing.
async fn remove_folder(dir: &Path) {
    let removed = || std::fs::remove_dir_all(dir).is_ok();
    feresa_testing::until("the folder can be deleted", removed).await;
}

#[tokio::test]
async fn a_vanished_data_folder_comes_back_from_the_newest_backup_and_hello_says_so() {
    let root = feresa_testing::tempdir().unwrap();
    let (dir, backups) = (root.path().join("data"), root.path().join("backups"));
    let folders = feresa_testing::tempdir().unwrap();
    let running = start_with_backups(&dir, &backups).await;
    let project = client(running.port, &running.token)
        .await
        .add_project(&make_dir(folders.path(), "keep me"))
        .await
        .unwrap();
    running.stop(Stop::Quit).await;
    let snapshot = feresa_core::backup::list(&backups).unwrap().remove(0);
    remove_folder(&dir).await;

    let running = start_with_backups(&dir, &backups).await;
    let mut window = client(running.port, &running.token).await;
    let hello = window.hello().await;
    assert_eq!(hello.restored_from_ms, Some(snapshot.made * 1000));
    assert_eq!(
        window
            .call::<ProjectList>(ProjectListParams {})
            .await
            .unwrap(),
        vec![project]
    );
    running.stop(Stop::Quit).await;

    // Only the start that put the backup back says so.
    let running = start_with_backups(&dir, &backups).await;
    let mut window = client(running.port, &running.token).await;
    assert_eq!(window.hello().await.restored_from_ms, None);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn migration_4_adds_prefs_and_terminals() {
    let dir = feresa_testing::tempdir().unwrap();
    let store = Store::open(&dir.path().join("feresa.db"), None).unwrap();
    let (version, tables) = store
        .call(|db| {
            let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
            let columns = |table: &str| -> rusqlite::Result<Vec<String>> {
                db.prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))?
                    .query_map([], |row| row.get(0))?
                    .collect()
            };
            Ok((version, [columns("prefs")?, columns("terminals")?]))
        })
        .await
        .unwrap();
    assert_eq!(
        version,
        feresa_core::store::migrations::MIGRATIONS.len() as i64
    );
    assert_eq!(tables[0], ["key", "json"]);
    assert_eq!(
        tables[1],
        ["id", "session_id", "title", "shell", "created_ms", "host"]
    );
}

#[tokio::test]
async fn migration_7_adds_links_and_drafts() {
    let dir = feresa_testing::tempdir().unwrap();
    let store = Store::open(&dir.path().join("feresa.db"), None).unwrap();
    let (sessions, drafts) = store
        .call(|db| {
            let columns = |table: &str| -> rusqlite::Result<Vec<String>> {
                db.prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))?
                    .query_map([], |row| row.get(0))?
                    .collect()
            };
            Ok((columns("sessions")?, columns("drafts")?))
        })
        .await
        .unwrap();
    let added = [
        "issue_json",
        "pull_json",
        "wt_branch_reused",
        "pinned_position",
    ]
    .map(String::from);
    assert!(
        sessions.windows(added.len()).any(|run| run == added),
        "{sessions:?}"
    );
    assert_eq!(
        drafts,
        [
            "id",
            "project_id",
            "thread_id",
            "json",
            "created_ms",
            "updated_ms"
        ]
    );
}

#[tokio::test]
async fn a_session_keeps_its_issue_and_pull_request() {
    let core = TestCore::start().await;
    let folder = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let session = new_session(&mut client, folder.path()).await;
    assert_eq!((session.issue.clone(), session.pull.clone()), (None, None));
    let issue = GithubLink {
        kind: GithubKind::Issue,
        number: 57,
        title: "Menu tick".into(),
        url: "https://github.com/o/r/issues/57".into(),
        state: None,
        head: None,
    };
    let id = session.id.clone();
    let linked = {
        let issue = issue.clone();
        core.running
            .core
            .store
            .call(move |db| feresa_core::store::sessions::set_links(db, &id, Some(&issue), None))
            .await
            .unwrap()
            .unwrap()
    };
    assert_eq!(linked.issue.as_ref(), Some(&issue));
    assert_eq!(listed(&mut client, &session.id).await.issue, Some(issue));
    core.stop().await;
}

#[tokio::test]
async fn a_session_keeps_several_issues_in_their_order() {
    let core = TestCore::start().await;
    let folder = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let session = new_session(&mut client, folder.path()).await;
    assert!(session.more_issues.is_empty());
    let link = |kind: GithubKind, number: u32| GithubLink {
        kind,
        number,
        title: format!("Item {number}"),
        url: format!("https://github.com/o/r/issues/{number}"),
        state: None,
        head: None,
    };
    let more = vec![link(GithubKind::Issue, 4), link(GithubKind::Issue, 3)];
    let id = session.id.clone();
    let (stored, relinked) = {
        let more = more.clone();
        core.running
            .core
            .store
            .call(move |db| {
                use feresa_core::store::sessions;
                let first = link(GithubKind::Issue, 2);
                sessions::set_links(db, &id, Some(&first), None)?;
                let stored = sessions::set_more_issues(db, &id, &more)?.unwrap();
                // Making a pull request links it with `set_links`, which keeps the issues.
                let pull = link(GithubKind::Pull, 9);
                let relinked = sessions::set_links(db, &id, Some(&first), Some(&pull))?.unwrap();
                Ok((stored, relinked))
            })
            .await
            .unwrap()
    };
    assert_eq!(stored.issue.map(|issue| issue.number), Some(2));
    assert_eq!(stored.more_issues, more);
    assert_eq!(relinked.more_issues, more);
    assert_eq!(relinked.pull.map(|pull| pull.number), Some(9));
    assert_eq!(listed(&mut client, &session.id).await.more_issues, more);
    core.stop().await;
}

#[tokio::test]
async fn migration_9_gives_each_session_more_issues() {
    let dir = feresa_testing::tempdir().unwrap();
    let path = dir.path().join(feresa_core::DB_FILE);
    let issue = GithubLink {
        kind: GithubKind::Issue,
        number: 57,
        title: "Menu tick".into(),
        url: "https://github.com/o/r/issues/57".into(),
        state: None,
        head: None,
    };
    {
        let db = rusqlite::Connection::open(&path).unwrap();
        for (index, script) in feresa_core::store::migrations::MIGRATIONS[..8]
            .iter()
            .enumerate()
        {
            db.execute_batch(script).unwrap();
            db.pragma_update(None, "user_version", index as i64 + 1)
                .unwrap();
        }
        db.execute(
            "INSERT INTO projects (id, name, path, path_key, is_git, created_ms)
                 VALUES ('p', 'app', 'C:\\app', 'c:\\app', 0, 0)",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO sessions (id, project_id, title, workdir, created_ms, updated_ms, issue_json)
                 VALUES ('s', 'p', 'Session', 'C:\\app', 0, 0, ?1)",
            [serde_json::to_string(&issue).unwrap()],
        )
        .unwrap();
    }
    let store = Store::open(&path, None).unwrap();
    let (schema, columns, session) = store
        .call(|db| {
            let schema: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
            let columns = db
                .prepare("SELECT name FROM pragma_table_info('sessions')")?
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let session = feresa_core::store::sessions::get(db, &SessionId("s".into()))?;
            Ok((schema, columns, session))
        })
        .await
        .unwrap();
    assert_eq!(
        schema,
        feresa_core::store::migrations::MIGRATIONS.len() as i64
    );
    assert!(
        columns.iter().any(|name| name == "more_issues_json"),
        "{columns:?}"
    );
    let session = session.unwrap();
    assert_eq!(session.issue, Some(issue));
    assert!(session.more_issues.is_empty());
}

#[tokio::test]
async fn second_instance_refuses_to_start() {
    let core = TestCore::start().await;
    match start(
        CoreConfig::new(core.dir.path().to_path_buf(), true),
        base_router(),
    )
    .await
    {
        Err(StartError::AlreadyRunning) => {}
        Err(StartError::Other(err)) => panic!("expected AlreadyRunning, got {err:#}"),
        Ok(_) => panic!("a second core started on the same data folder"),
    }
    let instance: InstanceFile =
        serde_json::from_slice(&std::fs::read(core.dir.path().join(INSTANCE_FILE)).unwrap())
            .unwrap();
    assert_eq!(
        instance.port,
        core.port(),
        "the refused start leaves the running core's file alone"
    );
    core.client()
        .await
        .call::<ProjectList>(ProjectListParams {})
        .await
        .unwrap();
    core.stop().await;
}

#[tokio::test]
async fn instance_file_is_written_and_removed() {
    let core = TestCore::start().await;
    let path = core.dir.path().join(INSTANCE_FILE);
    let instance: InstanceFile = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        instance,
        InstanceFile {
            port: core.port(),
            token: core.token(),
            pid: std::process::id(),
            protocol_version: PROTOCOL_VERSION,
            helper: false,
            went_back: false,
        }
    );
    assert_eq!(instance.token.len(), 64);
    assert!(instance.token.chars().all(|c| c.is_ascii_hexdigit()));

    let dir = core.stop().await;
    assert!(!dir.path().join(INSTANCE_FILE).exists());
}

/// A child the core does not run itself: `cmd` waits on its open stdin until it is ended.
async fn spawn_tagged(host: &Arc<LocalHost>, tag: String) -> String {
    let key = uuid::Uuid::now_v7().to_string();
    let cmd = std::env::var_os("ComSpec").unwrap_or_else(|| r"C:\Windows\System32\cmd.exe".into());
    host.spawn(SpawnSpec {
        key: ChildKey(key.clone()),
        mode: feresa_agents::host::Mode::Piped,
        exe: cmd.into(),
        args: vec!["/d".into(), "/q".into(), "/k".into()],
        cwd: std::env::temp_dir(),
        env: std::env::vars_os().collect(),
        initial_input: Vec::new(),
        tag,
        tape: false,
    })
    .await
    .unwrap();
    key
}

#[tokio::test]
async fn unknown_children_are_ended_at_start() {
    let dir = feresa_testing::tempdir().unwrap();
    let folders = feresa_testing::tempdir().unwrap();
    let host = LocalHost::new(None);
    let config = || {
        let mut config = CoreConfig::new(dir.path().to_path_buf(), true);
        config.host = Some(host.clone());
        config
    };
    let first = start(config(), base_router()).await.unwrap();
    let mut client = client(first.port, &first.token).await;
    let kept_session = new_session(&mut client, &make_dir(folders.path(), "kept")).await;
    let gone_session = new_session(&mut client, &make_dir(folders.path(), "gone")).await;
    let mut chat = async |session: &Session| {
        client
            .call::<ThreadCreate>(ThreadCreateParams {
                session_id: session.id.clone(),
                agent: AgentKind::Claude,
            })
            .await
            .unwrap()
    };
    let kept_chat = chat(&kept_session).await;
    let gone_chat = chat(&gone_session).await;
    let chat_tag = |id: &ThreadId| {
        SpawnTag::new(&id.0, "prefix", ThreadStart::default())
            .encode()
            .unwrap()
    };
    let kept = spawn_tagged(&host, chat_tag(&kept_chat.id)).await;
    let ended = [
        spawn_tagged(&host, chat_tag(&gone_chat.id)).await,
        spawn_tagged(&host, terminal_tag(&TerminalId("no-such-terminal".into()))).await,
        spawn_tagged(&host, r#"{"kind":"something else"}"#.into()).await,
    ];
    client
        .call::<SessionDelete>(SessionDeleteParams {
            session_id: gone_session.id,
            delete_branch: false,
            force: false,
            agreed: None,
        })
        .await
        .unwrap();
    drop(client);
    first.stop(Stop::Handover).await;

    let second = start(config(), base_router()).await.unwrap();
    {
        let live = second.core.live.lock().unwrap();
        let live = live
            .as_ref()
            .expect("taken only by the chats and terminals");
        // The kept chat may have taken its child back already.
        assert!(live.chats.keys().all(|id| *id == kept_chat.id));
        assert!(live.terminals.is_empty());
    }
    let running = |key: &str| {
        host.children()
            .iter()
            .any(|info| info.key == key && info.alive)
    };
    let deadline = std::time::Instant::now() + TIMEOUT;
    let known = || {
        let live = second.core.live.lock().unwrap();
        !live.as_ref().unwrap().unknown.is_empty()
    };
    while ended.iter().any(|key| running(key)) || known() {
        assert!(
            std::time::Instant::now() < deadline,
            "the strays were not ended"
        );
        feresa_testing::look_again().await;
    }
    // Its chat saved no agent, so the chat ends it rather than take it over.
    while running(&kept) {
        assert!(
            std::time::Instant::now() < deadline,
            "the child its chat never saved was not ended"
        );
        feresa_testing::look_again().await;
    }
    second.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_send_after_handover_began_is_refused_not_lost() {
    let core = TestCore::start().await;
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = core.client().await;
    let session = new_session(&mut client, &make_dir(folders.path(), "app")).await;
    let thread = client
        .call::<ThreadCreate>(ThreadCreateParams {
            session_id: session.id,
            agent: AgentKind::Claude,
        })
        .await
        .unwrap();
    client
        .call::<CoreHandover>(CoreHandoverParams::default())
        .await
        .unwrap();
    let refused = assert_code(
        client
            .call::<ThreadSend>(ThreadSendParams {
                thread_id: thread.id.clone(),
                text: "lost?".into(),
                images: vec![],
                mentions: vec![],
                attachments: vec![],
            })
            .await,
        ErrorCode::Unavailable,
    );
    assert_eq!(refused.message, "Feresa is updating.");
    tokio::time::timeout(TIMEOUT, core.running.handover_requested())
        .await
        .expect("the core was never asked to hand over");
    let TestCore { dir, running } = core;
    running.stop(Stop::Handover).await;
    let db = rusqlite::Connection::open(dir.path().join(feresa_core::DB_FILE)).unwrap();
    let items: i64 = db
        .query_row(
            "SELECT count(*) FROM items WHERE thread_id = ?1",
            [&thread.id.0],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(items, 0);
}

fn instance_of(dir: &Path) -> InstanceFile {
    serde_json::from_slice(&std::fs::read(dir.join(INSTANCE_FILE)).unwrap()).unwrap()
}

/// A helper served by this process, as a real one would be on the data folder.
async fn serve_helper(dir: &Path) -> tokio::task::JoinHandle<()> {
    use feresa_helper::server::{RestartRule, ServerConfig, Trust, serve};
    let cfg = ServerConfig {
        dev: true,
        restart: RestartRule {
            max: 0,
            ..RestartRule::default()
        },
        no_core_exit: Duration::from_secs(600),
        ..ServerConfig::new(
            dir.to_path_buf(),
            dir.join("no core here").join("feresa-core.exe"),
            Trust::ThisProcess,
        )
    };
    let server = tokio::spawn(async move {
        serve(cfg).await.unwrap();
    });
    let deadline = std::time::Instant::now() + TIMEOUT;
    while feresa_helper_protocol::HelperFile::read(dir).is_err() {
        assert!(
            std::time::Instant::now() < deadline,
            "the helper never started"
        );
        feresa_testing::look_again().await;
    }
    server
}

fn helper_options(dir: &Path, helper_exe: PathBuf) -> HelperOptions {
    HelperOptions {
        data_dir: dir.to_path_buf(),
        helper_exe,
        dev: true,
        tapes: dir.join(feresa_core::TAPES_DIR),
        trust_this_process: true,
    }
}

#[tokio::test]
async fn core_json_says_whether_the_helper_holds_the_children() {
    let dir = feresa_testing::tempdir().unwrap();
    let server = serve_helper(dir.path()).await;
    let helper = connect_or_start(helper_options(
        dir.path(),
        dir.path().join("feresa-helper.exe"),
    ))
    .await
    .unwrap();
    let mut config = CoreConfig::new(dir.path().to_path_buf(), true);
    config.host = Some(helper);
    let running = start(config, base_router()).await.unwrap();
    assert!(instance_of(dir.path()).helper);
    running.stop(Stop::Quit).await;
    server.abort();

    let running = start_in(dir.path(), base_router()).await;
    assert!(!instance_of(dir.path()).helper);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_core_that_ended_a_helper_says_not_all_was_taken_back() {
    for ended in [false, true] {
        let dir = feresa_testing::tempdir().unwrap();
        let mut config = CoreConfig::new(dir.path().to_path_buf(), true);
        config.ended_a_helper = ended;
        let running = start(config, base_router()).await.unwrap();
        let mut client = client(running.port, &running.token).await;
        let taken = client.call::<CoreTakenBack>(Empty {}).await.unwrap();
        assert_eq!(taken.all, !ended);
        drop(client);
        running.stop(Stop::Quit).await;
    }
}

#[tokio::test]
async fn a_core_that_cannot_start_the_helper_runs_children_itself() {
    let dir = feresa_testing::tempdir().unwrap();
    let missing = dir.path().join("not here").join("feresa-helper.exe");
    let opened = open_host(helper_options(dir.path(), missing))
        .await
        .unwrap();
    assert!(!opened.ended_a_helper);
    let host = opened.host;
    assert_eq!(host.kind(), HostKind::Local);
    let mut config = CoreConfig::new(dir.path().to_path_buf(), true);
    config.host = Some(host.clone());
    let running = start(config, base_router()).await.unwrap();
    assert!(!instance_of(dir.path()).helper);
    let folders = feresa_testing::tempdir().unwrap();
    let mut client = client(running.port, &running.token).await;
    let session = new_session(&mut client, &make_dir(folders.path(), "app")).await;
    let terminal = client
        .call::<TerminalCreate>(TerminalCreateParams {
            session_id: session.id,
            host: None,
            run: None,
        })
        .await
        .unwrap();
    assert_eq!(terminal.status, TerminalStatus::Running);
    assert!(host.children().iter().any(|info| info.alive));
    drop(client);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_core_does_not_start_beside_a_helper_it_cannot_reach_or_end() {
    let dir = feresa_testing::tempdir().unwrap();
    let held = std::fs::File::create(dir.path().join(feresa_helper_protocol::HELPER_LOCK)).unwrap();
    held.lock().unwrap();
    let missing = dir.path().join("not here").join("feresa-helper.exe");
    let Err(err) = open_host(helper_options(dir.path(), missing)).await else {
        panic!("the core went on beside a live helper");
    };
    assert!(err.to_string().contains("could not be ended"), "{err}");
}

/// A core starting beside a running one learns so before it reaches the helper, whose one
/// connection would otherwise move to it and away from the running core.
#[tokio::test]
async fn a_core_holds_the_folder_before_it_reaches_the_helper() {
    let dir = feresa_testing::tempdir().unwrap();
    let mut config = CoreConfig::new(dir.path().to_path_buf(), true);
    config.lock = Some(lock_data_dir(dir.path()).unwrap());
    let running = start(config, base_router()).await.unwrap();
    assert!(matches!(
        lock_data_dir(dir.path()),
        Err(StartError::AlreadyRunning)
    ));
    running.stop(Stop::Quit).await;
    assert!(lock_data_dir(dir.path()).is_ok());
}
