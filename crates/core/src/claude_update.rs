//! Keeps the installed Claude Code on its newest release, so a model Anthropic ships is offered
//! as soon as Feresa opens: checked when the core starts, when a window connects, and hourly.
//! While an update runs, chats starting their Claude wait for it, up to `HOLD_MAX`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use feresa_agents::update::{installed_by_winget, update_claude};
use feresa_agents::{AgentDriver, Install};
use feresa_protocol::AgentKind;
use futures_util::future::BoxFuture;
use tokio::sync::{OwnedMutexGuard, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, MissedTickBehavior};
use ureq::Agent;

use crate::Core;
use crate::github::images;
use crate::threads::Drivers;

/// The version of the newest release, as Claude Code's own updater reads it.
const LATEST_URL: &str = "https://downloads.claude.ai/claude-code-releases/latest";
const LATEST_TIMEOUT: Duration = Duration::from_secs(5);
const EVERY: Duration = Duration::from_secs(60 * 60);
/// A window connecting checks again only once this long has passed since the last check.
const WINDOW_GAP: Duration = Duration::from_secs(60);
/// How long a chat's start waits for an update before it starts on the version there is.
pub(crate) const HOLD_MAX: Duration = Duration::from_secs(3 * 60);
/// An update still running after this is no longer waited for; it carries on by itself.
const UPDATE_MAX: Duration = Duration::from_secs(15 * 60);
/// An update that did not reach a release is tried again for it only after this. A held one
/// failing is rare and worth another try soon; winget lags behind Anthropic's releases by days.
const RETRY_HELD: Duration = Duration::from_secs(60 * 60);
const RETRY_WINGET: Duration = Duration::from_secs(6 * 60 * 60);

/// Where the newest version comes from and how the install is updated; tests give their own.
pub trait ClaudeReleases: Send + Sync + 'static {
    fn latest(&self) -> BoxFuture<'static, Result<String, String>>;
    /// Runs the install's own updater; Ok once it exited cleanly.
    fn update(&self, install: Install) -> BoxFuture<'static, Result<(), String>>;
}

/// Anthropic's release list and Claude Code's own updater, with its output in `log`.
pub struct Releases {
    agent: Agent,
    log: PathBuf,
}

impl Releases {
    pub fn new(log: PathBuf) -> Self {
        let agent = Agent::config_builder()
            .tls_config(images::tls())
            .http_status_as_error(false)
            .timeout_global(Some(LATEST_TIMEOUT))
            .user_agent("Feresa")
            .build()
            .new_agent();
        Releases { agent, log }
    }
}

impl ClaudeReleases for Releases {
    fn latest(&self) -> BoxFuture<'static, Result<String, String>> {
        let agent = self.agent.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || read_latest(&agent))
                .await
                .map_err(|err| err.to_string())?
        })
    }

    fn update(&self, install: Install) -> BoxFuture<'static, Result<(), String>> {
        let log = self.log.clone();
        Box::pin(async move { update_claude(&install, &log).await })
    }
}

fn read_latest(agent: &Agent) -> Result<String, String> {
    let mut response = agent
        .get(LATEST_URL)
        .call()
        .map_err(|err| err.to_string())?;
    if !response.status().is_success() {
        return Err(format!("{LATEST_URL} answered {}", response.status()));
    }
    let text = response
        .body_mut()
        .with_config()
        .limit(64)
        .read_to_string()
        .map_err(|err| err.to_string())?;
    let latest = text.trim();
    if numbers(latest).is_none() {
        return Err(format!("{LATEST_URL} answered {latest:?}"));
    }
    Ok(latest.to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Hold {
    Open,
    Checking { since: Instant },
    Updating { to: String, since: Instant },
}

pub struct ClaudeUpdates {
    releases: Option<Arc<dyn ClaudeReleases>>,
    hold: watch::Sender<Hold>,
    flight: Arc<tokio::sync::Mutex<Tried>>,
    last_check: Mutex<Option<Instant>>,
    /// Why the last update that held chats failed, until the next one.
    failure: Mutex<Option<String>>,
    hourly: Mutex<Option<JoinHandle<()>>>,
    /// The core is stopping: nothing holds chats any more, so each can save and stop.
    stopped: AtomicBool,
}

/// The last release an update did not reach, and when it may be tried again.
#[derive(Default)]
struct Tried(Option<(String, Instant)>);

impl Tried {
    fn lately(&self, latest: &str) -> bool {
        self.0
            .as_ref()
            .is_some_and(|(version, until)| version == latest && Instant::now() < *until)
    }
}

impl ClaudeUpdates {
    pub(crate) fn new(releases: Option<Arc<dyn ClaudeReleases>>) -> Self {
        ClaudeUpdates {
            releases,
            hold: watch::Sender::new(Hold::Open),
            flight: Arc::default(),
            last_check: Mutex::new(None),
            failure: Mutex::new(None),
            hourly: Mutex::new(None),
            stopped: AtomicBool::new(false),
        }
    }

    pub(crate) fn watch(&self) -> watch::Receiver<Hold> {
        self.hold.subscribe()
    }

    pub(crate) fn failure(&self) -> Option<String> {
        lock(&self.failure).clone()
    }

    /// Checks at once, then hourly. The hold is on before this returns, so no chat starts on
    /// an old version first.
    pub(crate) fn start(core: &Arc<Core>) {
        if core.claude_updates.releases.is_none() {
            return;
        }
        check_soon(core, Duration::ZERO, true);
        let hourly_core = core.clone();
        let hourly = tokio::spawn(async move {
            let mut every = tokio::time::interval_at(Instant::now() + EVERY, EVERY);
            every.set_missed_tick_behavior(MissedTickBehavior::Delay);
            loop {
                every.tick().await;
                check_soon(&hourly_core, Duration::ZERO, false);
            }
        });
        *lock(&core.claude_updates.hourly) = Some(hourly);
    }

    pub(crate) fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        if let Some(hourly) = lock(&self.hourly).take() {
            hourly.abort();
        }
        self.hold.send_replace(Hold::Open);
    }

    /// Read under the watch's lock, which `stop` takes after it marks the core stopping.
    fn hold(&self, hold: Hold) {
        self.hold.send_if_modified(|now| {
            if hold != Hold::Open && self.stopped.load(Ordering::SeqCst) {
                return false;
            }
            *now = hold;
            true
        });
    }

    pub(crate) fn window_connected(core: &Arc<Core>) {
        check_soon(core, WINDOW_GAP, true);
    }
}

/// Checks now, after any check already under way, and returns once it is done.
pub async fn check_claude_code(core: &Arc<Core>) {
    if core.claude_updates.releases.is_none() {
        return;
    }
    let flight = core.claude_updates.flight.clone().lock_owned().await;
    *lock(&core.claude_updates.last_check) = Some(Instant::now());
    core.claude_updates.hold(Hold::Checking {
        since: Instant::now(),
    });
    check(core, flight).await;
}

/// Starts a check in the background, unless one is under way or the last began within `gap`.
/// With `hold`, chats starting meanwhile wait for it: as Feresa opens, a new model is the likely
/// reason, and the check takes a moment. A winget install is never held for, since winget lags.
fn check_soon(core: &Arc<Core>, gap: Duration, hold: bool) {
    let updates = &core.claude_updates;
    if updates.releases.is_none() {
        return;
    }
    let Ok(flight) = updates.flight.clone().try_lock_owned() else {
        return;
    };
    {
        let mut last = lock(&updates.last_check);
        if last.is_some_and(|at| at.elapsed() < gap) {
            return;
        }
        *last = Some(Instant::now());
    }
    let ours = core
        .config
        .drivers
        .get(AgentKind::Claude)
        .and_then(|driver| {
            driver
                .install()
                .map(|install| !installed_by_winget(&install.exe))
        });
    if hold && ours != Some(false) {
        updates.hold(Hold::Checking {
            since: Instant::now(),
        });
    }
    let core = core.clone();
    tokio::spawn(async move { check(&core, flight).await });
}

/// Opens the hold when dropped, so a check that fails or panics never leaves chats waiting.
struct Reopen<'a>(&'a watch::Sender<Hold>);

impl Drop for Reopen<'_> {
    fn drop(&mut self) {
        self.0.send_replace(Hold::Open);
    }
}

async fn check(core: &Arc<Core>, mut tried: OwnedMutexGuard<Tried>) {
    let updates = &core.claude_updates;
    let _reopen = Reopen(&updates.hold);
    let Some(releases) = updates.releases.clone() else {
        return;
    };
    let drivers = &core.config.drivers;
    let Some(driver) = drivers.find(AgentKind::Claude).await else {
        return;
    };
    let Some(found) = driver.install().cloned() else {
        return;
    };
    let latest = match tokio::time::timeout(LATEST_TIMEOUT, releases.latest()).await {
        Ok(Ok(latest)) => latest,
        Ok(Err(err)) => {
            tracing::warn!("cannot read Claude Code's newest version: {err}");
            return;
        }
        Err(_) => {
            tracing::warn!(
                "no answer about Claude Code's newest version within {LATEST_TIMEOUT:?}"
            );
            return;
        }
    };
    if !newer(&latest, &found.version) || tried.lately(&latest) {
        return;
    }
    // It may have been updated outside Feresa since it was found.
    let (driver, installed) = find_again(drivers, driver, found.clone()).await;
    if !newer(&latest, &installed.version) {
        if installed.version != found.version {
            program_changed(core);
        }
        return;
    }
    let held = !installed_by_winget(&installed.exe);
    updates.hold(if held {
        Hold::Updating {
            to: latest.clone(),
            since: Instant::now(),
        }
    } else {
        Hold::Open
    });
    tracing::info!(from = %installed.version, to = %latest, "updating Claude Code");
    let result = match tokio::time::timeout(UPDATE_MAX, releases.update(installed.clone())).await {
        Ok(result) => result,
        Err(_) => Err(format!("the update is still running after {UPDATE_MAX:?}")),
    };
    let (_, after) = find_again(drivers, driver, installed.clone()).await;
    let retry = if held { RETRY_HELD } else { RETRY_WINGET };
    let failure = match result {
        Ok(()) if !newer(&latest, &after.version) => {
            tracing::info!(version = %after.version, "Claude Code is up to date");
            None
        }
        // Claude Code's own updater follows the owner's release channel, which may trail.
        Ok(()) => {
            tracing::info!(version = %after.version, %latest, "Claude Code's updater stayed behind the newest release");
            tried.0 = Some((latest, Instant::now() + retry));
            None
        }
        Err(err) => {
            tracing::warn!("updating Claude Code failed: {err}");
            tried.0 = Some((latest, Instant::now() + retry));
            held.then_some(err)
        }
    };
    *lock(&updates.failure) = failure;
    if after.version != found.version {
        program_changed(core);
    }
}

/// Finds the program afresh; the old driver stays when it cannot be found now.
async fn find_again(
    drivers: &Drivers,
    old: Arc<dyn AgentDriver>,
    install: Install,
) -> (Arc<dyn AgentDriver>, Install) {
    drivers.lost(&old);
    let Some(driver) = drivers.find(AgentKind::Claude).await else {
        drivers.register(old.clone());
        return (old, install);
    };
    let found = driver.install().cloned().unwrap_or(install);
    (driver, found)
}

/// Agents already running carry on with the old program; each starts again once quiet.
fn program_changed(core: &Arc<Core>) {
    core.threads.program_changed();
}

/// Whether `latest` is a later version than `installed`; false when either cannot be read.
pub(crate) fn newer(latest: &str, installed: &str) -> bool {
    match (numbers(latest), numbers(installed)) {
        (Some(latest), Some(installed)) => latest > installed,
        _ => false,
    }
}

fn numbers(version: &str) -> Option<Vec<u32>> {
    version.split('.').map(|part| part.parse().ok()).collect()
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number() {
        assert!(newer("2.1.354", "2.1.332"));
        assert!(newer("2.2.0", "2.1.999"));
        assert!(newer("10.0.0", "9.9.9"));
        assert!(!newer("2.1.332", "2.1.332"));
        assert!(!newer("2.1.40", "2.1.332"));
        assert!(!newer("2.1.354", "2.1.354-beta"));
        assert!(!newer("", "2.1.332"));
        assert!(!newer("<html>", "2.1.332"));
    }

    /// Reaches Anthropic's release list over the network.
    #[tokio::test]
    #[ignore = "reaches downloads.claude.ai"]
    async fn reads_the_newest_version_from_anthropic() {
        let releases = Releases::new(std::env::temp_dir().join("feresa-claude-update.log"));
        let latest = releases.latest().await.unwrap();
        assert!(newer(&latest, "2.1.0"), "{latest}");
    }
}
