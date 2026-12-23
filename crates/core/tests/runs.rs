//! A command of a session here that another of the owner's devices runs.

#![expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]

#[path = "common/pair.rs"]
mod pair;

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use feresa_core::load::{LoadSource, Sample, Use, Working};
use feresa_core::moves::wire::{Answer, Ask};
use feresa_core::{CoreConfig, RunLimits, Stop};
use feresa_link::memory::Network;
use feresa_link::net::{Bind, IrohLinks};
use feresa_protocol::*;
use feresa_testing::until;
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
fn project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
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
        |limits| limits.free_to_start = 6 * GB + 100_000,
    )
    .await;
    let build = "mkdir out; head -c 200000 /dev/zero > out/built";
    let ran = run(&mut pc.client, &repo, build).await;
    assert_eq!(ran.ended, Ok(0));
    until("it is tidied", || kept(&laptop).len() == 2).await;
    LEFT.store(6 * GB, Ordering::SeqCst);
    let ran = run(&mut pc.client, &repo, "ls out").await;
    assert_eq!((ran.out.as_str(), ran.ended), ("built\n", Ok(0)));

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
        FREE.store(4 * GB, Ordering::SeqCst);
    };
    let (ran, ()) = tokio::join!(run(&mut pc.client, &repo, "sleep 100"), filling);
    let why =
        "Laptop ran low on disk space, so the command was stopped and its files there deleted.";
    assert_eq!(ran.ended, Err(why.into()));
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
