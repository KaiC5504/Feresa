//! Changed files against a session's base, over a real core and real git in temp folders.

#![expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use feresa_core::{CoreConfig, RunningCore, StartError, Stop, base_router, start};
use feresa_protocol::*;
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

const TIMEOUT: Duration = Duration::from_secs(60);

struct TestCore {
    _dir: feresa_testing::TempDir,
    running: RunningCore,
    client: Client,
}

impl TestCore {
    async fn start() -> Self {
        let dir = feresa_testing::tempdir().unwrap();
        let running = match start(
            CoreConfig::new(dir.path().to_path_buf(), true),
            base_router(),
        )
        .await
        {
            Ok(running) => running,
            Err(StartError::AlreadyRunning) => panic!("a core is already running"),
            Err(StartError::Other(err)) => panic!("the core failed to start: {err:#}"),
        };
        let client = Client::connect(running.port, &running.token).await;
        TestCore {
            _dir: dir,
            running,
            client,
        }
    }

    async fn session_in(&mut self, folder: &Path) -> Session {
        let project = self
            .client
            .call::<ProjectAdd>(ProjectAddParams {
                path: folder.to_str().unwrap().into(),
            })
            .await
            .unwrap();
        self.client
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

    /// Points a session at a worktree, as a worktree session made by Feresa would be stored.
    async fn make_worktree_session(
        &self,
        session: &Session,
        folder: &Path,
        branch: &str,
        base: &str,
    ) {
        let (id, folder, branch, base) = (
            session.id.0.clone(),
            folder.to_str().unwrap().to_owned(),
            branch.to_owned(),
            base.to_owned(),
        );
        self.running
            .core
            .store
            .call(move |db| {
                db.execute(
                    "UPDATE sessions SET workdir = ?2, wt_branch = ?3, wt_base = ?4,
                     wt_made_by_feresa = 1 WHERE id = ?1",
                    [id, folder, branch, base],
                )?;
                Ok(())
            })
            .await
            .unwrap();
    }

    async fn list(&mut self, session: &Session) -> Changes {
        self.client
            .call::<ChangesList>(ChangesListParams {
                session_id: session.id.clone(),
            })
            .await
            .unwrap()
    }

    async fn diff(&mut self, session: &Session, path: &str) -> Result<FileDiff, RpcError> {
        self.client
            .call::<ChangesDiff>(ChangesDiffParams {
                session_id: session.id.clone(),
                path: path.into(),
            })
            .await
    }

    async fn discard(&mut self, session: &Session, path: &str) -> Result<Empty, RpcError> {
        self.client
            .call::<ChangesDiscard>(ChangesDiscardParams {
                session_id: session.id.clone(),
                path: path.into(),
            })
            .await
    }

    async fn stop(self) {
        self.running.stop(Stop::Quit).await;
    }
}

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Client {
    ws: Ws,
    next_id: u64,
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
        let mut client = Client { ws, next_id: 1 };
        client
            .call::<Hello>(HelloParams {
                protocol_version: PROTOCOL_VERSION,
                client: "changes tests".into(),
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
            let message = tokio::time::timeout(TIMEOUT, self.ws.next())
                .await
                .expect("timed out waiting for a frame")
                .expect("the connection closed")
                .expect("reading a frame failed");
            let Message::Text(text) = message else {
                continue;
            };
            match serde_json::from_str::<ServerFrame>(&text).unwrap() {
                ServerFrame::Result { id: got, result } if got == id => {
                    return Ok(serde_json::from_value::<M::Result>(result).unwrap());
                }
                ServerFrame::Error { id: got, error } if got == id => return Err(error),
                ServerFrame::Event { .. } => {}
                other => panic!("unexpected frame {other:?}"),
            }
        }
    }
}

/// Runs git with an empty global config and no system config, so the owner's settings do not matter.
async fn git(folder: &Path, args: &[&str]) -> String {
    let empty_config = folder.parent().unwrap().join("empty.gitconfig");
    std::fs::write(&empty_config, "").unwrap();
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
    String::from_utf8(output.stdout).unwrap()
}

async fn git_repo(parent: &Path, name: &str) -> PathBuf {
    let folder = parent.join(name);
    std::fs::create_dir_all(&folder).unwrap();
    git(&folder, &["-c", "init.defaultBranch=main", "init", "-q"]).await;
    folder
}

async fn commit_all(folder: &Path, message: &str) {
    git(folder, &["add", "-A"]).await;
    git(folder, &["commit", "-q", "-m", message]).await;
}

fn write(folder: &Path, path: &str, text: &str) {
    let file = folder.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

/// The file's text with `\n` line ends, since git restores files with the owner's `core.autocrlf`.
fn read(folder: &Path, path: &str) -> String {
    std::fs::read_to_string(folder.join(path))
        .unwrap()
        .replace("\r\n", "\n")
}

fn file<'a>(changes: &'a Changes, path: &str) -> &'a ChangedFile {
    changes
        .files
        .iter()
        .find(|file| file.path == path)
        .unwrap_or_else(|| panic!("{path} is not listed in {changes:?}"))
}

fn paths(changes: &Changes) -> Vec<&str> {
    changes
        .files
        .iter()
        .map(|file| file.path.as_str())
        .collect()
}

fn lines(diff: &FileDiff) -> Vec<(LineKind, &str)> {
    diff.hunks
        .iter()
        .flat_map(|hunk| &hunk.lines)
        .map(|line| (line.kind, line.text.as_str()))
        .collect()
}

/// Held by each test that fills the recycle bin: Windows makes a drive's bin on its first use, and
/// two first uses at once can fail.
static RECYCLE_BIN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Empties what came from `folder` out of the Recycle Bin, returning the names it held.
fn take_from_recycle_bin(folder: &Path) -> Vec<String> {
    let folder = dunce::canonicalize(folder).unwrap();
    let items: Vec<_> = trash::os_limited::list()
        .unwrap()
        .into_iter()
        .filter(|item| dunce::canonicalize(&item.original_parent).ok().as_ref() == Some(&folder))
        .collect();
    let mut names: Vec<String> = items
        .iter()
        .map(|item| item.name.to_string_lossy().into_owned())
        .collect();
    names.sort();
    trash::os_limited::purge_all(&items).unwrap();
    names
}

fn assert_bad_request<T: std::fmt::Debug>(result: Result<T, RpcError>) {
    match result {
        Err(err) => assert_eq!(err.code, ErrorCode::BadRequest, "{err:?}"),
        Ok(value) => panic!("expected bad_request, got {value:?}"),
    }
}

#[tokio::test]
async fn a_folder_session_lists_uncommitted_changes() {
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "a repo").await;
    write(&repo, "edit.txt", "one\ntwo\nthree\n");
    write(&repo, "gone.txt", "bye\n");
    write(&repo, "old name.txt", "a\nb\nc\nd\ne\nf\n");
    write(&repo, "same.txt", "same\n");
    commit_all(&repo, "first").await;
    write(&repo, "edit.txt", "one\n2\nthree\nfour\n");
    std::fs::remove_file(repo.join("gone.txt")).unwrap();
    git(&repo, &["mv", "old name.txt", "new name.txt"]).await;
    write(&repo, "new name.txt", "a\nb\nc\nd\ne\nf\ng\n");

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    let changes = core.list(&session).await;
    assert!(changes.is_git);
    assert_eq!(changes.base, "HEAD");
    assert_eq!(paths(&changes), ["edit.txt", "gone.txt", "new name.txt"]);
    assert_eq!(
        file(&changes, "edit.txt"),
        &ChangedFile {
            path: "edit.txt".into(),
            old_path: None,
            change: FileChange::Modified,
            added: 2,
            removed: 1,
            binary: false,
            uncommitted: true,
        }
    );
    let gone = file(&changes, "gone.txt");
    assert_eq!(
        (gone.change, gone.removed, gone.uncommitted),
        (FileChange::Deleted, 1, true)
    );
    let renamed = file(&changes, "new name.txt");
    assert_eq!(renamed.change, FileChange::Renamed);
    assert_eq!(renamed.old_path.as_deref(), Some("old name.txt"));
    assert_eq!((renamed.added, renamed.removed), (1, 0));

    let diff = core.diff(&session, "edit.txt").await.unwrap();
    assert_eq!(
        (diff.change, diff.added, diff.removed),
        (FileChange::Modified, 2, 1)
    );
    assert_eq!(
        lines(&diff),
        [
            (LineKind::Context, "one"),
            (LineKind::Del, "two"),
            (LineKind::Add, "2"),
            (LineKind::Context, "three"),
            (LineKind::Add, "four"),
        ]
    );
    let diff = core.diff(&session, "new name.txt").await.unwrap();
    assert_eq!(diff.change, FileChange::Renamed);
    assert_eq!(diff.old_path.as_deref(), Some("old name.txt"));
    assert_eq!(lines(&diff).last(), Some(&(LineKind::Add, "g")));
    let diff = core.diff(&session, "gone.txt").await.unwrap();
    assert_eq!(diff.change, FileChange::Deleted);
    assert_eq!(lines(&diff), [(LineKind::Del, "bye")]);
    core.stop().await;
}

#[tokio::test]
async fn a_worktree_session_lists_commits_and_changes_since_its_base() {
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    write(&repo, "shared.txt", "shared\n");
    commit_all(&repo, "first").await;
    let worktree = temp.path().join("worktree");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feresa/x",
            worktree.to_str().unwrap(),
            "main",
        ],
    )
    .await;
    write(&worktree, "committed.txt", "made on the branch\n");
    commit_all(&worktree, "on the branch").await;
    write(&worktree, "shared.txt", "shared\nedited\n");
    write(&repo, "later on main.txt", "not the session's\n");
    commit_all(&repo, "main moves on").await;

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    core.make_worktree_session(&session, &worktree, "feresa/x", "main")
        .await;
    let changes = core.list(&session).await;
    assert_eq!(changes.base, "main");
    assert_eq!(paths(&changes), ["committed.txt", "shared.txt"]);
    let committed = file(&changes, "committed.txt");
    assert_eq!(
        (committed.change, committed.added, committed.uncommitted),
        (FileChange::Added, 1, false)
    );
    let shared = file(&changes, "shared.txt");
    assert_eq!(
        (shared.change, shared.added, shared.uncommitted),
        (FileChange::Modified, 1, true)
    );

    let diff = core.diff(&session, "committed.txt").await.unwrap();
    assert_eq!(diff.change, FileChange::Added);
    assert_eq!(lines(&diff), [(LineKind::Add, "made on the branch")]);
    assert_bad_request(core.discard(&session, "committed.txt").await);
    assert_eq!(read(&worktree, "committed.txt"), "made on the branch\n");
    core.stop().await;
}

#[tokio::test]
async fn untracked_files_count_as_added() {
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    write(&repo, ".gitignore", "*.log\n");
    commit_all(&repo, "first").await;
    write(&repo, "notes/new file.txt", "one\ntwo\nthree");
    write(&repo, "debug.log", "ignored\n");
    std::fs::write(repo.join("image.bin"), b"\x89PNG\0\0data").unwrap();

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    let changes = core.list(&session).await;
    assert_eq!(paths(&changes), ["image.bin", "notes/new file.txt"]);
    assert_eq!(
        file(&changes, "notes/new file.txt"),
        &ChangedFile {
            path: "notes/new file.txt".into(),
            old_path: None,
            change: FileChange::Added,
            added: 3,
            removed: 0,
            binary: false,
            uncommitted: true,
        }
    );
    let image = file(&changes, "image.bin");
    assert_eq!(
        (image.change, image.binary, image.added),
        (FileChange::Added, true, 0)
    );

    let diff = core.diff(&session, "notes/new file.txt").await.unwrap();
    assert_eq!(
        (diff.change, diff.added, diff.truncated),
        (FileChange::Added, 3, false)
    );
    let hunk = &diff.hunks[0];
    assert_eq!(
        (
            hunk.old_start,
            hunk.old_lines,
            hunk.new_start,
            hunk.new_lines
        ),
        (0, 0, 1, 3)
    );
    assert_eq!(
        lines(&diff),
        [
            (LineKind::Add, "one"),
            (LineKind::Add, "two"),
            (LineKind::Add, "three")
        ]
    );
    let diff = core.diff(&session, "image.bin").await.unwrap();
    assert!(diff.hunks.is_empty());
    core.stop().await;
}

#[tokio::test]
async fn a_repository_with_no_commits_lists_everything_as_added() {
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    write(&repo, "staged.txt", "staged\n");
    git(&repo, &["add", "staged.txt"]).await;
    write(&repo, "loose.txt", "loose\n");

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    let changes = core.list(&session).await;
    assert_eq!(changes.base, "HEAD");
    assert_eq!(paths(&changes), ["loose.txt", "staged.txt"]);
    for file in &changes.files {
        assert_eq!(
            (file.change, file.added, file.uncommitted),
            (FileChange::Added, 1, true)
        );
    }
    let diff = core.diff(&session, "staged.txt").await.unwrap();
    assert_eq!(lines(&diff), [(LineKind::Add, "staged")]);
    core.stop().await;
}

#[tokio::test]
async fn a_diff_is_cut_at_5000_lines() {
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    write(&repo, "big.txt", "start\n");
    commit_all(&repo, "first").await;
    let text: String = (0..6000).map(|i| format!("line {i}\n")).collect();
    write(&repo, "big.txt", &text);
    write(&repo, "big untracked.txt", &text);

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    for path in ["big.txt", "big untracked.txt"] {
        let diff = core.diff(&session, path).await.unwrap();
        assert!(diff.truncated, "{path}");
        assert_eq!(lines(&diff).len(), 5000, "{path}");
        assert_eq!(diff.added, 6000, "{path}");
    }
    core.stop().await;
}

#[tokio::test]
async fn a_diff_is_cut_at_2_mb_of_text() {
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    write(&repo, "wide.txt", "");
    commit_all(&repo, "first").await;
    let line = "a".repeat(1024 * 1024);
    let text = format!("{line}\n{line}\n{line}\n");
    write(&repo, "wide.txt", &text);
    write(&repo, "wide untracked.txt", &text);

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    for path in ["wide.txt", "wide untracked.txt"] {
        let diff = core.diff(&session, path).await.unwrap();
        assert!(diff.truncated, "{path}");
        let kept: Vec<_> = lines(&diff)
            .into_iter()
            .filter(|(kind, _)| *kind == LineKind::Add)
            .collect();
        assert_eq!(kept.len(), 2, "{path}");
        assert!(
            kept.iter().all(|(_, text)| text.len() == line.len()),
            "{path}"
        );
        assert_eq!(diff.added, 3, "{path}");
    }
    core.stop().await;
}

#[tokio::test]
async fn a_tracked_binary_file_lists_as_binary() {
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    std::fs::write(repo.join("image.bin"), b"\x89PNG\0\0one").unwrap();
    commit_all(&repo, "first").await;
    std::fs::write(repo.join("image.bin"), b"\x89PNG\0\0two").unwrap();

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    let changes = core.list(&session).await;
    let image = file(&changes, "image.bin");
    assert_eq!(
        (image.change, image.binary, image.added, image.uncommitted),
        (FileChange::Modified, true, 0, true)
    );
    let diff = core.diff(&session, "image.bin").await.unwrap();
    assert_eq!(diff.change, FileChange::Modified);
    assert!(diff.hunks.is_empty());
    core.stop().await;
}

#[tokio::test]
async fn discard_restores_a_tracked_file() {
    let _bin = RECYCLE_BIN.lock().await;
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    write(&repo, "kept.txt", "original\n");
    write(&repo, "old.txt", "moved\n");
    commit_all(&repo, "first").await;
    write(&repo, "kept.txt", "changed\n");
    git(&repo, &["add", "kept.txt"]).await;
    write(&repo, "kept.txt", "changed again\n");
    git(&repo, &["mv", "old.txt", "new.txt"]).await;

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    core.discard(&session, "kept.txt").await.unwrap();
    assert_eq!(read(&repo, "kept.txt"), "original\n");
    core.discard(&session, "new.txt").await.unwrap();
    assert_eq!(read(&repo, "old.txt"), "moved\n");
    assert!(!repo.join("new.txt").exists());
    assert_eq!(take_from_recycle_bin(&repo), ["new.txt"]);
    assert_eq!(core.list(&session).await.files, []);
    core.stop().await;
}

#[tokio::test]
async fn discard_moves_an_untracked_file_to_the_recycle_bin() {
    let _bin = RECYCLE_BIN.lock().await;
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    write(&repo, "kept.txt", "kept\n");
    commit_all(&repo, "first").await;
    write(&repo, "scratch/throw away.txt", "feresa discard test\n");

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    core.discard(&session, "scratch/throw away.txt")
        .await
        .unwrap();
    assert!(!repo.join("scratch/throw away.txt").exists());
    assert_eq!(
        take_from_recycle_bin(&repo.join("scratch")),
        ["throw away.txt"]
    );
    assert_eq!(read(&repo, "kept.txt"), "kept\n");
    assert_eq!(core.list(&session).await.files, []);
    core.stop().await;
}

#[tokio::test]
async fn discard_moves_a_newly_staged_file_to_the_recycle_bin() {
    let _bin = RECYCLE_BIN.lock().await;
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    write(&repo, "kept.txt", "kept\n");
    commit_all(&repo, "first").await;
    write(&repo, "staged.txt", "feresa discard test\n");
    write(&repo, "staged then edited.txt", "feresa discard test\n");
    git(&repo, &["add", "staged.txt", "staged then edited.txt"]).await;
    write(
        &repo,
        "staged then edited.txt",
        "feresa discard test, edited\n",
    );

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    for path in ["staged.txt", "staged then edited.txt"] {
        core.discard(&session, path).await.unwrap();
        assert!(!repo.join(path).exists(), "{path}");
    }
    assert_eq!(
        take_from_recycle_bin(&repo),
        ["staged then edited.txt", "staged.txt"]
    );
    assert_eq!(git(&repo, &["ls-files"]).await, "kept.txt\n");
    assert_eq!(core.list(&session).await.files, []);
    core.stop().await;
}

#[tokio::test]
async fn discard_works_in_a_repository_with_no_commits() {
    let _bin = RECYCLE_BIN.lock().await;
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    write(&repo, "staged.txt", "feresa discard test\n");
    git(&repo, &["add", "staged.txt"]).await;

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    core.discard(&session, "staged.txt").await.unwrap();
    assert!(!repo.join("staged.txt").exists());
    assert_eq!(take_from_recycle_bin(&repo), ["staged.txt"]);
    assert_eq!(git(&repo, &["ls-files"]).await, "");
    assert_eq!(core.list(&session).await.files, []);
    core.stop().await;
}

#[tokio::test]
async fn discard_undoes_an_edit_to_a_file_renamed_on_the_branch() {
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    write(&repo, "old.txt", "a\nb\nc\nd\n");
    commit_all(&repo, "first").await;
    let worktree = temp.path().join("worktree");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feresa/x",
            worktree.to_str().unwrap(),
            "main",
        ],
    )
    .await;
    git(&worktree, &["mv", "old.txt", "new.txt"]).await;
    git(&worktree, &["commit", "-q", "-m", "rename"]).await;
    write(&worktree, "new.txt", "a\nb\nc\nd\nedited\n");

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    core.make_worktree_session(&session, &worktree, "feresa/x", "main")
        .await;
    let renamed = core.list(&session).await;
    let renamed = file(&renamed, "new.txt");
    assert_eq!(
        (
            renamed.change,
            renamed.old_path.as_deref(),
            renamed.uncommitted
        ),
        (FileChange::Renamed, Some("old.txt"), true)
    );
    core.discard(&session, "new.txt").await.unwrap();
    assert_eq!(read(&worktree, "new.txt"), "a\nb\nc\nd\n");
    assert!(!worktree.join("old.txt").exists());
    let after = core.list(&session).await;
    assert!(!file(&after, "new.txt").uncommitted);
    core.stop().await;
}

async fn staged(folder: &Path) -> String {
    git(folder, &["diff", "--cached", "--name-status"]).await
}

/// A worktree of `repo` on its own branch, where `old.txt` was renamed to `new.txt` and committed.
async fn worktree_with_a_rename(temp: &Path) -> (PathBuf, PathBuf) {
    let repo = git_repo(temp, "repo").await;
    write(&repo, "old.txt", "a\nb\nc\nd\n");
    commit_all(&repo, "first").await;
    let worktree = temp.join("worktree");
    let path = worktree.to_str().unwrap();
    git(
        &repo,
        &["worktree", "add", "-q", "-b", "feresa/x", path, "main"],
    )
    .await;
    git(&worktree, &["mv", "old.txt", "new.txt"]).await;
    git(&worktree, &["commit", "-q", "-m", "rename"]).await;
    (repo, worktree)
}

#[tokio::test]
async fn discard_brings_back_a_deleted_file_that_was_renamed_on_the_branch() {
    let temp = feresa_testing::tempdir().unwrap();
    let (repo, worktree) = worktree_with_a_rename(temp.path()).await;
    std::fs::remove_file(worktree.join("new.txt")).unwrap();

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    core.make_worktree_session(&session, &worktree, "feresa/x", "main")
        .await;
    let changes = core.list(&session).await;
    assert_eq!(paths(&changes), ["old.txt"]);
    let deleted = file(&changes, "old.txt");
    assert_eq!(
        (deleted.change, deleted.uncommitted),
        (FileChange::Deleted, true)
    );
    core.discard(&session, "old.txt").await.unwrap();
    assert_eq!(read(&worktree, "new.txt"), "a\nb\nc\nd\n");
    assert!(!worktree.join("old.txt").exists());
    assert_eq!(staged(&worktree).await, "");
    core.stop().await;
}

#[tokio::test]
async fn discard_undoes_a_second_rename_of_a_file_renamed_on_the_branch() {
    let _bin = RECYCLE_BIN.lock().await;
    let temp = feresa_testing::tempdir().unwrap();
    let (repo, worktree) = worktree_with_a_rename(temp.path()).await;
    git(&worktree, &["mv", "new.txt", "newer.txt"]).await;

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    core.make_worktree_session(&session, &worktree, "feresa/x", "main")
        .await;
    let changes = core.list(&session).await;
    assert_eq!(paths(&changes), ["newer.txt"]);
    core.discard(&session, "newer.txt").await.unwrap();
    assert_eq!(take_from_recycle_bin(&worktree), ["newer.txt"]);
    assert_eq!(read(&worktree, "new.txt"), "a\nb\nc\nd\n");
    assert_eq!(staged(&worktree).await, "");
    let after = core.list(&session).await;
    assert_eq!(paths(&after), ["new.txt"]);
    assert!(!file(&after, "new.txt").uncommitted);
    core.stop().await;
}

#[tokio::test]
async fn discard_leaves_nothing_staged_of_a_rename_moved_on_by_hand() {
    let _bin = RECYCLE_BIN.lock().await;
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    write(&repo, "one.txt", "a\nb\nc\nd\n");
    commit_all(&repo, "first").await;
    git(&repo, &["mv", "one.txt", "two.txt"]).await;
    std::fs::rename(repo.join("two.txt"), repo.join("three.txt")).unwrap();

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    assert_eq!(
        paths(&core.list(&session).await),
        ["one.txt", "three.txt"],
        "git no longer sees where the file went"
    );
    core.discard(&session, "one.txt").await.unwrap();
    assert_eq!(read(&repo, "one.txt"), "a\nb\nc\nd\n");
    assert_eq!(staged(&repo).await, "");
    core.discard(&session, "three.txt").await.unwrap();
    assert_eq!(take_from_recycle_bin(&repo), ["three.txt"]);
    assert_eq!(core.list(&session).await.files, []);
    core.stop().await;
}

#[tokio::test]
async fn discard_keeps_a_new_file_made_under_the_old_name() {
    let _bin = RECYCLE_BIN.lock().await;
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    write(&repo, "old.txt", "a\nb\nc\nd\n");
    commit_all(&repo, "first").await;
    git(&repo, &["mv", "old.txt", "new.txt"]).await;
    write(&repo, "old.txt", "feresa discard test, a new file\n");

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    core.discard(&session, "new.txt").await.unwrap();
    assert_eq!(read(&repo, "old.txt"), "a\nb\nc\nd\n");
    assert_eq!(take_from_recycle_bin(&repo), ["new.txt", "old.txt"]);
    core.stop().await;
}

#[tokio::test]
async fn discard_keeps_an_ignored_file_made_under_the_old_name() {
    let _bin = RECYCLE_BIN.lock().await;
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    write(&repo, "config.json", "a\nb\nc\nd\n");
    commit_all(&repo, "first").await;
    git(&repo, &["mv", "config.json", "config.example.json"]).await;
    write(&repo, ".gitignore", "config.json\n");
    write(&repo, "config.json", "feresa discard test, a new file\n");

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    core.discard(&session, "config.example.json").await.unwrap();
    assert_eq!(read(&repo, "config.json"), "a\nb\nc\nd\n");
    assert_eq!(
        take_from_recycle_bin(&repo),
        ["config.example.json", "config.json"]
    );
    core.stop().await;
}

#[tokio::test]
async fn discard_refuses_while_something_else_stands_where_the_file_was() {
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    write(&repo, "utils", "a\nb\nc\nd\n");
    write(&repo, "lib/deep", "1\n2\n3\n4\n");
    commit_all(&repo, "first").await;
    git(&repo, &["mv", "utils", "helpers"]).await;
    git(&repo, &["mv", "lib/deep", "shallow"]).await;
    write(&repo, "utils/new.txt", "mine\n");
    let _ = std::fs::remove_dir(repo.join("lib"));
    write(&repo, "lib", "mine\n");

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    for path in ["helpers", "shallow"] {
        assert_bad_request(core.discard(&session, path).await);
        assert!(repo.join(path).exists(), "{path}");
    }
    assert_eq!(read(&repo, "utils/new.txt"), "mine\n");
    assert_eq!(read(&repo, "lib"), "mine\n");
    core.stop().await;
}

#[tokio::test]
async fn discard_undoes_a_file_moved_into_or_out_of_a_folder_of_its_own_name() {
    let _bin = RECYCLE_BIN.lock().await;
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    write(&repo, "a", "a\nb\nc\nd\n");
    write(&repo, "b/x", "1\n2\n3\n4\n");
    commit_all(&repo, "first").await;
    git(&repo, &["mv", "a", "moved"]).await;
    std::fs::create_dir(repo.join("a")).unwrap();
    git(&repo, &["mv", "moved", "a/x"]).await;
    git(&repo, &["mv", "b/x", "moved"]).await;
    let _ = std::fs::remove_dir(repo.join("b"));
    git(&repo, &["mv", "moved", "b"]).await;

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    assert_eq!(paths(&core.list(&session).await), ["a/x", "b"]);
    core.discard(&session, "a/x").await.unwrap();
    assert_eq!(take_from_recycle_bin(&repo.join("a")), ["x"]);
    core.discard(&session, "b").await.unwrap();
    assert_eq!(read(&repo, "a"), "a\nb\nc\nd\n");
    assert_eq!(read(&repo, "b/x"), "1\n2\n3\n4\n");
    assert_eq!(staged(&repo).await, "");
    take_from_recycle_bin(&repo);
    core.stop().await;
}

#[tokio::test]
async fn discard_leaves_a_folder_made_where_a_renamed_file_went() {
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    write(&repo, "one", "a\nb\nc\nd\n");
    commit_all(&repo, "first").await;
    git(&repo, &["mv", "one", "docs"]).await;
    std::fs::remove_file(repo.join("docs")).unwrap();
    write(&repo, "docs/note", "mine\n");

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    core.discard(&session, "one").await.unwrap();
    assert_eq!(read(&repo, "one"), "a\nb\nc\nd\n");
    assert_eq!(read(&repo, "docs/note"), "mine\n");
    assert_eq!(staged(&repo).await, "");
    core.stop().await;
}

#[cfg(windows)]
fn junction(link: &Path, target: &Path) {
    let made = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .args([link, target])
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
}

#[cfg(windows)]
#[tokio::test]
async fn discard_never_empties_the_folder_a_junction_leads_to() {
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    write(&repo, "link", "a\nb\n");
    commit_all(&repo, "first").await;
    let outside = temp.path().join("outside");
    write(&outside, "deep/kept.txt", "mine\n");
    std::fs::remove_file(repo.join("link")).unwrap();
    junction(&repo.join("link"), &outside);

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    assert_bad_request(core.discard(&session, "link").await);
    assert_eq!(read(&outside, "deep/kept.txt"), "mine\n");
    core.stop().await;
}

#[cfg(windows)]
#[tokio::test]
async fn discard_works_on_a_file_under_a_junction() {
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    write(&repo, "docs/x", "one\n");
    write(&repo, "docs/y", "kept\n");
    commit_all(&repo, "first").await;
    let outside = temp.path().join("outside");
    std::fs::rename(repo.join("docs"), &outside).unwrap();
    junction(&repo.join("docs"), &outside);
    write(&repo, "docs/x", "two\n");

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    core.discard(&session, "docs/x").await.unwrap();
    assert_eq!(read(&outside, "x"), "one\n");
    assert_eq!(read(&outside, "y"), "kept\n");
    core.stop().await;
}

#[tokio::test]
async fn discard_leaves_a_submodule_to_its_own_folder() {
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    let sub = git_repo(&repo, "sub").await;
    write(&sub, "a.txt", "one\n");
    commit_all(&sub, "first").await;
    commit_all(&repo, "with a repository inside").await;
    write(&sub, "a.txt", "two\n");
    commit_all(&sub, "second").await;

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    assert!(file(&core.list(&session).await, "sub").uncommitted);
    let err = core.discard(&session, "sub").await.unwrap_err();
    assert!(err.message.contains("submodule"), "{}", err.message);
    assert_eq!(read(&sub, "a.txt"), "two\n");
    core.stop().await;
}

#[tokio::test]
async fn discard_of_a_new_file_named_as_a_folder_was_goes_to_the_recycle_bin() {
    let _bin = RECYCLE_BIN.lock().await;
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    write(&repo, "a/x", "1\n2\n3\n");
    commit_all(&repo, "first").await;
    std::fs::remove_dir_all(repo.join("a")).unwrap();
    write(&repo, "a", "feresa discard test, unlike the rest\n");
    git(&repo, &["add", "-A"]).await;

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    core.discard(&session, "a").await.unwrap();
    assert_eq!(take_from_recycle_bin(&repo), ["a"]);
    core.stop().await;
}

/// Making a symbolic link takes a right that CI has and a PC may not.
#[tokio::test]
async fn an_untracked_symlink_is_not_followed() {
    let _bin = RECYCLE_BIN.lock().await;
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    write(&repo, "kept.txt", "kept\n");
    commit_all(&repo, "first").await;
    write(temp.path(), "outside.txt", "one\ntwo\nthree\n");
    let link = repo.join("link.txt");
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file("../outside.txt", &link);
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink("../outside.txt", &link);
    if let Err(err) = made {
        assert!(std::env::var_os("CI").is_none(), "{err}");
        eprintln!("skipped: {err}");
        return;
    }

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    assert_eq!(file(&core.list(&session).await, "link.txt").added, 1);
    let diff = core.diff(&session, "link.txt").await.unwrap();
    assert_eq!(lines(&diff), [(LineKind::Add, "../outside.txt")]);
    core.discard(&session, "link.txt").await.unwrap();
    assert!(std::fs::symlink_metadata(&link).is_err());
    assert_eq!(read(temp.path(), "outside.txt"), "one\ntwo\nthree\n");
    take_from_recycle_bin(&repo);
    core.stop().await;
}

#[tokio::test]
async fn discard_refuses_a_path_outside_the_list() {
    let temp = feresa_testing::tempdir().unwrap();
    let repo = git_repo(temp.path(), "repo").await;
    write(&repo, "clean.txt", "clean\n");
    commit_all(&repo, "first").await;
    write(&repo, "ignored.log", "ignored\n");
    write(&repo, ".gitignore", "*.log\n");
    write(temp.path(), "outside.txt", "outside\n");

    let mut core = TestCore::start().await;
    let session = core.session_in(&repo).await;
    for path in [
        "clean.txt",
        "ignored.log",
        "../outside.txt",
        "missing.txt",
        "",
    ] {
        assert_bad_request(core.discard(&session, path).await);
        assert_bad_request(core.diff(&session, path).await);
    }
    assert_eq!(read(&repo, "clean.txt"), "clean\n");
    assert_eq!(read(&repo, "ignored.log"), "ignored\n");
    assert_eq!(read(temp.path(), "outside.txt"), "outside\n");
    core.stop().await;
}

#[tokio::test]
async fn a_folder_that_is_not_a_repository_has_no_changes() {
    let temp = feresa_testing::tempdir().unwrap();
    let folder = temp.path().join("plain");
    write(&folder, "file.txt", "text\n");

    let mut core = TestCore::start().await;
    let session = core.session_in(&folder).await;
    let changes = core.list(&session).await;
    assert!(!changes.is_git);
    assert_eq!(changes.files, []);
    assert_bad_request(core.diff(&session, "file.txt").await);
    assert_bad_request(core.discard(&session, "file.txt").await);
    assert_eq!(read(&folder, "file.txt"), "text\n");
    core.stop().await;
}
