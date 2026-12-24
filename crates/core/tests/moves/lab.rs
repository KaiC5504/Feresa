//! Two paired devices with the fake claude, a project on one or both, and a session on the PC.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use feresa_agents::claude::folder_name;
use feresa_agents::host::LocalHost;
use feresa_agents::{AgentDriver, ClaudeDriver, Install, Running, ThreadStart, find_claude};
use feresa_core::claude_home::{ClaudeHome, HomeStatus, SystemClaudeHome};
use feresa_core::store::moves::{self, MoveRow, MoveState};
use feresa_core::store::{sessions, threads};
use feresa_link::PeerId;
use feresa_link::memory::Network;
use feresa_protocol::*;
use futures_util::future::BoxFuture;

use crate::common::fake_claude;
use crate::pair::{Device, Setup, pair};

/// A machine under load takes its time to start a Claude Code.
pub const TIMEOUT: Duration = Duration::from_secs(120);

/// Where every fake claude of this program keeps its conversations. Those of the two devices do
/// not meet, since each works in folders of its own.
pub fn conversations() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let dir = dunce::canonicalize(dir.keep()).unwrap();
        feresa_testing::delete_at_exit(dir.clone());
        // SAFETY: every test waits here before it starts a child.
        unsafe {
            std::env::set_var("FAKE_CLAUDE_PROJECTS_DIR", &dir);
            // A turn must outlast the check of a move on a machine under load.
            std::env::set_var("FAKE_CLAUDE_INTERVAL_MS", "250");
        }
        dir
    })
}

/// The Claude Code of one device, as the test would have it.
pub struct Home {
    real: SystemClaudeHome,
    change: Mutex<fn(&mut HomeStatus)>,
}

impl ClaudeHome for Home {
    fn status(&self) -> BoxFuture<'static, anyhow::Result<HomeStatus>> {
        let status = self.real.status();
        let change = *self.change.lock().unwrap();
        Box::pin(async move {
            let mut status = status.await?;
            change(&mut status);
            Ok(status)
        })
    }
}

/// The fake claude, which takes as long to start as the test says.
struct Slow {
    claude: ClaudeDriver,
    starting: Arc<Starting>,
}

/// How the agents of one device start.
#[derive(Default)]
pub struct Starting {
    /// How long it takes, or `NEVER`.
    pub after_ms: AtomicU64,
    pub count: AtomicUsize,
    /// The rules each was started with, in order.
    pub rules: Mutex<Vec<Option<String>>>,
}

pub const NEVER: u64 = u64::MAX;

impl AgentDriver for Slow {
    fn kind(&self) -> AgentKind {
        self.claude.kind()
    }

    fn start(&self, mut spec: ThreadStart, id: &str) -> BoxFuture<'static, io::Result<Running>> {
        // The program the core runs in here is this test, which is no MCP server.
        if let Some(mcp) = &mut spec.mcp {
            mcp.command = env!("CARGO_BIN_EXE_feresa-core").into();
        }
        self.starting.count.fetch_add(1, Ordering::SeqCst);
        self.starting.rules.lock().unwrap().push(spec.rules.clone());
        let after_ms = self.starting.after_ms.load(Ordering::SeqCst);
        let starting = self.claude.start(spec, id);
        Box::pin(async move {
            if after_ms == NEVER {
                return Err(io::Error::other("it does not start"));
            }
            feresa_testing::pause(
                Duration::from_millis(after_ms),
                "an agent that takes its time to start",
            )
            .await;
            starting.await
        })
    }

    fn install(&self) -> Option<&Install> {
        self.claude.install()
    }
}

/// What is free for the folders below each of these; everywhere else there is plenty.
static ROOM: Mutex<Vec<(PathBuf, u64)>> = Mutex::new(Vec::new());

fn room(folder: &Path) -> io::Result<u64> {
    let all = ROOM.lock().unwrap();
    let known = all.iter().rev().find(|(it, _)| folder.starts_with(it));
    Ok(known.map_or(u64::MAX, |(_, bytes)| *bytes))
}

pub struct Lab {
    pub root: PathBuf,
    pub network: Arc<Network>,
    pub pc: Device,
    pub laptop: Device,
    pub laptop_home: Arc<Home>,
    pub pc_agents: Arc<Starting>,
    pub laptop_agents: Arc<Starting>,
    /// Paired under these ids.
    pub pc_id: DeviceId,
    pub laptop_id: DeviceId,
    pub project: ProjectId,
    pub session: SessionId,
    pub thread: ThreadId,
    _dir: feresa_testing::TempDir,
}

/// How a lab begins.
#[derive(Clone, Copy)]
pub struct Begin {
    pub worktree: bool,
    /// The laptop has the project too.
    pub on_both: bool,
}

pub const WORKTREE: Begin = Begin {
    worktree: true,
    on_both: true,
};
pub const FOLDER: Begin = Begin {
    worktree: false,
    ..WORKTREE
};

impl Lab {
    pub async fn new(begin: Begin) -> Lab {
        let _ = tracing_subscriber::fmt()
            .with_test_writer()
            .with_ansi(false)
            .try_init();
        let fake = fake_claude();
        conversations();
        let dir = feresa_testing::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        make_project(&root.join("pc/app"));
        if begin.on_both {
            clone(&root, "pc/app", "laptop/app");
        }

        let network = Network::new();
        let install = find_claude(Some(fake)).await.unwrap();
        let home = || {
            let exe = Some(fake.to_owned());
            Arc::new(Home {
                real: SystemClaudeHome { exe },
                change: Mutex::new(|_| ()),
            })
        };
        let set_up = |home: Arc<Home>, agents: &Arc<Starting>| -> Setup {
            let (install, starting) = (install.clone(), agents.clone());
            Arc::new(move |config| {
                config.drivers.register(Arc::new(Slow {
                    claude: ClaudeDriver {
                        install: install.clone(),
                        host: LocalHost::new(None),
                    },
                    starting: starting.clone(),
                }));
                config.claude_home = home.clone();
                config.free_space = room;
                config.backup_dir = Some(config.data_dir.with_file_name("backups"));
            })
        };
        let laptop_home = home();
        let (pc_agents, laptop_agents) = (Arc::default(), Arc::default());
        let (at_pc, at_laptop) = (
            set_up(home(), &pc_agents),
            set_up(laptop_home.clone(), &laptop_agents),
        );
        let mut pc = Device::start_with(network.clone(), "PC", at_pc).await;
        let mut laptop = Device::start_with(network.clone(), "Laptop", at_laptop).await;
        pair(&mut pc, &mut laptop).await;
        let laptop_id = pc.paired_with().await.id;
        let pc_id = laptop.paired_with().await.id;

        let project = add_project(&mut pc, &root.join("pc/app")).await;
        if begin.on_both {
            add_project(&mut laptop, &root.join("laptop/app")).await;
        }
        let made = pc.client.call::<SessionCreate>(SessionCreateParams {
            project_id: project.clone(),
            title: Some("Fix the login".into()),
            worktree: begin.worktree,
            from: None,
            more_issues: Vec::new(),
        });
        let session = made.await.unwrap().id;
        let mut lab = Lab {
            root,
            network,
            pc,
            laptop,
            laptop_home,
            pc_agents,
            laptop_agents,
            pc_id,
            laptop_id,
            project,
            session,
            thread: ThreadId(String::new()),
            _dir: dir,
        };
        lab.thread = lab.new_chat().await;
        lab
    }

    pub async fn new_chat(&mut self) -> ThreadId {
        let made = self.pc.client.call::<ThreadCreate>(ThreadCreateParams {
            session_id: self.session.clone(),
            agent: AgentKind::Claude,
        });
        made.await.unwrap().id
    }

    pub fn peers(&self) -> (PeerId, PeerId) {
        let peer = |id: &DeviceId| id.0.parse().unwrap();
        (peer(&self.pc_id), peer(&self.laptop_id))
    }

    /// What is free on the drive of the laptop's data folder.
    pub fn set_laptops_room(&self, bytes: u64) {
        let folder = self.laptop.data_dir();
        let folder = folder.parent().unwrap().to_owned();
        ROOM.lock().unwrap().push((folder, bytes));
    }

    pub fn change_laptops_claude(&self, change: fn(&mut HomeStatus)) {
        *self.laptop_home.change.lock().unwrap() = change;
    }

    /// Both sides of a move there.
    pub fn there(&mut self) -> Way<'_> {
        Way {
            from: &mut self.pc,
            to: &mut self.laptop,
            session: self.session.clone(),
            device: self.laptop_id.clone(),
        }
    }

    pub fn back(&mut self) -> Way<'_> {
        Way {
            from: &mut self.laptop,
            to: &mut self.pc,
            session: self.session.clone(),
            device: self.pc_id.clone(),
        }
    }

    pub async fn session_at(&self, device: &Device) -> Option<Session> {
        let id = self.session.clone();
        let store = &device.core().store;
        store.call(move |db| sessions::get(db, &id)).await.unwrap()
    }

    /// Which of the two would let the session work, by what each has stored.
    pub async fn runs_on(&self) -> Vec<&'static str> {
        let mut at = Vec::new();
        for (name, device) in [("PC", &self.pc), ("Laptop", &self.laptop)] {
            let id = self.session.clone();
            let store = &device.core().store;
            let here = store.call(move |db| sessions::runs_here(db, &id));
            if here.await.unwrap() {
                at.push(name);
            }
        }
        at
    }

    pub async fn thread_at(&self, device: &Device, id: &ThreadId) -> Thread {
        let id = id.clone();
        let store = &device.core().store;
        let thread = store.call(move |db| threads::get(db, &id)).await;
        thread.unwrap().expect("the chat is there")
    }

    /// What the fake was told in the chat, from the conversation it keeps for that folder.
    pub async fn told(&self, device: &Device, chat: &ThreadId) -> Vec<String> {
        let session = self.session_at(device).await.unwrap();
        let conversation = self.thread_at(device, chat).await.agent_session_id;
        let conversation = conversation.expect("the chat has a conversation");
        let folder = folder_name(Path::new(&session.workdir));
        let file = conversations()
            .join(folder)
            .join(format!("{conversation}.jsonl"));
        let lines = std::fs::read_to_string(file).unwrap_or_default();
        let lines = lines
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap());
        lines
            .filter(|line| line["type"] == "user")
            .map(|line| match &line["message"]["content"] {
                serde_json::Value::String(text) => text.clone(),
                blocks => blocks[0]["text"].as_str().unwrap_or_default().to_owned(),
            })
            .collect()
    }
}

pub struct Way<'a> {
    pub from: &'a mut Device,
    pub to: &'a mut Device,
    session: SessionId,
    device: DeviceId,
}

impl Way<'_> {
    pub fn params(&self) -> SessionMoveParams {
        SessionMoveParams {
            session_id: self.session.clone(),
            device_id: self.device.clone(),
            thread_id: None,
            running: None,
            project_folder: None,
            continue_with: None,
        }
    }

    pub async fn check(&mut self, from_chat: Option<&ThreadId>) -> MoveCheck {
        let check = self
            .from
            .client
            .call::<SessionMoveCheck>(SessionMoveCheckParams {
                session_id: self.session.clone(),
                device_id: self.device.clone(),
                thread_id: from_chat.cloned(),
            });
        check.await.unwrap()
    }

    pub async fn start(&mut self, params: SessionMoveParams) -> Result<Move, RpcError> {
        self.from.client.call::<SessionMove>(params).await
    }

    /// Moves the session and waits until both sides say it is done.
    pub async fn go(&mut self, params: SessionMoveParams) -> Move {
        self.start(params).await.unwrap();
        let done = self.until(MovePhase::Done).await;
        let arrived = move_at(self.to, &self.session).await.unwrap();
        assert_eq!(arrived.phase, MovePhase::Done);
        done
    }

    pub async fn until(&mut self, phase: MovePhase) -> Move {
        self.until_phase(&format!("{phase:?}"), |now| *now == phase)
            .await
    }

    pub async fn until_failed(&mut self) -> (String, Move) {
        let failed = |now: &MovePhase| matches!(now, MovePhase::Failed { .. });
        let failed = self.until_phase("failed", failed).await;
        match failed.phase.clone() {
            MovePhase::Failed { why } => (why, failed),
            _ => unreachable!(),
        }
    }

    async fn until_phase(&mut self, what: &str, wanted: impl Fn(&MovePhase) -> bool) -> Move {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let now = move_at(self.from, &self.session).await;
            if let Some(now) = &now
                && wanted(&now.phase)
            {
                return now.clone();
            }
            let ended = matches!(
                now.as_ref().map(|it| &it.phase),
                Some(MovePhase::Done | MovePhase::Failed { .. } | MovePhase::Cancelled)
            );
            assert!(
                !ended && Instant::now() < deadline,
                "the move never was {what}: {now:?}"
            );
            feresa_testing::look_again().await;
        }
    }
}

/// What a device has of the session and around it, which a move that failed must not change.
pub async fn picture(lab: &Lab, device: &Device, name: &str) -> BTreeMap<String, String> {
    let mut all = files(lab, name);
    let root = lab.root.join(name);
    for args in [
        &["for-each-ref"][..],
        &["worktree", "list", "--porcelain"],
        &["config", "--local", "--list"],
        &["status", "--porcelain"],
    ] {
        all.insert(format!("git {args:?}"), git(&root.join("app"), args));
    }
    let ours = folder_name(&root);
    for folder in std::fs::read_dir(conversations()).unwrap() {
        let folder = folder.unwrap();
        if folder.file_name().to_string_lossy().starts_with(&ours) {
            note(conversations(), &folder.path(), &mut all);
        }
    }
    let rows = device.core().store.call(|db| {
        let mut rows = Vec::new();
        for table in ["projects", "sessions", "threads", "items", "terminals"] {
            let mut read = db.prepare(&format!("SELECT * FROM {table} ORDER BY 1, 2"))?;
            let columns = read.column_count();
            let found = read.query_map([], |row| {
                let values = (0..columns).map(|at| row.get_ref(at).map(|it| format!("{it:?}")));
                Ok(values.collect::<Result<Vec<_>, _>>()?.join(", "))
            })?;
            for (at, row) in found.enumerate() {
                rows.push((format!("{table} {at}"), row?));
            }
        }
        Ok(rows)
    });
    all.extend(rows.await.unwrap());
    all
}

pub fn files(lab: &Lab, name: &str) -> BTreeMap<String, String> {
    let mut all = BTreeMap::new();
    let root = lab.root.join(name);
    note(&root, &root, &mut all);
    all
}

fn note(root: &Path, folder: &Path, all: &mut BTreeMap<String, String>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path.strip_prefix(root).unwrap().display().to_string();
        if path.is_dir() {
            all.insert(name.clone(), "a folder".into());
            if !name.ends_with(".git") {
                note(root, &path, all);
            }
        } else {
            let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
            all.insert(name, text);
        }
    }
}

/// What the two pictures do not have in common.
pub fn changes(before: &BTreeMap<String, String>, now: &BTreeMap<String, String>) -> Vec<String> {
    let mut changes = Vec::new();
    for name in before.keys().chain(now.keys()) {
        if before.get(name) != now.get(name) && !changes.iter().any(|it: &String| it == name) {
            changes.push(name.clone());
        }
    }
    changes
}

/// Waits until nothing of a move is left in the data folder.
pub async fn until_clear(device: &Device) {
    let deadline = Instant::now() + TIMEOUT;
    let left = |folder: &str| match std::fs::read_dir(device.data_dir().join(folder)) {
        Ok(inside) => inside.count(),
        Err(_) => 0,
    };
    while left("incoming") + left("outgoing") > 0 {
        assert!(Instant::now() < deadline, "something is still staged");
        feresa_testing::look_again().await;
    }
}

/// Waits until the other device has answered for every move this one called off. Until then it is
/// told again and again, at growing intervals.
pub async fn until_told(device: &Device) {
    let deadline = Instant::now() + TIMEOUT;
    while rows(device)
        .await
        .iter()
        .any(|row| row.state == MoveState::Cancelled && row.plan["announced"] == true)
    {
        assert!(Instant::now() < deadline, "a cancelled move is still told");
        feresa_testing::look_again().await;
    }
}

/// Waits until the devices have nothing more to say to each other.
pub async fn until_quiet(network: &Network) {
    let deadline = Instant::now() + TIMEOUT;
    let mut opened = network.opened();
    loop {
        feresa_testing::pause(
            Duration::from_millis(300),
            "no new link in this time means it is quiet; it looks again otherwise",
        )
        .await;
        let now = network.opened();
        if now == opened {
            return;
        }
        assert!(Instant::now() < deadline, "the devices never fall silent");
        opened = now;
    }
}

/// The states of every move the device knows of, oldest first.
pub async fn states(device: &Device) -> Vec<MoveState> {
    rows(device)
        .await
        .into_iter()
        .map(|row| row.state)
        .collect()
}

async fn rows(device: &Device) -> Vec<MoveRow> {
    let read = device.core().store.call(|db| {
        let mut read = db.prepare("SELECT id FROM moves ORDER BY created_ms, rowid")?;
        let ids = read.query_map([], |row| row.get::<_, String>(0))?;
        let ids = ids.collect::<Result<Vec<_>, _>>()?;
        let rows = ids.into_iter().map(|id| moves::get(db, &MoveId(id)));
        let rows = rows.collect::<anyhow::Result<Vec<_>>>()?;
        Ok(rows.into_iter().flatten().collect())
    });
    read.await.unwrap()
}

pub async fn until_state(device: &Device, wanted: MoveState) {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let now = states(device).await;
        if now.last() == Some(&wanted) {
            return;
        }
        assert!(Instant::now() < deadline, "never {wanted:?}: {now:?}");
        feresa_testing::look_again().await;
    }
}

pub async fn move_at(device: &mut Device, session: &SessionId) -> Option<Move> {
    let all = device.client.call::<MoveList>(Empty {}).await.unwrap();
    all.into_iter().find(|it| it.session_id == *session)
}

pub async fn add_project(device: &mut Device, folder: &Path) -> ProjectId {
    let path = folder.to_str().unwrap().to_owned();
    let added = device.client.call::<ProjectAdd>(ProjectAddParams { path });
    added.await.unwrap().id
}

pub fn message(thread: &ThreadId, text: &str) -> ThreadSendParams {
    ThreadSendParams {
        thread_id: thread.clone(),
        text: text.into(),
        images: vec![],
        mentions: vec![],
        attachments: vec![],
    }
}

pub async fn send(device: &mut Device, thread: &ThreadId, text: &str) -> ItemId {
    let sent = device.client.call::<ThreadSend>(message(thread, text));
    sent.await.unwrap().item_id
}

pub async fn open(device: &mut Device, thread: &ThreadId) -> ThreadSnapshot {
    let opened = device.client.call::<ThreadOpen>(ThreadOpenParams {
        thread_id: thread.clone(),
        tail: None,
    });
    opened.await.unwrap()
}

/// What the device has stored of the chat, without loading it.
pub async fn stored(device: &Device, thread: &ThreadId) -> (ThreadStatus, Vec<Item>) {
    let id = thread.clone();
    let read = device.core().store.call(move |db| {
        let status = threads::get(db, &id)?.map(|it| it.status);
        Ok((status, feresa_core::store::items::load(db, &id)?.items))
    });
    let (status, items) = read.await.unwrap();
    (status.expect("the chat is there"), items)
}

/// Waits, without opening the chat, until what is stored of it is as wanted.
pub async fn stored_until(
    device: &Device,
    thread: &ThreadId,
    what: &str,
    wanted: impl Fn(ThreadStatus, &[Item]) -> bool,
) -> Vec<Item> {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let (status, items) = stored(device, thread).await;
        if wanted(status, &items) {
            return items;
        }
        assert!(Instant::now() < deadline, "{what}: {status:?} {items:#?}");
        feresa_testing::look_again().await;
    }
}

/// Sends the message and waits until it is answered.
pub async fn ask(device: &mut Device, thread: &ThreadId, text: &str) {
    let sent = send(device, thread, text).await;
    until_answered(device, thread, &sent).await;
}

pub async fn until_answered(device: &Device, thread: &ThreadId, message: &ItemId) {
    stored_until(device, thread, "it was not answered", |status, items| {
        let after = items.iter().skip_while(|item| item.id != *message);
        let answers = after.filter(|item| matches!(item.body, ItemBody::AssistantText { .. }));
        status == ThreadStatus::Idle && answers.count() > 0
    })
    .await;
}

pub fn messages(items: &[Item]) -> Vec<&str> {
    let text = |item| match item {
        &Item {
            body: ItemBody::UserMessage { ref text, .. },
            ..
        } => Some(text.as_str()),
        _ => None,
    };
    items.iter().filter_map(text).collect()
}

pub fn notices(items: &[Item]) -> Vec<&str> {
    let text = |item| match item {
        &Item {
            body: ItemBody::Notice { ref text, .. },
            ..
        } => Some(text.as_str()),
        _ => None,
    };
    items.iter().filter_map(text).collect()
}

pub fn git(folder: &Path, args: &[&str]) -> String {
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
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    // Its pipes would otherwise go to an agent that starts at the same moment, and stay open.
    let git = feresa_agents::spawn_alone_std(&mut command).unwrap();
    let output = git.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .trim_end()
        .to_owned()
}

/// The machine's own git settings must not decide a test.
fn settle(repo: &Path) {
    git(repo, &["config", "core.autocrlf", "false"]);
    git(repo, &["config", "core.excludesFile", ""]);
}

pub fn write(folder: &Path, path: &str, text: &str) {
    let file = folder.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

pub fn read(folder: &Path, path: &str) -> String {
    std::fs::read_to_string(folder.join(path)).unwrap_or_else(|err| panic!("{path}: {err}"))
}

pub fn make_project(folder: &Path) {
    std::fs::create_dir_all(folder).unwrap();
    git(folder, &["init", "-q", "--initial-branch=main"]);
    settle(folder);
    write(
        folder,
        ".gitignore",
        ".env\nnode_modules/\ntarget/\n*.pem\n",
    );
    write(folder, "login.txt", "first\n");
    git(folder, &["add", "-A"]);
    git(folder, &["commit", "-q", "-m", "first"]);
}

pub fn clone(root: &Path, from: &str, to: &str) {
    let (from, to) = (root.join(from), root.join(to));
    let (from, folder) = (from.to_str().unwrap(), to.to_str().unwrap());
    git(root, &["clone", "-q", from, folder]);
    git(&to, &["remote", "remove", "origin"]);
    settle(&to);
}
