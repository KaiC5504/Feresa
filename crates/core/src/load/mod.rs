//! How busy the PC is: read only while a chat works or a window shows it.

mod limits;
mod priority;
mod read;
mod shares;
mod tree;
pub(crate) mod warn;

use std::collections::HashMap;
use std::io;
use std::path::{Component, Path, Prefix};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use feresa_protocol::{Drive, Load, OnLoad, ThreadId};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::events::{Conn, ConnId, EventBus};
use crate::threads::Policy;
pub use limits::{High, Limits};
use priority::Lowered;
pub use read::SystemLoad;
use shares::Shares;
pub use shares::Use;
use warn::Cause;

const DRIVES_EVERY: Duration = Duration::from_secs(30);
/// An eighth of a GB, finer than any size is shown.
const ROUND_TO: u64 = 128 << 20;

#[derive(Debug, Clone)]
pub struct Sample {
    /// In percent, over all threads.
    pub cpu: u8,
    pub threads: u32,
    pub ram_used: u64,
    pub ram_total: u64,
    pub drives: Option<Vec<Space>>,
}

#[derive(Debug, Clone)]
pub struct Space {
    pub letter: String,
    pub free: u64,
    pub total: u64,
}

impl Sample {
    /// In percent.
    pub fn ram(&self) -> u8 {
        percent(self.ram_used, self.ram_total)
    }
}

fn percent(part: u64, whole: u64) -> u8 {
    if whole == 0 {
        return 0;
    }
    ((u128::from(part) * 100 + u128::from(whole) / 2) / u128::from(whole)).min(100) as u8
}

pub trait LoadSource: Send + Sync + 'static {
    /// May take a moment, so it is called off the async threads. `drives` asks for those too.
    fn read(&self, drives: bool) -> io::Result<Sample>;
    /// What the commands of each chat's agent use. May take a moment too.
    fn uses(&self, agents: &[(ThreadId, Option<u32>)]) -> io::Result<HashMap<ThreadId, Use>>;
}

/// The letter of the drive a folder is on.
pub(crate) fn drive_of(path: &Path) -> Option<String> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return None;
    };
    match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
            Some(char::from(letter).to_ascii_uppercase().to_string())
        }
        _ => None,
    }
}

pub(crate) struct LoadMonitor {
    source: Option<Arc<dyn LoadSource>>,
    every: Duration,
    hold: Duration,
    temp_drive: String,
    state: Mutex<State>,
    lowered: Arc<Mutex<Lowered>>,
    wake: Notify,
}

#[derive(Default)]
struct State {
    watchers: HashMap<ConnId, Conn>,
    /// The chats at work, with their agent's process when it has one.
    working: HashMap<ThreadId, Option<u32>>,
    load: Option<Load>,
    shares: Shares,
}

impl State {
    fn wanted(&self) -> bool {
        !self.watchers.is_empty() || !self.working.is_empty()
    }
}

impl LoadMonitor {
    pub fn new(source: Option<Arc<dyn LoadSource>>, policy: &Policy) -> Arc<LoadMonitor> {
        Arc::new(LoadMonitor {
            source,
            every: policy.load_every,
            hold: policy.load_hold,
            temp_drive: drive_of(&std::env::temp_dir()).unwrap_or_default(),
            state: Mutex::default(),
            lowered: Arc::default(),
            wake: Notify::new(),
        })
    }

    pub fn start(self: &Arc<Self>, events: &EventBus) -> JoinHandle<()> {
        let monitor = self.clone();
        events.on_disconnect(move |conn| {
            monitor.state().watchers.remove(&conn);
        });
        tokio::spawn(self.clone().run())
    }

    /// The latest reading, when there is one already.
    pub fn watch(&self, conn: Conn, on: bool) -> Option<Load> {
        let mut state = self.state();
        if !on {
            state.watchers.remove(&conn.id());
            return None;
        }
        state.watchers.insert(conn.id(), conn);
        self.wake.notify_one();
        state.load.clone()
    }

    pub fn working(&self, chat: &ThreadId, agent: Option<u32>) {
        self.state().working.insert(chat.clone(), agent);
        self.wake.notify_one();
    }

    pub fn not_working(&self, chat: &ThreadId) {
        self.state().working.remove(chat);
    }

    /// What to tell a chat that causes an overload; `None` for one that does not.
    pub fn warning(&self, chat: &ThreadId) -> Option<String> {
        let state = self.state();
        let load = state.load.as_ref()?;
        let cause = |high: bool, load: u8, of: fn(&Use) -> f32| {
            let own = state.shares.heavy(chat, of).filter(|_| high)?;
            Some(Cause { load, own })
        };
        let ram = percent(load.ram_used, load.ram_total);
        warn::text(
            cause(load.cpu_high, load.cpu, |share| share.cpu),
            cause(load.ram_high, ram, |share| share.ram),
        )
    }

    /// Puts every priority back; for a core that is stopping, once `run` has ended.
    pub async fn stop(&self) {
        self.prioritise(Lowered::stop).await;
    }

    async fn prioritise(&self, change: impl FnOnce(&mut Lowered) + Send + 'static) {
        let lowered = self.lowered.clone();
        let done = tokio::task::spawn_blocking(move || {
            change(&mut lowered.lock().unwrap_or_else(PoisonError::into_inner));
        });
        if let Err(err) = done.await {
            tracing::error!("changing the priority of the chats' commands failed: {err}");
        }
    }

    async fn restore(&self) {
        let any = {
            let lowered = self.lowered.lock().unwrap_or_else(PoisonError::into_inner);
            !lowered.is_empty()
        };
        if any {
            self.prioritise(Lowered::restore).await;
        }
    }

    async fn run(self: Arc<Self>) {
        let Some(source) = self.source.clone() else {
            return;
        };
        let mut limits = Limits::new(self.hold);
        let mut drives: Option<(Instant, Vec<Space>)> = None;
        let mut failing = false;
        loop {
            if !self.state().wanted() {
                limits = Limits::new(self.hold);
                drives = None;
                self.forget();
                self.restore().await;
                // A stored permit, so work that began since the check above still wakes it.
                self.wake.notified().await;
                continue;
            }
            let with_drives = drives
                .as_ref()
                .is_none_or(|(at, _)| at.elapsed() >= DRIVES_EVERY);
            let reader = source.clone();
            let read = tokio::task::spawn_blocking(move || reader.read(with_drives)).await;
            match read.unwrap_or_else(|err| Err(io::Error::other(err))) {
                Ok(sample) => {
                    failing = false;
                    limits.take(Instant::now(), &sample);
                    let high = limits.high();
                    self.weigh(&source, &sample).await;
                    if let Some(read) = &sample.drives {
                        drives = Some((Instant::now(), read.clone()));
                    }
                    let spaces = drives.as_ref().map_or(&[][..], |(_, spaces)| spaces);
                    self.publish(self.load(&sample, spaces, &high));
                    if high.cpu {
                        let agents: Vec<u32> =
                            self.state().working.values().copied().flatten().collect();
                        self.prioritise(move |lowered| lowered.lower(&agents)).await;
                    } else {
                        self.restore().await;
                    }
                }
                Err(err) => {
                    if !std::mem::replace(&mut failing, true) {
                        tracing::warn!("cannot read how busy the PC is: {err}");
                    }
                    limits = Limits::new(self.hold);
                    self.forget();
                    self.restore().await;
                }
            }
            tokio::time::sleep(self.every).await;
        }
    }

    /// Finds out whose load it is, starting before a limit is passed so the answer is there by
    /// then.
    async fn weigh(&self, source: &Arc<dyn LoadSource>, sample: &Sample) {
        if sample.cpu < limits::OVER && sample.ram() < limits::OVER {
            self.state().shares = Shares::default();
            return;
        }
        let working = self.state().working.clone();
        let agents: Vec<(ThreadId, Option<u32>)> = working.into_iter().collect();
        let source = source.clone();
        let read = tokio::task::spawn_blocking(move || source.uses(&agents)).await;
        match read.unwrap_or_else(|err| Err(io::Error::other(err))) {
            Ok(uses) => self.state().shares.take(uses),
            Err(err) => {
                tracing::warn!("cannot tell which chat the load comes from: {err}");
                self.state().shares = Shares::default();
            }
        }
    }

    fn forget(&self) {
        let mut state = self.state();
        state.load = None;
        state.shares = Shares::default();
    }

    fn load(&self, sample: &Sample, spaces: &[Space], high: &High) -> Load {
        let round = |bytes: u64| (bytes + ROUND_TO / 2) / ROUND_TO * ROUND_TO;
        Load {
            cpu: sample.cpu,
            threads: sample.threads,
            ram_used: round(sample.ram_used),
            ram_total: sample.ram_total,
            drives: spaces
                .iter()
                .map(|space| Drive {
                    letter: space.letter.clone(),
                    free: round(space.free),
                    total: space.total,
                    low: high.low_drives.contains(&space.letter),
                })
                .collect(),
            temp_drive: self.temp_drive.clone(),
            cpu_high: high.cpu,
            ram_high: high.ram,
        }
    }

    fn publish(&self, load: Load) {
        let mut state = self.state();
        if state.load.as_ref() == Some(&load) {
            return;
        }
        for conn in state.watchers.values() {
            conn.send::<OnLoad>(&load);
        }
        state.load = Some(load);
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_names_its_drive() {
        assert_eq!(drive_of(Path::new("d:\\work")).as_deref(), Some("D"));
        assert_eq!(drive_of(Path::new("\\\\?\\C:\\x")).as_deref(), Some("C"));
        assert_eq!(drive_of(Path::new("\\\\server\\share")), None);
    }

    #[test]
    fn a_percent_is_rounded() {
        assert_eq!(percent(945, 1000), 95);
        assert_eq!(percent(944, 1000), 94);
        assert_eq!(percent(0, 0), 0);
    }
}
