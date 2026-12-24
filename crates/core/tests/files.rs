//! A session's files as the owner opens and saves them, over a real core and real folders.

#![expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]

#[path = "common/lab.rs"]
mod lab;
#[path = "common/tools.rs"]
mod tools;

use std::path::Path;

use feresa_protocol::*;
use serde_json::json;

use lab::{Client, Lab};
use tools::Server;

struct Files {
    client: Client,
    session: SessionId,
}

impl Files {
    async fn of(lab: &Lab) -> Files {
        let mut client = lab.client().await;
        let project = client.project(&lab.repo()).await;
        let session = client.session(&project, false).await.id;
        Files { client, session }
    }

    async fn folder(&mut self, folder: &str) -> Vec<(String, bool, bool)> {
        let (session_id, folder) = (self.session.clone(), folder.into());
        let params = FilesFolderParams { session_id, folder };
        let listing = self.client.call::<FilesFolder>(params).await.unwrap();
        assert_eq!(listing.more, 0);
        let entries = listing.entries.into_iter();
        entries.map(|e| (e.name, e.folder, e.ignored)).collect()
    }

    async fn read(&mut self, path: &str, known: Option<&str>) -> Result<FileRead, RpcError> {
        let params = FileReadParams {
            session_id: self.session.clone(),
            path: path.into(),
            known: known.map(Into::into),
        };
        self.client.call::<FileReadGet>(params).await
    }

    async fn write(
        &mut self,
        path: &str,
        text: &str,
        version: Option<&str>,
    ) -> Result<String, RpcError> {
        let params = FileWriteParams {
            session_id: self.session.clone(),
            path: path.into(),
            text: text.into(),
            version: version.map(Into::into),
        };
        let written = self.client.call::<FileWrite>(params).await?;
        Ok(written.version)
    }
}

fn put(root: &Path, path: &str, bytes: &[u8]) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

#[tokio::test]
async fn a_folder_lists_what_is_in_it_and_what_git_ignores() {
    let lab = Lab::new().await;
    let repo = lab.repo();
    put(&repo, ".gitignore", b".env\nnode_modules/\n/src/made.txt\n");
    for path in [
        ".env",
        "node_modules/a.js",
        "src/made.txt",
        "src/Main.rs",
        "src/deep/b.rs",
        "src/app.rs",
    ] {
        put(&repo, path, b"x");
    }
    let mut files = Files::of(&lab).await;
    let top = files.folder("").await;
    let has = |name: &str| {
        top.iter()
            .find(|(found, ..)| found == name)
            .map(|(_, folder, ignored)| (*folder, *ignored))
    };
    assert_eq!(has("node_modules"), Some((true, true)));
    assert_eq!(has("src"), Some((true, false)));
    assert_eq!(has(".env"), Some((false, true)));
    assert_eq!(has(".gitignore"), Some((false, false)));
    assert_eq!(has(".git"), None);
    let row = |name: &str, folder, ignored| (name.to_owned(), folder, ignored);
    assert_eq!(
        files.folder("src").await,
        [
            row("deep", true, false),
            row("app.rs", false, false),
            row("made.txt", false, true),
            row("Main.rs", false, false),
        ]
    );
    lab.stop().await;
}

#[tokio::test]
async fn a_file_is_read_and_saved_as_it_was_written() {
    let lab = Lab::new().await;
    let repo = lab.repo();
    put(&repo, "notes.txt", b"caf\xE9\r\none\r\n");
    let mut files = Files::of(&lab).await;

    let read = files.read("notes.txt", None).await.unwrap();
    let text = FileContent::Text {
        text: "café\none\n".into(),
    };
    assert_eq!(read.content, text);
    let again = files.read("notes.txt", Some(&read.version)).await.unwrap();
    assert_eq!(again.content, FileContent::Same);

    let saved = files
        .write("notes.txt", "café\ntwo\n", Some(&read.version))
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(repo.join("notes.txt")).unwrap(),
        b"caf\xE9\r\ntwo\r\n"
    );
    let after = files.read("notes.txt", Some(&saved)).await.unwrap();
    assert_eq!(after.content, FileContent::Same);
    lab.stop().await;
}

#[tokio::test]
async fn a_save_never_goes_over_a_change_it_has_not_seen() {
    let lab = Lab::new().await;
    let repo = lab.repo();
    put(&repo, "a.txt", b"one");
    let mut files = Files::of(&lab).await;
    let read = files.read("a.txt", None).await.unwrap();

    put(&repo, "a.txt", b"Claude's");
    let refused = files
        .write("a.txt", "mine", Some(&read.version))
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::Conflict);
    let refused = files.write("a.txt", "mine", None).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::Conflict);
    assert_eq!(std::fs::read(repo.join("a.txt")).unwrap(), b"Claude's");

    std::fs::remove_file(repo.join("a.txt")).unwrap();
    let gone = files.read("a.txt", Some(&read.version)).await.unwrap_err();
    assert_eq!(gone.code, ErrorCode::NotFound);
    let refused = files
        .write("a.txt", "mine", Some(&read.version))
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::Conflict);
    assert!(!repo.join("a.txt").exists());
    files.write("a.txt", "mine", None).await.unwrap();
    assert_eq!(std::fs::read(repo.join("a.txt")).unwrap(), b"mine");
    lab.stop().await;
}

#[tokio::test]
async fn what_is_no_text_is_a_picture_or_said_to_be_neither() {
    let lab = Lab::new().await;
    let repo = lab.repo();
    put(&repo, "a.png", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
    put(&repo, "a.exe", b"MZ\0\0\0");
    let big = std::fs::File::create(repo.join("big.log")).unwrap();
    big.set_len(11 * 1024 * 1024).unwrap();
    let mut files = Files::of(&lab).await;
    let picture = files.read("a.png", None).await.unwrap().content;
    assert!(matches!(picture, FileContent::Image { media_type, .. } if media_type == "image/png"));
    let program = files.read("a.exe", None).await.unwrap();
    assert_eq!(program.content, FileContent::Other);
    let big = files.read("big.log", None).await.unwrap().content;
    assert_eq!(
        big,
        FileContent::TooBig {
            bytes: 11 * 1024 * 1024
        }
    );
    let refused = files
        .write("a.exe", "text", Some(&program.version))
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::BadRequest);
    assert_eq!(std::fs::read(repo.join("a.exe")).unwrap(), b"MZ\0\0\0");
    lab.stop().await;
}

#[tokio::test]
async fn only_files_inside_the_sessions_folder_open() {
    let lab = Lab::new().await;
    let repo = lab.repo();
    let outside = lab.folders.path().join("outside");
    put(&outside, "secret.txt", b"secret");
    put(&repo, "src/a.rs", b"a");
    #[cfg(windows)]
    {
        // A junction, as anyone may make one.
        let mut link = std::process::Command::new("cmd");
        link.args(["/c", "mklink", "/J"])
            .args([repo.join("link"), outside.clone()]);
        link.stdout(std::process::Stdio::null());
        assert!(
            feresa_agents::spawn_alone_std(&mut link)
                .unwrap()
                .wait()
                .unwrap()
                .success()
        );
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, repo.join("link")).unwrap();
    assert!(repo.join("link/secret.txt").exists());

    let mut files = Files::of(&lab).await;
    let full = outside.join("secret.txt").to_string_lossy().into_owned();
    let stream = repo.join("src").join("a.rs:stream");
    let stream = stream.to_string_lossy().into_owned();
    for path in [
        full.as_str(),
        "../outside/secret.txt",
        "link/secret.txt",
        r"\\server\share\a.txt",
        r"\/server\share\a.txt",
        "src/a.rs:stream",
        stream.as_str(),
    ] {
        files.read(path, None).await.unwrap_err();
        files.write(path, "mine", None).await.unwrap_err();
    }
    files.write("link/new.txt", "mine", None).await.unwrap_err();
    assert_eq!(
        std::fs::read(outside.join("secret.txt")).unwrap(),
        b"secret"
    );
    assert!(!outside.join("new.txt").exists());

    let inside = repo.join("src").join("a.rs").to_string_lossy().into_owned();
    let paths = vec![
        "src/a.rs".into(),
        inside,
        "src".into(),
        "src/b.rs".into(),
        full,
    ];
    let session_id = files.session.clone();
    let named = files
        .client
        .call::<FilesNamed>(FilesNamedParams { session_id, paths })
        .await;
    let there = Some("src/a.rs".to_owned());
    assert_eq!(named.unwrap(), [there.clone(), there, None, None, None]);

    // The link leads nowhere now, and what is saved through it would land there.
    std::fs::remove_dir_all(&outside).unwrap();
    for path in ["link", "link/new.txt"] {
        files.write(path, "mine", None).await.unwrap_err();
    }
    assert!(!outside.exists());
    lab.stop().await;
}

#[tokio::test]
async fn a_long_path_opens_and_is_saved() {
    let lab = Lab::new().await;
    let repo = lab.repo();
    let path = format!("{}/a.txt", ["a-folder-with-a-long-name"; 12].join("/"));
    let mut files = Files::of(&lab).await;
    let saved = files.write(&path, "one", None).await.unwrap();
    let read = files.read(&path, None).await.unwrap();
    assert_eq!(read.version, saved);
    files.write(&path, "two", Some(&saved)).await.unwrap();
    assert_eq!(std::fs::read(repo.join(&path)).unwrap(), b"two");
    lab.stop().await;
}

#[tokio::test]
async fn a_missing_folder_is_not_taken_for_a_deleted_file() {
    let lab = Lab::new().await;
    let repo = lab.repo();
    put(&repo, "a.txt", b"one");
    let mut files = Files::of(&lab).await;
    files.read("a.txt", None).await.unwrap();
    std::fs::rename(&repo, repo.with_extension("away")).unwrap();
    let refused = files.read("a.txt", None).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::Unavailable);
    lab.stop().await;
}

#[tokio::test]
async fn a_file_git_ignores_is_found_by_name_but_not_what_is_in_an_ignored_folder() {
    let lab = Lab::new().await;
    let repo = lab.repo();
    put(&repo, ".gitignore", b".env\nnode_modules/\n");
    for path in [".env", "app/.env", "node_modules/.env"] {
        put(&repo, path, b"x");
    }
    let mut files = Files::of(&lab).await;
    let mut find = async |works_in| {
        let params = FileSearchParams {
            session_id: files.session.clone(),
            query: ".env".into(),
            limit: 10,
            works_in,
        };
        files.client.call::<FileSearch>(params).await.unwrap()
    };
    assert_eq!(find(true).await, [".env", "app/.env"]);
    assert!(find(false).await.is_empty());
    lab.stop().await;
}

#[tokio::test]
async fn claude_opens_a_file_for_the_owner_in_the_window() {
    let mut lab = Lab::new().await;
    put(&lab.repo(), ".env", b"KEY=\n");
    let mut client = lab.client().await;
    let project = client.project(&lab.repo()).await;
    let session = client.session(&project, false).await;
    let (thread, _agent) = lab.chat(&mut client, &session).await;
    let mut server = Server::start(lab.dir.path(), &thread);
    server.initialize().await;

    let ask = json!({"path": ".env", "line": 1, "message": "Paste your key"});
    let (text, is_error) = server.call_tool("open_file", ask.clone()).await;
    assert!(is_error && text.contains("window is closed"), "{text}");

    client.call::<BrowserServe>(Empty {}).await.unwrap();
    let (text, is_error) = server.call_tool("open_file", ask).await;
    assert!(!is_error && text.starts_with(".env is open"), "{text}");
    let asked = client.event::<OnFileAsked>().await;
    assert_eq!(asked.session_id, session.id);
    assert_eq!((asked.path.as_str(), asked.line), (".env", Some(1)));
    assert_eq!(asked.message, "Paste your key");

    for wrong in [
        json!({"path": "none.txt", "message": "Look"}),
        json!({"path": ".env", "message": "two\nlines"}),
        json!({"path": ".env", "message": " "}),
        json!({"path": ".env", "line": 0, "message": "Look"}),
    ] {
        let (text, is_error) = server.call_tool("open_file", wrong).await;
        assert!(is_error, "{text}");
    }
    lab.stop().await;
}
