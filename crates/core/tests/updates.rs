//! A new version of Feresa going from the owner's PC to the laptop.

#[path = "common/pair.rs"]
mod pair;
#[path = "common/played.rs"]
mod played;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use feresa_core::store::{sessions, threads};
use feresa_core::updates::wire::{Entry, Offer, Said, system};
use feresa_core::{CoreConfig, Stop, UpdateTimes};
use feresa_link::memory::Network;
use feresa_link::{LINK_VERSION, Stream, frame};
use feresa_protocol::*;
use feresa_testing::until;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::time::timeout;

use pair::{Device, pair};
use played::{Played, TIMEOUT, hello, peer, receiving, reply};

const PROGRAMS: [&str; 3] = ["feresa.exe", "feresa-core.exe", "feresa-helper.exe"];

fn sha256(bytes: &[u8]) -> String {
    let hash = Sha256::digest(bytes);
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn schema() -> usize {
    feresa_core::store::migrations::MIGRATIONS.len()
}

/// A build of small files: its programs say `text`, and so does the window's own part.
#[derive(Clone)]
struct Made {
    built_ms: i64,
    files: Vec<(String, Vec<u8>)>,
    manifest: Value,
}

fn made(built_ms: i64, text: &str) -> Made {
    let files: Vec<(String, Vec<u8>)> = [
        ("programs/feresa.exe", format!("launcher {text}")),
        ("programs/feresa-core.exe", format!("core {text}")),
        ("programs/feresa-helper.exe", "the same helper".into()),
        ("window/feresa.exe", "electron ".repeat(20_000)),
        ("window/resources/app/main.cjs", format!("window {text}")),
    ]
    .map(|(path, content)| (path.to_owned(), content.into_bytes()))
    .into();
    let stamp = |at: usize| json!({"size": files[at].1.len(), "sha256": sha256(&files[at].1)});
    let manifest = json!({
        "app_version": "0.1.0",
        "protocol_version": PROTOCOL_VERSION,
        "schema_version": schema(),
        "built_ms": built_ms,
        "desktop": stamp(0),
        "core": stamp(1),
        "helper": stamp(2),
        "window": format!("w{built_ms}"),
        "helper_protocol": [1, 1],
    });
    Made {
        built_ms,
        files,
        manifest,
    }
}

impl Made {
    fn offer(&self) -> Offer {
        let entry = |(path, content): &(String, Vec<u8>)| Entry {
            path: path.clone(),
            bytes: content.len() as u64,
            sha256: sha256(content),
        };
        Offer {
            system: system(true),
            manifest: self.manifest.clone(),
            files: self.files.iter().map(entry).collect(),
        }
    }

    fn content(&self, path: &str) -> &[u8] {
        let found = self.files.iter().find(|(known, _)| known == path);
        &found.expect("a file of the build").1
    }

    fn write_programs(&self, folder: &Path, manifest: &str) {
        std::fs::create_dir_all(folder).unwrap();
        for name in PROGRAMS {
            let content = self.content(&format!("programs/{name}"));
            std::fs::write(folder.join(name), content).unwrap();
        }
        std::fs::write(folder.join(manifest), self.manifest.to_string()).unwrap();
    }

    fn write_window(&self, on: &Device) {
        let window = on.data_dir().join("window");
        let window = window.join(format!("w{}", self.built_ms));
        for (path, content) in &self.files {
            if let Some(path) = path.strip_prefix("window/") {
                let to = window.join(path);
                std::fs::create_dir_all(to.parent().unwrap()).unwrap();
                std::fs::write(to, content).unwrap();
            }
        }
        std::fs::write(window.join("whole"), "").unwrap();
    }

    /// As `tools/update.ps1` leaves it.
    fn stage(&self, on: &Device) {
        self.write_window(on);
        self.write_programs(&on.data_dir().join("update"), "manifest.json");
    }

    /// Whether all of it is staged there, for the window to put in.
    fn is_staged(&self, on: &Device) -> bool {
        let Some(manifest) = staged(on) else {
            return false;
        };
        let window = on.data_dir().join("window");
        let window = window.join(format!("w{}", self.built_ms));
        let same = |(path, content): &(String, Vec<u8>)| {
            let at = match path.strip_prefix("programs/") {
                Some(name) => on.data_dir().join("update").join(name),
                None => window.join(path.strip_prefix("window/").unwrap()),
            };
            std::fs::read(at).is_ok_and(|it| it == *content)
        };
        manifest["built_ms"] == self.built_ms
            && window.join("whole").is_file()
            && self.files.iter().all(same)
    }
}

fn staged(on: &Device) -> Option<Value> {
    let manifest = on.data_dir().join("update").join("manifest.json");
    serde_json::from_slice(&std::fs::read(manifest).ok()?).ok()
}

/// What a version that did not get there may not leave.
fn leftovers(on: &Device) -> Vec<PathBuf> {
    let data = on.data_dir();
    let all = ["update.incoming", "update", "window"].map(|it| data.join(it));
    all.into_iter().filter(|it| it.exists()).collect()
}

/// A device with a build installed, and the folder that is in.
async fn device(
    network: &Arc<Network>,
    kind: DeviceKind,
    installed: Option<&Made>,
    free: fn(&Path) -> io::Result<u64>,
) -> (feresa_testing::TempDir, Device) {
    let install = feresa_testing::tempdir().unwrap();
    let install_dir = install.path().to_owned();
    let setup = move |config: &mut CoreConfig| {
        config.device_kind = kind;
        config.install_dir = Some(install_dir.clone());
        config.free_space = free;
        config.update_times = UpdateTimes {
            look_every: Duration::from_millis(50),
            again_after: Duration::from_secs(3600),
        };
    };
    let name = match kind {
        DeviceKind::Desktop => "PC",
        DeviceKind::Laptop => "Laptop",
    };
    if let Some(installed) = installed {
        installed.write_programs(install.path(), "feresa-build.json");
    }
    let device = Device::start_with(network.clone(), name, Arc::new(setup)).await;
    if let Some(installed) = installed {
        installed.write_window(&device);
    }
    (install, device)
}

fn plenty(_: &Path) -> io::Result<u64> {
    Ok(500 << 30)
}

struct Both {
    pc: Device,
    laptop: Device,
    installs: [feresa_testing::TempDir; 2],
}

/// The two, paired, each with the build of 1000 installed.
async fn both(free_there: fn(&Path) -> io::Result<u64>) -> Both {
    let network = Network::new();
    let old = made(1000, "old");
    let (on_pc, mut pc) = device(&network, DeviceKind::Desktop, Some(&old), plenty).await;
    let (on_laptop, mut laptop) =
        device(&network, DeviceKind::Laptop, Some(&old), free_there).await;
    pair(&mut pc, &mut laptop).await;
    Both {
        pc,
        laptop,
        installs: [on_pc, on_laptop],
    }
}

fn update(devices: &Devices) -> Option<&DeviceUpdate> {
    devices.devices.first()?.update.as_ref()
}

fn waits_idle(built_ms: i64) -> impl Fn(&Devices) -> bool {
    move |all| {
        let work = AtWork::default();
        let state = DeviceUpdateState::Waiting { work };
        update(all) == Some(&DeviceUpdate { built_ms, state })
    }
}

#[tokio::test]
async fn a_version_staged_on_the_pc_is_staged_on_the_laptop() {
    let mut both = both(plenty).await;
    let known = |all: &Devices| all.devices[0].built_ms == Some(1000);
    both.pc.client.until(known).await;
    both.laptop.client.until(known).await;
    assert_eq!(both.pc.client.devices().await.built_ms, Some(1000));

    let new = made(2000, "new");
    new.stage(&both.pc);
    until("the laptop has it staged", || new.is_staged(&both.laptop)).await;
    assert_eq!(staged(&both.laptop).unwrap()["sent_from"], "PC");
    both.pc.client.until(waits_idle(2000)).await;
    assert!(!both.laptop.data_dir().join("update.incoming").exists());

    // Its window puts it in, which only the build file tells the core.
    let update = both.laptop.data_dir().join("update");
    std::fs::rename(
        update.join("manifest.json"),
        both.installs[1].path().join("feresa-build.json"),
    )
    .unwrap();
    let is_in = |all: &Devices| all.devices[0].built_ms == Some(2000) && update_is_none(all);
    both.pc.client.until(is_in).await;
}

fn update_is_none(devices: &Devices) -> bool {
    update(devices).is_none()
}

#[tokio::test]
async fn a_laptop_that_was_off_gets_only_the_newest() {
    let mut both = both(plenty).await;
    let known = |all: &Devices| all.devices[0].built_ms == Some(1000);
    both.pc.client.until(known).await;
    both.laptop.stop(Stop::Quit).await;
    both.pc.client.until_online(false).await;

    let (skipped, newest) = (made(2000, "skipped"), made(3000, "newest"));
    let off = |built_ms: i64| {
        move |all: &Devices| {
            let state = DeviceUpdateState::Off;
            update(all) == Some(&DeviceUpdate { built_ms, state })
        }
    };
    skipped.stage(&both.pc);
    both.pc.client.until(off(2000)).await;
    newest.stage(&both.pc);
    both.pc.client.until(off(3000)).await;

    // What a device runs is known after a restart too.
    both.pc.stop(Stop::Quit).await;
    both.pc.start_again().await;
    both.pc.client.until(off(3000)).await;

    both.laptop.start_again().await;
    until("the laptop has the newest", || {
        newest.is_staged(&both.laptop)
    })
    .await;
    let window = both.laptop.data_dir().join("window");
    assert!(!window.join("w2000").exists());
}

#[tokio::test]
async fn the_newest_replaces_one_that_waits_there() {
    let both = both(plenty).await;
    let (first, second) = (made(2000, "first"), made(3000, "second"));
    first.stage(&both.pc);
    until("the first is there", || first.is_staged(&both.laptop)).await;
    second.stage(&both.pc);
    until("the second is there", || second.is_staged(&both.laptop)).await;
    // The first may be going in at that moment.
    let window = both.laptop.data_dir().join("window");
    assert!(window.join("w2000").join("whole").is_file());
}

#[tokio::test]
async fn a_version_already_installed_on_the_pc_is_sent_too() {
    let network = Network::new();
    let new = made(2000, "new");
    let (_a, mut pc) = device(&network, DeviceKind::Desktop, Some(&new), plenty).await;
    let old = made(1000, "old");
    let (_b, mut laptop) = device(&network, DeviceKind::Laptop, Some(&old), plenty).await;
    pair(&mut pc, &mut laptop).await;
    until("the laptop has it staged", || new.is_staged(&laptop)).await;
}

#[tokio::test]
async fn a_laptop_without_room_says_so_and_keeps_nothing() {
    let mut both = both(|_| Ok(1 << 20)).await;
    made(2000, "new").stage(&both.pc);
    let failed = |all: &Devices| {
        let why = "There is not enough room on the other device.".to_owned();
        let state = DeviceUpdateState::Failed { why };
        let built_ms = 2000;
        update(all) == Some(&DeviceUpdate { built_ms, state })
    };
    both.pc.client.until(failed).await;
    until("nothing is left", || {
        !both.laptop.data_dir().join("update.incoming").exists()
    })
    .await;
    assert!(staged(&both.laptop).is_none());
}

/// A core that is offered versions by a device the test plays, which speaks another version of
/// the link.
struct Offered {
    network: Arc<Network>,
    core: Device,
    sender: Played,
    _install: feresa_testing::TempDir,
}

const OTHER: u32 = LINK_VERSION + 1;

impl Offered {
    async fn start(installed: Option<&Made>) -> Offered {
        let network = Network::new();
        let (install, mut core) = device(&network, DeviceKind::Laptop, installed, plenty).await;
        // Its name is what `Played` expects of a core.
        core.client.rename(None, "PC").await.unwrap();
        let sender = Played::paired(&network, &mut core, hello("Laptop")).await;
        Offered {
            network,
            core,
            sender,
            _install: install,
        }
    }

    async fn offer(&self, offer: &Offer) -> (Said, Stream) {
        let mut stream = self
            .sender
            .say(&self.core, OTHER, json!({"update": offer}))
            .await;
        (heard(&mut stream).await, stream)
    }
}

/// The next thing said that is not that it is still at it.
async fn heard(stream: &mut Stream) -> Said {
    loop {
        let message = timeout(TIMEOUT, frame::read::<Value>(&mut stream.recv)).await;
        let message = message.expect("nothing was said").unwrap();
        let said = serde_json::from_value(message["said"].clone()).unwrap();
        if said != Said::Working {
            return said;
        }
    }
}

fn wanted(said: Said) -> Vec<String> {
    match said {
        Said::Want { files } => files,
        said => panic!("{said:?}"),
    }
}

fn why_not(said: Said) -> String {
    match said {
        Said::Refused(why) => why,
        said => panic!("{said:?}"),
    }
}

#[tokio::test]
async fn devices_with_different_link_versions_pass_one_on() {
    let old = made(1000, "old");
    let offered = Offered::start(Some(&old)).await;
    let new = made(2000, "new");
    let (said, mut stream) = offered.offer(&new.offer()).await;
    // The helper and Electron are there already.
    let files = wanted(said);
    assert_eq!(
        files,
        [
            "programs/feresa.exe",
            "programs/feresa-core.exe",
            "window/resources/app/main.cjs"
        ]
    );
    for path in &files {
        stream.send.write_all(new.content(path)).await.unwrap();
    }
    let work = AtWork::default();
    let built_ms = 2000;
    assert_eq!(heard(&mut stream).await, Said::Waits { built_ms, work });
    assert!(new.is_staged(&offered.core));

    // Asked again, it says what that waits for.
    let id = offered.core.core().devices.by_name("Laptop").unwrap().id;
    receiving(&offered.core, &id, "m1").await;
    let (said, _) = offered.offer(&new.offer()).await;
    let work = AtWork { moves: 1, ..work };
    assert_eq!(said, Said::Waits { built_ms, work });
}

#[tokio::test]
async fn a_pc_offers_to_a_laptop_of_another_link_version() {
    let network = Network::new();
    let old = made(1000, "old");
    let (_install, mut pc) = device(&network, DeviceKind::Desktop, Some(&old), plenty).await;
    let mut laptop = Played::paired(&network, &mut pc, hello("Laptop")).await;
    let mut greeting = hello("Laptop");
    greeting["built_ms"] = json!(500);
    let greeting = json!({"ask": {"hello": greeting}});
    laptop.ask(&pc, OTHER, greeting).await;
    let (asked, mut stream) = laptop.asked().await;
    let offer: Offer = serde_json::from_value(asked["said"]["update"].clone()).unwrap();
    assert_eq!(offer, old.offer());
    let work = json!({"agents": 2, "of_a_later_version": 1});
    let waits = json!({"waits": {"built_ms": 1000, "work": work}});
    reply(&mut stream, OTHER, waits).await;
    let two_agents = |all: &Devices| {
        let work = AtWork {
            agents: 2,
            ..AtWork::default()
        };
        update(all).is_some_and(|it| it.state == DeviceUpdateState::Waiting { work })
    };
    pc.client.until(two_agents).await;
}

#[tokio::test]
async fn one_that_is_cut_off_or_changed_on_the_way_leaves_nothing() {
    let mut offered = Offered::start(None).await;
    let new = made(2000, "new");
    let first = new.content("programs/feresa.exe").to_owned();

    let (said, mut stream) = offered.offer(&new.offer()).await;
    assert_eq!(wanted(said).len(), new.files.len());
    stream.send.write_all(&first).await.unwrap();
    stream.send.write_all(b"half of").await.unwrap();
    let work = offered.core.client.call::<CoreAtWork>(Empty {}).await;
    assert!(work.unwrap().arriving);
    let incoming = offered.core.data_dir().join("update.incoming");
    until("some of it is there", || {
        incoming.join("programs").join(PROGRAMS[1]).exists()
    })
    .await;
    let own = offered.sender.id_at(&offered.core);
    let id = offered.core.core().devices.by_name("Laptop").unwrap().id;
    offered.network.cut(peer(&id), own);
    until("nothing of it is left", || {
        leftovers(&offered.core).is_empty()
    })
    .await;
    offered.network.heal(peer(&id), own);
    offered.core.client.until_online(true).await;

    let (said, mut stream) = offered.offer(&new.offer()).await;
    wanted(said);
    let mut changed = first;
    changed[0] ^= 1;
    stream.send.write_all(&changed).await.unwrap();
    let why = why_not(heard(&mut stream).await);
    assert_eq!(why, "What was sent arrived damaged.");
    assert_eq!(leftovers(&offered.core), Vec::<PathBuf>::new());
}

#[tokio::test]
async fn one_put_in_on_the_pc_while_it_is_sent_goes_on_from_there() {
    let network = Network::new();
    let old = made(1000, "old");
    let (install, mut pc) = device(&network, DeviceKind::Desktop, Some(&old), plenty).await;
    let new = made(2000, "new");
    new.stage(&pc);
    let mut laptop = Played::paired(&network, &mut pc, hello("Laptop")).await;
    let mut greeting = hello("Laptop");
    greeting["built_ms"] = json!(500);
    let greeting = json!({"ask": {"hello": greeting}});
    laptop.ask(&pc, OTHER, greeting).await;
    let offered = |asked: &Value| asked["said"]["update"]["manifest"]["built_ms"] == 2000;
    let mut stream = loop {
        let (asked, stream) = laptop.asked().await;
        if offered(&asked) {
            break stream;
        }
    };

    new.write_programs(install.path(), "feresa-build.json");
    std::fs::remove_dir_all(pc.data_dir().join("update")).unwrap();
    let want = json!({"want": {"files": ["programs/feresa.exe"]}});
    reply(&mut stream, OTHER, want).await;
    let mut stream = loop {
        let (asked, stream) = laptop.asked().await;
        if offered(&asked) {
            break stream;
        }
    };
    let work = AtWork::default();
    let waits = json!({"waits": {"built_ms": 2000, "work": work}});
    reply(&mut stream, OTHER, waits).await;
    pc.client.until(waits_idle(2000)).await;
    let failed = |(_, data): &(String, Value)| {
        let state = &data["devices"][0]["update"]["state"];
        state["type"] == "failed"
    };
    assert!(!pc.client.heard.iter().any(failed));
}

#[tokio::test]
async fn a_chat_that_works_or_waits_for_an_answer_counts_as_work() {
    let network = Network::new();
    let (_install, mut laptop) = device(&network, DeviceKind::Laptop, None, plenty).await;
    let folder = feresa_testing::tempdir().unwrap();
    let path = folder.path().to_str().unwrap().to_owned();
    let added = laptop.client.call::<ProjectAdd>(ProjectAddParams { path });
    let project = added.await.unwrap().id;
    let store = &laptop.core().store;
    let session = store
        .call(move |db| {
            let place = sessions::Place::Folder { branch: None };
            Ok(sessions::create(db, &project, None, place)?.unwrap())
        })
        .await
        .unwrap();
    let thread = laptop
        .client
        .call::<ThreadCreate>(ThreadCreateParams {
            session_id: session.id,
            agent: AgentKind::Claude,
        })
        .await
        .unwrap()
        .id;
    for (status, agents) in [
        (ThreadStatus::Idle, 0),
        (ThreadStatus::Running, 1),
        (ThreadStatus::NeedsAnswer, 1),
        (ThreadStatus::NeedsApproval, 1),
        (ThreadStatus::Idle, 0),
    ] {
        let id = thread.clone();
        let store = &laptop.core().store;
        store
            .call(move |db| threads::set_status(db, &id, status).map(drop))
            .await
            .unwrap();
        let work = laptop.client.call::<CoreAtWork>(Empty {}).await.unwrap();
        assert_eq!(work.agents, agents, "{status:?}");
    }
}

#[tokio::test]
async fn an_older_or_the_same_version_is_not_taken() {
    let own = made(2000, "own");
    let offered = Offered::start(Some(&own)).await;
    for built_ms in [1000, 2000] {
        let (said, _) = offered.offer(&made(built_ms, "other").offer()).await;
        assert_eq!(said, Said::Has { built_ms: 2000 });
    }
    let waiting = made(4000, "waiting");
    waiting.stage(&offered.core);
    let (said, _) = offered.offer(&made(3000, "between").offer()).await;
    assert!(
        matches!(said, Said::Waits { built_ms: 4000, .. }),
        "{said:?}"
    );
    assert!(waiting.is_staged(&offered.core));
}

#[tokio::test]
async fn an_offer_that_does_not_fit_is_refused() {
    let offered = Offered::start(None).await;
    let good = made(2000, "new").offer();
    let with = |change: &dyn Fn(&mut Offer)| {
        let mut offer = good.clone();
        change(&mut offer);
        offer
    };
    let odd = "It is not put together as this device expects.";
    let climbs = |path: &'static str| with(&move |it| it.files[4].path = path.into());
    for (offer, wanted) in [
        (
            with(&|it| it.system = "macos-aarch64".into()),
            "It is for another kind of device.",
        ),
        (climbs("window/../../../up.exe"), odd),
        (climbs("window/a\\b"), odd),
        (climbs("window/C:x"), odd),
        (climbs("elsewhere/a"), odd),
        (climbs("programs/other.exe"), odd),
        (climbs("window/whole"), odd),
        (climbs("window/FERESA.exe"), odd),
        (with(&|it| it.manifest["window"] = json!("../up")), odd),
        (with(&|it| drop(it.files.remove(1))), odd),
        (with(&|it| it.files[1].sha256 = "0".repeat(64)), odd),
        (
            with(&|it| it.manifest["schema_version"] = json!(1)),
            "It was built from older code than the one that runs there.",
        ),
    ] {
        let (said, _) = offered.offer(&offer).await;
        assert_eq!(why_not(said), wanted, "{:?}", offer.files);
    }
    assert_eq!(leftovers(&offered.core), Vec::<PathBuf>::new());
}
