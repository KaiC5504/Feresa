//! Whether the owner's devices are ready for work, as the Devices page asks it.

#[path = "common/pair.rs"]
mod pair;

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feresa_core::check_up::{Machine, Power, Tool};
use feresa_core::claude_home::{ClaudeHome, HomeStatus};
use feresa_core::github::{GhError, GhOutput, GhRunner};
use feresa_core::{CoreConfig, Stop};
use feresa_link::memory::Network;
use feresa_protocol::CheckUpState::{Fine, Problem, Unknown};
use feresa_protocol::*;
use futures_util::future::{BoxFuture, ready};

use pair::{Client, Device, pair};

const SIGNED_OUT: (i32, &str) = (1, "You are not logged into any GitHub hosts.");

/// What a PC of these tests has. At first it lacks nothing.
struct Pc {
    /// Whether Claude Code is signed in; `None` when it does not say.
    claude: Mutex<Option<bool>>,
    claude_version: Mutex<&'static str>,
    gh_says: Mutex<(i32, &'static str)>,
    /// The version; an error when it does not say.
    rust: Mutex<Result<Option<&'static str>, ()>>,
    sleeps: AtomicBool,
}

impl Default for Pc {
    fn default() -> Pc {
        Pc {
            claude: Mutex::new(Some(true)),
            claude_version: Mutex::new("2.1.355"),
            gh_says: Mutex::new((0, "")),
            rust: Mutex::new(Ok(Some("1.100.1"))),
            sleeps: AtomicBool::new(false),
        }
    }
}

struct Has(Arc<Pc>);

impl ClaudeHome for Has {
    fn status(&self) -> BoxFuture<'static, anyhow::Result<HomeStatus>> {
        let version = self.0.claude_version.lock().unwrap().to_string();
        let signed_in = *self.0.claude.lock().unwrap();
        let status = signed_in.map(|signed_in| HomeStatus {
            signed_in,
            projects_dir: "projects".into(),
            version,
        });
        Box::pin(ready(status.ok_or_else(|| anyhow::anyhow!("no answer"))))
    }
}

impl GhRunner for Has {
    fn run(
        &self,
        _: Vec<String>,
        _: Option<Vec<u8>>,
    ) -> BoxFuture<'static, Result<GhOutput, GhError>> {
        let (status, says) = *self.0.gh_says.lock().unwrap();
        Box::pin(ready(Ok(GhOutput {
            status,
            stdout: Vec::new(),
            stderr: says.into(),
        })))
    }

    fn run_in(&self, _: &Path, args: Vec<String>) -> BoxFuture<'static, Result<GhOutput, GhError>> {
        self.run(args, None)
    }
}

impl Machine for Has {
    fn version(&self, tool: Tool) -> BoxFuture<'static, io::Result<Option<String>>> {
        let has = match tool {
            Tool::Rust => *self.0.rust.lock().unwrap(),
            _ => Ok(Some("99.0")),
        };
        let has = has.map(|it| it.map(str::to_owned));
        Box::pin(ready(has.map_err(|()| io::ErrorKind::Other.into())))
    }

    fn power(&self) -> io::Result<Power> {
        let sleeps = self.0.sleeps.load(SeqCst);
        Ok(Power {
            plugged_in: true,
            sleeps_after: sleeps.then_some(Duration::from_secs(30 * 60)),
            hibernates_after: sleeps.then_some(Duration::from_secs(180 * 60)),
        })
    }
}

fn plenty(_: &Path) -> io::Result<u64> {
    Ok(100 << 30)
}

/// Only for the one test that fills the disk.
static NEARLY_FULL: AtomicBool = AtomicBool::new(false);

fn may_be_full(_: &Path) -> io::Result<u64> {
    let gb = if NEARLY_FULL.load(SeqCst) { 9 } else { 100 };
    Ok(gb << 30)
}

fn no_drive(_: &Path) -> io::Result<u64> {
    Err(io::ErrorKind::NotFound.into())
}

type FreeSpace = fn(&Path) -> io::Result<u64>;

async fn device(network: Arc<Network>, name: &str, pc: &Arc<Pc>, free_space: FreeSpace) -> Device {
    let pc = pc.clone();
    let setup = move |config: &mut CoreConfig| {
        config.claude_home = Arc::new(Has(pc.clone()));
        config.gh = Arc::new(Has(pc.clone()));
        config.machine = Arc::new(Has(pc.clone()));
        config.free_space = free_space;
    };
    Device::start_with(network, name, Arc::new(setup)).await
}

async fn check(client: &mut Client, of: CheckedDevice) -> DeviceCheckUp {
    let params = DeviceCheckUpParams { of };
    client.call::<DeviceCheckUpRun>(params).await.unwrap()
}

/// What is not fine here, each with what to do about it.
async fn wrong(device: &mut Device) -> Vec<(CheckUpState, String, String)> {
    let checked = check(&mut device.client, CheckedDevice::Here).await;
    assert!(checked.reached);
    let lines = checked.last.unwrap().lines.into_iter();
    let wrong = lines.filter(|it| it.state != Fine).map(|it| {
        let todo: Vec<_> = [it.todo, it.command].into_iter().flatten().collect();
        (it.state, it.says, todo.join(" "))
    });
    wrong.collect()
}

/// A project named `kestrel` that needs Rust 1.96.
async fn add_project(device: &mut Device, dir: &Path) {
    let folder = dir.join("kestrel");
    std::fs::create_dir(&folder).unwrap();
    let needs = "[package]\nrust-version = \"1.96\"\n";
    std::fs::write(folder.join("Cargo.toml"), needs).unwrap();
    let path = folder.to_str().unwrap().into();
    let params = ProjectAddParams { path };
    device.client.call::<ProjectAdd>(params).await.unwrap();
}

#[tokio::test]
async fn what_is_wrong_gives_a_line_that_goes_once_it_is_put_right() {
    let pc = Arc::new(Pc::default());
    let mut desk = device(Network::new(), "Desk", &pc, may_be_full).await;
    let dir = feresa_testing::tempdir().unwrap();
    add_project(&mut desk, dir.path()).await;
    assert_eq!(wrong(&mut desk).await, []);

    *pc.claude.lock().unwrap() = Some(false);
    *pc.gh_says.lock().unwrap() = SIGNED_OUT;
    *pc.rust.lock().unwrap() = Ok(Some("1.92.0"));
    pc.sleeps.store(true, SeqCst);
    NEARLY_FULL.store(true, SeqCst);
    let found = wrong(&mut desk).await;
    for (says, todo) in [
        (
            "Claude Code is signed out",
            "Sign in with claude auth login",
        ),
        ("GitHub CLI is signed out", "Sign in with gh auth login"),
        (
            "Rust 1.92.0 is too old",
            "kestrel needs 1.96. Update it with rustup update",
        ),
        ("Only 9 GB free on ", "Free up some space."),
        (
            "It goes to sleep after 30 minutes",
            "Turn that off while it is plugged in with powercfg /change standby-timeout-ac 0",
        ),
    ] {
        let told = found.iter().any(|(state, said, what)| {
            *state == Problem && said.starts_with(says) && what.starts_with(todo)
        });
        assert!(told, "{says}: {found:?}");
    }

    *pc.rust.lock().unwrap() = Ok(None);
    let found = wrong(&mut desk).await;
    let missing = found.iter().find(|it| it.1 == "Rust is missing").unwrap();
    assert!(missing.2.starts_with("kestrel needs it."), "{missing:?}");

    *pc.claude.lock().unwrap() = Some(true);
    *pc.gh_says.lock().unwrap() = (0, "");
    *pc.rust.lock().unwrap() = Ok(Some("1.96.0"));
    pc.sleeps.store(false, SeqCst);
    NEARLY_FULL.store(false, SeqCst);
    assert_eq!(wrong(&mut desk).await, []);
}

#[tokio::test]
async fn a_check_that_could_not_run_is_unknown_and_not_fine() {
    let pc = Arc::new(Pc::default());
    let mut desk = device(Network::new(), "Desk", &pc, no_drive).await;
    let dir = feresa_testing::tempdir().unwrap();
    add_project(&mut desk, dir.path()).await;
    *pc.claude.lock().unwrap() = None;
    *pc.gh_says.lock().unwrap() = (1, "Timeout trying to log in to github.com");
    *pc.rust.lock().unwrap() = Err(());
    let found = wrong(&mut desk).await;
    assert!(found.iter().all(|it| it.0 == Unknown), "{found:?}");
    for what in ["Claude Code", "GitHub CLI", "Rust", "Disk "] {
        let told = found.iter().any(|it| it.1.starts_with(what));
        assert!(told, "{what}: {found:?}");
    }

    // What `gh` says of a good sign-in when there is no internet, and then of a revoked one.
    for (says, state) in [
        ("The token in keyring is invalid.", Unknown),
        (
            "The token is invalid. gh: Bad credentials (HTTP 401)",
            Problem,
        ),
    ] {
        *pc.gh_says.lock().unwrap() = (1, says);
        let found = wrong(&mut desk).await;
        let gh = found.iter().find(|it| it.1.starts_with("GitHub CLI"));
        assert_eq!(gh.unwrap().0, state, "{says}");
    }
}

#[tokio::test]
async fn a_paired_device_is_checked_there_and_one_that_is_off_shows_its_last_check() {
    let network = Network::new();
    let [here, there] = [Pc::default(), Pc::default()].map(Arc::new);
    let mut desk = device(network.clone(), "Desk", &here, plenty).await;
    let mut laptop = device(network, "Laptop", &there, plenty).await;
    pair(&mut desk, &mut laptop).await;
    let device_id = desk.paired_with().await.id;
    let of = || CheckedDevice::Paired {
        device_id: device_id.clone(),
    };
    let before = desk.client.call::<DeviceCheckUps>(Empty {}).await.unwrap();
    assert_eq!(before.len(), 2);
    assert!(before.iter().all(|it| it.last.is_none()));

    *there.gh_says.lock().unwrap() = SIGNED_OUT;
    *there.claude_version.lock().unwrap() = "2.1.350";
    let checked = check(&mut desk.client, of()).await;
    let lines = &checked.last.as_ref().unwrap().lines;
    let line = |what: &str| lines.iter().find(|it| it.what == what).unwrap();
    assert_eq!(line("GitHub CLI").state, Problem);
    assert_eq!(line("Claude Code").says, "Claude Code 2.1.350 is too old");
    assert_eq!(line("Git").state, Fine);
    line("Feresa");

    laptop.stop(Stop::Quit).await;
    desk.client.until_online(false).await;
    let off = check(&mut desk.client, of()).await;
    assert!(!off.reached);
    assert_eq!(off.last, checked.last);
    let known = desk.client.call::<DeviceCheckUps>(Empty {}).await.unwrap();
    assert_eq!(known[1], off);

    let device_id = device_id.clone();
    let params = DeviceUnpairParams { device_id };
    desk.client.call::<DeviceUnpair>(params).await.unwrap();
    let params = DeviceCheckUpParams { of: of() };
    let gone = desk.client.call::<DeviceCheckUpRun>(params).await;
    assert_eq!(gone.unwrap_err().code, ErrorCode::NotFound);
}
