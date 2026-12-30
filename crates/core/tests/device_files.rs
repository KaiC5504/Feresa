//! Files that git does not carry, sent to another of the owner's devices.

#![expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]

#[path = "common/pair.rs"]
mod pair;

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use feresa_core::CoreConfig;
use feresa_link::memory::Network;
use feresa_protocol::*;
use feresa_testing::until;

use pair::{Device, pair};

/// Held by each test that fills the recycle bin: Windows makes a drive's bin on its first use, and
/// two first uses at once can fail.
static RECYCLE_BIN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn git(folder: &Path, args: &[&str]) -> String {
    let settings = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
    let mut git = Command::new("git");
    let done = git.arg("-C").arg(folder).args(settings).args(args).output();
    let done = done.unwrap();
    assert!(done.status.success(), "{args:?}: {done:?}");
    String::from_utf8(done.stdout).unwrap().trim().to_owned()
}

type FreeSpace = fn(&Path) -> io::Result<u64>;

fn plenty(_: &Path) -> io::Result<u64> {
    Ok(1 << 40)
}

/// A PC and a laptop with a clone each of one project.
struct Two {
    pc: Device,
    laptop: Device,
    device_id: DeviceId,
    project_id: ProjectId,
    here: PathBuf,
    there: PathBuf,
    dir: feresa_testing::TempDir,
}

async fn two(free_space: FreeSpace) -> Two {
    let dir = feresa_testing::tempdir().unwrap();
    let [here, there] = ["pc", "laptop"].map(|it| dir.path().join(it).join("app"));
    std::fs::create_dir_all(&here).unwrap();
    write(&here, ".gitignore", ".env*\nout/\n*.key\nlocal/*.json\n");
    write(&here, "a.txt", "committed");
    git(&here, &["init", "-q", "-b", "main"]);
    git(&here, &["add", "-A"]);
    git(&here, &["commit", "-q", "-m", "first"]);
    let to = there.to_str().unwrap();
    git(&here, &["clone", "-q", ".", to]);

    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let setup = move |config: &mut CoreConfig| config.free_space = free_space;
    let mut laptop = Device::start_with(network, "Laptop", Arc::new(setup)).await;
    pair(&mut pc, &mut laptop).await;
    let project_id = add(&mut pc, &here).await;
    add(&mut laptop, &there).await;
    let device_id = pc.paired_with().await.id;
    Two {
        pc,
        laptop,
        device_id,
        project_id,
        here,
        there,
        dir,
    }
}

async fn add(device: &mut Device, folder: &Path) -> ProjectId {
    let params = ProjectAddParams {
        path: folder.to_str().unwrap().into(),
    };
    device.client.call::<ProjectAdd>(params).await.unwrap().id
}

fn write(folder: &Path, name: &str, text: &str) {
    let file = folder.join(name);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
}

fn read(folder: &Path, name: &str) -> String {
    std::fs::read_to_string(folder.join(name)).unwrap()
}

fn on_their_way(device: &Device) -> Vec<PathBuf> {
    match std::fs::read_dir(device.data_dir().join("incoming-files")) {
        Ok(inside) => inside.map(|it| it.unwrap().path()).collect(),
        Err(err) => {
            assert_eq!(err.kind(), io::ErrorKind::NotFound);
            Vec::new()
        }
    }
}

impl Two {
    async fn compare(&mut self) -> LocalFiles {
        self.compare_with(None).await
    }

    async fn compare_with(&mut self, pick: Option<&str>) -> LocalFiles {
        let params = DeviceLocalFilesParams {
            device_id: self.device_id.clone(),
            project_id: self.project_id.clone(),
            pick: pick.map(str::to_owned),
        };
        let client = &mut self.pc.client;
        client.call::<DeviceLocalFiles>(params).await.unwrap()
    }

    /// How `main` is on the PC and on the laptop.
    async fn branches(&mut self, update: bool) -> [DefaultBranchState; 2] {
        let params = DeviceDefaultBranchParams {
            device_id: self.device_id.clone(),
            project_id: self.project_id.clone(),
            update,
        };
        let client = &mut self.pc.client;
        let both = client.call::<DeviceDefaultBranch>(params).await.unwrap();
        [both.here.state, both.there.state]
    }

    async fn states(&mut self) -> Vec<(String, LocalFileState)> {
        let compared = self.compare().await;
        assert_eq!(compared.problem, None);
        let files = compared.files.into_iter();
        files.map(|it| (it.path, it.state)).collect()
    }

    async fn ask(&mut self, to: FilesGoTo, files: Vec<FileToSend>) -> Result<Empty, RpcError> {
        let params = DeviceSendFilesParams {
            device_id: self.device_id.clone(),
            to,
            files,
        };
        self.pc.client.call::<DeviceSendFiles>(params).await
    }

    async fn send_project(&mut self, folder: &Path) -> Result<Empty, RpcError> {
        let params = DeviceSendProjectParams {
            device_id: self.device_id.clone(),
            project_id: self.project_id.clone(),
            folder: folder.to_str().unwrap().into(),
        };
        self.pc.client.call::<DeviceSendProject>(params).await
    }

    async fn failed(&mut self) -> String {
        match self.over().await {
            FilesSentState::Failed { why } => why,
            other => panic!("{other:?}"),
        }
    }

    /// Neither device keeps a copy of what was on its way.
    fn nothing_is_left(&self) {
        self.nothing_is_left_here();
        assert_eq!(on_their_way(&self.laptop), Vec::<PathBuf>::new());
    }

    fn nothing_is_left_here(&self) {
        assert_eq!(on_their_way(&self.pc), Vec::<PathBuf>::new());
    }

    fn project(&self) -> FilesGoTo {
        FilesGoTo::Project {
            project_id: self.project_id.clone(),
        }
    }

    async fn over(&mut self) -> FilesSentState {
        let state = |devices: &Devices| devices.devices[0].files.clone().map(|it| it.state);
        let is_over = |devices: &Devices| {
            use FilesSentState::{Packing, Placing, Sending};
            !matches!(
                state(devices),
                None | Some(Packing | Sending { .. } | Placing)
            )
        };
        state(&self.pc.client.until(is_over).await).unwrap()
    }

    async fn send(&mut self, to: FilesGoTo, files: Vec<FileToSend>) -> (u32, Vec<String>) {
        self.ask(to, files).await.unwrap();
        self.done().await
    }

    /// How many are in place, and the notes.
    async fn done(&mut self) -> (u32, Vec<String>) {
        match self.over().await {
            FilesSentState::Done { placed, notes, .. } => (placed, notes),
            other => panic!("{other:?}"),
        }
    }

    /// Sends what differs, with leave to replace what was compared.
    async fn send_all(&mut self) -> (u32, Vec<String>) {
        let files = self.compare().await.files;
        let files = files.into_iter().map(|it| FileToSend {
            path: it.path,
            replaces: it.there,
        });
        let project = self.project();
        self.send(project, files.collect()).await
    }

    fn assert_nothing_waits(&self) {
        let kept = std::fs::read_dir(self.laptop.data_dir().join("incoming-files"));
        assert_eq!(kept.map_or(0, Iterator::count), 0);
    }
}

fn file(path: impl Into<String>) -> FileToSend {
    FileToSend {
        path: path.into(),
        replaces: None,
    }
}

/// Empties what came from `folder` out of the Recycle Bin, returning the names it held.
fn take_from_recycle_bin(folder: &Path) -> Vec<String> {
    let folder = dunce::canonicalize(folder).unwrap();
    let items: Vec<_> = trash::os_limited::list()
        .unwrap()
        .into_iter()
        .filter(|item| dunce::canonicalize(&item.original_parent).ok().as_ref() == Some(&folder))
        .collect();
    let names = items.iter();
    let names = names.map(|item| item.name.to_string_lossy().into_owned());
    let names = names.collect();
    trash::os_limited::purge_all(&items).unwrap();
    names
}

#[tokio::test]
async fn a_projects_local_files_are_brought_up_to_date() {
    use LocalFileState::{Both, Different, New, Newer, Older};
    let _bin = RECYCLE_BIN.lock().await;
    let mut two = two(plenty).await;
    let (here, there) = (two.here.clone(), two.there.clone());
    write(&here, ".env", "one");
    write(&here, "local/a.json", "{}");
    write(&here, "draft.txt", "not added yet");
    write(&here, "out/big", "made again");
    write(&here, "a.txt", "an edit git carries");
    write(&here, ".env.other", "of the PC");
    write(&there, ".env.other", "of the laptop");

    let compared = two.compare().await;
    let files: Vec<_> = compared.files.iter().collect();
    let files: Vec<_> = files.iter().map(|it| (&*it.path, it.state)).collect();
    let expected = [
        (".env", New),
        (".env.other", Different),
        ("draft.txt", New),
        ("local/a.json", New),
    ];
    assert_eq!(files, expected);
    assert_eq!(compared.folders, ["out"]);
    assert_eq!(compared.left_out, Vec::<String>::new());

    let project = two.project();
    let new = [".env", "draft.txt", "local/a.json"].map(file);
    assert_eq!(two.send(project, new.into()).await, (3, vec![]));
    assert_eq!(read(&there, ".env"), "one");
    assert_eq!(read(&there, "draft.txt"), "not added yet");
    assert_eq!(read(&there, "local/a.json"), "{}");
    assert_eq!(read(&there, "a.txt"), "committed");
    assert_eq!(read(&there, ".env.other"), "of the laptop");
    let time = |folder: &Path| folder.join(".env").metadata().unwrap().modified().unwrap();
    let apart = time(&here).duration_since(time(&there)).unwrap_or_default();
    assert!(apart.as_millis() <= 1, "{apart:?}");
    assert_eq!(two.states().await, [(".env.other".into(), Different)]);

    write(&here, ".env", "two, here");
    write(&there, "draft.txt", "went on there");
    write(&here, "local/a.json", "{here}");
    write(&there, "local/a.json", "{there}");
    let expected = [
        (".env".into(), Newer),
        (".env.other".into(), Different),
        ("draft.txt".into(), Older),
        ("local/a.json".into(), Both),
    ];
    assert_eq!(two.states().await, expected);
    // The laptop knows as well when the two last had the same.
    let on_pc = two.laptop.paired_with().await.id;
    let on_laptop = two
        .laptop
        .client
        .call::<ProjectList>(ProjectListParams {})
        .await;
    let params = DeviceLocalFilesParams {
        device_id: on_pc,
        project_id: on_laptop.unwrap()[0].id.clone(),
        pick: None,
    };
    let seen = two.laptop.client.call::<DeviceLocalFiles>(params).await;
    let seen = seen.unwrap().files.into_iter();
    let seen: Vec<_> = seen.map(|it| it.state).collect();
    assert_eq!(seen, [Older, Different, Newer, Both]);

    // Not even one that is older there is replaced without its hash.
    let project = two.project();
    let (placed, notes) = two.send(project, vec![file(".env")]).await;
    assert_eq!(placed, 0);
    assert_eq!(notes, ["Not put there: .env (changed there meanwhile)."]);
    assert_eq!(read(&there, ".env"), "one");

    let (placed, notes) = two.send_all().await;
    assert_eq!(placed, 4);
    assert_eq!(notes, ["The 4 old ones of Laptop are in its Recycle Bin."]);
    assert_eq!(read(&there, ".env"), "two, here");
    assert_eq!(read(&there, "local/a.json"), "{here}");
    let mut old = take_from_recycle_bin(&there);
    old.sort();
    assert_eq!(old, [".env", ".env.other", "draft.txt"]);
    assert_eq!(take_from_recycle_bin(&there.join("local")), ["a.json"]);
    assert_eq!(two.states().await, []);
    two.assert_nothing_waits();
}

#[tokio::test]
async fn a_file_that_changes_there_after_the_look_stays() {
    let mut two = two(plenty).await;
    let there = two.there.clone();
    write(&two.here, ".env", "here");
    write(&there, ".env", "there");
    let seen = two.compare().await.files.remove(0);
    write(&there, ".env", "changed since");
    let one = FileToSend {
        path: seen.path,
        replaces: seen.there,
    };
    let project = two.project();
    let (placed, notes) = two.send(project, vec![one]).await;
    assert_eq!(placed, 0);
    assert_eq!(notes, ["Not put there: .env (changed there meanwhile)."]);
    assert_eq!(read(&there, ".env"), "changed since");
}

#[tokio::test]
async fn any_file_goes_into_any_folder_beside_what_is_there() {
    let mut two = two(plenty).await;
    let from = two.dir.path().join("mine");
    let into = two.dir.path().join("Downloads");
    write(&from, "fonts.zip", "new");
    write(&from, "empty", "");
    write(&into, "fonts.zip", "old");
    let full = |name: &str| file(from.join(name).to_str().unwrap());
    let to = |folder: &Path| FilesGoTo::Folder {
        path: folder.to_str().unwrap().into(),
    };
    let files = vec![full("fonts.zip"), full("empty")];
    let (placed, notes) = two.send(to(&into), files).await;
    assert_eq!(placed, 2);
    let renamed = "fonts.zip is there as fonts (2).zip, as the name was taken.";
    assert_eq!(notes, [renamed]);
    assert_eq!(read(&into, "fonts.zip"), "old");
    assert_eq!(read(&into, "fonts (2).zip"), "new");
    assert_eq!(read(&into, "empty"), "");
    assert_eq!(two.pc.paired_with().await.files.unwrap().to, "Downloads");

    for (folder, why) in [
        (from.join("none"), "There is no folder"),
        (two.laptop.data_dir(), "Files cannot go into"),
    ] {
        two.ask(to(&folder), vec![full("empty")]).await.unwrap();
        match two.over().await {
            FilesSentState::Failed { why: said } => assert!(said.starts_with(why), "{said}"),
            other => panic!("{other:?}"),
        }
    }
    two.assert_nothing_waits();
}

#[tokio::test]
async fn what_never_leaves_is_refused_by_name() {
    let mut two = two(plenty).await;
    write(&two.here, "app.key", "secret");
    write(&two.here, ".env", "x");
    let project = two.project();
    let refused = two.ask(project, vec![file(".env"), file("app.key")]).await;
    let refused = refused.unwrap_err();
    assert_eq!(refused.code, ErrorCode::BadRequest);
    let why = "app.key is a key or certificate, which goes only once it is picked.";
    assert_eq!(refused.message, why);
    assert_eq!(two.pc.paired_with().await.files, None);
}

#[tokio::test]
async fn without_room_there_nothing_is_sent() {
    let mut two = two(|_| Ok(2)).await;
    write(&two.here, ".env", "three");
    let project = two.project();
    two.ask(project, vec![file(".env")]).await.unwrap();
    match two.over().await {
        FilesSentState::Failed { why } => assert!(why.contains("not enough room"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert!(!two.there.join(".env").exists());
}

static ASKED: AtomicBool = AtomicBool::new(false);
static GO_ON: AtomicBool = AtomicBool::new(false);

/// Keeps the batch waiting until the test lets it go on.
fn held(_: &Path) -> io::Result<u64> {
    ASKED.store(true, Ordering::SeqCst);
    feresa_testing::until_blocking("the test goes on", || GO_ON.load(Ordering::SeqCst));
    Ok(1 << 40)
}

#[tokio::test]
async fn a_batch_that_is_stopped_leaves_the_other_device_as_it_was() {
    let mut two = two(held).await;
    write(&two.here, ".env", "x");
    let project = two.project();
    two.ask(project.clone(), vec![file(".env")]).await.unwrap();
    until("the laptop looks", || ASKED.load(Ordering::SeqCst)).await;
    let second = two.ask(project.clone(), vec![file(".env")]).await;
    assert_eq!(second.unwrap_err().code, ErrorCode::Conflict);
    let params = DeviceStopFilesParams {
        device_id: two.device_id.clone(),
    };
    for _ in 0..2 {
        let stop = two.pc.client.call::<DeviceStopFiles>(params.clone()).await;
        stop.unwrap();
    }
    assert_eq!(two.over().await, FilesSentState::Stopped);
    GO_ON.store(true, Ordering::SeqCst);

    // The next one goes through, which it would not had the first one arrived.
    write(&two.here, ".env", "another");
    assert_eq!(two.send(project, vec![file(".env")]).await, (1, vec![]));
    let there = std::fs::read_to_string(two.there.join(".env")).unwrap();
    assert_eq!(there, "another");
}

/// Gives the PC another project, which the laptop does not have.
async fn only_here(two: &mut Two) -> PathBuf {
    let other = two.dir.path().join("other");
    write(&other, "b.txt", "b");
    write(&other, ".gitignore", ".env\n*.key\n");
    git(&other, &["init", "-q", "-b", "main"]);
    git(&other, &["add", "-A"]);
    git(&other, &["commit", "-q", "-m", "another beginning"]);
    two.project_id = add(&mut two.pc, &other).await;
    other
}

#[tokio::test]
async fn a_project_that_is_not_there_says_so_whatever_it_has_to_send() {
    let mut two = two(plenty).await;
    let other = only_here(&mut two).await;
    for file in [None, Some("app.key"), Some(".env")] {
        if let Some(name) = file {
            write(&other, name, "x");
        }
        let compared = two.compare().await;
        let missing = compared.missing_project.expect("it is not there");
        assert!(Path::new(&missing.folder).is_absolute(), "{missing:?}");
        assert_eq!((compared.problem, compared.files), (None, vec![]));
    }
}

#[tokio::test]
async fn a_key_goes_only_once_it_was_picked() {
    use LocalFileState::{New, Newer, NotCompared};
    let _bin = RECYCLE_BIN.lock().await;
    let mut two = two(plenty).await;
    write(&two.here, "app.key", "secret");
    write(&two.here, "other.key", "secret");
    let states = |compared: LocalFiles| {
        let files = compared.files.into_iter().map(|it| {
            assert_eq!(it.key.as_deref(), Some("a key or certificate"));
            (it.path, it.state)
        });
        files.collect::<Vec<_>>()
    };
    let is = |state| {
        [
            ("app.key".to_owned(), state),
            ("other.key".to_owned(), NotCompared),
        ]
    };
    assert_eq!(states(two.compare().await), is(NotCompared));
    let project = two.project();
    let refused = two.ask(project.clone(), vec![file("app.key")]).await;
    assert!(
        refused
            .unwrap_err()
            .message
            .contains("only once it is picked")
    );

    let picked = two.compare_with(Some("app.key")).await;
    assert_eq!(states(picked), is(New));
    let refused = two.ask(project.clone(), vec![file("other.key")]).await;
    assert!(
        refused
            .unwrap_err()
            .message
            .contains("only once it is picked")
    );
    let whole = two.here.join("app.key").to_str().unwrap().to_owned();
    let folder = FilesGoTo::Folder {
        path: two.there.to_str().unwrap().into(),
    };
    assert!(two.ask(folder, vec![file(whole)]).await.is_err());
    assert!(!two.there.join("app.key").exists());

    let sent = two.send(project, vec![file("app.key")]).await;
    assert_eq!(sent, (1, vec![]));
    assert_eq!(read(&two.there, "app.key"), "secret");
    let left = states(two.compare().await);
    assert_eq!(left, [("other.key".to_owned(), NotCompared)]);

    write(&two.here, "app.key", "a newer secret");
    let compared = two.compare().await;
    let replaces = compared.files[0].there.clone();
    assert!(replaces.is_some());
    assert_eq!(states(compared), is(Newer));
    let again = FileToSend {
        path: "app.key".into(),
        replaces,
    };
    let project = two.project();
    assert_eq!(two.send(project, vec![again]).await.0, 1);
    assert_eq!(read(&two.there, "app.key"), "a newer secret");
    assert_eq!(take_from_recycle_bin(&two.there), ["app.key"]);
}

#[tokio::test]
async fn what_is_only_there_is_named() {
    let mut two = two(plenty).await;
    write(&two.there, ".env", "theirs");
    write(&two.there, "app.key", "theirs");
    write(&two.there, "new.txt", "theirs");
    write(&two.there, "out/built.txt", "made again");
    write(&two.there, "inner/b.txt", "theirs");
    git(&two.there.join("inner"), &["init", "-q"]);
    write(&two.here, "new.txt", "mine");
    git(&two.here, &["add", "new.txt"]);
    let compared = two.compare().await;
    assert_eq!(compared.files, []);
    assert_eq!(compared.only_there, [".env", "app.key", "inner"]);
}

#[cfg(windows)]
#[tokio::test]
async fn a_file_that_cannot_be_read_is_not_taken_for_the_same() {
    use std::os::windows::fs::OpenOptionsExt;
    let mut two = two(plenty).await;
    for folder in [&two.here, &two.there] {
        write(folder, ".env", "same");
    }
    let mut open = std::fs::OpenOptions::new();
    let held = open.read(true).share_mode(0).open(two.here.join(".env"));
    let held = held.unwrap();
    let compared = two.compare().await;
    assert_eq!(compared.files, []);
    assert_eq!(compared.left_out, [".env (could not be read)"]);
    drop(held);
    assert_eq!(two.compare().await, LocalFiles::default());
}

#[tokio::test]
async fn main_is_compared_with_origins_on_both_and_brought_up_to_it() {
    use DefaultBranchState::{Behind, NoRemote, Same, Unchecked};
    let mut two = two(plenty).await;
    assert_eq!(two.branches(false).await, [NoRemote, Same]);

    let origin = two.dir.path().join("origin.git");
    let at = origin.to_str().unwrap();
    git(&two.here, &["clone", "-q", "--bare", ".", at]);
    git(&two.here, &["remote", "add", "origin", at]);
    git(&two.there, &["remote", "set-url", "origin", at]);
    for n in ["1", "2"] {
        write(&two.here, "a.txt", n);
        git(&two.here, &["commit", "-q", "-a", "-m", n]);
    }
    git(&two.here, &["push", "-q", "origin", "main"]);
    let behind = Behind {
        commits: 2,
        held: None,
    };
    assert_eq!(two.branches(false).await, [Same, behind.clone()]);
    assert_eq!(read(&two.there, "a.txt"), "committed");
    assert_eq!(two.branches(true).await, [Same, Same]);
    assert_eq!(read(&two.there, "a.txt"), "2");
    git(&two.here, &["reset", "-q", "--hard", "HEAD~2"]);
    assert_eq!(two.branches(false).await, [behind, Same]);
    assert_eq!(two.branches(true).await, [Same, Same]);

    std::fs::rename(&origin, two.dir.path().join("gone.git")).unwrap();
    let why = || "it could not reach origin".to_owned();
    let unchecked = [Unchecked { why: why() }, Unchecked { why: why() }];
    assert_eq!(two.branches(false).await, unchecked);
}

#[tokio::test]
async fn a_project_that_is_there_with_nothing_to_send_is_up_to_date() {
    let mut two = two(plenty).await;
    assert_eq!(two.compare().await, LocalFiles::default());
}

#[tokio::test]
async fn with_too_many_files_to_compare_it_still_says_whether_the_project_is_there() {
    let mut two = two(plenty).await;
    let too_many = |folder: &Path| {
        for n in 0..=2_000 {
            write(folder, &format!("{n}.log"), "");
        }
    };
    too_many(&two.here);
    let why = "Git leaves out 2001 files here, too many to compare. Send them with Other files.";
    assert_eq!(two.compare().await.problem.as_deref(), Some(why));
    let other = only_here(&mut two).await;
    too_many(&other);
    let compared = two.compare().await;
    assert_eq!((compared.problem, compared.files), (None, vec![]));
    assert!(compared.missing_project.is_some());
}

#[tokio::test]
async fn a_project_without_commits_says_so() {
    let mut two = two(plenty).await;
    let empty = two.dir.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    git(&empty, &["init", "-q", "-b", "main"]);
    two.project_id = add(&mut two.pc, &empty).await;
    let why = "This project has no commits yet. Make the first one, then send it.";
    assert_eq!(two.compare().await.problem.as_deref(), Some(why));
    let refused = two.send_project(&two.dir.path().join("new")).await;
    assert_eq!(refused.unwrap_err().message, why);
    assert_eq!(two.pc.paired_with().await.files, None);
}

#[tokio::test]
async fn the_branch_it_is_on_does_not_pass_for_the_default_one_of_origin() {
    let mut two = two(plenty).await;
    let other = only_here(&mut two).await;
    let address = "https://example.com/acme/other.git";
    git(&other, &["remote", "add", "origin", address]);
    git(&other, &["checkout", "-q", "-b", "topic"]);
    for branch in ["main", "topic"] {
        let pushed = format!("refs/remotes/origin/{branch}");
        git(&other, &["update-ref", &pushed, branch]);
    }
    let to = two.dir.path().join("new");
    two.send_project(&to).await.unwrap();
    assert_eq!(two.done().await, (1, vec![]));
    assert_eq!(git(&to, &["symbolic-ref", "--short", "HEAD"]), "topic");
    let known = git(
        &to,
        &["for-each-ref", "--format=%(refname)", "refs/remotes"],
    );
    assert_eq!(known, "refs/remotes/origin/main\nrefs/remotes/origin/topic");
}

#[tokio::test]
async fn a_project_goes_there_whole() {
    let mut two = two(plenty).await;
    let other = only_here(&mut two).await;
    let address = "https://me:token@example.com/acme/other.git";
    git(&other, &["remote", "add", "origin", address]);
    for args in [
        ["update-ref", "refs/remotes/origin/main", "HEAD"],
        [
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    ] {
        git(&other, &args);
    }
    git(&other, &["branch", "topic"]);
    write(&other, "b.txt", "not pushed");
    git(&other, &["commit", "-q", "-a", "-m", "second"]);
    write(&other, "b.txt", "not committed");
    write(&other, ".env", "x");
    write(&other, "app.key", "secret");

    let to = two.dir.path().join("laptop/new/other");
    two.send_project(&to).await.unwrap();
    let going = two.pc.paired_with().await.files.unwrap();
    assert_eq!((going.count, going.to.as_str()), (1, "other"));
    assert!(going.whole_project);
    assert_eq!(two.done().await, (1, vec![]));

    assert_eq!(read(&to, "b.txt"), "not pushed");
    assert!(!to.join(".env").exists() && !to.join("app.key").exists());
    for (args, said) in [
        (&["rev-list", "--count", "main"][..], "2"),
        (&["rev-list", "--count", "topic"], "1"),
        (&["symbolic-ref", "--short", "HEAD"], "main"),
        (
            &["remote", "get-url", "origin"],
            "https://example.com/acme/other.git",
        ),
        (&["rev-parse", "--abbrev-ref", "main@{u}"], "origin/main"),
        (&["status", "--porcelain"], ""),
    ] {
        assert_eq!(git(&to, args), said, "{args:?}");
    }
    let projects = two
        .laptop
        .client
        .call::<ProjectList>(ProjectListParams {})
        .await;
    let projects = projects.unwrap();
    let there = projects.iter().find(|it| Path::new(&it.path) == to);
    assert!(there.is_some_and(|it| it.is_git), "{projects:?}");

    let compared = two.compare().await;
    assert_eq!(compared.missing_project, None);
    assert_eq!(compared.left_out, Vec::<String>::new());
    let left = [
        (".env".into(), LocalFileState::New),
        ("app.key".into(), LocalFileState::NotCompared),
    ];
    assert_eq!(two.states().await, left);
    let again = two.dir.path().join("laptop/again");
    two.send_project(&again).await.unwrap();
    let why = two.failed().await;
    assert!(
        why.starts_with("Laptop has this project already, in "),
        "{why}"
    );
    assert!(!again.exists());
    two.nothing_is_left();
}

#[tokio::test]
async fn a_project_never_goes_into_a_folder_that_holds_something() {
    let mut two = two(plenty).await;
    only_here(&mut two).await;
    let taken = two.dir.path().join("taken");
    write(&taken, "mine.txt", "mine");
    two.send_project(&taken).await.unwrap();
    let why = two.failed().await;
    assert!(
        why.ends_with("on Laptop is already there and is not empty."),
        "{why}"
    );
    assert_eq!(std::fs::read_dir(&taken).unwrap().count(), 1);
    two.nothing_is_left();
}

#[tokio::test]
async fn a_project_that_cannot_be_set_up_leaves_nothing_there() {
    let mut two = two(plenty).await;
    let other = only_here(&mut two).await;
    // Windows takes no file of this name, which another system can have committed.
    let id = git(&other, &["rev-parse", "HEAD:b.txt"]);
    let listed = two.dir.path().join("listed");
    std::fs::write(&listed, format!("100644 blob {id}\ta:b\n")).unwrap();
    let mut mktree = Command::new("git");
    let listed = std::fs::File::open(listed).unwrap();
    let tree = mktree.arg("-C").arg(&other).arg("mktree").stdin(listed);
    let tree = String::from_utf8(tree.output().unwrap().stdout).unwrap();
    let commit = git(&other, &["commit-tree", tree.trim(), "-m", "named"]);
    git(&other, &["update-ref", "HEAD", &commit]);
    let to = two.dir.path().join("new/place/other");
    two.send_project(&to).await.unwrap();
    let why = "The project could not be set up on Laptop.";
    assert_eq!(two.failed().await, why);
    assert!(!two.dir.path().join("new").exists());
    let projects = two
        .laptop
        .client
        .call::<ProjectList>(ProjectListParams {})
        .await;
    assert_eq!(projects.unwrap().len(), 1);
    two.nothing_is_left();
}

static PROJECT_ASKED: AtomicBool = AtomicBool::new(false);
static PROJECT_GO_ON: AtomicBool = AtomicBool::new(false);

fn project_held(_: &Path) -> io::Result<u64> {
    PROJECT_ASKED.store(true, Ordering::SeqCst);
    feresa_testing::until_blocking("the test goes on", || PROJECT_GO_ON.load(Ordering::SeqCst));
    Ok(1 << 40)
}

#[tokio::test]
async fn a_project_can_be_stopped_on_its_way() {
    let mut two = two(project_held).await;
    only_here(&mut two).await;
    let to = two.dir.path().join("new");
    let params = DeviceStopFilesParams {
        device_id: two.device_id.clone(),
    };
    // While it is packed, or at the latest while the laptop looks for room.
    two.send_project(&to).await.unwrap();
    let second = two.send_project(&to).await;
    assert_eq!(second.unwrap_err().code, ErrorCode::Conflict);
    let stop = two.pc.client.call::<DeviceStopFiles>(params.clone()).await;
    stop.unwrap();
    assert_eq!(two.over().await, FilesSentState::Stopped);
    // And once it is packed.
    PROJECT_ASKED.store(false, Ordering::SeqCst);
    two.send_project(&to).await.unwrap();
    until("the laptop looks", || PROJECT_ASKED.load(Ordering::SeqCst)).await;
    let stop = two.pc.client.call::<DeviceStopFiles>(params).await;
    stop.unwrap();
    assert_eq!(two.over().await, FilesSentState::Stopped);
    assert!(!to.exists());
    two.nothing_is_left_here();

    PROJECT_GO_ON.store(true, Ordering::SeqCst);
    two.send_project(&to).await.unwrap();
    assert_eq!(two.done().await, (1, vec![]));
    assert_eq!(read(&to, "b.txt"), "b");
}

#[tokio::test]
async fn the_folders_of_the_other_device_can_be_looked_through() {
    let mut two = two(plenty).await;
    let path = two.there.parent().unwrap().to_str().unwrap().to_owned();
    let mut look = async |path: Option<String>| {
        let device_id = two.device_id.clone();
        let params = DeviceFoldersParams { device_id, path };
        two.pc.client.call::<DeviceFoldersGet>(params).await
    };
    let shown = look(Some(path.clone())).await.unwrap();
    assert_eq!((shown.path, shown.folders), (path, vec!["app".into()]));
    assert!(!shown.drives.is_empty());
    let none = look(Some("C:\\no such folder".into())).await;
    assert_eq!(none.unwrap_err().code, ErrorCode::BadRequest);
    assert!(!look(None).await.unwrap().path.is_empty());
}
