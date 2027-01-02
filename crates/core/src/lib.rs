//! The background program every Feresa client talks to.

mod areas;
mod awake;
pub mod backup;
mod browser_use;
mod build_files;
mod changes;
mod chats;
pub mod check_up;
pub mod claude_home;
pub mod claude_update;
mod commands;
mod copied;
pub mod devices;
pub mod drafts;
pub mod events;
mod finish;
mod git;
mod git_bash;
pub mod github;
mod guard;
mod handlers;
pub mod instance;
pub mod issue_picker;
mod issue_rules;
pub mod issue_writer;
mod landing;
mod leftovers;
pub mod live;
pub mod load;
mod local_issues;
pub mod made;
pub mod mcp;
#[doc(hidden)]
pub mod meanwhile;
#[doc(hidden)]
pub mod moves;
pub mod next;
mod once;
pub mod outside;
pub mod paths;
mod patience;
mod phone;
mod prefs;
mod programs;
mod project_icons;
mod rewind;
pub mod router;
pub mod runs;
mod server;
mod session_files;
mod session_work;
pub mod skills;
pub mod ssh;
mod start_settings;
mod starts;
pub mod store;
pub mod terminals;
pub mod threads;
pub mod titles;
pub mod trips;
pub mod unused;
pub mod updates;
mod work_through;
mod works_in;
mod worktrees;

pub use devices::ScreenPart;
pub use phone::{PhoneNet, PhoneWaits};
pub use threads::{Drivers, Policy};

use std::collections::VecDeque;
use std::fmt;
use std::io;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::Context;
use feresa_agents::host::{HelperOptions, HostKind, LocalHost, ProcessHost, take_over};
use feresa_link::Links;
use feresa_link::net::Bind;
use feresa_protocol::{
    DeviceKind, OnProjectChanged, OnSessionChanged, PROTOCOL_VERSION, RpcError, Session, SessionId,
};
use tokio::net::TcpListener;
use tokio::sync::{Notify, watch};
use tokio::task::{JoinError, JoinHandle};
use tokio::time::Instant;

use crate::backup::Restored;
use crate::browser_use::BrowserUse;
use crate::check_up::{Machine, ThisPc};
use crate::claude_home::{ClaudeHome, NoClaudeHome};
use crate::claude_update::{ClaudeReleases, ClaudeUpdates};
use crate::devices::Devices;
use crate::events::{EventBus, Outbox};
use crate::github::{GhRunner, SystemGh};
use crate::handlers::files::FilesListed;
use crate::instance::InstanceFile;
pub use crate::instance::InstanceLock;
use crate::issue_picker::{IssuePicker, NoIssuePicker};
use crate::issue_writer::{IssueWriter, NoIssueWriter};
pub use crate::landing::LandingTimes;
use crate::landing::Landings;
use crate::live::{LiveChildren, TakingBack};
use crate::load::{LoadMonitor, LoadSource};
use crate::moves::Moving;
use crate::next::{Process, Spare, Turn};
use crate::once::Once;
use crate::outside::{NoOutsideAdvisor, OutsideAdvisor};
use crate::phone::Phones;
use crate::router::{Router, internal, not_found};
pub use crate::runs::RunLimits;
use crate::runs::Runs;
use crate::session_work::SessionWork;
use crate::skills::{NoSkillLock, NoSkillReviewer, SkillLock, SkillReviewer, Skills};
use crate::ssh::{Ssh, SshSetup};
use crate::starts::Starts;
use crate::store::{Store, sessions};
use crate::terminals::Terminals;
use crate::threads::Threads;
use crate::titles::{NoTitler, Titler};
use crate::trips::Installer;
pub use crate::updates::UpdateTimes;
use crate::updates::Updates;
pub use crate::work_through::WorkThroughTimes;
use crate::work_through::WorkThroughs;

pub const DB_FILE: &str = "feresa.db";
const TERMINALS_DIR: &str = "terminals";
pub const TAPES_DIR: &str = "tapes";
const PHONE_CODE_LIFE: Duration = Duration::from_secs(5 * 60);
/// How long a hand-over waits for the requests that are being carried out.
const QUIET_WITHIN: Duration = Duration::from_secs(3);
const QUIET_POLL: Duration = Duration::from_millis(2);

pub struct CoreConfig {
    pub data_dir: PathBuf,
    /// Where `feresa.db` is snapshotted, outside the data folder so the backups outlive it.
    /// `None` makes no backups and restores none.
    pub backup_dir: Option<PathBuf>,
    pub dev: bool,
    /// `Origin` values a connection may carry. A connection without one (a native client) is
    /// always let in.
    pub allowed_origins: Vec<String>,
    /// A thread whose agent has no driver here answers `agent_missing`.
    pub drivers: Drivers,
    pub policy: Policy,
    /// Names each chat after its first message.
    pub titler: Arc<dyn Titler>,
    /// Writes an issue from the owner's words on the New issue page.
    pub issue_writer: Arc<dyn IssueWriter>,
    /// Picks which open issues Claude works on by itself.
    pub issue_picker: Arc<dyn IssuePicker>,
    /// Reviews a skill Claude proposes, before the owner approves it.
    pub skill_reviewer: Arc<dyn SkillReviewer>,
    /// Asked about a stranger's text on GitHub, and about each command that is held.
    pub outside_advisor: Arc<dyn OutsideAdvisor>,
    /// Where an approval of a skill is kept.
    pub skill_lock: Arc<dyn SkillLock>,
    /// Claude Code's own folder, `~/.claude`: where the skills for all projects are.
    pub claude_dir: PathBuf,
    /// Where chats and terminals run; `None` runs them in this process, with no tapes.
    pub host: Option<Arc<dyn ProcessHost>>,
    /// Reaching the host ended a helper with all it ran.
    pub ended_a_helper: bool,
    /// The data folder's lock, when it was taken before the host was reached; `start` takes it
    /// otherwise.
    pub lock: Option<InstanceLock>,
    /// The turn this core waited for, as the next one of an update; its lock is in there.
    pub turn: Option<Turn>,
    /// The core after this one failed, and this one goes on.
    pub went_back: bool,
    /// Runs `gh` for everything GitHub.
    pub gh: Arc<dyn GhRunner>,
    /// Keeps Claude Code on its newest release; `None` leaves it as it is.
    pub claude_releases: Option<Arc<dyn ClaudeReleases>>,
    /// Installs what Claude's commands miss, on the owner's click; `None` offers nothing.
    pub installer: Option<Arc<dyn Installer>>,
    /// Opens the link to the owner's other devices; `None` never does.
    pub links: Option<Arc<dyn Links>>,
    /// What `links` binds to, which says which addresses it can reach.
    pub link_bind: Bind,
    /// Whether Claude Code is signed in here, and where it keeps its conversations.
    pub claude_home: Arc<dyn ClaudeHome>,
    /// What this PC says of its tools and its power when it is checked.
    pub machine: Arc<dyn Machine>,
    /// The bytes that are free for Feresa on a folder's drive.
    pub free_space: fn(&Path) -> io::Result<u64>,
    /// What the commands of other devices may take of this one's disk.
    pub run_limits: RunLimits,
    /// Whether this is the owner's PC, which sends new versions, or a laptop, which gets them.
    pub device_kind: DeviceKind,
    /// Where Feresa's programs are; `None` neither sends versions nor takes them in.
    pub install_dir: Option<PathBuf>,
    pub update_times: UpdateTimes,
    pub work_through: WorkThroughTimes,
    /// How often Feresa looks whether it can have the next failure fixed by itself.
    pub trips_look_every: Duration,
    pub landing: LandingTimes,
    /// Where paired phones reach this core from.
    pub phone_net: PhoneNet,
    /// How long a code to pair a phone with may be used.
    pub phone_code_life: Duration,
    pub phone_waits: PhoneWaits,
    /// Stands in for Apple's push service; `None` is Apple itself.
    pub apple_push: Option<String>,
    /// Reads how busy the PC is; `None` reads nothing and warns nobody.
    pub load_source: Option<Arc<dyn LoadSource>>,
    /// Holds a folder for each session's temporary files.
    pub session_temps: PathBuf,
    /// Asked where `/tmp` is; `None` is the installed Git's.
    pub git_bash: Option<PathBuf>,
    /// How long counting a folder's size may take while someone waits for it.
    pub size_timeout: Duration,
    pub ssh: SshSetup,
    /// Shows this device's screen on the owner's other devices; `None` never does.
    pub screen: Option<Arc<dyn ScreenPart>>,
}

impl CoreConfig {
    pub fn new(data_dir: PathBuf, dev: bool) -> Self {
        let mut allowed_origins = vec![
            "http://tauri.localhost",
            "https://tauri.localhost",
            "tauri://localhost",
            "feresa://app",
        ];
        if dev {
            allowed_origins.extend(["http://localhost:1420", "http://127.0.0.1:1420"]);
        }
        let allowed_origins = allowed_origins.into_iter().map(str::to_owned).collect();
        // A dev core is told its folders, so that a test leaves nothing behind.
        let session_temps = if dev {
            data_dir.join("temp")
        } else {
            std::env::temp_dir().join("feresa-sessions")
        };
        let claude_dir = match std::env::var_os("USERPROFILE") {
            Some(home) if !dev => PathBuf::from(home).join(".claude"),
            _ => data_dir.join("claude"),
        };
        let mut ssh = SshSetup::of_this_pc();
        if dev {
            ssh.settings = data_dir.join("ssh").join("config");
            ssh.settings_named = true;
            ssh.downloads = data_dir.join("downloads");
        }
        CoreConfig {
            data_dir,
            backup_dir: None,
            dev,
            allowed_origins,
            drivers: Drivers::default(),
            policy: Policy::default(),
            titler: Arc::new(NoTitler),
            issue_writer: Arc::new(NoIssueWriter),
            issue_picker: Arc::new(NoIssuePicker),
            skill_reviewer: Arc::new(NoSkillReviewer),
            outside_advisor: Arc::new(NoOutsideAdvisor),
            skill_lock: Arc::new(NoSkillLock),
            claude_dir,
            host: None,
            ended_a_helper: false,
            lock: None,
            turn: None,
            went_back: false,
            gh: Arc::new(SystemGh::new()),
            claude_releases: None,
            installer: None,
            links: None,
            link_bind: Bind::Lan,
            claude_home: Arc::new(NoClaudeHome),
            machine: Arc::new(ThisPc),
            free_space: paths::free_space,
            run_limits: RunLimits::default(),
            device_kind: devices::kind_of_this_device(),
            install_dir: None,
            update_times: UpdateTimes::default(),
            work_through: WorkThroughTimes::default(),
            trips_look_every: Duration::from_secs(30),
            landing: LandingTimes::default(),
            phone_net: PhoneNet::Off,
            phone_code_life: PHONE_CODE_LIFE,
            phone_waits: PhoneWaits::default(),
            apple_push: None,
            load_source: None,
            session_temps,
            git_bash: None,
            size_timeout: made::SIZE_TIMEOUT,
            ssh,
            screen: None,
        }
    }

    /// Whether the sessions' temp folders are all this core's: one with a data folder of its own
    /// shares them with the owner's.
    pub(crate) fn owns_temps(&self) -> bool {
        self.session_temps.starts_with(&self.data_dir)
            || self.data_dir == paths::default_data_dir(self.dev)
    }

    /// Where the tapes of agents running in the helper are kept.
    pub fn tapes_dir(&self) -> PathBuf {
        self.data_dir.join(TAPES_DIR)
    }
}

#[cfg(test)]
mod config_tests {
    use super::*;

    #[test]
    fn only_a_core_with_temp_folders_of_its_own_owns_them() {
        let elsewhere = || PathBuf::from(r"Q:\data");
        assert!(CoreConfig::new(elsewhere(), true).owns_temps());
        assert!(!CoreConfig::new(elsewhere(), false).owns_temps());
        assert!(CoreConfig::new(paths::default_data_dir(false), false).owns_temps());
    }
}

pub struct Core {
    pub config: CoreConfig,
    pub store: Store,
    pub events: EventBus,
    pub threads: Arc<Threads>,
    title_calls: Arc<tokio::sync::Semaphore>,
    pub(crate) issue_runs: issue_writer::Runs,
    pub(crate) outside_asking: outside::Asking,
    pub(crate) outside_merges: outside::Merges,
    pub(crate) outside_changes: outside::Changes,
    pub(crate) skills: Skills,
    pub(crate) session_work: SessionWork,
    pub terminals: Terminals,
    pub(crate) ssh: Ssh,
    pub host: Arc<dyn ProcessHost>,
    /// The children the host still ran at start whose chat or terminal is still here, until
    /// those take them back.
    pub live: Mutex<Option<LiveChildren>>,
    taking_back: watch::Sender<TakingBack>,
    pub github_images: github::Images,
    pub(crate) pull_lookups: github::PullLookups,
    /// The last delete checks by id, newest first: what "Delete anyway" agrees to.
    pub(crate) told_losses: Mutex<VecDeque<(String, worktrees::Losses)>>,
    /// Held from finding out whether a deleted session's folder is shared until its row is gone.
    pub(crate) worktree_removals: tokio::sync::Mutex<()>,
    pub(crate) starts: Starts,
    /// Woken when a session leaves a folder to be deleted.
    pub(crate) leftover_added: Notify,
    pub(crate) claude_updates: ClaudeUpdates,
    pub(crate) trips: trips::Trips,
    pub devices: Devices,
    pub(crate) moving: Moving,
    pub(crate) runs: Runs,
    pub(crate) updates: Updates,
    pub(crate) phones: Phones,
    pub(crate) icons: Arc<project_icons::Icons>,
    pub(crate) load: Arc<LoadMonitor>,
    pub(crate) browser: BrowserUse,
    pub(crate) commands: made::Commands,
    pub(crate) programs: programs::Programs,
    pub(crate) work_throughs: WorkThroughs,
    pub(crate) landings: Landings,
    pub(crate) once: Once,
    pub(crate) files_listed: FilesListed,
    /// Woken by `core.shutdown`; whoever runs the core stops it with `Stop::Quit`.
    pub shutdown: Notify,
    /// Woken by `core.handover`; whoever runs the core stops it with `Stop::Handover`.
    pub handover: Notify,
    handing_over: AtomicBool,
    /// Read by every request while it is carried out, so a hand-over can wait until none is.
    pub(crate) asked: Arc<tokio::sync::RwLock<()>>,
    /// The core that waits for this one to hand over.
    next: Mutex<Option<Process>>,
    /// When this core started from a backup because the database was missing: the time that
    /// backup was made.
    pub restored_from_ms: Option<i64>,
}

impl Core {
    pub(crate) fn begin_handover(&self) {
        self.handing_over.store(true, Ordering::SeqCst);
        // A stored permit, so the stop happens even if nothing is waiting for it yet.
        self.handover.notify_one();
    }

    /// Hands over to `next` in a moment in which nothing is being asked; false when none came.
    pub(crate) async fn hand_over_to(&self, next: Process) -> bool {
        let until = Instant::now() + QUIET_WITHIN;
        loop {
            if let Ok(_quiet) = self.asked.try_write() {
                *lock(&self.next) = Some(next);
                self.begin_handover();
                return true;
            }
            if Instant::now() >= until {
                return false;
            }
            tokio::time::sleep(QUIET_POLL).await;
        }
    }

    /// From then on every request answers `unavailable`.
    pub(crate) fn handing_over(&self) -> bool {
        self.handing_over.load(Ordering::SeqCst)
    }

    pub(crate) async fn session(&self, id: &SessionId) -> Result<Session, RpcError> {
        let id = id.clone();
        self.store
            .call(move |db| sessions::get(db, &id))
            .await
            .map_err(internal)?
            .ok_or_else(|| not_found("That session does not exist."))
    }

    /// Runs `f` on the database and sends what it put in the outbox while the database is
    /// still held, so broadcasts go out in the order their changes were committed. Nothing is
    /// sent when `f` fails.
    pub async fn commit<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut rusqlite::Connection, &mut Outbox) -> anyhow::Result<T> + Send + 'static,
    ) -> anyhow::Result<T> {
        let (events, threads) = (self.events.clone(), self.threads.clone());
        let icons = self.icons.clone();
        self.store
            .call(move |db| {
                let mut outbox = Outbox::default();
                let value = f(db, &mut outbox)?;
                let of_a_session = outbox.tells_of::<OnSessionChanged>();
                let of_a_project = outbox.tells_of::<OnProjectChanged>();
                events.publish(outbox);
                if of_a_session {
                    threads.session_changed();
                }
                if of_a_project {
                    icons.look_again();
                }
                Ok(value)
            })
            .await
    }
}

pub struct RunningCore {
    pub port: u16,
    pub token: String,
    pub core: Arc<Core>,
    stop: watch::Sender<bool>,
    server: JoinHandle<()>,
    background: Vec<JoinHandle<()>>,
    /// What writes in chats by itself: the work through issues, and the merges.
    work_throughs: JoinHandle<()>,
    load: JoinHandle<()>,
    lock: InstanceLock,
}

impl RunningCore {
    /// Returns once a client has asked the core to stop.
    pub async fn shutdown_requested(&self) {
        self.core.shutdown.notified().await;
    }

    /// Returns once a client has asked the core to hand over to the next one.
    pub async fn handover_requested(&self) {
        self.core.handover.notified().await;
    }

    /// Closes every connection, saves every loaded thread and writes every terminal's
    /// scrollback, then ends or leaves the children as `how` says, closes the link to other
    /// devices, backs up the database, removes `core.json` and releases the instance lock.
    ///
    /// A core that hands over to one that waits lets that one begin before it does what takes
    /// time, and answers with what it needs to go on if that one fails.
    pub async fn stop(self, how: Stop) -> Option<Spare> {
        let RunningCore {
            core,
            stop,
            server,
            background,
            work_throughs,
            load,
            lock,
            ..
        } = self;
        let mut next = None;
        if how == Stop::Handover {
            core.handing_over.store(true, Ordering::SeqCst);
            next = crate::lock(&core.next).take();
        }
        let _ = stop.send(true);
        // Before the chats are let go, which would otherwise look like ended ones.
        work_throughs.abort();
        let _ = work_throughs.await;
        core.issue_runs.close();
        core.outside_asking.close();
        core.skills.close();
        core.threads.refuse_freezes();
        // Before the chats are let go, which would otherwise look like the end of their turns.
        core.moving.stop().await;
        core.claude_updates.stop();
        // Beside the rest, so waiting for a device that does not answer adds little to a stop.
        let unlinked = tokio::spawn({
            let core = core.clone();
            async move { Devices::close(&core).await }
        });
        // Before the chats are saved: a phone's request could load one again after that.
        let making = core.config.phone_waits.making;
        let served = |ended: Result<(), JoinError>| {
            if let Err(err) = ended {
                tracing::error!("the server task failed: {err}");
            }
        };
        // Nothing is being asked in a hand-over to a core that waits, so its connections can
        // close by themselves.
        let server = match next {
            Some(_) => {
                core.phones.let_go(making).await;
                Some(server)
            }
            None => {
                let (server, ()) = tokio::join!(server, core.phones.stop(making));
                served(server);
                None
            }
        };
        core.ssh.transfers.stop_all().await;
        match how {
            Stop::Quit => {
                core.terminals.shutdown().await;
                core.threads.shutdown().await;
                core.host.shutdown().await;
            }
            Stop::Handover | Stop::Interrupted => {
                // Before the host is left, so every Saved goes out ahead of the Detach.
                core.threads.handover().await;
                core.terminals.handover().await;
                if how == Stop::Handover {
                    core.host.detach().await;
                } else {
                    // The helper then keeps the children and starts a core again.
                    core.host.leave().await;
                }
            }
        }
        for task in std::iter::once(load).chain(background) {
            task.abort();
            let _ = task.await;
        }
        let unlinked = async {
            if let Err(err) = unlinked.await {
                tracing::error!("closing the link to other devices failed: {err}");
            }
        };
        if let Some(next) = next {
            if core.config.went_back {
                // It would otherwise read as if the next core had failed.
                next::forget_going_back(&core.config.data_dir);
            }
            match core.store.hand_to(next.pid).await {
                Ok(()) => {
                    // Its core.json stays: the next core puts its own in its place, and until
                    // then it says that one has not begun.
                    drop(lock);
                    tracing::info!(next = next.pid, "handed over");
                    let data_dir = core.config.data_dir.clone();
                    // The spare watches the next core from here on, whatever these still wait for.
                    tokio::spawn(async move {
                        let closed = async {
                            if let Some(server) = server {
                                served(server.await);
                            }
                        };
                        tokio::join!(closed, core.phones.close(), unlinked);
                    });
                    return Some(Spare { data_dir, next });
                }
                Err(err) => tracing::error!("cannot give the next core its turn: {err:#}"),
            }
        }
        unlinked.await;
        // Before core.json goes, so an update waiting for that finds the snapshot made.
        core.store.back_up().await;
        let data_dir = core.config.data_dir.clone();
        match tokio::task::spawn_blocking(move || instance::remove_instance_file(&data_dir)).await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => tracing::error!("cannot remove {}: {err}", instance::INSTANCE_FILE),
            Err(err) => tracing::error!("removing {} failed: {err}", instance::INSTANCE_FILE),
        }
        // Released only after core.json is gone, so this stop cannot remove the file of a core
        // that starts right after it.
        drop(lock);
        tracing::info!("core stopped");
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// Quit: every chat's agent and every shell ends.
    Quit,
    /// An update: the next core takes over the children.
    Handover,
    /// Ctrl+C: saved as for a handover, but the host is left without a word.
    Interrupted,
}

#[derive(Debug)]
pub enum StartError {
    AlreadyRunning,
    Other(anyhow::Error),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StartError::AlreadyRunning => {
                f.write_str("another Feresa core is already running on this data folder")
            }
            StartError::Other(err) => write!(f, "{err:#}"),
        }
    }
}

impl std::error::Error for StartError {}

impl From<anyhow::Error> for StartError {
    fn from(err: anyhow::Error) -> Self {
        StartError::Other(err)
    }
}

/// Where this core's agents and shells run.
pub struct OpenedHost {
    pub host: Arc<dyn ProcessHost>,
    /// For `CoreConfig::ended_a_helper`.
    pub ended_a_helper: bool,
}

/// The data folder's helper, started when none runs. With no helper to be had this core runs the
/// children in its own process, where they end with it. It must not start while a helper it
/// cannot reach still runs them: it would resume their chats a second time.
pub async fn open_host(opts: HelperOptions) -> Result<OpenedHost, StartError> {
    let taken = take_over(opts).await.context("taking over the helper")?;
    let host: Arc<dyn ProcessHost> = match taken.host {
        Some(helper) => helper,
        None => {
            tracing::error!("no helper can be started, so agents and terminals run in the core");
            LocalHost::new(None)
        }
    };
    Ok(OpenedHost {
        host,
        ended_a_helper: taken.ended_one,
    })
}

/// Takes the data folder's lock. A core takes it before it reaches the helper: connecting takes
/// the helper from whichever core holds it, so a second core must not get that far.
pub fn lock_data_dir(data_dir: &Path) -> Result<InstanceLock, StartError> {
    std::fs::create_dir_all(data_dir)
        .with_context(|| format!("creating {}", data_dir.display()))?;
    instance::lock(data_dir)
}

/// Binds 127.0.0.1 on a free port, takes the instance lock unless the config holds it, writes
/// core.json, serves.
pub async fn start(mut config: CoreConfig, router: Router) -> Result<RunningCore, StartError> {
    let data_dir = config.data_dir.clone();
    let backup_dir = config.backup_dir.clone();
    let (taken, waited) = match config.turn.take() {
        Some(turn) => (Some(turn.lock), Some((turn.listener, turn.token))),
        None => (config.lock.take(), None),
    };
    let in_update = waited.is_some();
    let (lock, store, restored) =
        tokio::task::spawn_blocking(move || open_data_dir(&data_dir, backup_dir, taken))
            .await
            .context("opening the data folder failed")??;
    store.take_turn(&config.data_dir.join(DB_FILE)).await?;

    let (listener, token) = match waited {
        Some(waited) => waited,
        None => {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                .await
                .context("binding 127.0.0.1")?;
            (listener, instance::new_token()?)
        }
    };
    let port = listener
        .local_addr()
        .context("reading the bound port")?
        .port();
    let host = config
        .host
        .clone()
        .unwrap_or_else(|| LocalHost::new(None) as Arc<dyn ProcessHost>);
    let reported = live::sort(host.children());
    let live = store.call(move |db| live::known(db, reported)).await?;
    let strays = live.unknown.clone();
    let ssh = Ssh::new(config.ssh.clone());
    let terminals = Terminals::new(config.data_dir.join(TERMINALS_DIR));
    let github_images = github::Images::new(config.data_dir.join("cache").join("github-images"));
    let (kind, install_dir) = (config.device_kind, config.install_dir.clone());
    let runs_folder = runs::usual_folder(&config);
    let devices = store
        .call(move |db| {
            let built_ms = install_dir.as_deref().and_then(updates::installed_ms);
            Ok(Devices::load(db, kind, built_ms, runs_folder))
        })
        .await?;
    let claude_updates = ClaudeUpdates::new(config.claude_releases.clone());
    let phones = Phones::new(
        config.phone_net,
        config.phone_code_life,
        config.apple_push.clone(),
    );
    let load = LoadMonitor::new(config.load_source.clone(), &config.policy);
    let taking_back = if config.ended_a_helper {
        TakingBack::NotAll
    } else {
        TakingBack::Going
    };
    let core = Arc::new(Core {
        config,
        store,
        events: EventBus::default(),
        threads: Arc::default(),
        title_calls: Arc::new(tokio::sync::Semaphore::new(titles::MAX_CALLS)),
        issue_runs: issue_writer::Runs::default(),
        outside_asking: outside::Asking::default(),
        outside_merges: outside::Merges::default(),
        outside_changes: outside::Changes::default(),
        skills: Skills::default(),
        session_work: SessionWork::default(),
        terminals,
        ssh,
        host,
        live: Mutex::new(Some(live)),
        taking_back: watch::Sender::new(taking_back),
        github_images,
        pull_lookups: github::PullLookups::default(),
        told_losses: Mutex::default(),
        worktree_removals: tokio::sync::Mutex::new(()),
        starts: Starts::default(),
        leftover_added: Notify::new(),
        claude_updates,
        trips: trips::Trips::default(),
        devices,
        moving: Moving::default(),
        runs: Runs::default(),
        updates: Updates::default(),
        phones,
        icons: Arc::default(),
        load,
        browser: BrowserUse::default(),
        commands: made::Commands::default(),
        programs: programs::Programs::default(),
        work_throughs: WorkThroughs::default(),
        landings: Landings::default(),
        once: Once::default(),
        files_listed: FilesListed::default(),
        shutdown: Notify::new(),
        handover: Notify::new(),
        handing_over: AtomicBool::new(false),
        asked: Arc::default(),
        next: Mutex::default(),
        restored_from_ms: restored.map(|restored| restored.made_ms),
    });
    if !strays.is_empty() {
        let host = core.host.clone();
        tokio::spawn(live::end_strays(Arc::downgrade(&core), host, strays));
    }
    core.terminals.start(&core).await?;
    core.threads.start(&core);
    ClaudeUpdates::start(&core);
    moves::recover(&core).await;
    skills::recover(&core).await;
    let router = Arc::new(router);
    if let Err(err) = core.phones.start(&core, router.clone()).await {
        tracing::error!("phones cannot reach this core: {err:#}");
    }

    let instance = InstanceFile {
        port,
        token: token.clone(),
        pid: std::process::id(),
        protocol_version: PROTOCOL_VERSION,
        helper: core.host.kind() == HostKind::Helper,
        went_back: core.config.went_back,
    };
    let data_dir = core.config.data_dir.clone();
    tokio::task::spawn_blocking(move || instance.write(&data_dir))
        .await
        .context("writing the instance file failed")??;

    let (stop, stopped) = watch::channel(false);
    let shared = Arc::new(server::Shared {
        core: core.clone(),
        router: router.clone(),
        token: token.clone(),
    });
    let server = tokio::spawn(server::serve(listener, shared, stopped));
    let backups = core
        .config
        .backup_dir
        .is_some()
        .then(|| tokio::spawn(back_up_at_start(core.clone(), in_update)));
    let mut background = vec![
        tokio::spawn(leftovers::keep_sweeping(core.clone())),
        tokio::spawn(build_files::keep_small(core.clone())),
        tokio::spawn(unused::keep_clearing(core.clone())),
        tokio::spawn(runs::keep_small(core.clone())),
        tokio::spawn(runs::show_tasks(core.clone())),
        tokio::spawn(programs::keep_telling(core.clone())),
        tokio::spawn(updates::keep_sending(core.clone())),
        tokio::spawn(project_icons::keep(core.clone())),
    ];
    background.extend(backups);
    let of_work = core.clone();
    let work_throughs = tokio::spawn(async move {
        tokio::join!(
            work_through::keep_going(of_work.clone()),
            trips::keep_going(of_work.clone()),
            landing::keep_going(of_work)
        );
    });
    let load = core.load.start(&core);
    let of_browser = Arc::downgrade(&core);
    core.events.on_disconnect(move |conn| {
        if let Some(core) = of_browser.upgrade() {
            core.browser.left(conn);
        }
    });
    // Last, so a start that fails leaves no agent running; and in the background, so the
    // socket answers while the cut-off turns are resumed.
    core.phones.open(&core);
    core.threads.recover(&core);
    Devices::start(&core, router);
    tracing::info!(port, dev = core.config.dev, data_dir = %core.config.data_dir.display(), "core started");
    Ok(RunningCore {
        port,
        token,
        core,
        stop,
        server,
        background,
        work_throughs,
        load,
        lock,
    })
}

/// An update makes a backup before it lets this core start.
async fn back_up_at_start(core: Arc<Core>, in_update: bool) {
    if !in_update && core.store.opened_unsaved() {
        core.store.back_up().await;
    }
}

/// Takes the lock before touching anything else, so a second core changes nothing. A database
/// that is missing while backups exist is put back from the newest good one.
fn open_data_dir(
    data_dir: &Path,
    backup_dir: Option<PathBuf>,
    taken: Option<InstanceLock>,
) -> Result<(InstanceLock, Store, Option<Restored>), StartError> {
    let lock = match taken {
        Some(lock) => lock,
        None => lock_data_dir(data_dir)?,
    };
    let db_path = data_dir.join(DB_FILE);
    let restored = match &backup_dir {
        Some(dir) => restore_if_missing(&db_path, dir),
        None => None,
    };
    let store = Store::open(&db_path, backup_dir)?;
    issue_writer::delete_left_files(data_dir);
    Ok((lock, store, restored))
}

/// A backup that cannot be put back is logged, and the core starts as on a first run; the
/// backups themselves are left as they are.
fn restore_if_missing(db_path: &Path, backup_dir: &Path) -> Option<Restored> {
    match db_path.try_exists() {
        Ok(false) => {}
        Ok(true) => return None,
        Err(err) => {
            tracing::error!("cannot tell whether {} exists: {err}", db_path.display());
            return None;
        }
    }
    match backup::restore(db_path, backup_dir) {
        Ok(Some(restored)) => {
            tracing::error!(
                from = %restored.from.display(),
                "{} was missing, so the newest good backup was put in its place",
                db_path.display()
            );
            Some(restored)
        }
        Ok(None) => None,
        Err(err) => {
            tracing::error!(
                "{} is missing and no backup could be put back: {err:#}",
                db_path.display()
            );
            None
        }
    }
}

pub fn base_router() -> Router {
    let mut router = Router::new();
    handlers::register(&mut router);
    router
}

/// The guarded values stay consistent even if a holder panicked.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
