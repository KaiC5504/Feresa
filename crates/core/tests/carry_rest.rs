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
use feresa_core::moves::records::{self, Records};
use feresa_core::moves::work::{self, Landed, Landing, LandingPlace, Work};
use feresa_core::moves::{FilesUndo, FilesUndone, conversations, ignored};
use feresa_core::store::sessions::Place;
use feresa_core::store::{Store, drafts, items, prefs, projects, sessions, terminals, threads};
use feresa_protocol::{
    AgentKind, DeviceId, DraftCreateParams, GithubKind, GithubLink, ImageRef, Item, ItemBody,
    ItemId, ProjectId, Session, SessionId, SessionPlace, TerminalId, ThreadId, ThreadMeta,
    ThreadStatus,
};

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
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Devices {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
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

    async fn pack_ignored(&self) {
        let found = ignored::pick(&self.pc()).await.unwrap();
        let left_out = ignored::pack(&self.pc(), &found, &self.path("sent")).unwrap();
        assert!(left_out.is_empty(), "{left_out:?}");
    }

    fn install_ignored(&self, folder: &Path) -> FilesUndo {
        ignored::install(&self.path("sent"), folder, &self.path("aside"), |_| Ok(())).unwrap()
    }

    fn install_conversations(&self, cwd: &Path, id: &str) -> anyhow::Result<FilesUndo> {
        conversations::install(
            &self.path("sent"),
            &self.path("projects"),
            cwd,
            &[id.to_owned()],
            &self.path("aside"),
            |_| Ok(()),
        )
    }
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
    let found = ignored::pick(&pc).await.unwrap();
    assert_eq!(found.files, picked(&[".env", "config/.env"]));
    assert!(found.left_out.is_empty(), "{found:?}");
    assert_eq!(found.folders, ["node_modules", "web/node_modules"]);

    devices.pack_ignored().await;
    let before = snapshot(&laptop);
    let undo = devices.install_ignored(&laptop);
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
    let left_out = ignored::pack(&pc, &found, &devices.path("sent")).unwrap();
    assert_eq!(left_out, named);
    for file in snapshot(&devices.path("sent")).into_values() {
        assert!(!String::from_utf8_lossy(&file).contains("secret"));
    }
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
    let junction = Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .args([pc.join("link-folder"), elsewhere.clone()])
        .output()
        .unwrap();
    assert!(junction.status.success());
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

const C1: &str = "3f1c2b7e-0000-4000-8000-000000000001";
const C2: &str = "3f1c2b7e-0000-4000-8000-000000000002";

#[test]
fn a_conversation_lands_under_the_new_folder_with_its_side_files() {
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
    let undo = devices.install_conversations(cwd, C1).unwrap();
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
    for id in ["", "..", "a/b", r"..\projects\b\x"] {
        assert_eq!(conversations::find(&projects, id), None, "{id}");
    }
}

#[test]
fn a_chat_without_a_conversation_is_no_error() {
    let devices = Devices::new();
    let (projects, sent) = (devices.path("projects"), devices.path("sent"));
    assert_eq!(conversations::find(&projects, C1), None);
    assert_eq!(conversations::find(&devices.path("nowhere"), C1), None);
    conversations::pack(&projects, &[C1.into()], &sent).unwrap();
    assert!(conversations::packed(&sent).unwrap().is_empty());
    let undo = devices
        .install_conversations(Path::new(r"C:\new"), C1)
        .unwrap();
    assert!(snapshot(&projects).is_empty());
    undo.undo().unwrap();
}

#[test]
fn only_the_sessions_own_conversations_land() {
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
        .unwrap_err();
    assert!(err.to_string().contains("does not belong"), "{err:#}");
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

    let conversation = devices.install_conversations(&laptop, C1).unwrap();
    let env = devices.install_ignored(&laptop);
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
    let undo = devices.install_ignored(&landed.folder);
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
    items::save(db, thread, seq, &serde_json::to_string(&meta)?, &rows, None)
}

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
                id: "pic.png".into(),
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
            };
            save_items(db, &first, 42, &[item("b", asked), says("a", "Looking")])?;
            prefs::set(db, &format!("remote.{}", first.0), &false)?;
            let failed = threads::create(db, &session, AgentKind::Claude)?
                .unwrap()
                .thread
                .id;
            threads::set_status(db, &failed, ThreadStatus::Failed)?;
            threads::set_resumable(db, &failed, true)?;
            let terminal = terminals::create(db, &session, "pwsh.exe")?.unwrap().id;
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
    let image = format!("images/{}/pic.png", chats.first.0);
    write(data_dir, &image, "an image");
    let log = format!("terminals/{}.log", chats.terminal.0);
    write(data_dir, &log, "PS> ls\r\n");
    chats
}

async fn read_records(store: &Store, session: &SessionId) -> Records {
    let session = session.clone();
    store
        .call(move |db| records::read(db, &session))
        .await
        .unwrap()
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
        .call(move |db| records::write(db, &records, &landed, &project, epoch))
        .await
}

#[tokio::test]
async fn records_round_trip() {
    let devices = Devices::new();
    let (pc_data, laptop_data) = (devices.path("pc"), devices.path("laptop"));
    let (pc, pc_project) = devices.store("pc").await;
    let (laptop, project) = devices.store("laptop").await;
    let chats = full_session(&pc, &pc_project, &pc_data).await;
    let mut sent = read_records(&pc, &chats.session).await;
    assert_eq!(sent.threads.len(), 2);
    assert!(sent.threads.iter().all(|thread| thread.cut_off));
    assert_eq!(sent.drafts.len(), 2);
    sent.base = Some("origin/main".into());

    let folder = devices.path("sent");
    records::pack(&sent, &pc_data, &folder).unwrap();
    let arrived = records::unpack(&folder).unwrap();
    assert_eq!(arrived, sent);
    let aside = devices.path("aside");
    records::install_files(&folder, &arrived, &laptop_data, &aside, |_| Ok(())).unwrap();
    let image = format!("images/{}/pic.png", chats.first.0);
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
    assert_eq!(session.title, "Login");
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
            let remote: Option<bool> = prefs::get(db, &format!("remote.{}", chats.first.0))?;
            assert_eq!(remote, Some(false));
            let shell = &terminals::all(db)?[0].shell;
            assert_ne!(shell, "pwsh.exe", "the shell is this device's own");
            Ok(())
        })
        .await
        .unwrap();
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
            prefs::remove(db, &format!("remote.{}", first.0))?;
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
    assert_eq!(now.threads[0].remote, None);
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
    let clash = async |records: &Records| {
        let records = records.clone();
        pc.call(move |db| records::clash(db, &records))
            .await
            .unwrap()
    };
    assert_eq!(clash(&sent).await, None, "its own older copy is none");

    let mut another = sent.clone();
    another.session.id = SessionId("another".into());
    let chat = clash(&another).await.unwrap();
    assert!(
        chat.contains("The chat \u{201C}Fix the login\u{201D}"),
        "{chat}"
    );
    another.threads.clear();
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
    let another = || SessionId("another".into());
    let changes: [&dyn Fn(&mut Records); 6] = [
        &|records| records.threads[1].thread.session_id = another(),
        &|records| records.terminals[0].session_id = another(),
        &|records| records.drafts[0].thread_id = Some(ThreadId("another".into())),
        &|records| records.drafts[0].thread_id = None,
        &|records| records.threads[0].thread.id = ThreadId("../x".into()),
        &|records| records.terminals[0].id = TerminalId("../core".into()),
    ];
    let (_, landed) = devices
        .land(&devices.pc(), &devices.laptop(), from_pc())
        .await;
    for change in changes {
        let mut records = sent.clone();
        change(&mut records);
        let landed = Landed {
            folder: landed.folder.clone(),
            branch: landed.branch.clone(),
            made_branch: landed.made_branch,
            undo: landed.undo.clone(),
        };
        let written = write_records(&laptop, &records, landed, &project, 1).await;
        assert!(written.is_err(), "{records:?}");
        let list = serde_json::to_vec(&records).unwrap();
        write(&devices.path("sent"), "records.json", list);
        assert!(records::unpack(&devices.path("sent")).is_err());
    }
    let left = laptop
        .call(|db| Ok((sessions::list(db, None)?, terminals::all(db)?)))
        .await
        .unwrap();
    assert!(left.0.is_empty() && left.1.is_empty(), "{left:?}");
}

#[tokio::test]
async fn nothing_but_the_sessions_files_lands_in_the_data_folder() {
    let devices = Devices::new();
    let (pc, project) = devices.store("pc").await;
    let chats = full_session(&pc, &project, &devices.path("pc")).await;
    let sent = read_records(&pc, &chats.session).await;
    let folder = devices.path("sent");
    records::pack(&sent, &devices.path("pc"), &folder).unwrap();
    let (data_dir, aside) = (devices.path("data"), devices.path("aside"));
    write(&data_dir, "feresa.db", "the database");
    let before = snapshot(&data_dir);
    let list = read(&folder, "files.json");
    let image = format!("images/{}/pic.png", chats.first.0);
    assert!(list.contains(&image));
    for path in [
        "feresa.db".to_owned(),
        "device.key".to_owned(),
        "images/another/pic.png".to_owned(),
        "terminals/another.log".to_owned(),
        format!("images/{}/deeper/pic.png", chats.first.0),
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
