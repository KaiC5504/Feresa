//! How busy the PC is: read only while a chat works, a window shows it or another device's
//! command runs here.

mod at_pc;
mod family;
mod limits;
mod read;
mod shares;
pub(crate) mod tree;
pub(crate) mod warn;

use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::path::{Component, Path, Prefix};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use feresa_protocol::{Drive, Load, OnLoad, SessionId, ThreadId};
use tokio::sync::Notify;
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::Instant;

use crate::events::{Conn, ConnId};
use crate::threads::Policy;
use crate::{Core, lock, made};
use at_pc::Threads;
pub use family::Family;
pub use limits::{High, Limits};
pub use read::SystemLoad;
pub(crate) use read::cpu_time;
use shares::Shares;
pub use shares::Use;
pub(crate) use tree::{Key, Process, Tree, as_ms, clock, open as open_process};
use warn::{Cause, Full};

/// How many readings in a row, ten seconds with the usual ones, say whether the PC is full, and
/// from which average, in percent.
const RECENT: usize = 5;
const FULL: u8 = 98;
/// So much less than what the chats have is full already, as they never use quite all of it.
const SHORT: u8 = 2;
const DRIVES_EVERY: Duration = Duration::from_secs(30);
/// Counting the size of a session's folders reads every one of them.
const FOLDERS_EVERY: Duration = Duration::from_secs(10 * 60);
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

/// A chat at work, with what its agent started when that is known.
pub type Working = (ThreadId, Option<Arc<Family>>);

pub trait LoadSource: Send + Sync + 'static {
    /// May take a moment, so it is called off the async threads. `drives` asks for those too.
    fn read(&self, drives: bool) -> io::Result<Sample>;
    /// Whether somebody uses the PC.
    fn somebody_there(&self) -> bool {
        false
    }
    /// What the commands of each chat's agent use. May take a moment too.
    fn uses(&self, chats: &[Working]) -> io::Result<HashMap<ThreadId, Use>>;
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
    wake: Notify,
}

#[derive(Default)]
struct State {
    watchers: HashMap<ConnId, Conn>,
    /// How many hold a `Lent`.
    lent: usize,
    working: HashMap<ThreadId, (SessionId, Option<Arc<Family>>)>,
    load: Option<Load>,
    /// CPU and RAM of the last readings, in percent.
    recent: VecDeque<(u8, u8)>,
    /// What of the CPU the chats have, in percent, while they do not have all.
    share: Option<u8>,
    shares: Shares,
    /// What each session's folders take of each drive and when that was counted, only while a
    /// drive is nearly full.
    folders: HashMap<SessionId, (Instant, HashMap<String, u64>)>,
}

impl State {
    /// The nearly full drive the chat's session has the most on, when its folders take enough of
    /// it. Nobody hears of it before every session at work has been counted.
    fn full(&self, chat: &ThreadId) -> Option<Full> {
        let (own, _) = self.working.get(chat)?;
        let load = self.load.as_ref()?;
        let sessions: HashSet<&SessionId> = self.working.values().map(|(id, _)| id).collect();
        let counted: Vec<(&SessionId, &HashMap<String, u64>)> = sessions
            .into_iter()
            .map(|id| Some((id, &self.folders.get(id)?.1)))
            .collect::<Option<_>>()?;
        load.drives
            .iter()
            .filter(|drive| drive.low)
            .filter_map(|drive| {
                let uses = counted
                    .iter()
                    .map(|(id, on)| (*id, on.get(&drive.letter).copied().unwrap_or(0)));
                Some(Full {
                    letter: drive.letter.clone(),
                    free: drive.free,
                    own: shares::large(own, uses, drive.total)?,
                })
            })
            .max_by_key(|full| full.own)
    }

    fn remember(&mut self, sample: &Sample) {
        self.recent.truncate(RECENT - 1);
        self.recent.push_front((sample.cpu, sample.ram()));
    }

    /// From where the CPU has nothing left for the chats, in percent.
    fn cpu_full(&self) -> u8 {
        self.share.map_or(FULL, |share| FULL.min(share - SHORT))
    }

    /// What of the PC is full, as in `CPU 100%`.
    fn filled(&self) -> Option<String> {
        let average = |of: fn(&(u8, u8)) -> u8| {
            let sum: u32 = self.recent.iter().map(|it| u32::from(of(it))).sum();
            sum / (self.recent.len() as u32).max(1)
        };
        let all = [
            ("CPU", average(|it| it.0), self.cpu_full()),
            ("RAM", average(|it| it.1), FULL),
        ];
        let full = all.iter().filter(|(_, it, from)| *it >= u32::from(*from));
        let full: Vec<String> = full.map(|(name, it, _)| format!("{name} {it}%")).collect();
        (!full.is_empty()).then(|| full.join(", "))
    }

    fn wanted(&self) -> bool {
        !self.watchers.is_empty() || !self.working.is_empty() || self.lent > 0
    }
}

/// Has the load read for as long as it is held.
pub(crate) struct Lent(Arc<LoadMonitor>);

impl Drop for Lent {
    fn drop(&mut self) {
        self.0.state().lent -= 1;
    }
}

/// For the core itself, which has no window either.
pub fn run_at_full_speed() {
    if let Some(own) = Process::open(std::process::id()) {
        own.run_at_full_speed();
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
            wake: Notify::new(),
        })
    }

    pub fn start(self: &Arc<Self>, core: &Arc<Core>) -> JoinHandle<()> {
        let monitor = self.clone();
        core.events.on_disconnect(move |conn| {
            monitor.state().watchers.remove(&conn);
        });
        let of_programs = Arc::downgrade(core);
        core.events.on_disconnect(move |conn| {
            if let Some(core) = of_programs.upgrade() {
                core.programs.left(conn);
            }
        });
        tokio::spawn(self.clone().run(core.clone()))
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

    pub fn lend(self: &Arc<Self>) -> Lent {
        self.state().lent += 1;
        self.wake.notify_one();
        Lent(self.clone())
    }

    pub fn latest(&self) -> Option<Load> {
        self.state().load.clone()
    }

    pub fn working(&self, chat: &ThreadId, session: &SessionId, agent: Option<Arc<Family>>) {
        if self.source.is_none() {
            return;
        }
        self.state()
            .working
            .insert(chat.clone(), (session.clone(), agent));
        self.wake.notify_one();
    }

    pub fn not_working(&self, chat: &ThreadId) {
        self.state().working.remove(chat);
    }

    /// What of the PC has no room for another heavy command; `None` while it has.
    pub fn full(&self) -> Option<String> {
        self.state().filled()
    }

    /// What to tell a chat that causes an overload; `None` for one that does not. `others` says
    /// whether another device is online.
    pub fn warning(&self, chat: &ThreadId, others: bool) -> Option<String> {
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
            state.full(chat),
            others,
        )
    }

    async fn run(self: Arc<Self>, core: Arc<Core>) {
        let Some(source) = self.source.clone() else {
            return;
        };
        let mut limits = Limits::new(self.hold);
        let mut drives: Option<(Instant, Vec<Space>)> = None;
        let mut failing = false;
        let mut counting = JoinSet::new();
        let threads = Threads::of_pc();
        loop {
            if !self.state().wanted() {
                limits = Limits::new(self.hold);
                drives = None;
                counting.abort_all();
                self.state().folders.clear();
                self.forget();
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
                    self.make_way(source.somebody_there(), threads);
                    let cpu_full = self.state().cpu_full();
                    limits.take(Instant::now(), &sample, cpu_full);
                    self.state().remember(&sample);
                    let high = limits.high();
                    self.weigh(&source, &sample).await;
                    if let Some(read) = &sample.drives {
                        drives = Some((Instant::now(), read.clone()));
                    }
                    let spaces = drives.as_ref().map_or(&[][..], |(_, spaces)| spaces);
                    self.publish(self.load(&sample, spaces, &high));
                    self.count_folders(&core, &high, &mut counting);
                    core.programs.show().await;
                }
                Err(err) => {
                    if !std::mem::replace(&mut failing, true) {
                        tracing::warn!("cannot read how busy the PC is: {err}");
                    }
                    limits = Limits::new(self.hold);
                    self.forget();
                }
            }
            tokio::time::sleep(self.every).await;
        }
    }

    /// Leaves a little of the PC free of the chats while somebody is there, and none of it after.
    fn make_way(&self, somebody: bool, threads: Option<Threads>) {
        let Some(threads) = threads else { return };
        let mut state = self.state();
        let share = somebody.then(|| threads.share());
        let changed = state.share != share;
        if changed {
            tracing::info!(share, "somebody came to the PC or left it");
            state.share = share;
        }
        let working = state.working.values();
        let families: Vec<Arc<Family>> = working.filter_map(|(_, it)| it.clone()).collect();
        drop(state);
        let theirs = if somebody {
            threads.shared
        } else {
            threads.all
        };
        for family in families {
            if let Err(err) = family.keep_to(theirs, threads.all) {
                // Said once and not with every reading.
                if changed {
                    tracing::warn!("a chat's commands keep the threads they had: {err}");
                } else {
                    tracing::debug!("a chat's commands keep the threads they had: {err}");
                }
            }
        }
    }

    /// Finds out whose load it is, starting before a limit is passed so the answer is there by
    /// then.
    async fn weigh(&self, source: &Arc<dyn LoadSource>, sample: &Sample) {
        let chats: Vec<Working> = self
            .state()
            .working
            .iter()
            .map(|(chat, (_, family))| (chat.clone(), family.clone()))
            .collect();
        let cpu_from = self.state().cpu_full().min(limits::HIGH);
        let is_near =
            sample.cpu >= limits::over(cpu_from) || sample.ram() >= limits::over(limits::HIGH);
        // Finding out reads every process of the PC, which costs more than all else at rest.
        if chats.is_empty() || !is_near {
            self.state().shares = Shares::default();
            return;
        }
        let source = source.clone();
        let read = tokio::task::spawn_blocking(move || source.uses(&chats)).await;
        match read.unwrap_or_else(|err| Err(io::Error::other(err))) {
            Ok(uses) => self.state().shares.take(uses),
            Err(err) => {
                tracing::warn!("cannot tell which chat the load comes from: {err}");
                self.state().shares = Shares::default();
            }
        }
    }

    /// One session at a time, so that a nearly full drive does not become a busy one.
    fn count_folders(self: &Arc<Self>, core: &Arc<Core>, high: &High, counting: &mut JoinSet<()>) {
        while counting.try_join_next().is_some() {}
        let mut state = self.state();
        if high.low_drives.is_empty() {
            state.folders.clear();
            counting.abort_all();
            return;
        }
        if !counting.is_empty() {
            return;
        }
        let due = |id: &&SessionId| {
            let counted = state.folders.get(id);
            counted.is_none_or(|(at, _)| at.elapsed() >= FOLDERS_EVERY)
        };
        let next = state.working.values().map(|(id, _)| id).find(due).cloned();
        drop(state);
        let Some(session) = next else { return };
        let (monitor, core) = (self.clone(), core.clone());
        counting.spawn(async move {
            let on = made::space(&core, &session).await.unwrap_or_else(|err| {
                tracing::warn!("cannot count the size of a session's folders: {err:#}");
                HashMap::new()
            });
            let mut state = monitor.state();
            state.folders.insert(session, (Instant::now(), on));
        });
    }

    fn forget(&self) {
        let mut state = self.state();
        state.load = None;
        state.recent.clear();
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
        lock(&self.state)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use super::tree::tests::{Agent, WAIT, wait_until};
    use super::*;
    use crate::{CoreConfig, Stop, base_router};

    #[test]
    fn the_pc_is_full_once_its_last_readings_are() {
        let mut state = State::default();
        assert_eq!(state.filled(), None);
        let mut read = |cpu: u8, ram_used: u64| {
            state.remember(&Sample {
                cpu,
                threads: 1,
                ram_used,
                ram_total: 100,
                drives: None,
            });
            state.filled()
        };
        assert_eq!(read(20, 50), None);
        for _ in 0..RECENT - 1 {
            assert_eq!(read(100, 50), None);
        }
        assert_eq!(read(100, 50).as_deref(), Some("CPU 100%"));
        assert_eq!(read(94, 50).as_deref(), Some("CPU 98%"));
        assert_eq!(read(60, 50), None);
        for _ in 0..RECENT - 1 {
            read(10, 99);
        }
        assert_eq!(read(10, 99).as_deref(), Some("RAM 99%"));
    }

    struct Pc {
        cpu: u8,
        somebody: AtomicBool,
        read: AtomicUsize,
        weighed: AtomicUsize,
    }

    impl Pc {
        fn busy(cpu: u8) -> Arc<Pc> {
            Arc::new(Pc {
                cpu,
                somebody: AtomicBool::new(true),
                read: AtomicUsize::new(0),
                weighed: AtomicUsize::new(0),
            })
        }
    }

    impl LoadSource for Pc {
        fn read(&self, _: bool) -> io::Result<Sample> {
            self.read.fetch_add(1, Ordering::SeqCst);
            Ok(Sample {
                cpu: self.cpu,
                threads: 1,
                ram_used: 0,
                ram_total: 1,
                drives: None,
            })
        }

        fn somebody_there(&self) -> bool {
            self.somebody.load(Ordering::SeqCst)
        }

        fn uses(&self, _: &[Working]) -> io::Result<HashMap<ThreadId, Use>> {
            self.weighed.fetch_add(1, Ordering::SeqCst);
            Ok(HashMap::new())
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_chats_leave_some_of_the_pc_free_only_while_somebody_is_there() {
        let agent = Agent::run(WAIT);
        let threads = Threads::of_pc().expect("a PC with more than one thread");
        let family = Arc::new(Family::of(agent.id()).unwrap());
        let all_on = |on: usize| Process::open(agent.id()).unwrap().threads() == Some(on);
        let pc = Pc::busy(threads.share());

        let dir = tempfile::tempdir().unwrap();
        let mut config = CoreConfig::new(dir.path().to_path_buf(), true);
        config.load_source = Some(pc.clone());
        config.policy.load_every = Duration::from_millis(20);
        let running = crate::start(config, base_router()).await.unwrap();
        let load = running.core.load.clone();
        load.working(&ThreadId("a".into()), &SessionId("s".into()), Some(family));
        wait_until("the chat leaves some free", || all_on(threads.shared));
        // What is left for the chats is used up, so the next heavy command goes elsewhere.
        wait_until("the PC counts as full", || load.full().is_some());

        pc.somebody.store(false, Ordering::SeqCst);
        wait_until("the chat has all of it", || all_on(threads.all));
        wait_until("the PC has room again", || load.full().is_none());
        running.stop(Stop::Quit).await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_busy_pc_is_searched_for_the_cause_only_while_a_chat_works() {
        let pc = Pc::busy(100);
        let dir = tempfile::tempdir().unwrap();
        let mut config = CoreConfig::new(dir.path().to_path_buf(), true);
        config.load_source = Some(pc.clone());
        config.policy.load_every = Duration::from_millis(20);
        let running = crate::start(config, base_router()).await.unwrap();
        let load = running.core.load.clone();
        let _shown = load.lend();
        wait_until("some readings", || pc.read.load(Ordering::SeqCst) > 3);
        assert_eq!(pc.weighed.load(Ordering::SeqCst), 0);

        load.working(&ThreadId("a".into()), &SessionId("s".into()), None);
        wait_until("the cause is looked for", || {
            pc.weighed.load(Ordering::SeqCst) > 0
        });
        running.stop(Stop::Quit).await;
    }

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
