//! What git does not carry of a session: ignored files, Claude Code's conversations and
//! Feresa's own records, in temp folders.

#![expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use feresa_core::claude_home::{ClaudeHome, HomeStatus, NoClaudeHome, SystemClaudeHome};
use feresa_core::moves::records::{self, Cleared, Records};
use feresa_core::moves::work::{self, Landed, Landing, LandingPlace, Work};
use feresa_core::moves::{FilesUndo, FilesUndone, Hashes, conversations, ignored};
use feresa_core::store::sessions::Place;
use feresa_core::store::{Store, drafts, items, outside, projects, sessions, terminals, threads};
use feresa_protocol::{
    AgentKind, DeviceId, DraftCreateParams, GithubKind, GithubLink, ImageRef, Item, ItemBody,
    ItemId, MoveId, ProjectId, Session, SessionId, SessionPlace, StepStatus, TerminalId, ThreadId,
    ThreadMeta, ThreadStatus, Worktree,
};
use sha2::{Digest, Sha256};

const MB: u64 = 1024 * 1024;

fn git(folder: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    command
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(args)
        .current_dir(folder)
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// The machine's own git settings must not decide a test.
fn settle(repo: &Path) {
    git(repo, &["config", "core.autocrlf", "false"]);
    git(repo, &["config", "core.excludesFile", ""]);
}

fn write(folder: &Path, path: &str, bytes: impl AsRef<[u8]>) {
    let file = folder.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, bytes).unwrap();
}

fn sized(folder: &Path, path: &str, bytes: u64) {
    let file = fs::File::create(folder.join(path)).unwrap();
    file.set_len(bytes).unwrap();
}

fn read(folder: &Path, path: &str) -> String {
    fs::read_to_string(folder.join(path)).unwrap_or_else(|err| panic!("{path}: {err}"))
}

/// Every file below a folder with its bytes, and every folder.
fn snapshot(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(snapshot(&path));
            found.insert(path, Vec::new());
        } else {
            found.insert(path.clone(), fs::read(&path).unwrap());
        }
    }
    found
}

/// Two devices with one project on both, and the folders a move uses.
struct Devices {
    _dir: feresa_testing::TempDir,
    root: PathBuf,
}

impl Devices {
    fn new() -> Self {
        let dir = feresa_testing::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let devices = Self { _dir: dir, root };
        let (pc, laptop) = (devices.pc(), devices.laptop());
        fs::create_dir_all(&pc).unwrap();
        git(&pc, &["init", "-q", "--initial-branch=main"]);
        settle(&pc);
        write(
            &pc,
            ".gitignore",
            ".env\nnode_modules/\n*.bin\n*.p8\n*.PEM\nlink*\n",
        );
        git(&pc, &["add", "-A"]);
        git(&pc, &["commit", "-q", "-m", "first"]);
        for folder in ["laptop", "sent", "aside", "projects"] {
            fs::create_dir(devices.path(folder)).unwrap();
        }
        let (from, to) = (pc.to_str().unwrap(), laptop.to_str().unwrap());
        git(&devices.root, &["clone", "-q", from, to]);
        git(&laptop, &["remote", "remove", "origin"]);
        settle(&laptop);
        devices
    }

    fn path(&self, path: &str) -> PathBuf {
        // `mklink` takes a `/` for the start of an option.
        self.root.join(path).components().collect()
    }

    fn pc(&self) -> PathBuf {
        self.path("pc/app")
    }

    fn laptop(&self) -> PathBuf {
        self.path("laptop/app")
    }

    async fn land(&self, from: &Path, repo: &Path, place: LandingPlace) -> (Work, Landed) {
        let bundle = self.path("work.bundle");
        let known = work::tips(repo).await.unwrap();
        let sent = work::pack(from, &SessionId("s".into()), &known, false, &bundle)
            .await
            .unwrap();
        let to = Landing {
            repo: repo.to_path_buf(),
            place,
        };
        let landed = work::install(&bundle, &sent, to).await.unwrap();
        (sent, landed)
    }

    async fn store(&self, device: &str) -> (Store, ProjectId) {
        let store = Store::open(&self.path(&format!("{device}/feresa.db")), None).unwrap();
        let folder = self.path(&format!("{device}/app"));
        let project = store
            .call(move |db| {
                let path = folder.to_str().unwrap().to_owned();
                let new = projects::NewProject {
                    name: "app".into(),
                    path_key: path.to_lowercase(),
                    path,
                    is_git: true,
                    github: None,
                };
                Ok(projects::insert(db, new)?.unwrap().id)
            })
            .await
            .unwrap();
        (store, project)
    }

    async fn pack_ignored(&self) -> Hashes {
        self.pack_ignored_of(&self.pc()).await
    }

    async fn pack_ignored_of(&self, folder: &Path) -> Hashes {
        let found = ignored::pick(folder).await.unwrap();
        let packed = ignored::pack(folder, &found, &self.path("sent")).unwrap();
        assert!(packed.left_out.is_empty(), "{packed:?}");
        packed.sent
    }

    fn install_ignored(&self, folder: &Path, last_sent: &Hashes) -> FilesUndo {
        self.try_install_ignored(folder, last_sent).unwrap()
    }

    fn try_install_ignored(&self, folder: &Path, last_sent: &Hashes) -> anyhow::Result<FilesUndo> {
        let (sent, aside) = (self.path("sent"), self.path("aside"));
        ignored::install(&sent, folder, &aside, last_sent, |_| Ok(()))
    }

    /// Packed files as another device may send them, whatever it should have left out.
    fn arrive(&self, name: &str, files: &[(&str, &[u8])]) {
        let list: Vec<_> = files
            .iter()
            .map(|(path, bytes)| {
                serde_json::json!({"path": path, "bytes": bytes.len(), "sha256": sha256(bytes)})
            })
            .collect();
        let data: Vec<_> = files
            .iter()
            .flat_map(|(_, bytes)| *bytes)
            .copied()
            .collect();
        write(
            &self.path("sent"),
            &format!("{name}.json"),
            serde_json::to_vec(&list).unwrap(),
        );
        write(&self.path("sent"), &format!("{name}.data"), data);
    }

    async fn install_conversations(&self, cwd: &Path, id: &str) -> anyhow::Result<FilesUndo> {
        let device = (0..)
            .map(|n| format!("chats-{n}"))
            .find(|device| !self.path(device).exists())
            .unwrap();
        fs::create_dir(self.path(&device)).unwrap();
        let (store, project) = self.store(&device).await;
        let conversation = id.to_owned();
        let session = store
            .call(move |db| {
                let session = sessions::create(db, &project, None, Place::Folder { branch: None })?
                    .unwrap()
                    .id;
                let thread = threads::create(db, &session, AgentKind::Claude)?
                    .unwrap()
                    .thread
                    .id;
                threads::set_agent_session(db, &thread, Some(&conversation))?;
                Ok(session)
            })
            .await?;
        let records = clear(&store, read_records(&store, &session).await).await?;
        conversations::install(
            &self.path("sent"),
            &self.path("projects"),
            cwd,
            &records.unwrap(),
            &self.path("aside"),
            |_| Ok(()),
        )
    }
}

fn sha256(bytes: &[u8]) -> String {
    let hash = Sha256::digest(bytes);
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn junction(link: &Path, to: &Path) {
    let made = Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .args([link, to])
        .output()
        .unwrap();
    assert!(made.status.success());
}

fn move_id() -> MoveId {
    MoveId("0198f00d-0000-7000-8000-0000000000bb".into())
}

fn picked(files: &[&str]) -> Vec<PathBuf> {
    files.iter().map(PathBuf::from).collect()
}

#[tokio::test]
async fn env_goes_and_node_modules_stays() {
    let devices = Devices::new();
    let (pc, laptop) = (devices.pc(), devices.laptop());
    write(&pc, ".env", "KEY=1\r\n");
    write(&pc, "config/.env", "KEY=2");
    write(&pc, "node_modules/left/pad.js", "x");
    write(&pc, "node_modules/.env", "x");
    write(&pc, "web/node_modules/left/pad.js", "x");
    write(&pc, "new.txt", "git carries this");
    // What an undo of an earlier move could not clear away.
    let leftover = ".feresa-019b4000-0000-7000-8000-000000000001";
    write(&pc, &format!("{leftover}/.gitignore"), "*\n");
    write(&pc, &format!("{leftover}/0"), "KEY=0");
    let found = ignored::pick(&pc).await.unwrap();
    assert_eq!(found.files, picked(&[".env", "config/.env"]));
    assert!(found.left_out.is_empty(), "{found:?}");
    assert_eq!(found.folders, ["node_modules", "web/node_modules"]);

    devices.pack_ignored().await;
    let before = snapshot(&laptop);
    let undo = devices.install_ignored(&laptop, &Hashes::new());
    assert!(undo.stayed().is_empty());
    assert_eq!(read(&laptop, ".env"), "KEY=1\r\n");
    assert_eq!(read(&laptop, "config/.env"), "KEY=2");
    assert_eq!(snapshot(&laptop).len(), before.len() + 3);
    assert_eq!(undo.undo().unwrap(), FilesUndone::default());
    assert_eq!(snapshot(&laptop), before);
}

#[tokio::test]
async fn keys_never_go_and_are_named() {
    let devices = Devices::new();
    let pc = devices.pc();
    write(&pc, "cert.PEM", "secret");
    write(&pc, "a.p8", "secret");
    write(&pc, ".env", "KEY=1");
    let found = ignored::pick(&pc).await.unwrap();
    assert_eq!(found.files, picked(&[".env"]));
    let named = [
        "a.p8 (a key or certificate)",
        "cert.PEM (a key or certificate)",
    ];
    assert_eq!(found.left_out, named);
    let packed = ignored::pack(&pc, &found, &devices.path("sent")).unwrap();
    assert_eq!(packed.left_out, named);
    assert_eq!(
        packed.sent,
        Hashes::from([(".env".into(), sha256(b"KEY=1"))])
    );
    for file in snapshot(&devices.path("sent")).into_values() {
        assert!(!String::from_utf8_lossy(&file).contains("secret"));
    }
}

/// A project that keeps its owner's settings, each program's sign-in ignored beside them.
#[tokio::test]
async fn sign_in_files_never_go_and_are_named() {
    let devices = Devices::new();
    let pc = devices.pc();
    let rules = ".env\n.credentials.json\nauth.json\nhosts.yml\n.git-credentials\n*netrc\n";
    write(&pc, ".gitignore", rules);
    for settings in [
        ".claude/settings.json",
        ".codex/config.toml",
        ".config/gh/config.yml",
        "ansible/site.yml",
        "app/login.txt",
    ] {
        write(&pc, settings, "settings");
    }
    git(&pc, &["add", "-A"]);
    git(&pc, &["commit", "-q", "-m", "settings"]);
    let sign_ins = [
        ".claude/.credentials.json",
        ".codex/auth.json",
        ".config/gh/hosts.yml",
        ".git-credentials",
        ".netrc",
        "_netrc",
    ];
    for file in sign_ins {
        write(&pc, file, "made-up token");
    }
    let ordinary = [".env", "ansible/hosts.yml", "app/auth.json"];
    for file in ordinary {
        write(&pc, file, "KEY=1");
    }
    let found = ignored::pick(&pc).await.unwrap();
    assert_eq!(found.files, picked(&ordinary));
    assert_eq!(
        found.left_out,
        sign_ins.map(|file| format!("{file} (a sign-in file)"))
    );
    ignored::pack(&pc, &found, &devices.path("sent")).unwrap();
    for file in snapshot(&devices.path("sent")).into_values() {
        assert!(!String::from_utf8_lossy(&file).contains("token"));
    }
}

/// The project can itself be the folder a program keeps its sign-in in.
#[tokio::test]
async fn a_sign_in_file_in_a_project_named_codex_never_goes() {
    let devices = Devices::new();
    let home = devices.path("home/.codex");
    fs::create_dir_all(&home).unwrap();
    git(&home, &["init", "-q", "--initial-branch=main"]);
    settle(&home);
    write(&home, ".gitignore", "auth.json\n");
    write(&home, "auth.json", "made-up token");
    let found = ignored::pick(&home).await.unwrap();
    assert!(found.files.is_empty(), "{found:?}");
    assert_eq!(found.left_out, ["auth.json (a sign-in file)"]);
}

#[tokio::test]
async fn too_big_is_named() {
    let devices = Devices::new();
    let pc = devices.pc();
    sized(&pc, "a.bin", 5 * MB + 1);
    let largest: Vec<_> = (0..10).map(|n| format!("b{n}.bin")).collect();
    for name in &largest {
        sized(&pc, name, 5 * MB);
    }
    sized(&pc, "c.bin", 1);
    let found = ignored::pick(&pc).await.unwrap();
    let names: Vec<_> = largest.iter().map(String::as_str).collect();
    assert_eq!(found.files, picked(&names));
    assert_eq!(
        found.left_out,
        ["a.bin (over 5 MB)", "c.bin (over 50 MB in all)"]
    );
}

#[tokio::test]
async fn a_link_is_left_out() {
    let devices = Devices::new();
    let pc = devices.pc();
    let elsewhere = devices.path("elsewhere");
    write(&elsewhere, ".env", "not the project's");
    junction(&pc.join("link-folder"), &elsewhere);
    // Windows lets only some accounts make this kind.
    let linked =
        std::os::windows::fs::symlink_file(elsewhere.join(".env"), pc.join("link.env")).is_ok();
    write(&pc, ".env", "KEY=1");
    let found = ignored::pick(&pc).await.unwrap();
    assert_eq!(found.files, picked(&[".env"]));
    let named: &[&str] = if linked { &["link.env (a link)"] } else { &[] };
    assert_eq!(found.left_out, named);
    assert!(found.folders.is_empty(), "{found:?}");
}

/// Between picking and packing, the owner's programs go on.
#[tokio::test]
async fn packing_looks_at_the_files_again() {
    let devices = Devices::new();
    let pc = devices.pc();
    for path in [".env", "a/.env", "big.bin", "gone.bin"] {
        write(&pc, path, "KEY=1");
    }
    let found = ignored::pick(&pc).await.unwrap();
    assert_eq!(found.files.len(), 4);
    let elsewhere = devices.path("elsewhere");
    write(&elsewhere, ".env", "not the project's");
    fs::remove_dir_all(pc.join("a")).unwrap();
    junction(&pc.join("a"), &elsewhere);
    sized(&pc, "big.bin", 5 * MB + 1);
    fs::remove_file(pc.join("gone.bin")).unwrap();
    let packed = ignored::pack(&pc, &found, &devices.path("sent")).unwrap();
    assert_eq!(packed.left_out, ["a/.env (a link)", "big.bin (over 5 MB)"]);
    assert_eq!(packed.sent.into_keys().collect::<Vec<_>>(), [".env"]);
    let data = fs::read(devices.path("sent/ignored.data")).unwrap();
    assert_eq!(data, b"KEY=1");

    for n in 0..11 {
        write(&pc, &format!("{n:02}.bin"), "small");
    }
    fs::remove_file(pc.join("big.bin")).unwrap();
    let found = ignored::pick(&pc).await.unwrap();
    for n in 0..11 {
        sized(&pc, &format!("{n:02}.bin"), 5 * MB);
    }
    let packed = ignored::pack(&pc, &found, &devices.path("sent")).unwrap();
    let left_out = [
        "a/.env (a link)",
        // The `.env` takes a few bytes too.
        "09.bin (over 50 MB in all)",
        "10.bin (over 50 MB in all)",
    ];
    assert_eq!(packed.left_out, left_out);
}

#[test]
fn ignored_files_that_should_not_have_been_sent_are_refused() {
    let devices = Devices::new();
    let laptop = devices.laptop();
    let before = snapshot(&laptop);
    let large = vec![0; 5 * MB as usize];
    let names: Vec<_> = (0..11).map(|n| format!("{n}.bin")).collect();
    let too_many: Vec<_> = names
        .iter()
        .map(|name| (name.as_str(), &large[..]))
        .collect();
    let mut larger = large.clone();
    larger.push(0);
    type Case<'a> = (&'a [(&'a str, &'a [u8])], &'a str);
    let cases: [Case; 7] = [
        (
            &[(".env", b"x"), ("a/.pem", b"x")],
            "a/.pem is a key or certificate",
        ),
        (&[("a.P12", b"x")], "a.P12 is a key or certificate"),
        (
            &[(".env", b"x"), (".codex/Auth.json", b"x")],
            ".codex/Auth.json is a sign-in file",
        ),
        (&[(".netrc", b"x")], ".netrc is a sign-in file"),
        (&[("a.bin", &larger)], "a.bin is over 5 MB"),
        (&too_many, "over 50 MB in all"),
        (&[(".git/config", b"x")], "is not a path"),
    ];
    for (files, why) in cases {
        devices.arrive("ignored", files);
        let err = devices
            .try_install_ignored(&laptop, &Hashes::new())
            .unwrap_err();
        assert!(err.to_string().contains(why), "{why}: {err:#}");
        assert_eq!(snapshot(&laptop), before);
    }
}

#[tokio::test]
async fn an_ignored_file_changed_here_since_it_was_sent_stays() {
    let devices = Devices::new();
    let (pc, laptop) = (devices.pc(), devices.laptop());
    for path in [".env", "a/.env", "b/.env", "c.bin"] {
        write(&pc, path, "KEY=sent");
    }
    let sent = devices.pack_ignored().await;
    devices.install_ignored(&laptop, &Hashes::new());

    // Meanwhile both devices go on, and only some files change on one side.
    write(&pc, ".env", "KEY=changed here");
    write(&pc, "b/.env", "KEY=changed alike");
    write(&laptop, ".env", "KEY=changed there");
    write(&laptop, "a/.env", "KEY=changed there");
    write(&laptop, "b/.env", "KEY=changed alike");
    write(&laptop, "d.bin", "new there");
    write(&pc, "d.bin", "new here");
    let before = snapshot(&pc);
    devices.pack_ignored_of(&laptop).await;
    let undo = devices.install_ignored(&pc, &sent);
    assert_eq!(read(&pc, ".env"), "KEY=changed here");
    assert_eq!(read(&pc, "a/.env"), "KEY=changed there");
    assert_eq!(read(&pc, "b/.env"), "KEY=changed alike");
    assert_eq!(read(&pc, "d.bin"), "new here");
    let stayed = [
        ".env was changed here, so it was left as it is",
        "d.bin was changed here, so it was left as it is",
    ];
    assert_eq!(undo.stayed(), stayed);
    let saved = serde_json::to_string(&undo).unwrap();
    let undo: FilesUndo = serde_json::from_str(&saved).unwrap();
    assert_eq!(undo.stayed(), stayed, "after a restart too");
    assert_eq!(undo.undo().unwrap(), FilesUndone::default());
    assert_eq!(snapshot(&pc), before);

    // What the owner put in the place of a file is a change as well.
    fs::remove_file(pc.join(".env")).unwrap();
    write(&pc, ".env/mine", "x");
    fs::rename(pc.join("a"), devices.path("moved")).unwrap();
    junction(&pc.join("a"), &devices.path("moved"));
    let undo = devices.install_ignored(&pc, &sent);
    assert_eq!(undo.stayed().len(), 3, "{:?}", undo.stayed());
    assert_eq!(read(&pc, ".env/mine"), "x");
    assert_eq!(read(&devices.path("moved"), ".env"), "KEY=sent");
}

const C1: &str = "3f1c2b7e-0000-4000-8000-000000000001";
const C2: &str = "3f1c2b7e-0000-4000-8000-000000000002";

#[tokio::test]
async fn a_conversation_lands_under_the_new_folder_with_its_side_files() {
    let devices = Devices::new();
    let projects = devices.path("projects");
    let old = projects.join("C--old");
    write(&old, &format!("{C1}.jsonl"), "{\"n\":1}\n");
    write(&old, &format!("{C1}/subagents/agent-1.jsonl"), "{}\n");
    write(&old, &format!("{C1}/tool-results/a b.txt"), "x");
    write(&old, &format!("{C2}.jsonl"), "another chat");
    write(&old, "memory/MEMORY.md", "stays");
    let before = snapshot(&projects);

    let found = conversations::find(&projects, C1).unwrap();
    assert_eq!(found.transcript, old.join(format!("{C1}.jsonl")));
    assert_eq!(found.side, Some(old.join(C1)));
    let sent = devices.path("sent");
    conversations::pack(&projects, &[C1.into()], &sent).unwrap();
    assert_eq!(conversations::packed(&sent).unwrap(), [C1]);

    let cwd = Path::new(r"D:\Work\.feresa-worktrees\app\topic_1");
    let undo = devices.install_conversations(cwd, C1).await.unwrap();
    let new = projects.join("D--Work--feresa-worktrees-app-topic-1");
    assert_eq!(read(&new, &format!("{C1}.jsonl")), "{\"n\":1}\n");
    assert_eq!(read(&new, &format!("{C1}/subagents/agent-1.jsonl")), "{}\n");
    assert_eq!(read(&new, &format!("{C1}/tool-results/a b.txt")), "x");
    assert_eq!(snapshot(&new).len(), 6);
    assert_eq!(undo.undo().unwrap(), FilesUndone::default());
    assert_eq!(snapshot(&projects), before);
}

#[test]
fn the_folder_is_named_as_claude_code_does() {
    let name = |cwd: &str| conversations::folder_name(Path::new(cwd));
    assert_eq!(name(r"D:\Repos\my app_2"), "D--Repos-my-app-2");
    assert_eq!(name(r"C:\é\😀"), "C------");
    assert_eq!(name(&format!(r"C:\{}", "a".repeat(300))).len(), 200);
}

#[test]
fn the_last_written_copy_of_a_conversation_is_found() {
    let devices = Devices::new();
    let projects = devices.path("projects");
    for (folder, age) in [("a", 60), ("b", 0), ("c", 120)] {
        let path = format!("{folder}/{C1}.jsonl");
        write(&projects, &path, folder);
        let file = fs::File::options()
            .write(true)
            .open(projects.join(path))
            .unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(age))
            .unwrap();
    }
    let found = conversations::find(&projects, C1).unwrap();
    assert_eq!(
        found.transcript,
        projects.join("b").join(format!("{C1}.jsonl"))
    );
    assert_eq!(found.side, None);
    write(&projects, "a/memory.jsonl", "x");
    for id in [
        "",
        "..",
        "a/b",
        r"..\projects\b\x",
        "memory",
        &C1.to_uppercase(),
    ] {
        assert_eq!(conversations::find(&projects, id), None, "{id}");
    }
}

/// A session that moved back finds its older conversation there, which the arriving one only
/// makes needless when it goes on from it.
#[tokio::test]
async fn an_older_conversation_goes_only_when_the_arriving_one_has_it_all() {
    let devices = Devices::new();
    let (projects, data) = (devices.path("projects"), devices.path("data"));
    let cwd = Path::new(r"C:\app");
    let here = projects.join("C--app");
    let from = devices.path("elsewhere");
    let paths = [
        format!("{C1}.jsonl"),
        format!("{C1}/subagents/agent-1.jsonl"),
        format!("{C1}/tool-results/1.txt"),
    ];
    for (path, older) in paths.iter().zip(["one\n", "other\n", "one\ntwo\nand more"]) {
        write(&here, path, older);
        write(&from.join("p"), path, "one\ntwo\n");
    }
    conversations::pack(&from, &[C1.into()], &devices.path("sent")).unwrap();
    let undo = devices.install_conversations(cwd, C1).await.unwrap();
    // Claude Code has gone on by the time the older ones go.
    write(&here, &paths[0], "one\ntwo\nthree\n");

    let kept = devices.path(&format!("data/kept/{}/C--app", move_id().0));
    let expected = [kept.join(&paths[1]), kept.join(&paths[2])];
    let said = undo.finish(&data, &move_id()).unwrap();
    assert_eq!(said, expected);
    assert_eq!(read(&kept, &paths[1]), "other\n");
    assert_eq!(read(&kept, &paths[2]), "one\ntwo\nand more");
    assert!(!kept.join(&paths[0]).exists());
    assert!(snapshot(&devices.path("aside")).is_empty());
    assert_eq!(read(&here, &paths[0]), "one\ntwo\nthree\n");
    assert_eq!(undo.finish(&data, &move_id()).unwrap(), expected, "again");
    assert_eq!(undo.undo().unwrap(), FilesUndone::default());
    assert_eq!(read(&here, &paths[1]), "one\ntwo\n");
}

#[tokio::test]
async fn an_older_env_is_deleted_after_the_go() {
    let devices = Devices::new();
    let laptop = devices.laptop();
    write(&laptop, ".env", "KEY=older");
    write(&devices.pc(), ".env", "KEY=newer");
    devices.pack_ignored().await;
    let last_sent = Hashes::from([(".env".into(), sha256(b"KEY=older"))]);
    let undo = devices.install_ignored(&laptop, &last_sent);
    let data = devices.path("data");
    assert!(undo.finish(&data, &move_id()).unwrap().is_empty());
    assert_eq!(read(&laptop, ".env"), "KEY=newer");
    assert!(snapshot(&devices.path("aside")).is_empty());
    assert!(!data.exists());

    let undo = devices.install_ignored(&laptop, &last_sent);
    for id in ["", "..", "../x", "C:"] {
        assert!(undo.finish(&data, &MoveId(id.into())).is_err(), "{id}");
    }
}

#[test]
fn a_conversation_behind_a_link_is_not_sent() {
    let devices = Devices::new();
    let (projects, elsewhere) = (devices.path("projects"), devices.path("elsewhere"));
    write(&elsewhere, "side/secret.txt", "not the chat's");
    write(&elsewhere, "transcript", "not the chat's");
    write(&projects, &format!("p/{C1}.jsonl"), "one\n");
    junction(&projects.join("p").join(C1), &elsewhere.join("side"));
    assert_eq!(conversations::find(&projects, C1).unwrap().side, None);
    let sent = devices.path("sent");
    conversations::pack(&projects, &[C1.into()], &sent).unwrap();
    assert_eq!(fs::read(sent.join("conversations.data")).unwrap(), b"one\n");

    let link = projects.join("p").join(format!("{C2}.jsonl"));
    // Windows lets only some accounts make this kind.
    if std::os::windows::fs::symlink_file(elsewhere.join("transcript"), link).is_ok() {
        assert_eq!(conversations::find(&projects, C2), None);
    }
}

#[tokio::test]
async fn a_chat_without_a_conversation_is_no_error() {
    let devices = Devices::new();
    let (projects, sent) = (devices.path("projects"), devices.path("sent"));
    assert_eq!(conversations::find(&projects, C1), None);
    assert_eq!(conversations::find(&devices.path("nowhere"), C1), None);
    conversations::pack(&projects, &[C1.into()], &sent).unwrap();
    assert!(conversations::packed(&sent).unwrap().is_empty());
    let undo = devices
        .install_conversations(Path::new(r"C:\new"), C1)
        .await
        .unwrap();
    assert!(snapshot(&projects).is_empty());
    undo.undo().unwrap();
}

#[tokio::test]
async fn only_the_sessions_own_conversations_land() {
    let devices = Devices::new();
    let projects = devices.path("projects");
    write(&projects, &format!("C--old/{C2}.jsonl"), "sent");
    conversations::pack(&projects, &[C2.into()], &devices.path("sent")).unwrap();
    write(
        &projects,
        &format!("C--app/{C2}.jsonl"),
        "another session's",
    );
    let before = snapshot(&projects);
    let err = devices
        .install_conversations(Path::new(r"C:\app"), C1)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("does not belong"), "{err:#}");
    assert_eq!(snapshot(&projects), before);

    devices.arrive("conversations", &[("memory/MEMORY.md", b"x")]);
    let err = devices
        .install_conversations(Path::new(r"C:\app"), "memory")
        .await;
    assert!(err.is_err(), "an id Claude Code never makes");
    assert_eq!(snapshot(&projects), before);
}

#[tokio::test]
async fn undo_puts_back_an_older_conversation_and_env() {
    let devices = Devices::new();
    let (projects, laptop) = (devices.path("projects"), devices.laptop());
    let folder = projects.join(conversations::folder_name(&laptop));
    write(&folder, &format!("{C1}.jsonl"), "older");
    write(&folder, &format!("{C1}/tool-results/1.txt"), "older");
    write(&laptop, ".env", "KEY=older");
    let before = (snapshot(&projects), snapshot(&laptop));

    let from = devices.path("elsewhere");
    write(&from, &format!("p/{C1}.jsonl"), "older\nnewer");
    write(&from, &format!("p/{C1}/tool-results/2.txt"), "newer");
    conversations::pack(&from, &[C1.into()], &devices.path("sent")).unwrap();
    write(&devices.pc(), ".env", "KEY=newer");
    devices.pack_ignored().await;

    let conversation = devices.install_conversations(&laptop, C1).await.unwrap();
    let last_sent = Hashes::from([(".env".into(), sha256(b"KEY=older"))]);
    let env = devices.install_ignored(&laptop, &last_sent);
    assert_eq!(read(&folder, &format!("{C1}.jsonl")), "older\nnewer");
    assert_eq!(read(&folder, &format!("{C1}/tool-results/1.txt")), "older");
    assert_eq!(read(&laptop, ".env"), "KEY=newer");

    // As the core reads them back after a restart.
    for undo in [&conversation, &env] {
        let saved = serde_json::to_string(undo).unwrap();
        let undo: FilesUndo = serde_json::from_str(&saved).unwrap();
        assert_eq!(undo.undo().unwrap(), FilesUndone::default());
    }
    assert_eq!((snapshot(&projects), snapshot(&laptop)), before);
}

/// Taking the ignored files out first leaves the landing's worktree with nothing but the work.
#[tokio::test]
async fn a_landing_is_undone_whole_after_its_ignored_files() {
    let devices = Devices::new();
    let (_, landed) = devices
        .land(&devices.pc(), &devices.laptop(), from_pc())
        .await;
    write(&devices.pc(), ".env", "KEY=1");
    write(&devices.pc(), "config/.env", "KEY=2");
    devices.pack_ignored().await;
    let undo = devices.install_ignored(&landed.folder, &Hashes::new());
    assert_eq!(read(&landed.folder, "config/.env"), "KEY=2");
    assert_eq!(undo.undo().unwrap(), FilesUndone::default());
    let undone = work::undo(&landed.undo).await.unwrap();
    assert!(undone.left.is_empty(), "{undone:?}");
    assert!(!landed.folder.exists());
}

fn from_pc() -> LandingPlace {
    LandingPlace::New {
        branch: "main-from-pc".into(),
    }
}

fn link(kind: GithubKind, number: u32) -> GithubLink {
    GithubLink {
        kind,
        number,
        title: format!("Number {number}"),
        url: format!("https://github.com/acme/app/issues/{number}"),
        state: None,
        head: None,
    }
}

fn item(id: &str, body: ItemBody) -> Item {
    Item {
        id: ItemId(id.into()),
        turn_id: None,
        parent_id: None,
        at_ms: 5,
        body,
    }
}

fn says(id: &str, text: &str) -> Item {
    let text = text.into();
    item(
        id,
        ItemBody::AssistantText {
            text,
            streaming: false,
        },
    )
}

fn save_items(
    db: &mut rusqlite::Connection,
    thread: &ThreadId,
    seq: u64,
    all: &[Item],
) -> anyhow::Result<()> {
    let rows: Vec<_> = all
        .iter()
        .enumerate()
        .map(|(pos, item)| items::Row {
            item_id: item.id.0.clone(),
            pos: pos as u32,
            json: serde_json::to_string(item).unwrap(),
        })
        .collect();
    let meta = ThreadMeta {
        model: Some("opus".into()),
        ..ThreadMeta::default()
    };
    items::save(
        db,
        thread,
        seq,
        &serde_json::to_string(&meta)?,
        &rows,
        &[],
        None,
    )
}

const PICTURE: &str = "0198f00d-0000-7000-8000-00000000000a.png";
/// Of another session, chat or terminal.
const ANOTHER: &str = "0198f00d-0000-7000-8000-00000000000b";

struct Chats {
    session: SessionId,
    first: ThreadId,
    failed: ThreadId,
    terminal: TerminalId,
}

/// A session with something of everything in it, in the project's own folder.
async fn full_session(store: &Store, project: &ProjectId, data_dir: &Path) -> Chats {
    let project = project.clone();
    let chats = store
        .call(move |db| {
            let place = Place::Folder {
                branch: Some("main".into()),
            };
            let session = sessions::create(db, &project, Some("Login".into()), place)?
                .unwrap()
                .id;
            sessions::update(db, &session, None, Some(true), None)?;
            sessions::set_links(
                db,
                &session,
                Some(&link(GithubKind::Issue, 7)),
                Some(&link(GithubKind::Pull, 8)),
            )?;
            sessions::set_more_issues(db, &session, &[link(GithubKind::Issue, 9)])?;
            let first = threads::create(db, &session, AgentKind::Claude)?
                .unwrap()
                .thread
                .id;
            threads::rename(db, &first, "Fix the login")?;
            threads::set_agent_session(db, &first, Some(C1))?;
            threads::set_status(db, &first, ThreadStatus::Running)?;
            let image = ImageRef {
                id: PICTURE.into(),
                media_type: "image/png".into(),
                width: None,
                height: None,
            };
            let asked = ItemBody::UserMessage {
                text: "look".into(),
                images: vec![image],
                mentions: Vec::new(),
                attachments: Vec::new(),
                queued: false,
                held_back: false,
                given: false,
                worked: None,
            };
            save_items(db, &first, 42, &[item("b", asked), says("a", "Looking")])?;
            let failed = threads::create(db, &session, AgentKind::Claude)?
                .unwrap()
                .thread
                .id;
            threads::set_status(db, &failed, ThreadStatus::Failed)?;
            threads::set_resumable(db, &failed, true)?;
            let terminal = terminals::create(db, &session, "pwsh.exe", None, "Terminal")?
                .unwrap()
                .id;
            for title in ["Tick", "Tock"] {
                let new = DraftCreateParams {
                    thread_id: first.clone(),
                    title: title.into(),
                    body: "The box".into(),
                    labels: vec!["bug".into()],
                    assignees: Vec::new(),
                };
                let draft = drafts::create(db, new)?.unwrap();
                if title == "Tock" {
                    drafts::discard(db, &draft.id)?.unwrap();
                }
            }
            Ok(Chats {
                session,
                first,
                failed,
                terminal,
            })
        })
        .await
        .unwrap();
    let image = format!("images/{}/{PICTURE}", chats.first.0);
    write(data_dir, &image, "an image");
    let log = format!("terminals/{}.log", chats.terminal.0);
    write(data_dir, &log, "PS> ls\r\n");
    chats
}

/// Looks for ids of another session, as every install needs.
async fn clear(store: &Store, records: Records) -> anyhow::Result<Result<Cleared, String>> {
    store.call(move |db| records::clash(db, records)).await
}

async fn read_records(store: &Store, session: &SessionId) -> Records {
    let session = session.clone();
    store
        .call(move |db| records::read(db, &session))
        .await
        .unwrap()
}

fn same(landed: &Landed) -> Landed {
    Landed {
        folder: landed.folder.clone(),
        branch: landed.branch.clone(),
        made_branch: landed.made_branch,
        left: Vec::new(),
        undo: landed.undo.clone(),
    }
}

async fn write_records(
    store: &Store,
    records: &Records,
    landed: Landed,
    project: &ProjectId,
    epoch: u64,
) -> anyhow::Result<Session> {
    let (records, project) = (records.clone(), project.clone());
    store
        .call(move |db| {
            let tx = db.transaction()?;
            let session = records::write(&tx, &records, &landed, &project, epoch)?;
            tx.commit()?;
            Ok(session)
        })
        .await
}

#[tokio::test]
async fn whose_a_commit_is_stays_settled_when_the_other_device_does_not_know() {
    let devices = Devices::new();
    let (pc, _) = devices.store("pc").await;
    let known = |id: &str, number, author: &str| outside::Known {
        id: id.into(),
        whose: Some(outside::Whose {
            repo: "o/app".into(),
            number,
            author: author.into(),
        }),
        written: String::new(),
    };
    let open = |id: &str| outside::Undecided {
        id: id.into(),
        repo: "o/app".into(),
        number: 5,
        author: "Mika".into(),
        head: "a1".into(),
        shared: vec![("a1".into(), vec!["a.js".into()])],
        is_unknown: false,
        since: None,
        open: Vec::new(),
    };
    let here = [known("here", 7, "Lenn"), known("there", 5, "Mika")];
    let sent = [known("here", 5, "Mika"), known("there", 7, "Lenn")];
    let (open_here, open_there) = (open("here"), open("there"));
    let told = pc.call(move |db| {
        outside::keep_commits(db, &here)?;
        outside::keep_undecided(db, &open_there)?;
        outside::take_commits(db, &sent, None)?;
        let ids = ["here".to_owned(), "there".to_owned()];
        assert_eq!(outside::undecided_among(db, &ids)?.len(), 1);
        outside::take_commits(db, &sent, Some(&[open_here]))?;
        assert_eq!(outside::undecided_among(db, &ids)?, []);
        outside::whose_are(db, sent.to_vec())
    });
    for (id, whose) in told.await.unwrap() {
        assert_eq!(whose.unwrap().author, "Lenn", "{id}");
    }
}

#[tokio::test]
async fn records_round_trip() {
    let devices = Devices::new();
    let (pc_data, laptop_data) = (devices.path("pc"), devices.path("laptop"));
    let (pc, pc_project) = devices.store("pc").await;
    let (laptop, project) = devices.store("laptop").await;
    let chats = full_session(&pc, &pc_project, &pc_data).await;
    let mut sent = read_records(&pc, &chats.session).await;
    assert!(!sent.read_outside);
    let reader = chats.session.clone();
    let code = outside::Pull {
        repo: "o/app".into(),
        number: 7,
        author: "Mika".into(),
        head: "abc".into(),
        files: Some(vec!["package.json".into()]),
        changes: None,
        here: true,
        allowed: false,
    };
    let taken = code.clone();
    let whose = outside::Whose {
        repo: "o/app".into(),
        number: 7,
        author: "Mika".into(),
    };
    let commits = vec![outside::Known {
        id: "abc".into(),
        whose: Some(whose),
        written: "mika@example.com 1".into(),
    }];
    let printed = outside::Printed {
        pull: outside::Pull {
            number: 8,
            changes: Some(vec!["package.json".into(), "a.js".into()]),
            here: false,
            ..code.clone()
        },
        by: Some("call-1".into()),
        since: 5,
        before: None,
    };
    let undecided = outside::Undecided {
        id: "abc".into(),
        repo: "o/app".into(),
        number: 7,
        author: "Mika".into(),
        head: "abd".into(),
        shared: vec![("abd".into(), vec!["package.json".into()])],
        is_unknown: false,
        since: None,
        open: Vec::new(),
    };
    let (its, prints, open) = (commits.clone(), printed.clone(), undecided.clone());
    let mark = move |db: &mut rusqlite::Connection| {
        outside::keep_commits(db, &its)?;
        outside::keep_undecided(db, &open)?;
        outside::print_code(db, &reader, &prints)?;
        outside::take_code(db, &reader, &taken)
    };
    pc.call(mark).await.unwrap();
    let marked = read_records(&pc, &chats.session).await;
    assert_eq!(marked.outside_code, [code]);
    assert_eq!(marked.outside_commits, commits);
    (sent.read_outside, sent.outside_code) = (marked.read_outside, marked.outside_code);
    assert!(!marked.outside_read.is_empty());
    sent.outside_read = marked.outside_read;
    sent.outside_commits = marked.outside_commits;
    sent.outside_undecided = marked.outside_undecided;
    sent.outside_printed = marked.outside_printed;
    assert_eq!(sent.threads.len(), 2);
    assert!(sent.threads.iter().all(|thread| thread.cut_off));
    assert_eq!(sent.drafts.len(), 2);
    sent.base = Some("origin/main".into());
    // Windows puts such files into folders with pictures.
    let stray = format!("images/{}/Thumbs.db", chats.first.0);
    write(&pc_data, &stray, "not an image");

    let folder = devices.path("sent");
    records::pack(&sent, &pc_data, &folder).unwrap();
    let arrived = records::unpack(&folder).unwrap();
    assert_eq!(arrived, sent);
    let aside = devices.path("aside");
    let arrived = clear(&laptop, arrived).await.unwrap().unwrap();
    records::install_files(&folder, &arrived, &laptop_data, &aside, |_| Ok(())).unwrap();
    let image = format!("images/{}/{PICTURE}", chats.first.0);
    assert_eq!(read(&laptop_data, &image), "an image");
    let log = format!("terminals/{}.log", chats.terminal.0);
    assert_eq!(read(&laptop_data, &log), "PS> ls\r\n");

    let (_, landed) = devices
        .land(&devices.pc(), &devices.laptop(), from_pc())
        .await;
    let workdir = landed.folder.clone();
    let session = write_records(&laptop, &arrived, landed, &project, 5)
        .await
        .unwrap();
    assert_eq!(session.id, chats.session);
    assert_eq!(session.project_id, project);
    assert_eq!(session.title, "Fix the login");
    assert_eq!(session.workdir, workdir.to_str().unwrap());
    assert_eq!(session.place, SessionPlace::Here);
    assert!(session.pinned && session.pinned_position.is_some());
    let worktree = session.worktree.clone().unwrap();
    assert_eq!(
        (worktree.branch.as_str(), worktree.base.as_str()),
        ("main-from-pc", "origin/main")
    );
    assert_eq!(session.issue, Some(link(GithubKind::Issue, 7)));
    assert_eq!(session.pull, Some(link(GithubKind::Pull, 8)));
    assert_eq!(session.more_issues, [link(GithubKind::Issue, 9)]);

    let mut there = read_records(&laptop, &chats.session).await;
    assert_eq!(there.session, session);
    assert_eq!(there.threads, sent.threads);
    assert_eq!(there.terminals, sent.terminals);
    assert!(there.read_outside, "it read a stranger's text before");
    assert_eq!(there.outside_read, sent.outside_read);
    assert_eq!(there.outside_code, sent.outside_code);
    assert_eq!(there.outside_commits, commits);
    assert_eq!(there.outside_undecided, sent.outside_undecided);
    // Once it turned out to be the owner's, nothing of it is left to move on with the session.
    let id = chats.session.clone();
    let left = laptop.call(move |db| {
        outside::rule_out(db, &undecided)?;
        outside::stand_in(db, &undecided, "")?;
        Ok((outside::code_of(db, &id)?, outside::commits_in(db, &id)?))
    });
    assert_eq!(left.await.unwrap(), (Vec::new(), Vec::new()));
    assert_eq!(there.outside_printed, [printed]);
    for draft in &mut there.drafts {
        assert_eq!(draft.project_id, project);
        draft.project_id = pc_project.clone();
    }
    assert_eq!(there.drafts, sent.drafts);
    laptop
        .call(move |db| {
            let id = &chats.session;
            assert_eq!(sessions::place(db, id)?, Some((SessionPlace::Here, 5)));
            assert!(!sessions::reuses_branch(db, id)?);
            // What a restart carries on, and what Retry does.
            assert_eq!(threads::under_way(db)?, std::slice::from_ref(&chats.first));
            assert!(threads::resumable(db, &chats.failed)?);
            assert_eq!(drafts::list(db, &project)?.len(), 1);
            let shell = &terminals::all(db)?[0].shell;
            assert_ne!(shell, "pwsh.exe", "the shell is this device's own");
            Ok(())
        })
        .await
        .unwrap();
}

/// The go can be answered twice, and the session runs from the first time on.
#[tokio::test]
async fn a_second_write_keeps_what_was_added_since_the_first() {
    let devices = Devices::new();
    let (pc, pc_project) = devices.store("pc").await;
    let (laptop, project) = devices.store("laptop").await;
    let chats = full_session(&pc, &pc_project, &devices.path("pc")).await;
    let sent = read_records(&pc, &chats.session).await;
    let (_, landed) = devices
        .land(&devices.pc(), &devices.laptop(), from_pc())
        .await;

    // A write whose transaction never came to its end is as if it had not been.
    let (records, at, to) = (sent.clone(), same(&landed), project.clone());
    let left = laptop
        .call(move |db| {
            records::write(&db.transaction()?, &records, &at, &to, 5)?;
            Ok(sessions::list(db, None)?.len())
        })
        .await
        .unwrap();
    assert_eq!(left, 0);

    write_records(&laptop, &sent, same(&landed), &project, 5)
        .await
        .unwrap();
    let (id, first) = (chats.session.clone(), chats.first.clone());
    laptop
        .call(move |db| {
            save_items(
                db,
                &first,
                50,
                &[says("a", "Looking"), says("c", "Carried on")],
            )?;
            threads::create(db, &id, AgentKind::Claude)?;
            Ok(())
        })
        .await
        .unwrap();
    let before = read_records(&laptop, &chats.session).await;
    let session = write_records(&laptop, &sent, landed, &project, 5)
        .await
        .unwrap();
    assert_eq!(session, before.session);
    assert_eq!(read_records(&laptop, &chats.session).await, before);
}

#[tokio::test]
async fn records_replace_the_older_copy_on_the_way_back() {
    let devices = Devices::new();
    let (pc, pc_project) = devices.store("pc").await;
    let (laptop, laptop_project) = devices.store("laptop").await;
    let chats = full_session(&pc, &pc_project, &devices.path("pc")).await;
    let sent = read_records(&pc, &chats.session).await;
    let (work, landed) = devices
        .land(&devices.pc(), &devices.laptop(), from_pc())
        .await;
    let there = landed.folder.clone();
    write_records(&laptop, &sent, landed, &laptop_project, 1)
        .await
        .unwrap();

    // The PC's copy is locked, and a newer session takes the first place in the list.
    let (id, project) = (chats.session.clone(), pc_project.clone());
    let before = pc
        .call(move |db| {
            let moved = SessionPlace::Moved {
                device_id: DeviceId("ab12".into()),
                device: "Laptop".into(),
            };
            let session = sessions::set_place(db, &id, &moved, 1)?.unwrap();
            sessions::create(db, &project, None, Place::Folder { branch: None })?;
            assert!(drafts::list(db, &project)?.is_empty());
            Ok(session)
        })
        .await
        .unwrap();

    let (id, first) = (chats.session.clone(), chats.first.clone());
    laptop
        .call(move |db| {
            sessions::update(db, &id, Some("Login, again"), None, None)?;
            save_items(db, &first, 50, &[says("a", "Done"), says("c", "And more")])?;
            threads::set_status(db, &first, ThreadStatus::Idle)?;
            threads::create(db, &id, AgentKind::Claude)?;
            Ok(())
        })
        .await
        .unwrap();
    let back = read_records(&laptop, &chats.session).await;
    let place = LandingPlace::Back {
        folder: devices.pc(),
        last: work,
    };
    let (_, landed) = devices.land(&there, &devices.pc(), place).await;
    assert_eq!(landed.folder, devices.pc());
    let session = write_records(&pc, &back, landed, &pc_project, 2)
        .await
        .unwrap();
    assert_eq!(session.title, "Login, again");
    assert_eq!(session.place, SessionPlace::Here);
    assert_eq!(session.worktree, None);
    assert!(session.branch.is_some());
    assert_eq!(session.position, before.position);
    assert_eq!(session.pinned_position, before.pinned_position);

    let now = read_records(&pc, &chats.session).await;
    assert_eq!(now.threads, back.threads);
    assert_eq!(now.threads.len(), 3);
    let project = pc_project.clone();
    pc.call(move |db| {
        assert_eq!(sessions::list(db, None)?.len(), 2);
        assert_eq!(terminals::all(db)?.len(), 1);
        assert_eq!(drafts::list(db, &project)?.len(), 1);
        Ok(())
    })
    .await
    .unwrap();

    // What an older attempt still had to say comes too late.
    let (_, landed) = devices
        .land(&devices.pc(), &devices.laptop(), from_pc())
        .await;
    let err = write_records(&pc, &sent, landed, &pc_project, 1)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("newer copy"), "{err:#}");
    assert_eq!(read_records(&pc, &chats.session).await, now);
}

#[tokio::test]
async fn a_branch_keeps_whose_it_was() {
    let devices = Devices::new();
    let (pc, pc_project) = devices.store("pc").await;
    let (laptop, laptop_project) = devices.store("laptop").await;
    let folder = devices.path("pc/.feresa-worktrees/app/topic");
    let workdir = folder.to_str().unwrap().to_owned();
    git(
        &devices.pc(),
        &["worktree", "add", "-q", "-b", "topic", &workdir],
    );
    let project = pc_project.clone();
    let id = pc
        .call(move |db| {
            let place = Place::Worktree {
                workdir,
                branch: "topic".into(),
                base: "main".into(),
                made_branch: true,
            };
            Ok(sessions::create(db, &project, None, place)?.unwrap().id)
        })
        .await
        .unwrap();
    // The laptop has the branch already, so there it is the owner's to keep.
    git(&devices.laptop(), &["branch", "topic"]);
    let sent = read_records(&pc, &id).await;
    let topic = LandingPlace::New {
        branch: "topic".into(),
    };
    let (work, landed) = devices.land(&folder, &devices.laptop(), topic).await;
    assert_eq!(landed.branch, "topic");
    assert!(!landed.made_branch);
    let there = landed.folder.clone();
    write_records(&laptop, &sent, landed, &laptop_project, 1)
        .await
        .unwrap();
    let back = read_records(&laptop, &id).await;
    assert!(back.branch_reused);

    let place = LandingPlace::Back {
        folder: folder.clone(),
        last: work,
    };
    let (_, landed) = devices.land(&there, &devices.pc(), place).await;
    assert_eq!(landed.folder, folder);
    let session = write_records(&pc, &back, landed, &pc_project, 2)
        .await
        .unwrap();
    assert_eq!(session.worktree.unwrap().base, "main");
    let now = read_records(&pc, &id).await;
    assert!(!now.branch_reused, "here the session made it");
}

#[tokio::test]
async fn an_id_of_another_session_is_a_clash() {
    let devices = Devices::new();
    let (pc, project) = devices.store("pc").await;
    let chats = full_session(&pc, &project, &devices.path("pc")).await;
    let sent = read_records(&pc, &chats.session).await;
    let clash = async |records: &Records| clear(&pc, records.clone()).await.unwrap().err();
    assert_eq!(clash(&sent).await, None, "its own older copy is none");

    let mut another = sent.clone();
    let id = SessionId(ANOTHER.into());
    another.session.id = id.clone();
    for record in &mut another.threads {
        record.thread.session_id = id.clone();
    }
    another.terminals[0].session_id = id;
    let chat = clash(&another).await.unwrap();
    assert!(
        chat.contains("The chat \u{201C}Fix the login\u{201D}"),
        "{chat}"
    );
    // A chat of its own that goes on from the same conversation.
    another.threads.truncate(1);
    another.threads[0].thread.id = ThreadId(ANOTHER.into());
    for draft in &mut another.drafts {
        draft.thread_id = Some(ThreadId(ANOTHER.into()));
    }
    let conversation = clash(&another).await.unwrap();
    assert_eq!(
        conversation,
        "The conversation of \u{201C}Fix the login\u{201D} is already part of another session there."
    );
    another.threads[0].thread.agent_session_id = None;
    let terminal = clash(&another).await.unwrap();
    assert!(terminal.contains("The terminal"), "{terminal}");
    another.terminals.clear();
    let draft = clash(&another).await.unwrap();
    assert!(
        draft.contains("The issue draft \u{201C}Tick\u{201D}"),
        "{draft}"
    );
    another.drafts.clear();
    assert_eq!(clash(&another).await, None);
}

#[tokio::test]
async fn records_that_name_another_session_are_refused() {
    let devices = Devices::new();
    let (pc, pc_project) = devices.store("pc").await;
    let (laptop, project) = devices.store("laptop").await;
    let chats = full_session(&pc, &pc_project, &devices.path("pc")).await;
    let sent = read_records(&pc, &chats.session).await;
    let another = || SessionId(ANOTHER.into());
    let conversation = |records: &mut Records, id: &str| {
        records.threads[0].thread.agent_session_id = Some(id.into());
    };
    let picture = |records: &mut Records, id: &str| {
        let ItemBody::UserMessage { images, .. } = &mut records.threads[0].items[0].body else {
            panic!("the first message is the owner's");
        };
        images[0].id = id.into();
    };
    let base = |records: &mut Records, name: &str| records.base = Some(name.into());
    let changes: [&dyn Fn(&mut Records); 27] = [
        &|records| {
            records.threads[0].items[1].body = ItemBody::IssueDraft {
                draft_id: Some("d-aaaaaa".into()),
                title: "Another session's".into(),
                status: StepStatus::Done,
            };
        },
        &|records| base(records, "--fork-point"),
        &|records| base(records, "-x"),
        &|records| base(records, "main..other"),
        &|records| base(records, "main other"),
        &|records| base(records, "main@{1}"),
        &|records| base(records, ""),
        &|records| {
            records.session.worktree = Some(Worktree {
                branch: "topic".into(),
                base: "--fork-point".into(),
                made_by_feresa: true,
            });
        },
        &|records| records.session.branch = Some("--fork-point".into()),
        &|records| {
            let id = &mut records.terminals[0].id;
            *id = TerminalId(id.0.to_uppercase());
        },
        &|records| {
            let id = &mut records.threads[1].thread.id;
            *id = ThreadId(id.0.to_uppercase());
        },
        &|records| records.threads[1].thread.id = ThreadId("chat-1".into()),
        &|records| conversation(records, "memory"),
        &|records| conversation(records, "--dangerously-skip-permissions"),
        &|records| conversation(records, &C1.to_uppercase()),
        &|records| picture(records, "../../device.png"),
        &|records| picture(records, "pic.png"),
        &|records| picture(records, &PICTURE.replace(".png", ".exe")),
        &|records| picture(records, PICTURE.trim_end_matches(".png")),
        &|records| records.drafts[0].id = "d-ABCDEF".into(),
        &|records| {
            let id = SessionId("s/../../heads/main".into());
            records.session.id = id.clone();
            records.drafts.clear();
            for record in &mut records.threads {
                record.thread.session_id = id.clone();
            }
            records.terminals[0].session_id = id;
        },
        &|records| records.threads[1].thread.session_id = another(),
        &|records| records.terminals[0].session_id = another(),
        &|records| records.drafts[0].thread_id = Some(ThreadId(ANOTHER.into())),
        &|records| records.drafts[0].thread_id = None,
        &|records| records.threads[0].thread.id = ThreadId("../x".into()),
        &|records| records.terminals[0].id = TerminalId("../core".into()),
    ];
    let (_, landed) = devices
        .land(&devices.pc(), &devices.laptop(), from_pc())
        .await;
    let mut accepted = Vec::new();
    for (n, change) in changes.iter().enumerate() {
        let mut records = sent.clone();
        change(&mut records);
        let landed = same(&landed);
        let written = write_records(&laptop, &records, landed, &project, 1).await;
        let list = serde_json::to_vec(&records).unwrap();
        write(&devices.path("sent"), "records.json", list);
        if written.is_ok() || records::unpack(&devices.path("sent")).is_ok() {
            accepted.push(n);
        }
    }
    assert!(accepted.is_empty(), "accepted: {accepted:?}");
    let left = laptop
        .call(|db| Ok((sessions::list(db, None)?, terminals::all(db)?)))
        .await
        .unwrap();
    assert!(left.0.is_empty() && left.1.is_empty(), "{left:?}");

    let list = fs::File::create(devices.path("sent/records.json")).unwrap();
    list.set_len(1024 * MB).unwrap();
    let err = records::unpack(&devices.path("sent")).unwrap_err();
    assert!(format!("{err:#}").contains("too long"), "{err:#}");
}

/// Claude can have changed a draft that another chat made, whose card then stands here too.
#[tokio::test]
async fn a_card_of_another_sessions_draft_goes_without_the_draft() {
    let devices = Devices::new();
    let (pc, project) = devices.store("pc").await;
    let chats = full_session(&pc, &project, &devices.path("pc")).await;
    let own = read_records(&pc, &chats.session).await.drafts[0].id.clone();
    let card = |id: &str, draft: &str| {
        let body = ItemBody::IssueDraft {
            draft_id: Some(draft.into()),
            title: "Tick".into(),
            status: StepStatus::Done,
        };
        item(id, body)
    };
    let cards = [card("a", &own), card("b", "d-aaaaaa")];
    let first = chats.first.clone();
    pc.call(move |db| save_items(db, &first, 50, &cards))
        .await
        .unwrap();
    let sent = read_records(&pc, &chats.session).await;
    let drafts: Vec<_> = sent.threads[0]
        .items
        .iter()
        .map(|item| match &item.body {
            ItemBody::IssueDraft {
                draft_id, title, ..
            } => (draft_id.clone(), title.as_str()),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(drafts, [(Some(own), "Tick"), (None, "Tick")]);
    records::pack(&sent, &devices.path("pc"), &devices.path("sent")).unwrap();
}

#[tokio::test]
async fn images_behind_a_link_are_not_sent() {
    let devices = Devices::new();
    let data = devices.path("pc");
    let (pc, project) = devices.store("pc").await;
    let chats = full_session(&pc, &project, &data).await;
    let images = data.join("images").join(&chats.first.0);
    fs::rename(&images, devices.path("moved")).unwrap();
    junction(&images, &devices.path("moved"));
    let sent = read_records(&pc, &chats.session).await;
    records::pack(&sent, &data, &devices.path("sent")).unwrap();
    assert!(!read(&devices.path("sent"), "files.json").contains("images/"));
}

#[tokio::test]
async fn nothing_but_the_sessions_files_lands_in_the_data_folder() {
    let devices = Devices::new();
    let (pc, project) = devices.store("pc").await;
    let chats = full_session(&pc, &project, &devices.path("pc")).await;
    let sent = read_records(&pc, &chats.session).await;
    let folder = devices.path("sent");
    records::pack(&sent, &devices.path("pc"), &folder).unwrap();
    let sent = clear(&pc, sent).await.unwrap().unwrap();
    let (data_dir, aside) = (devices.path("data"), devices.path("aside"));
    write(&data_dir, "feresa.db", "the database");
    let before = snapshot(&data_dir);
    let list = read(&folder, "files.json");
    let image = format!("images/{}/{PICTURE}", chats.first.0);
    assert!(list.contains(&image));
    for path in [
        "feresa.db".to_owned(),
        "device.key".to_owned(),
        format!("images/{ANOTHER}/{PICTURE}"),
        format!("terminals/{ANOTHER}.log"),
        format!("terminals/{}.log", chats.terminal.0.to_uppercase()),
        format!("images/{}/deeper/{PICTURE}", chats.first.0),
        format!("images/{}/run.exe", chats.first.0),
    ] {
        write(&folder, "files.json", list.replace(&image, &path));
        let install = records::install_files(&folder, &sent, &data_dir, &aside, |_| Ok(()));
        let err = install.unwrap_err().to_string();
        assert!(err.contains("does not belong"), "{path}: {err}");
        assert_eq!(snapshot(&data_dir), before);
    }
}

#[tokio::test]
async fn status_reads_only_two_fields() {
    let home = SystemClaudeHome {
        exe: Some(common::fake_claude().to_path_buf()),
    };
    let status = home.status().await.unwrap();
    let kept = format!("{status:?}");
    assert!(!kept.contains("example.com"), "{kept}");
    let HomeStatus {
        signed_in,
        projects_dir,
        version,
    } = status;
    assert!(signed_in);
    assert!(projects_dir.is_absolute(), "{}", projects_dir.display());
    assert_eq!(version, "2.1.999");

    let gone = SystemClaudeHome {
        exe: Some(std::env::temp_dir().join("feresa-no-such-folder/claude.exe")),
    };
    assert!(gone.status().await.is_err());
    assert!(NoClaudeHome.status().await.is_err());
}
