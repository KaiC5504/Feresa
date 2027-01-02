//! A command of a session here that another of the owner's devices runs.

#![expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]

#[path = "common/pair.rs"]
mod pair;

use std::collections::HashMap;
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use feresa_agents::driver::{HookAnswer, HookAsk, HookPoint, Output};
use feresa_agents::{AgentDriver, Input, Running, ThreadStart};
use feresa_core::load::{LoadSource, Sample, Use, Working};
use feresa_core::moves::wire::{Answer, Ask};
use feresa_core::{CoreConfig, RunLimits, Stop};
use feresa_link::memory::Network;
use feresa_link::net::{Bind, IrohLinks};
use feresa_protocol::*;
use feresa_testing::{pause, until};
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::timeout;

use pair::{Client, Device, pair};

const GB: u64 = 1 << 30;

fn git(folder: &Path, args: &[&str]) -> String {
    let settings = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
    let done = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(settings)
        .args(args)
        .output()
        .unwrap();
    assert!(done.status.success(), "{args:?}: {done:?}");
    String::from_utf8(done.stdout).unwrap()
}

/// A repository with one commit of `a.txt` and `gone.txt`, which ignores `out` and `.env`.
fn project() -> (feresa_testing::TempDir, PathBuf) {
    let dir = feresa_testing::tempdir().unwrap();
    let repo = dir.path().join("my app");
    std::fs::create_dir_all(repo.join("sub")).unwrap();
    let write = |name: &str, text: &str| std::fs::write(repo.join(name), text).unwrap();
    write(".gitignore", "out/\n.env\nignored.key\n");
    write("a.txt", "committed\n");
    write("gone.txt", "x\n");
    write("sub/b.txt", "b\n");
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    (dir, repo)
}

struct Ran {
    out: String,
    err: String,
    ended: Result<i32, String>,
}

async fn run(client: &mut Client, folder: &Path, command: &str) -> Ran {
    run_on(client, "the laptop", folder, command).await
}

async fn run_on(client: &mut Client, device: &str, folder: &Path, command: &str) -> Ran {
    client.heard.clear();
    let params = DeviceRunParams {
        device: device.into(),
        folder: folder.to_str().unwrap().into(),
        command: command.into(),
        temp: None,
    };
    let ended = client.call::<DeviceRun>(params).await;
    let printed = |wanted: bool| {
        let mut bytes = Vec::new();
        for (event, data) in &client.heard {
            if event == OnDeviceRunOutput::NAME {
                let said: DeviceRunOutput = serde_json::from_value(data.clone()).unwrap();
                if said.err == wanted {
                    bytes.extend(STANDARD.decode(said.data).unwrap());
                }
            }
        }
        String::from_utf8(bytes).unwrap().replace('\r', "")
    };
    Ran {
        out: printed(false),
        err: printed(true),
        ended: ended.map(|it| it.code).map_err(|err| err.message),
    }
}

type Limits = fn(&mut RunLimits);

async fn two(free_space: fn(&Path) -> io::Result<u64>, limits: Limits) -> (Device, Device) {
    let network = Network::new();
    let mut pc = Device::start(network.clone(), "PC").await;
    let setup = move |config: &mut CoreConfig| {
        config.free_space = free_space;
        limits(&mut config.run_limits);
    };
    let mut laptop = Device::start_with(network, "Laptop", Arc::new(setup)).await;
    pair(&mut pc, &mut laptop).await;
    (pc, laptop)
}

fn plenty(_: &Path) -> io::Result<u64> {
    Ok(500 * GB)
}

/// What the laptop keeps for other devices.
fn kept(laptop: &Device) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(laptop.data_dir().join("runs")) else {
        return Vec::new();
    };
    let mut names: Vec<_> = entries
        .map(|it| it.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// The project's one folder there.
fn folder_there(laptop: &Device) -> PathBuf {
    let name = kept(laptop).into_iter().find(|it| !it.contains('.'));
    laptop.data_dir().join("runs").join(name.unwrap())
}

#[tokio::test]
async fn it_runs_on_the_files_as_they_are_now() {
    let (mut pc, laptop) = two(plenty, |_| ()).await;
    let (_dir, repo) = project();
    let write = |name: &str, text: &str| std::fs::write(repo.join(name), text).unwrap();
    write("a.txt", "changed\n");
    write("new.txt", "new\n");
    write(".env", "secret=1\n");
    write("signing.pem", "key\n");
    write("ignored.key", "key\n");
    std::fs::remove_file(repo.join("gone.txt")).unwrap();
    std::fs::create_dir(repo.join("out")).unwrap();
    write("out/built", "here\n");
    let before = git(&repo, &["status", "--porcelain"]);

    let command =
        "ls -A; cat a.txt new.txt .env; echo oops >&2; mkdir out; echo 1 > out/built; exit 3";
    let ran = run(&mut pc.client, &repo, command).await;
    assert_eq!(ran.ended, Ok(3), "{}", ran.err);
    assert_eq!(
        ran.out,
        ".env\n.git\n.gitignore\na.txt\nnew.txt\nsub\nchanged\nnew\nsecret=1\n"
    );
    assert!(ran.err.contains("oops\n"), "{}", ran.err);
    let left = "not sent: signing.pem (a key or sign-in file), ignored.key (a key or certificate)";
    assert!(ran.err.contains(left), "{}", ran.err);

    // Nothing of the owner's changed, and git has no name left of it.
    assert_eq!(git(&repo, &["status", "--porcelain"]), before);
    assert_eq!(std::fs::read(repo.join("out/built")).unwrap(), b"here\n");
    assert_eq!(git(&repo, &["for-each-ref", "refs/feresa"]), "");

    // The next one finds what the last one built, and an unchanged file is not written again.
    let there = folder_there(&laptop);
    let written = |name: &str| {
        std::fs::metadata(there.join(name))
            .unwrap()
            .modified()
            .unwrap()
    };
    let (a, new) = (written("a.txt"), written("new.txt"));
    write("a.txt", "again\n");
    let ran = run(
        &mut pc.client,
        &repo.join("sub"),
        "cat b.txt ../a.txt ../out/built",
    )
    .await;
    assert_eq!((ran.out.as_str(), ran.ended), ("b\nagain\n1\n", Ok(0)));
    assert_ne!(written("a.txt"), a);
    assert_eq!(written("new.txt"), new);

    // Also with nothing changed but an ignored file, which goes there as it went here.
    std::fs::remove_file(repo.join(".env")).unwrap();
    let ran = run(&mut pc.client, &repo, "cat a.txt; ls .env").await;
    assert_eq!((ran.out.as_str(), ran.ended), ("again\n", Ok(2)));

    // Every character arrives as it was typed.
    let command = r#"printf '%s|' '\\\\' "a  b" '$x' 'ä'; cmd //c "exit 7""#;
    let ran = run(&mut pc.client, &repo, command).await;
    assert_eq!((ran.out.as_str(), ran.ended), (r"\\\\|a  b|$x|ä|", Ok(7)));

    // Windows programs get its own temp folder, and `/tmp` is not that one, as others share it.
    let command = r#"cmd //c "echo %TMP%"; cygpath -w /tmp"#;
    let ran = run(&mut pc.client, &repo, command).await;
    let said: Vec<&str> = ran.out.lines().map(str::trim).collect();
    assert!(said[0].ends_with(".temp"), "{}", ran.out);
    assert!(!said[1].ends_with(".temp"), "{}", ran.out);
}

#[tokio::test]
async fn output_comes_while_it_runs_and_hanging_up_stops_it() {
    let (pc, laptop) = two(plenty, |_| ()).await;
    let (_dir, repo) = project();
    let mut window = pc.window().await;
    let command = "echo begun; while true; do date >> out.log; sleep 0.1; done";
    let running = run(&mut window, &repo, command);
    let _ = timeout(Duration::from_secs(1), running).await;
    until("the command runs", || {
        kept(&laptop).iter().any(|it| !it.contains('.'))
            && folder_there(&laptop).join("out.log").exists()
    })
    .await;
    drop(window);

    // Tidied once it has ended, and nothing writes any more.
    until("the command ends", || {
        !kept(&laptop).iter().any(|it| it.ends_with(".temp"))
    })
    .await;
    let log = folder_there(&laptop).join("out.log");
    let size = std::fs::metadata(&log).unwrap().len();
    feresa_testing::pause(
        Duration::from_millis(500),
        "the log may not grow in this time",
    )
    .await;
    assert_eq!(std::fs::metadata(&log).unwrap().len(), size);
}

#[tokio::test]
async fn only_what_changed_is_sent_again() {
    let (mut pc, laptop) = two(plenty, |_| ()).await;
    let (_dir, repo) = project();
    // Nothing in it repeats, so git cannot make it smaller.
    let mut seed = 1_u64;
    let noise: Vec<u8> = std::iter::repeat_with(|| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        (seed >> 56) as u8
    })
    .take(3 << 20)
    .collect();
    std::fs::write(repo.join("large.bin"), noise).unwrap();
    let ran = run(&mut pc.client, &repo, "true").await;
    assert!(ran.err.contains("sent 3.0 MB to Laptop"), "{}", ran.err);
    std::fs::write(repo.join("a.txt"), "changed\n").unwrap();
    let ran = run(&mut pc.client, &repo, "cat a.txt").await;
    assert!(ran.err.contains("sent 0.0 MB to Laptop"), "{}", ran.err);
    assert_eq!(ran.out, "changed\n");

    // The commit the laptop has is gone here, so all of it goes again.
    git(&repo, &["prune", "--expire=now"]);
    let ran = run(&mut pc.client, &repo, "cat a.txt").await;
    assert!(ran.err.contains("sent 3.0 MB to Laptop"), "{}", ran.err);
    assert_eq!((ran.out.as_str(), ran.ended), ("changed\n", Ok(0)));
    assert!(folder_there(&laptop).join("large.bin").exists());
}

/// The link inside the test hangs up in its own way, so this one is the real one.
#[tokio::test]
async fn it_runs_and_stops_over_the_real_link() {
    let links = || {
        Arc::new(IrohLinks {
            bind: Bind::Loopback,
        })
    };
    let mut pc = Device::start(links(), "PC").await;
    let mut laptop = Device::start(links(), "Laptop").await;
    pc.client.pairing_opened().await;
    let address = laptop.client.pairing_opened().await.addresses.remove(0);
    let address = DevicePairAddressParams { address };
    pc.client.call::<DevicePairAddress>(address).await.unwrap();
    for device in [&mut pc, &mut laptop] {
        device.client.until_confirm().await;
        device.client.confirm(true).await.unwrap();
    }
    pc.client.until_online(true).await;

    let (_dir, repo) = project();
    let command = "head -c 3000000 /dev/zero | tr '\\0' x; exit 4";
    let ran = run(&mut pc.client, &repo, command).await;
    assert_eq!(
        (ran.out.len(), ran.ended),
        (3_000_000, Ok(4)),
        "{}",
        ran.err
    );

    let mut window = pc.window().await;
    let running = tokio::spawn(async move { run(&mut window, &repo, "sleep 100").await });
    let runs = || kept(&laptop).iter().any(|it| it.ends_with(".temp"));
    until("the command runs", runs).await;
    running.abort();
    until("the command ends", || !runs()).await;
}

#[tokio::test]
async fn it_ends_when_the_other_device_stops() {
    let (mut pc, mut laptop) = two(plenty, |_| ()).await;
    let (_dir, repo) = project();
    let runs = laptop.data_dir().join("runs");
    let stopping = async {
        let begun = || {
            let entries = std::fs::read_dir(&runs).into_iter().flatten().flatten();
            entries
                .map(|it| it.path().join("begun"))
                .any(|it| it.exists())
        };
        until("the command runs", begun).await;
        laptop.stop(Stop::Quit).await;
    };
    let (ran, ()) = tokio::join!(
        run(&mut pc.client, &repo, "touch begun; sleep 100"),
        stopping
    );
    let why = ran.ended.unwrap_err();
    assert_eq!(why, "Laptop stopped answering, so the command was cut off.");
}

#[tokio::test]
async fn only_little_stays_there_and_not_for_long() {
    let (mut pc, laptop) = two(plenty, |limits| limits.kept = 200_000).await;
    let (_dir, repo) = project();
    let ran = run(
        &mut pc.client,
        &repo,
        "mkdir -p out; head -c 1000 /dev/zero > out/built",
    )
    .await;
    assert_eq!(ran.ended, Ok(0));
    until("it is tidied", || kept(&laptop).len() == 2).await;
    let ran = run(
        &mut pc.client,
        &repo,
        "head -c 300000 /dev/zero > out/built",
    )
    .await;
    assert_eq!(ran.ended, Ok(0), "{}", ran.err);
    until("what is over the limit goes", || kept(&laptop).is_empty()).await;

    let (mut pc, laptop) = two(plenty, |limits| {
        limits.kept_for = Duration::from_millis(500);
        limits.look_every = Duration::from_millis(100);
    })
    .await;
    // Longer than its files stay without a command.
    let ran = run(&mut pc.client, &repo, "sleep 1.5; cat a.txt").await;
    assert_eq!((ran.out.as_str(), ran.ended), ("committed\n", Ok(0)));
    until("what is not used goes", || kept(&laptop).is_empty()).await;
}

const AT_WORK: &str = "runs here";

/// Once the laptop has tidied up after the command before.
async fn set_folder(client: &mut Client, folder: &Path) -> Result<(), String> {
    let set = async {
        loop {
            let params = DeviceSetRunsFolderParams {
                folder: folder.display().to_string(),
            };
            match client.call::<DeviceSetRunsFolder>(params).await {
                Err(err) if err.message.contains(AT_WORK) => tokio::task::yield_now().await,
                other => return other.map(|_| ()).map_err(|err| err.message),
            }
        }
    };
    timeout(Duration::from_secs(60), set).await.unwrap()
}

#[tokio::test]
async fn commands_run_in_the_folder_the_owner_picks() {
    let often: Limits = |limits| limits.look_every = Duration::from_millis(100);
    let (mut pc, mut laptop) = two(plenty, often).await;
    let (_dir, repo) = project();
    assert_eq!(run(&mut pc.client, &repo, "true").await.ended, Ok(0));
    assert!(!kept(&laptop).is_empty());

    let refused = set_folder(&mut laptop.client, &repo).await;
    assert!(refused.unwrap_err().contains("project of its own"));

    let drive = feresa_testing::tempdir().unwrap();
    let mine = drive.path().join("mine.txt");
    std::fs::write(&mine, "").unwrap();
    let old = folder_there(&laptop);
    // Another program has a file of it open, as a scanner does.
    let open = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(old.join("a.txt"))
        .unwrap();
    let picked = set_folder(&mut laptop.client, drive.path()).await;
    picked.unwrap();
    assert!(old.exists());
    drop(open);
    let gone = || !laptop.data_dir().join("runs").exists();
    until("the old folder goes once it can", gone).await;

    let own = drive.path().join("feresa-runs");
    let theirs = own.join("theirs");
    std::fs::create_dir_all(&theirs).unwrap();
    let listed = laptop.client.call::<DeviceList>(Empty {}).await.unwrap();
    assert_eq!(listed.runs_folder, Some(own.display().to_string()));
    let mut window = pc.window().await;
    let there = repo.clone();
    let running = tokio::spawn(async move { run(&mut window, &there, "sleep 100").await });
    let begun = || std::fs::read_dir(&own).unwrap().count() > 1;
    until("the command is at work there", begun).await;
    let params = DeviceSetRunsFolderParams {
        folder: drive.path().display().to_string(),
    };
    let changed = laptop.client.call::<DeviceSetRunsFolder>(params).await;
    assert!(changed.unwrap_err().message.contains(AT_WORK));
    running.abort();

    // The folder itself is taken as it is, not one more made in it.
    let changed = set_folder(&mut laptop.client, &own).await;
    changed.unwrap();
    assert!(!own.join("feresa-runs").exists());
    let ran = run(&mut pc.client, &repo, "pwd -W").await;
    let at = ran.out.trim().replace('/', "\\");
    assert!(Path::new(&at).starts_with(&own), "{at}");
    assert!(
        mine.exists() && theirs.exists(),
        "only Feresa's own files go"
    );
}

#[tokio::test]
async fn a_disk_with_little_room_is_left_alone() {
    let (mut pc, laptop) = two(|_| Ok(8 * GB), |_| ()).await;
    let (_dir, repo) = project();
    let ran = run(&mut pc.client, &repo, "echo ran").await;
    let why = "Laptop has only 8 GB free, and a command from another device needs 12 GB there.";
    assert_eq!((ran.out.as_str(), ran.ended), ("", Err(why.into())));
    assert_eq!(
        kept(&laptop)
            .iter()
            .filter(|it| !it.ends_with(".used"))
            .count(),
        0
    );

    // Its own files from the last time count as free.
    static LEFT: AtomicU64 = AtomicU64::new(500 * GB);
    let (mut pc, laptop) = two(
        |_| Ok(LEFT.load(Ordering::SeqCst)),
        |limits| {
            limits.free_to_start = 6 * GB + 100_000;
            limits.look_every = Duration::from_secs(60 * 60);
        },
    )
    .await;
    let build = "mkdir out; head -c 200000 /dev/zero > out/built";
    let ran = run(&mut pc.client, &repo, build).await;
    assert_eq!(ran.ended, Ok(0));
    until("it is tidied", || kept(&laptop).len() == 2).await;
    LEFT.store(6 * GB, Ordering::SeqCst);
    let ran = run(&mut pc.client, &repo, "ls out").await;
    assert_eq!((ran.out.as_str(), ran.ended), ("built\n", Ok(0)));

    // What is kept goes once it leaves too little for the next command.
    static KEPT: AtomicU64 = AtomicU64::new(500 * GB);
    let (mut pc, laptop) = two(
        |_| Ok(KEPT.load(Ordering::SeqCst)),
        |limits| limits.look_every = Duration::from_millis(100),
    )
    .await;
    assert_eq!(run(&mut pc.client, &repo, "true").await.ended, Ok(0));
    until("it is tidied", || kept(&laptop).len() == 2).await;
    KEPT.store(8 * GB, Ordering::SeqCst);
    until("it goes", || kept(&laptop).is_empty()).await;

    // It fills while the command runs.
    static FREE: AtomicU64 = AtomicU64::new(500 * GB);
    let (mut pc, laptop) = two(
        |_| Ok(FREE.load(Ordering::SeqCst)),
        |limits| limits.look_every = Duration::from_millis(100),
    )
    .await;
    let filling = async {
        until("the command runs", || {
            kept(&laptop).iter().any(|it| it.ends_with(".temp"))
        })
        .await;
        // Another program has a file of it open, as a scanner does.
        let file = folder_there(&laptop).join("a.txt");
        let mut open = None;
        until("nothing else has it open", || {
            let mut alone = std::fs::OpenOptions::new();
            open = alone.read(true).share_mode(0).open(&file).ok();
            open.is_some()
        })
        .await;
        FREE.store(4 * GB, Ordering::SeqCst);
        open
    };
    let (ran, open) = tokio::join!(run(&mut pc.client, &repo, "sleep 100"), filling);
    let why =
        "Laptop ran low on disk space, so the command was stopped and its files there deleted.";
    assert_eq!(ran.ended, Err(why.into()));
    // Its temporary files go once Feresa has given up on the others.
    until("the first try is over", || {
        !kept(&laptop).iter().any(|it| it.ends_with(".temp"))
    })
    .await;
    assert!(folder_there(&laptop).exists());
    drop(open);
    until("its files go", || kept(&laptop).is_empty()).await;
}

#[tokio::test]
async fn what_cannot_run_there_says_why() {
    let (mut pc, mut laptop) = two(plenty, |_| ()).await;
    let (dir, repo) = project();
    let ran = run_on(&mut pc.client, "Mac", &repo, "ls").await;
    assert_eq!(
        ran.ended,
        Err("No device is called Mac. Paired: Laptop.".into())
    );
    let ran = run(&mut pc.client, dir.path(), "ls").await;
    let why = "Only a folder of a git repository can run elsewhere.";
    assert_eq!(ran.ended, Err(why.into()));
    laptop.stop(Stop::Quit).await;
    pc.client.until_online(false).await;
    let ran = run(&mut pc.client, &repo, "ls").await;
    assert_eq!(ran.ended, Err("Laptop is not online.".into()));
}

#[tokio::test]
async fn commands_of_one_project_take_turns() {
    let (mut pc, _laptop) = two(plenty, |_| ()).await;
    let (_dir, repo) = project();
    let mut other = pc.window().await;
    let command = "mkdir turn && sleep 1 && rmdir turn";
    let (one, two) = tokio::join!(
        run(&mut pc.client, &repo, command),
        run(&mut other, &repo, command)
    );
    assert_eq!((one.ended, two.ended), (Ok(0), Ok(0)));
    let waited = |ran: &str| ran.contains("waiting for another command on Laptop");
    assert!(
        waited(&one.err) != waited(&two.err),
        "{}{}",
        one.err,
        two.err
    );
}

#[tokio::test]
async fn each_worktree_finds_what_it_built_and_waits_for_no_other() {
    let (mut pc, mut laptop) = two(plenty, |_| ()).await;
    let (dir, repo) = project();
    let other = dir.path().join("other tree");
    let path = other.to_str().unwrap();
    git(&repo, &["worktree", "add", "-q", "-b", "other", path]);
    std::fs::write(other.join("a.txt"), "other\n").unwrap();

    let mut window = pc.window().await;
    let there = repo.clone();
    let command = "mkdir -p out; echo mine > out/built; until [ -e ../go ]; do sleep 0.1; done";
    let first = tokio::spawn(async move { run(&mut window, &there, command).await });
    until("the first is at work", || {
        kept(&laptop).iter().any(|it| it.ends_with(".temp"))
    })
    .await;
    let build = "cat a.txt; mkdir out && echo theirs > out/built";
    let ran = run(&mut pc.client, &other, build).await;
    assert_eq!((ran.out.as_str(), ran.ended), ("other\n", Ok(0)));
    assert!(!ran.err.contains("waiting"), "{}", ran.err);
    std::fs::write(laptop.data_dir().join("runs").join("go"), "").unwrap();
    assert_eq!(first.await.unwrap().ended, Ok(0));

    for (folder, built) in [(&repo, "committed\nmine\n"), (&other, "other\ntheirs\n")] {
        let ran = run(&mut pc.client, folder, "cat a.txt out/built").await;
        assert_eq!((ran.out.as_str(), ran.ended), (built, Ok(0)));
    }
    let folders = |of: &Device| kept(of).iter().filter(|it| !it.contains('.')).count();
    assert_eq!(folders(&laptop), 2 + 1, "one each, and `go`");

    let tree = |nth: u8| {
        let tree = dir.path().join(format!("tree {nth}"));
        let path = tree.to_str().unwrap();
        git(&repo, &["worktree", "add", "-q", "--detach", path]);
        tree
    };
    // Answered only once the laptop has tidied up, which notes the time of use.
    let refused = set_folder(&mut laptop.client, &dir.path().join("none")).await;
    assert!(refused.unwrap_err().contains("Pick a folder"));
    // A folder left alone goes to the next worktree, with what was built in it.
    let used = kept(&laptop)
        .into_iter()
        .map(|it| laptop.data_dir().join("runs").join(it))
        .find(|it| std::fs::read(it.join("out/built")).is_ok_and(|it| it == b"mine\n"))
        .expect("the first worktree's folder")
        .with_extension("used");
    let long_ago = std::time::SystemTime::now() - Duration::from_secs(60 * 60);
    let used = std::fs::OpenOptions::new().write(true).open(used).unwrap();
    used.set_modified(long_ago).unwrap();
    drop(used);
    let look = "ls out 2>/dev/null; cat a.txt";
    let third = tree(3);
    let ran = run(&mut pc.client, &third, look).await;
    assert_eq!(ran.out, "built\ncommitted\n");
    assert_eq!(folders(&laptop), 2 + 1);

    // One more than there can be takes over the one unused longest.
    for (nth, found) in [(4, ""), (5, ""), (6, "built\n")] {
        let ran = run(&mut pc.client, &tree(nth), look).await;
        assert_eq!(ran.out, format!("{found}committed\n"), "tree {nth}");
    }
    assert_eq!(folders(&laptop), 4 + 1);
    let ran = run(&mut pc.client, &third, "cat out/built").await;
    assert_eq!(ran.out, "mine\n", "the one used after it is still its own");
}

/// Plays how busy a device is, in percent of its CPU.
struct Busy(u8);

impl LoadSource for Busy {
    fn read(&self, _: bool) -> io::Result<Sample> {
        Ok(Sample {
            cpu: self.0,
            threads: 8,
            ram_used: GB,
            ram_total: 16 * GB,
            drives: None,
        })
    }

    fn uses(&self, _: &[Working]) -> io::Result<HashMap<ThreadId, Use>> {
        Ok(HashMap::new())
    }
}

#[tokio::test]
async fn a_device_says_whether_it_has_room() {
    let room = async |cpu: u8, free_space: fn(&Path) -> io::Result<u64>| {
        let network = Network::new();
        let mut pc = Device::start(network.clone(), "PC").await;
        let setup = move |config: &mut CoreConfig| {
            config.free_space = free_space;
            config.load_source = Some(Arc::new(Busy(cpu)));
        };
        let mut laptop = Device::start_with(network, "Laptop", Arc::new(setup)).await;
        pair(&mut pc, &mut laptop).await;
        let id = pc.paired_with().await.id;
        match pc.core().devices.ask(&id, Ask::Room).await.unwrap() {
            Answer::Room { spare } => spare,
            other => panic!("{other:?}"),
        }
    };
    assert!(room(10, plenty).await);
    assert!(!room(90, plenty).await);
    assert!(!room(10, |_| Ok(8 * GB)).await);
}

#[tokio::test]
async fn it_ends_when_the_asking_device_stops() {
    let (mut pc, laptop) = two(plenty, |_| ()).await;
    let (_dir, repo) = project();
    let mut window = pc.window().await;
    let running = tokio::spawn(async move { run(&mut window, &repo, "sleep 100").await });
    let runs = || kept(&laptop).iter().any(|it| it.ends_with(".temp"));
    until("the command runs", runs).await;
    timeout(Duration::from_secs(20), pc.stop(Stop::Handover))
        .await
        .expect("the core stops at once");
    until("the command ends", || !runs()).await;
    running.abort();
}

/// As a session's Claude runs it.
#[tokio::test]
async fn the_command_line_prints_and_ends_as_the_command_does() {
    let (pc, _laptop) = two(plenty, |_| ()).await;
    let (_dir, repo) = project();
    let run = move |data_dir: PathBuf, words: &'static [&'static str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_feresa-core"));
        command.args(["on", "laptop", "--data-dir"]).arg(data_dir);
        command.arg("--").args(words).current_dir(repo.join("sub"));
        tokio::task::spawn_blocking(move || command.output().unwrap())
    };
    let done = run(pc.data_dir(), &["printf", "%s|", "a b", "$HOME"])
        .await
        .unwrap();
    assert_eq!(String::from_utf8(done.stdout).unwrap(), "a b|$HOME|");
    assert_eq!(done.status.code(), Some(0));
}

/// Counts how often it is read.
struct Counted(Arc<AtomicU64>);

impl LoadSource for Counted {
    fn read(&self, drives: bool) -> io::Result<Sample> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Busy(40).read(drives)
    }

    fn uses(&self, chats: &[Working]) -> io::Result<HashMap<ThreadId, Use>> {
        Busy(40).uses(chats)
    }
}

/// The PC, the laptop, how often the laptop's load was read, and the network between them.
async fn watched(shown_for: Duration) -> (Device, Device, Arc<AtomicU64>, Arc<Network>) {
    let network = Network::new();
    let setup = move |config: &mut CoreConfig| config.run_limits.shown_for = shown_for;
    let mut pc = Device::start_with(network.clone(), "PC", Arc::new(setup)).await;
    let reads = Arc::new(AtomicU64::new(0));
    let counted = reads.clone();
    let setup = move |config: &mut CoreConfig| {
        config.free_space = plenty;
        config.load_source = Some(Arc::new(Counted(counted.clone())));
        config.policy.load_every = Duration::from_millis(20);
    };
    let mut laptop = Device::start_with(network.clone(), "Laptop", Arc::new(setup)).await;
    pair(&mut pc, &mut laptop).await;
    for client in [&mut pc.client, &mut laptop.client] {
        let watch = DeviceTasksWatchParams { on: true };
        let none = client.call::<DeviceTasksWatch>(watch).await.unwrap();
        assert_eq!(none, DeviceTasks::default());
    }
    (pc, laptop, reads, network)
}

async fn tasks(client: &mut Client, wanted: impl Fn(&DeviceTasks) -> bool) -> DeviceTasks {
    client.until_event::<OnDeviceTasks>(wanted).await
}

fn only(tasks: &DeviceTasks) -> Option<&DeviceTask> {
    tasks.devices.first()?.tasks.first()
}

/// All Git Bashes share the first one's `/tmp`, so one can miss it once another test's folder is gone.
fn printed(task: &DeviceTask) -> Vec<&str> {
    let of_bash = |it: &&str| it.starts_with("bash.exe: warning: could not find /tmp");
    let lines = task.lines.iter().map(String::as_str);
    lines.filter(|it| !of_bash(it)).collect()
}

/// Runs the command in a window of its own, as a session's Claude does.
async fn in_background(
    pc: &Device,
    repo: &Path,
    command: &'static str,
    temp: Option<String>,
) -> tokio::task::JoinHandle<Result<DeviceRunEnded, RpcError>> {
    let mut window = pc.window().await;
    let params = DeviceRunParams {
        device: "Laptop".into(),
        folder: repo.to_str().unwrap().into(),
        command: command.into(),
        temp,
    };
    tokio::spawn(async move { window.call::<DeviceRun>(params).await })
}

#[tokio::test]
async fn a_window_sees_a_command_until_some_time_after_it_ended() {
    let (mut pc, mut laptop, reads, _network) = watched(Duration::from_secs(2)).await;
    let (_dir, repo) = project();
    let command =
        "echo running 3 tests; echo 'test a ... ok'; until [ -e ../go ]; do sleep 0.1; done";
    let running = in_background(&pc, &repo, command, None).await;

    let is_busy = |it: &DeviceTasks| {
        it.devices.first().is_some_and(|it| it.load.is_some())
            && only(it).is_some_and(|it| printed(it).len() == 2)
    };
    let seen = tasks(&mut pc.client, is_busy).await;
    assert_eq!(seen.devices[0].name, "Laptop");
    assert_eq!(seen.devices[0].load.as_ref().unwrap().cpu, 40);
    let task = only(&seen).unwrap();
    assert_eq!(
        (task.command.as_str(), &task.state),
        (command, &DeviceTaskState::Running)
    );
    assert_eq!(printed(task), ["running 3 tests", "test a ... ok"]);
    assert_eq!(task.progress.map(|it| (it.done, it.total)), Some((1, 3)));
    assert!(seen.helping.is_empty());
    let there = tasks(&mut laptop.client, |it| !it.helping.is_empty()).await;
    for device in [&mut pc, &mut laptop] {
        let work = device.client.call::<CoreAtWork>(Empty {}).await.unwrap();
        assert_eq!(work.commands, 1);
    }
    assert_eq!(
        (there.helping, there.devices),
        (vec!["PC".to_owned()], vec![])
    );

    std::fs::write(laptop.data_dir().join("runs").join("go"), "").unwrap();
    assert_eq!(running.await.unwrap().unwrap().code, 0);
    let ended = |it: &DeviceTasks| only(it).is_some_and(|it| it.ended_ms.is_some());
    let seen = tasks(&mut pc.client, ended).await;
    assert_eq!(only(&seen).unwrap().state, DeviceTaskState::Done);
    assert_eq!(seen.devices[0].load, None);
    tasks(&mut pc.client, |it| it.devices.is_empty()).await;
    tasks(&mut laptop.client, |it| it.helping.is_empty()).await;

    let before = reads.load(Ordering::SeqCst);
    let why = "nothing may be read; the one that had begun is let through";
    pause(Duration::from_millis(500), why).await;
    let after = reads.load(Ordering::SeqCst);
    assert!(after <= before + 1, "read {} times more", after - before);
}

#[tokio::test]
async fn the_owner_stops_a_command_from_a_window() {
    let (mut pc, laptop, _reads, _network) = watched(Duration::from_secs(600)).await;
    let (_dir, repo) = project();
    let running = in_background(&pc, &repo, "echo begun; sleep 1000", None).await;
    let begun = |it: &DeviceTasks| only(it).is_some_and(|it| printed(it) == ["begun"]);
    let task_id = only(&tasks(&mut pc.client, begun).await)
        .unwrap()
        .id
        .clone();
    let stop = DeviceTaskStopParams { task_id };
    pc.client
        .call::<DeviceTaskStop>(stop.clone())
        .await
        .unwrap();
    let why = running.await.unwrap().unwrap_err().message;
    assert!(
        why.starts_with("The owner stopped this command in Feresa."),
        "{why}"
    );
    let ended = |it: &DeviceTasks| only(it).is_some_and(|it| it.ended_ms.is_some());
    let seen = tasks(&mut pc.client, ended).await;
    assert_eq!(only(&seen).unwrap().state, DeviceTaskState::Stopped);
    assert!(!why.contains("may still run"), "{why}");
    until("the command ends there", || {
        !kept(&laptop).iter().any(|it| it.ends_with(".temp"))
    })
    .await;
    let again = pc.client.call::<DeviceTaskStop>(stop).await.unwrap_err();
    assert_eq!(again.code, ErrorCode::Conflict);
}

#[tokio::test]
async fn a_command_waits_for_the_one_before_and_ends_with_the_window_that_sent_it() {
    let (mut pc, _laptop, _reads, _network) = watched(Duration::from_secs(600)).await;
    let (_dir, repo) = project();
    let first = in_background(&pc, &repo, "echo begun; sleep 1000", None).await;
    let begun = |it: &DeviceTasks| only(it).is_some_and(|it| printed(it) == ["begun"]);
    tasks(&mut pc.client, begun).await;
    let second = in_background(&pc, &repo, "echo after", None).await;
    let states = |it: &DeviceTasks| -> Vec<DeviceTaskState> {
        let tasks = it.devices.iter().flat_map(|it| &it.tasks);
        tasks.map(|it| it.state.clone()).collect()
    };
    let waits = [DeviceTaskState::Running, DeviceTaskState::Waiting];
    tasks(&mut pc.client, |it| states(it) == waits).await;

    first.abort();
    assert_eq!(second.await.unwrap().unwrap().code, 0);
    let ended = [DeviceTaskState::Stopped, DeviceTaskState::Done];
    let seen = tasks(&mut pc.client, |it| states(it) == ended).await;
    assert_eq!(printed(&seen.devices[0].tasks[1]), ["after"]);
}

#[tokio::test]
async fn a_device_that_goes_quiet_is_not_shown_as_live() {
    let (mut pc, mut laptop, _reads, network) = watched(Duration::from_secs(600)).await;
    let (_dir, repo) = project();
    let running = in_background(&pc, &repo, "echo begun; sleep 1000", None).await;
    let live = |it: &DeviceTasks| {
        it.devices.first().is_some_and(|it| it.load.is_some())
            && only(it).is_some_and(|it| printed(it) == ["begun"])
    };
    tasks(&mut pc.client, live).await;
    let peer = |id: DeviceId| id.0.parse::<feresa_link::PeerId>().unwrap();
    let there = peer(pc.paired_with().await.id);
    let here = peer(laptop.paired_with().await.id);
    network.stall(here, there);
    let silent = |it: &DeviceTasks| only(it).is_some_and(|it| it.silent);
    assert_eq!(tasks(&mut pc.client, silent).await.devices[0].load, None);
    let why = running.await.unwrap().unwrap_err().message;
    let cut = "Laptop stopped answering, so the command was cut off.";
    assert_eq!(why, cut);
    let ended = |it: &DeviceTasks| only(it).is_some_and(|it| it.ended_ms.is_some());
    let seen = tasks(&mut pc.client, ended).await;
    let failed = DeviceTaskState::Failed { why: cut.into() };
    assert_eq!(only(&seen).unwrap().state, failed);
}

#[tokio::test]
async fn a_command_is_shown_with_the_session_that_sent_it() {
    let (mut pc, _laptop, _reads, _network) = watched(Duration::from_secs(600)).await;
    let (_dir, repo) = project();
    let project = pc
        .client
        .call::<ProjectAdd>(ProjectAddParams {
            path: repo.to_str().unwrap().into(),
        })
        .await
        .unwrap();
    let session = SessionCreateParams {
        project_id: project.id,
        title: None,
        worktree: false,
        from: None,
        more_issues: Vec::new(),
    };
    let session = pc.client.call::<SessionCreate>(session).await.unwrap();
    let temp = feresa_core::made::temp_dir(pc.core(), &session.id).join("deeper");
    let temp = temp.to_str().unwrap().replace('\\', "/");
    let of_session = in_background(&pc, &repo, "true", Some(temp)).await;
    assert_eq!(of_session.await.unwrap().unwrap().code, 0);
    let elsewhere = std::env::temp_dir().to_str().unwrap().to_owned();
    let of_none = in_background(&pc, &repo, "false", Some(elsewhere)).await;
    assert_eq!(of_none.await.unwrap().unwrap().code, 1);
    let both = |it: &DeviceTasks| {
        let Some(busy) = it.devices.first() else {
            return false;
        };
        busy.tasks.len() == 2 && busy.tasks.iter().all(|it| it.ended_ms.is_some())
    };
    let seen = tasks(&mut pc.client, both).await;
    let [first, second] = &seen.devices[0].tasks[..] else {
        panic!("{seen:?}");
    };
    assert_eq!(first.session_id.as_ref(), Some(&session.id));
    assert_eq!(second.session_id, None);
    let why = "Exit code 1".into();
    assert_eq!(second.state, DeviceTaskState::Failed { why });
}

#[tokio::test]
async fn a_sessions_programs_there_are_listed_and_stopped() {
    let (mut pc, _laptop, _reads, _network) = watched(Duration::from_secs(600)).await;
    let (_dir, repo) = project();
    let project = ProjectAddParams {
        path: repo.to_str().unwrap().into(),
    };
    let project = pc.client.call::<ProjectAdd>(project).await.unwrap();
    let mut chats = Vec::new();
    let mut temps = Vec::new();
    for _ in 0..2 {
        let session = SessionCreateParams {
            project_id: project.id.clone(),
            title: None,
            worktree: false,
            from: None,
            more_issues: Vec::new(),
        };
        let session = pc.client.call::<SessionCreate>(session).await.unwrap();
        let temp = feresa_core::made::temp_dir(pc.core(), &session.id);
        temps.push(temp.to_str().unwrap().to_owned());
        let thread = ThreadCreateParams {
            session_id: session.id,
            agent: AgentKind::Claude,
        };
        chats.push(pc.client.call::<ThreadCreate>(thread).await.unwrap().id);
    }
    let command = "echo begun; ping -n 600 127.0.0.1 >/dev/null & cmd //d //c 'ping -n 601 127.0.0.1' >/dev/null; echo on; sleep 1000";
    let running = in_background(&pc, &repo, command, Some(temps[0].clone())).await;
    let list = async |client: &mut Client, chat: &ThreadId| {
        let thread_id = chat.clone();
        client
            .call::<ProgramsList>(ProgramsListParams { thread_id })
            .await
            .unwrap()
    };
    let named = |it: &Program, name: &str| {
        let mut inside = it.inside.iter();
        // The line of the cmd that starts a ping has the ping's in it.
        inside
            .find(|it| it.name.contains(name) && it.name.contains("cmd") == (name == "cmd"))
            .map(|it| it.id.clone())
    };
    let whole = loop {
        let now = list(&mut pc.client, &chats[0]).await;
        let all = now.programs.first().filter(|it| {
            ["-n 600", "-n 601", "cmd"]
                .iter()
                .all(|name| named(it, name).is_some())
        });
        if let Some(all) = all {
            assert_eq!(now.unsure, [] as [&str; 0]);
            break all.clone();
        }
        feresa_testing::look_again().await;
    };
    assert_eq!(whole.device.as_deref(), Some("Laptop"));
    assert_eq!(whole.name, command);
    assert!(whole.ram > 0);
    assert_eq!(list(&mut pc.client, &chats[1]).await, Programs::default());

    let stop = async |client: &mut Client, chat: &ThreadId, program: &ProgramId| {
        let (thread_id, program) = (chat.clone(), program.clone());
        client
            .call::<ProgramStop>(ProgramStopParams { thread_id, program })
            .await
    };
    let theirs = stop(&mut pc.client, &chats[1], &whole.id)
        .await
        .unwrap_err();
    assert_eq!(theirs.code, ErrorCode::NotFound);

    let nested = named(&whole, "cmd").unwrap();
    let heard_before = pc.client.heard.len();
    let went = stop(&mut pc.client, &chats[0], &nested).await.unwrap();
    assert_eq!(went.left, []);
    assert!(went.ended >= 2, "{went:?}");
    let goes_on = |it: &DeviceTasks| only(it).is_some_and(|it| printed(it) == ["begun", "on"]);
    // It may have been told before the stop was answered.
    let told = pc.client.heard[heard_before..].iter().any(|(event, data)| {
        event == OnDeviceTasks::NAME && goes_on(&serde_json::from_value(data.clone()).unwrap())
    });
    if !told {
        tasks(&mut pc.client, goes_on).await;
    }
    let now = list(&mut pc.client, &chats[0]).await;
    assert_eq!(named(&now.programs[0], "-n 601"), None);
    assert!(named(&now.programs[0], "-n 600").is_some());

    let went = stop(&mut pc.client, &chats[0], &whole.id).await.unwrap();
    assert_eq!(went.left, []);
    assert!(went.ended >= 3, "{went:?}");
    let why = running.await.unwrap().unwrap_err().message;
    assert_eq!(why, "This command was stopped with stop_program.");
    let now = list(&mut pc.client, &chats[0]).await;
    assert!(now.programs[0].ended.is_some());
    assert_eq!(now.programs[0].inside, []);
}

#[tokio::test]
async fn a_stop_the_other_device_does_not_answer_is_not_called_one() {
    let (mut pc, mut laptop, _reads, network) = watched(Duration::from_secs(600)).await;
    let (_dir, repo) = project();
    let running = in_background(&pc, &repo, "echo begun; sleep 1000", None).await;
    let begun = |it: &DeviceTasks| only(it).is_some_and(|it| printed(it) == ["begun"]);
    let task_id = only(&tasks(&mut pc.client, begun).await)
        .unwrap()
        .id
        .clone();
    let peer = |id: DeviceId| id.0.parse::<feresa_link::PeerId>().unwrap();
    let there = peer(pc.paired_with().await.id);
    let here = peer(laptop.paired_with().await.id);
    network.stall(here, there);
    pc.client
        .call::<DeviceTaskStop>(DeviceTaskStopParams { task_id })
        .await
        .unwrap();
    running.await.unwrap().unwrap_err();
    let ended = |it: &DeviceTasks| only(it).is_some_and(|it| it.ended_ms.is_some());
    let seen = tasks(&mut pc.client, ended).await;
    let state = &only(&seen).unwrap().state;
    assert!(matches!(state, DeviceTaskState::Failed { .. }), "{state:?}");
}

/// Plays the agent of the PC's chats.
struct Scripted(mpsc::UnboundedSender<Agent>);

struct Agent {
    input: mpsc::Receiver<Input>,
    output: mpsc::Sender<Output>,
}

impl AgentDriver for Scripted {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn start(&self, _: ThreadStart, _: &str) -> BoxFuture<'static, io::Result<Running>> {
        let (input_tx, input) = mpsc::channel(256);
        let (output, output_rx) = mpsc::channel(256);
        let _ = self.0.send(Agent { input, output });
        Box::pin(async move {
            Ok(Running {
                input: input_tx,
                output: output_rx,
                link: None,
            })
        })
    }
}

impl Agent {
    /// Why the core holds the command, if it does.
    async fn held(&mut self, command: &str, cwd: &Path, subagent: Option<&str>) -> Option<String> {
        let ask = HookAsk {
            id: "h".into(),
            point: HookPoint::BeforeShell,
            tool: "Bash".into(),
            call: None,
            input: json!({"command": command, "description": "Run the tests"}),
            output: Value::Null,
            cwd: cwd.to_owned(),
            agent_id: subagent.map(String::from),
        };
        self.output.send(Output::Hook(ask)).await.unwrap();
        loop {
            let input = timeout(Duration::from_secs(180), self.input.recv()).await;
            match input.expect("an answer to the hook").unwrap() {
                Input::Hook {
                    answer: HookAnswer::Refuse(why),
                    ..
                } => return Some(why),
                Input::Hook { .. } => return None,
                _ => {}
            }
        }
    }
}

/// As busy as it was last set, and how often that was read.
#[derive(Clone, Default)]
struct Set {
    cpu: Arc<AtomicU8>,
    reads: Arc<AtomicU64>,
}

impl Set {
    /// Returns once the core has forgotten what it read before.
    async fn now(&self, cpu: u8) {
        self.cpu.store(cpu, Ordering::SeqCst);
        let from = self.reads.load(Ordering::SeqCst);
        let read = || self.reads.load(Ordering::SeqCst) >= from + 7;
        until("the load is read", read).await;
    }
}

impl LoadSource for Set {
    fn read(&self, drives: bool) -> io::Result<Sample> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        Busy(self.cpu.load(Ordering::SeqCst)).read(drives)
    }

    fn uses(&self, chats: &[Working]) -> io::Result<HashMap<ThreadId, Use>> {
        Busy(0).uses(chats)
    }
}

#[tokio::test]
async fn a_heavy_command_on_a_full_pc_goes_to_a_device_with_room() {
    let network = Network::new();
    let (pc_load, laptop_load) = (Set::default(), Set::default());
    let (starts, mut started) = mpsc::unbounded_channel();
    let load = pc_load.clone();
    let setup = move |config: &mut CoreConfig| {
        config.drivers.register(Arc::new(Scripted(starts.clone())));
        config.load_source = Some(Arc::new(load.clone()));
        config.policy.load_every = Duration::from_millis(20);
        // Long for a busy machine, and nothing remembered of a laptop without room.
        config.run_limits.find_within = Duration::from_secs(60);
        config.run_limits.named_for = Duration::from_secs(600);
        config.run_limits.no_room_for = Duration::ZERO;
        config.device_kind = DeviceKind::Desktop;
    };
    let mut pc = Device::start_with(network.clone(), "PC", Arc::new(setup)).await;
    let load = laptop_load.clone();
    let setup = move |config: &mut CoreConfig| {
        config.free_space = plenty;
        config.load_source = Some(Arc::new(load.clone()));
        config.device_kind = DeviceKind::Laptop;
    };
    let mut laptop = Device::start_with(network, "Laptop", Arc::new(setup)).await;
    let (_dir, repo) = project();
    let path = repo.to_str().unwrap().to_owned();
    let project = pc.client.call::<ProjectAdd>(ProjectAddParams { path });
    let project = project.await.unwrap();
    let session = SessionCreateParams {
        project_id: project.id,
        title: None,
        worktree: false,
        from: None,
        more_issues: Vec::new(),
    };
    let session = pc.client.call::<SessionCreate>(session).await.unwrap();
    let chat = ThreadCreateParams {
        session_id: session.id,
        agent: AgentKind::Claude,
    };
    let chat = pc.client.call::<ThreadCreate>(chat).await.unwrap();
    let message = ThreadSendParams {
        thread_id: chat.id,
        text: "go".into(),
        images: Vec::new(),
        mentions: Vec::new(),
        attachments: Vec::new(),
    };
    pc.client.call::<ThreadSend>(message).await.unwrap();
    let mut agent = started.recv().await.unwrap();
    let test = "cargo test 2>&1 | tail -5";

    // Nothing is paired yet, so all of it starts here.
    pc_load.now(100).await;
    assert_eq!(agent.held(test, &repo, None).await, None);
    pair(&mut pc, &mut laptop).await;

    let why = agent.held(test, &repo, Some("a-1")).await.unwrap();
    assert!(why.contains("This PC is full (CPU 100%)"), "{why}");
    assert!(why.contains(" on Laptop --data-dir "), "{why}");
    // It is kept for that one, so the next starts here.
    assert_eq!(agent.held(test, &repo, None).await, None);

    // Once the command was there, the laptop has room again.
    assert_eq!(run(&mut pc.client, &repo, "true").await.ended, Ok(0));
    for stays in ["git status", "cargo test # stays here"] {
        assert_eq!(agent.held(stays, &repo, None).await, None, "{stays}");
    }
    let outside = feresa_testing::tempdir().unwrap();
    assert_eq!(agent.held(test, outside.path(), None).await, None);
    laptop_load.cpu.store(90, Ordering::SeqCst);
    assert_eq!(agent.held(test, &repo, None).await, None);
    laptop_load.cpu.store(10, Ordering::SeqCst);
    pc_load.now(60).await;
    assert_eq!(agent.held(test, &repo, None).await, None);

    // All tests of a Cargo project go there first, with room here too.
    std::fs::write(repo.join("Cargo.toml"), "").unwrap();
    for stays in [
        "cargo test one_of_them",
        "cargo build",
        "cargo test # stays here",
    ] {
        assert_eq!(agent.held(stays, &repo, None).await, None, "{stays}");
    }
    let why = agent.held(test, &repo, None).await.unwrap();
    assert!(
        why.contains("Whole test runs go to the owner's Laptop first"),
        "{why}"
    );
    assert_eq!(run(&mut pc.client, &repo, "true").await.ended, Ok(0));
    laptop_load.cpu.store(90, Ordering::SeqCst);
    assert_eq!(agent.held(test, &repo, None).await, None);
    laptop_load.cpu.store(10, Ordering::SeqCst);
    std::fs::remove_file(repo.join("Cargo.toml")).unwrap();
    pc_load.now(100).await;
    assert!(agent.held(test, &repo, None).await.is_some());

    // While a command of the project runs there, the next one starts here.
    let mut window = pc.window().await;
    let there = repo.clone();
    let running = tokio::spawn(async move { run(&mut window, &there, "sleep 100").await });
    until("the command runs", || {
        kept(&laptop).iter().any(|it| it.ends_with(".temp"))
    })
    .await;
    assert_eq!(agent.held(test, &repo, None).await, None);

    // A device that could not run it is left alone for a while.
    laptop.stop(Stop::Quit).await;
    assert!(running.await.unwrap().ended.is_err());
    pc.client.until_online(false).await;
    laptop.start_again().await;
    pc.client.until_online(true).await;
    assert_eq!(agent.held(test, &repo, None).await, None);
}
