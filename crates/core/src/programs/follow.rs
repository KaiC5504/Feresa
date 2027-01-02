//! Everything one process has started, from Windows' word on it and from its job.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, Weak};
use std::thread::sleep;
use std::time::{Duration, Instant};

use feresa_protocol::{
    AppKind, ItemId, Program, ProgramEnd, ProgramId, ProgramInside, ProgramKind, ProgramLeft,
    ProgramStopped, Programs,
};
use tokio::sync::watch;
use windows_sys::Win32::System::Threading::{BELOW_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS};

use super::apps::app_at;
use super::port::{self, Hears};
use super::{behind, words};
use crate::commands::Shell;
use crate::load::{Family, Key, Process, Tree, as_ms, clock, cpu_time};
use crate::lock;

/// The ones that ended which are kept to be asked about.
const ENDED_KEPT: usize = 60;
/// How many of those a list has whatever they did, and how long one ran that is always in it.
const ENDED_SHOWN: usize = 5;
const RAN_LONG: i64 = 10_000;
const COMMANDS_KEPT: usize = 50;
const HANDING_KEPT: usize = 20;
/// How long after a program has ended Windows may still start what it asked for.
const HANDED_WITHIN: Duration = Duration::from_secs(10);
/// How long ago one that was missed can have started.
const MISSED_WITHIN: Duration = Duration::from_secs(2);
/// How long one that runs on may still be about to ask. What Windows starts later is more likely
/// the owner's.
/// A busy machine takes longer than that over a test's PowerShell.
pub(super) const ASKS_FOR: Duration = Duration::from_secs(if cfg!(test) { 600 } else { 60 });
/// The CPU is measured between two looks.
const SHORTEST: Duration = Duration::from_millis(200);
const LONGEST: Duration = Duration::from_secs(10);
/// How long a program may take to end once Windows was asked to end it.
const PATIENCE: Duration = Duration::from_secs(10);
const REFUSED: Duration = Duration::from_secs(1);
const LOOK_EVERY: Duration = Duration::from_millis(20);
/// Windows tells of a new program before others can read its command line.
const LINE_WITHIN: Duration = Duration::from_millis(200);
const LINE_EVERY: Duration = Duration::from_millis(2);
/// The Mac's name to this PC's ssh.
pub(crate) const MAC: &str = "mac";
/// Changes when something the window is told of starts or ends, in any chat: a connection to the
/// Mac, or an app that has a tab.
static CHANGED: LazyLock<watch::Sender<()>> = LazyLock::new(|| watch::Sender::new(()));

/// Windows' own helper for a program without a window.
pub(super) const CONSOLE: &str = "conhost";

/// Hears when what the window is told of may have changed.
pub(crate) fn changes() -> watch::Receiver<()> {
    CHANGED.subscribe()
}

pub(super) fn changed() {
    CHANGED.send_replace(());
}

/// A build fills every thread, and at the same priority what the owner types in a terminal waits
/// its turn behind it. Done for each program, as one can put itself back to normal and what it
/// starts is then normal too.
fn lower(process: &Process) {
    if process.priority() == NORMAL_PRIORITY_CLASS {
        process.set_priority(BELOW_NORMAL_PRIORITY_CLASS);
    }
}

/// A command that has ended.
#[derive(Debug, Clone)]
pub(crate) struct Ran {
    /// As Claude gave it.
    pub command: String,
    pub shell: Shell,
    /// The CPU time of all it started, and how long it ran, in ticks of 100 ns.
    pub cpu: u64,
    pub took: u64,
}

/// Hears of each command as it ends.
pub(crate) type OnEnd = Box<dyn Fn(Ran) + Send + Sync>;

pub(crate) struct Follower {
    family: Arc<Family>,
    state: Mutex<State>,
    /// Whether Windows tells of new and ended programs.
    heard: AtomicBool,
    /// What all of it is called, when none of it is for the process itself.
    all: Option<Arc<Label>>,
    on_end: Option<OnEnd>,
    /// Where it works.
    folder: String,
}

#[derive(Default)]
struct State {
    seen: HashMap<Key, Seen>,
    asked: VecDeque<Asked>,
    /// CPU time by program at one moment, and what each used in the time before it, in percent.
    measured: Option<(Instant, u64, HashMap<Key, u64>)>,
    cpu: HashMap<Key, f32>,
    /// The CPU time of what has ended of each command that runs.
    used: HashMap<ItemId, u64>,
    /// Said to have ended, while Windows still clears them away.
    ending: Vec<Key>,
    /// Told of before the older ones were found, which waits for them: Windows tells of those too,
    /// without saying what they are. `None` from then on.
    early: Option<Vec<Process>>,
    /// The last ones that have Windows start a program, each with its command.
    handing: VecDeque<(Process, String)>,
    /// When programs ran that had ended before they could be looked at, in ticks of 100 ns.
    missed: Option<RangeInclusive<u64>>,
}

/// A command that was running before Feresa followed its chat.
pub(crate) struct Earlier {
    pub call: ItemId,
    pub command: String,
    pub description: Option<String>,
}

struct Seen {
    process: Process,
    /// Those it comes from, its parent first.
    above: Vec<Key>,
    /// What it comes from had ended before Feresa saw it.
    lost: bool,
    line: String,
    /// Another Feresa started it, as in a test of Feresa, and has its window in a tab of its own.
    is_anothers: bool,
    /// The one it is, with its exe, when it has a tab.
    app: Option<(AppKind, String)>,
    /// The tool's command it is or comes from; `None` for what Claude Code runs for itself.
    of: Option<Arc<Label>>,
}

#[derive(Default)]
struct Label {
    name: String,
    command: Option<String>,
    item: Option<ItemId>,
    /// As Claude gave it, and in which shell, when that is known.
    asked: Option<(String, Shell)>,
}

/// A command as Claude asked for it, until the program that runs it is there.
struct Asked {
    call: String,
    command: String,
    label: Arc<Label>,
    at: u64,
}

impl Asked {
    fn new(
        call: &str,
        command: &str,
        description: Option<&str>,
        shell: Option<Shell>,
        at: u64,
    ) -> Asked {
        let line = words::one_line(command);
        let name = description.map(words::one_line).filter(|it| !it.is_empty());
        let label = Label {
            command: name.is_some().then(|| line.clone()),
            name: name.unwrap_or(line),
            item: Some(ItemId(call.to_owned())),
            asked: shell.map(|shell| (command.to_owned(), shell)),
        };
        Asked {
            call: call.to_owned(),
            command: command.to_owned(),
            label: Arc::new(label),
            at,
        }
    }
}

impl Seen {
    fn running(&self) -> bool {
        self.process.running()
    }

    fn id(&self) -> ProgramId {
        let (id, started) = self.process.key();
        ProgramId(format!("{id}-{:x}", mark(started)))
    }

    /// The program Claude Code started for a command, which all the rest of it comes from.
    fn is_command(&self) -> bool {
        self.above.is_empty() && !self.lost
    }

    fn is_to_mac(&self) -> bool {
        words::is_ssh_to(&self.line, MAC)
    }

    fn is_feresa(&self) -> bool {
        matches!(&*self.name(), "feresa" | "feresa-core" | "feresa-helper")
    }

    fn is_console(&self) -> bool {
        self.name() == CONSOLE
    }

    fn name(&self) -> String {
        let file = self.process.file().unwrap_or_default();
        words::stem(&file).to_lowercase()
    }

    /// A shell of Claude Code's own has the command wrapped in its line.
    fn own_name(&self, label: &Label) -> String {
        match words::is_tools_shell(&self.line) {
            true => label.name.clone(),
            false => words::short(&self.line),
        }
    }

    fn started_ms(&self) -> i64 {
        as_ms(self.process.started)
    }

    fn end(&self) -> Option<ProgramEnd> {
        self.process.ended().map(|at| ProgramEnd {
            at_ms: as_ms(at),
            code: self.process.exit_code(),
        })
    }

    fn from(&self, target: Key) -> bool {
        self.process.key() == target || self.above.contains(&target)
    }
}

impl State {
    /// One that started at `from`, or a moment ago, ended before it could be looked at.
    fn miss(&mut self, from: Option<u64>) {
        let now = clock();
        let from = from.unwrap_or(now - ticks(MISSED_WITHIN));
        let before = self.missed.take();
        let before = before.filter(|it| from <= it.end() + ticks(HANDED_WITHIN));
        let from = before.map_or(from, |it| from.min(*it.start()));
        self.missed = Some(from..=now);
    }

    /// Remembers the program if it has Windows start another.
    fn note_handing(&mut self, key: Key) {
        let Some(it) = self.seen.get(&key) else {
            return;
        };
        // PowerShell is given its command out of sight.
        let asked = it.of.as_ref().and_then(|of| of.asked.as_ref());
        let asked = asked.filter(|_| it.above.is_empty());
        if !words::hands_over(&it.line) && !asked.is_some_and(|(it, _)| words::hands_over(it)) {
            return;
        }
        let command = it.of.as_ref();
        let command = command.map(|of| of.command.as_ref().unwrap_or(&of.name).clone());
        let command = command.unwrap_or_else(|| words::short(&it.line));
        let Some(again) = Process::open(it.process.id).filter(|it| it.key() == key) else {
            return;
        };
        if self.handing.len() == HANDING_KEPT {
            self.handing.pop_front();
        }
        self.handing.push_back((again, command));
        behind::tell_of_asking();
    }

    /// Reads the lines that were not there yet when Windows told of their programs. On a full PC
    /// that can take longer than `LINE_WITHIN`.
    fn read_late_lines(&mut self) {
        let without = self.running().filter(|it| it.line.is_empty());
        let late = without.filter_map(|it| Some((it.process.key(), it.process.command_line()?)));
        let late: Vec<(Key, String)> = late.filter(|(_, line)| !line.is_empty()).collect();
        for (key, line) in late {
            if let Some(it) = self.seen.get_mut(&key) {
                it.line = line;
            }
            self.note_handing(key);
        }
    }

    fn running(&self) -> impl Iterator<Item = &Seen> {
        self.seen.values().filter(|it| it.running())
    }

    /// The one with this id now, or else the last one that had it.
    fn by_id(&self, id: u32) -> Option<&Seen> {
        let same = self.seen.values().filter(|it| it.process.id == id);
        same.max_by_key(|it| it.process.started)
    }

    /// The one a list gave this id, or the one with this process id.
    fn named(&self, id: &str) -> Option<&Seen> {
        let Some((id, started)) = id.split_once('-') else {
            return self.by_id(id.parse().ok()?);
        };
        let id: u32 = id.parse().ok()?;
        let started = u64::from_str_radix(started, 16).ok()?;
        let is = |it: &&Seen| it.process.id == id && mark(it.process.started) == started;
        self.seen.values().find(is)
    }

    /// What may come from the command, through a program that ended before Feresa saw it. Git Bash
    /// leaves its scripts without a parent.
    fn may_be_from(&self, target: Key) -> impl Iterator<Item = &Seen> {
        let command = self.seen.get(&target).is_some_and(|it| !it.lost);
        self.running().filter(move |it| {
            command
                && it.lost
                && it.above.is_empty()
                && !it.is_console()
                && it.process.started >= target.1
        })
    }

    /// Lets go of the ones that ended, but for the last few that ended with nothing around them.
    fn forget_ended(&mut self) {
        let mut ending = std::mem::take(&mut self.ending);
        ending.retain(|key| {
            let Some(it) = self.seen.get(key) else {
                return false;
            };
            if it.running() {
                return true;
            }
            let inside = |key: &Key| self.seen.get(key).is_some_and(Seen::running);
            // One inside a command that goes on is of no interest any more.
            if it.of.is_none() || it.is_console() || it.above.iter().any(inside) {
                self.seen.remove(key);
            }
            false
        });
        self.ending = ending;
        let ended = self.seen.iter();
        let ended = ended.filter_map(|(key, it)| Some((it.process.ended()?, *key)));
        let mut ended: Vec<(u64, Key)> = ended.collect();
        ended.sort_unstable();
        let over = ended.len().saturating_sub(ENDED_KEPT);
        for (_, key) in &ended[..over] {
            self.seen.remove(key);
        }
    }

    /// Adds a program that ended to what its command has used, and gives the command when this was
    /// its end.
    fn count_ended(&mut self, key: Key) -> Option<Ran> {
        let it = self.seen.get(&key)?;
        let cpu = it.process.cpu_now().unwrap_or(0);
        let label = it.of.as_ref()?;
        // On a busy PC its command may have ended too by the time this one's end is heard of.
        let end = it.process.end_time().unwrap_or(u64::MAX);
        let ran_then = |it: &&Seen| {
            it.is_command() && it.process.end_time().is_none_or(|its_end| end <= its_end)
        };
        let Some(item) = label.item.clone() else {
            // Of a script whose start was not seen, which can only be from a command that ran.
            let commands = self.seen.values().filter(ran_then);
            let items = commands.filter_map(|it| it.of.as_ref()?.item.clone());
            let items: Vec<ItemId> = items.collect();
            if let ([only], true) = (&items[..], it.lost) {
                *self.used.entry(only.clone()).or_default() += cpu;
            }
            return None;
        };
        if !it.is_command() {
            // What outlives its command is no part of what that took.
            let of_it = |it: &Seen| {
                it.of
                    .as_ref()
                    .is_some_and(|of| of.item.as_ref() == Some(&item))
            };
            if self.seen.values().filter(ran_then).any(of_it) {
                *self.used.entry(item).or_default() += cpu;
            }
            return None;
        }
        let took = clock().saturating_sub(it.process.started);
        let asked = label.asked.clone();
        let cpu = self.used.remove(&item).unwrap_or(0) + cpu;
        let (command, shell) = asked?;
        Some(Ran {
            command,
            shell,
            cpu,
            took,
        })
    }

    fn label(&mut self, process: &Process, line: &str) -> Option<Arc<Label>> {
        // The hook that tells of a command answers before Claude Code starts it.
        let before = |it: &Asked| it.at <= process.started;
        let shell = words::is_tools_shell(line);
        let named = |it: &Asked| before(it) && words::has(line, &it.command);
        let at = self.asked.iter().position(named).or_else(|| {
            // PowerShell is given its command out of sight, so only the one that waits can be it.
            let bash = line.contains("eval '");
            let fits = |(_, it): &(usize, &Asked)| {
                before(it) && matches!(it.label.asked, Some((_, Shell::Bash))) == bash
            };
            let mut waiting = self.asked.iter().enumerate().filter(fits);
            let only = waiting.next().filter(|_| shell)?;
            waiting.next().is_none().then_some(only.0)
        });
        if let Some(asked) = at.and_then(|at| self.asked.remove(at)) {
            return Some(asked.label);
        }
        shell.then(|| {
            Arc::new(Label {
                name: words::unwrapped(line).unwrap_or_else(|| "A PowerShell command".into()),
                ..Label::default()
            })
        })
    }

    fn measure(&mut self) {
        let Some(total) = cpu_time() else { return };
        let now: HashMap<Key, u64> = self
            .running()
            .filter_map(|it| Some((it.process.key(), it.process.cpu_now()?)))
            .collect();
        if let Some((_, total_before, before)) = &self.measured {
            let whole = total.saturating_sub(*total_before).max(1) as f32;
            // One not seen before has begun since then, or was only found now.
            let used = |(key, cpu): (&Key, &u64)| {
                let used = cpu.saturating_sub(*before.get(key)?);
                Some((*key, (used as f32 * 100.0 / whole).min(100.0)))
            };
            self.cpu = now.iter().filter_map(used).collect();
        }
        self.measured = Some((Instant::now(), total, now));
    }
}

impl Follower {
    /// `None` when the process has ended.
    pub fn of(
        id: u32,
        folder: &str,
        earlier: &[Earlier],
        on_end: Option<OnEnd>,
    ) -> Option<Arc<Follower>> {
        Follower::new(id, folder, None, earlier, on_end)
    }

    /// For a shell that runs one command and nothing else.
    pub fn of_all(id: u32, folder: &str, command: &str) -> Option<Arc<Follower>> {
        let label = Label {
            name: words::one_line(command),
            ..Label::default()
        };
        Follower::new(id, folder, Some(Arc::new(label)), &[], None)
    }

    fn new(
        id: u32,
        folder: &str,
        all: Option<Arc<Label>>,
        earlier: &[Earlier],
        on_end: Option<OnEnd>,
    ) -> Option<Arc<Follower>> {
        let family = Arc::new(Family::of(id)?);
        family.process().run_at_full_speed();
        let follower = Arc::new(Follower {
            heard: AtomicBool::new(false),
            all,
            on_end,
            folder: folder.to_owned(),
            family,
            state: Mutex::new(State {
                early: Some(Vec::new()),
                ..State::default()
            }),
        });
        let hears = Arc::downgrade(&follower) as Weak<dyn Hears>;
        let heard = match follower.family.job() {
            Some(job) => port::listen(job, hears),
            None => Err(io::Error::other("it has no job")),
        };
        match heard {
            Ok(()) => follower.heard.store(true, Ordering::Relaxed),
            Err(_) if follower.family.ended() => {}
            Err(err) => tracing::warn!("Windows tells of no programs: {err}"),
        }
        follower.find_older(earlier);
        let mut state = follower.state();
        for process in state.early.take().unwrap_or_default() {
            follower.add(&mut state, process);
        }
        drop(state);
        behind::keep(&follower);
        Some(follower)
    }

    /// The command that may have had Windows start a program at `at`, in ticks of 100 ns.
    pub fn asked_windows(&self, at: u64) -> Option<String> {
        let mut state = self.state();
        state.read_late_lines();
        let mut last_first = state.handing.iter().rev();
        let asked = last_first.find(|(it, _)| {
            let asks_until = it.started + ticks(ASKS_FOR);
            let end = it.end_time().map_or(asks_until, |end| end.min(asks_until));
            (it.started..=end + ticks(HANDED_WITHIN)).contains(&at)
        });
        asked.map(|(_, command)| command.clone())
    }

    /// Whether one that nothing is known of may have had Windows start a program at `at`.
    pub fn may_have_asked(&self, at: u64) -> bool {
        let state = self.state();
        let missed = state.missed.as_ref();
        missed.is_some_and(|it| (*it.start()..=it.end() + ticks(HANDED_WITHIN)).contains(&at))
    }

    pub fn folder(&self) -> &str {
        &self.folder
    }

    /// The command that a program of its comes from; `None` for what Claude Code runs for itself.
    pub fn command_of(&self, id: u32) -> Option<String> {
        // Windows' word on it may not have come yet.
        self.look();
        let state = self.state();
        let label = state.by_id(id)?.of.as_ref()?;
        Some(label.command.as_ref().unwrap_or(&label.name).clone())
    }

    /// The connections to the Mac that commands have open: the process of each, and what the command
    /// is for.
    pub fn to_mac(&self) -> Vec<(u32, String)> {
        let state = self.state();
        let to_mac = state.running().filter(|it| it.is_to_mac());
        let named = to_mac.filter_map(|it| Some((it.process.id, it.of.as_ref()?.name.clone())));
        named.collect()
    }

    /// The calls whose commands have one of these processes.
    pub fn listening(&self, processes: &HashSet<u32>) -> HashSet<ItemId> {
        let state = self.state();
        let of = state
            .running()
            .filter(|it| processes.contains(&it.process.id));
        of.filter_map(|it| it.of.as_ref()?.item.clone()).collect()
    }

    /// The apps with a tab that commands run: the process of each, its exe, and what the command is
    /// for.
    pub fn apps(&self) -> Vec<(u32, AppKind, String, String)> {
        let state = self.state();
        let apps = state.running().filter_map(|it| {
            let (app, file) = it.app.clone()?;
            Some((it.process.id, app, file, it.of.as_ref()?.name.clone()))
        });
        apps.collect()
    }

    pub fn family(&self) -> &Arc<Family> {
        &self.family
    }

    /// Commands that ran before the job was there, or before this core.
    fn find_older(&self, earlier: &[Earlier]) {
        if let Ok(tree) = Tree::read() {
            self.add_older(self.family.members(&tree), earlier);
        }
    }

    fn add_older(&self, mut members: Vec<(Process, bool)>, earlier: &[Earlier]) {
        // Windows names one for a moment after its end. What it left would count as part of it, and
        // nothing is known of it here.
        members.retain(|(process, _)| process.running());
        // Those in Bash first: they are known by their text, so that one left over is PowerShell's.
        members.sort_by_cached_key(|(process, _)| {
            let line = process.command_line().unwrap_or_default();
            (!line.contains("eval '"), process.started)
        });
        let mut state = self.state();
        state.asked.extend(earlier.iter().map(|it| {
            let description = it.description.as_deref();
            Asked::new(&it.call.0, &it.command, description, None, 0)
        }));
        for (process, inside) in members {
            lower(&process);
            process.run_at_full_speed();
            if inside {
                self.add(&mut state, process);
                continue;
            }
            let ours = process.parent().is_some_and(|parent| {
                let tools = || words::is_tools_shell(&process.command_line().unwrap_or_default());
                let known = |it: &Seen| it.process.id == parent && it.of.is_some();
                state.seen.values().any(known) || parent == self.family.agent().0 && tools()
            });
            if ours {
                self.add(&mut state, process);
            }
        }
        state
            .asked
            .retain(|asked| !earlier.iter().any(|it| it.call.0 == asked.call));
    }

    /// Claude is about to run a command.
    pub fn asked(&self, call: &str, command: &str, description: Option<&str>, bash: bool) {
        let mut state = self.state();
        if state.asked.len() == COMMANDS_KEPT {
            state.asked.pop_front();
        }
        let shell = if bash { Shell::Bash } else { Shell::PowerShell };
        let asked = Asked::new(call, command, description, Some(shell), clock());
        state.asked.push_back(asked);
    }

    /// The command has ended or runs in the background, so nothing that starts later is it.
    pub fn answered(&self, call: &str) {
        self.state().asked.retain(|it| it.call != call);
    }

    fn add(&self, state: &mut State, process: Process) {
        let line = process.command_line();
        self.add_with(state, process, line);
    }

    fn add_with(&self, state: &mut State, process: Process, line: Option<String>) {
        let key = process.key();
        let agent = self.family.agent();
        if key == agent || state.seen.contains_key(&key) {
            return;
        }
        lower(&process);
        process.run_at_full_speed();
        if line.is_none() && !process.running() {
            state.miss(Some(process.started));
        }
        let line = line.unwrap_or_default();
        let parent = process.parent();
        let known = parent
            .and_then(|parent| state.by_id(parent))
            .filter(|parent| parent.process.started <= process.started);
        let from_agent = parent == Some(agent.0);
        let (above, of, lost) = match known {
            Some(parent) => {
                let mut above = vec![parent.process.key()];
                above.extend(&parent.above);
                (above, parent.of.clone(), parent.lost)
            }
            None if from_agent => {
                let label = self.all.clone();
                let label = label.or_else(|| state.label(&process, &line));
                (Vec::new(), label, false)
            }
            None => {
                let label = Label {
                    name: words::short(&line),
                    ..Label::default()
                };
                (Vec::new(), Some(Arc::new(label)), true)
            }
        };
        let is_anothers = above.first().and_then(|parent| state.seen.get(parent));
        let is_anothers = is_anothers.is_some_and(|it| it.is_anothers || it.is_feresa());
        let file = process.file().filter(|_| !is_anothers);
        let app = file.and_then(|file| Some((app_at(&file)?, file)));
        let seen = Seen {
            process,
            above,
            lost,
            line,
            is_anothers,
            app,
            of,
        };
        if seen.is_to_mac() || seen.app.is_some() {
            changed();
        }
        state.seen.insert(key, seen);
        state.note_handing(key);
    }

    /// Compares what was heard with what the job holds, and returns what cannot be told of what
    /// runs.
    fn look(&self) -> Vec<String> {
        let mut unsure = Vec::new();
        self.state().forget_ended();
        let ids = match self.family.ids() {
            Ok(ids) => ids,
            Err(_) if self.family.ended() => return unsure,
            Err(err) => {
                tracing::warn!("cannot read which programs a chat has: {err}");
                unsure.push("Feresa cannot read which programs this chat has running.".into());
                return unsure;
            }
        };
        let mut closed = Vec::new();
        for id in ids {
            let known = self.state().by_id(id).is_some_and(Seen::running);
            if known || id == self.family.agent().0 {
                continue;
            }
            match Process::open(id) {
                Some(process) if self.family.holds(&process) => {
                    wait_for_line(&process);
                    self.add(&mut self.state(), process);
                }
                Some(_) => {}
                None => closed.push(id),
            }
        }
        if !closed.is_empty() {
            // Most have just ended.
            let still: HashSet<u32> = self.family.ids().unwrap_or_default().into_iter().collect();
            closed.retain(|id| still.contains(id) && Process::open(*id).is_none());
        }
        if !closed.is_empty() {
            let ids: Vec<String> = closed.iter().map(u32::to_string).collect();
            unsure.push(format!(
                "Windows does not let Feresa look at some programs that run: process id {}.",
                ids.join(", ")
            ));
        }
        unsure
    }

    /// What runs, and the last ones that ended. Waits a moment when the CPU was not measured
    /// just before.
    pub fn list(&self) -> Programs {
        let mut unsure = self.look();
        if !self.heard.load(Ordering::Relaxed) {
            unsure.push(
                "Windows does not tell Feresa when programs of this chat start and end, so one \
                 that has ended may be missing."
                    .into(),
            );
        }
        let age = |state: &State| state.measured.as_ref().map(|(at, ..)| at.elapsed());
        let stale = age(&self.state()).is_none_or(|age| age > LONGEST);
        if stale {
            let mut state = self.state();
            state.measured = None;
            state.cpu.clear();
            state.measure();
            drop(state);
            sleep(SHORTEST);
        }
        let mut state = self.state();
        if stale || age(&state).is_some_and(|age| age >= SHORTEST) {
            state.measure();
        }
        Programs {
            programs: shown(&state),
            unsure,
        }
    }

    /// Whether a program that runs, or that ended a while ago, has this id.
    pub fn knows(&self, id: &str) -> bool {
        self.look();
        let state = self.state();
        state.named(id).is_some()
    }

    /// Ends the program and all that comes from it. `None` for one that is not a command's.
    pub fn stop(&self, id: &str) -> Option<ProgramStopped> {
        self.look();
        let (target, name) = {
            let state = self.state();
            let it = state.named(id)?;
            let label = it.of.as_ref()?;
            let name = match it.above.is_empty() {
                true => label.name.clone(),
                false => it.own_name(label),
            };
            (it.process.key(), name)
        };
        Some(self.end(name, target))
    }

    fn end(&self, name: String, target: Key) -> ProgramStopped {
        let begun = Instant::now();
        let mut told: HashMap<Key, io::Result<()>> = HashMap::new();
        loop {
            // Also finds what they started meanwhile.
            let unsure = self.look();
            let state = self.state();
            let mut left: Vec<&Seen> = state.running().filter(|it| it.from(target)).collect();
            // The outer ones first, as they may start an inner one again.
            left.sort_by_key(|it| (it.above.len(), it.process.started));
            // One Windows refuses to end is asked for a while, as it may be ending already.
            let refused = |it: &&Seen| matches!(told.get(&it.process.key()), Some(Err(_)));
            let patience = match left.iter().all(refused) {
                true => REFUSED,
                false => PATIENCE,
            };
            if left.is_empty() || begun.elapsed() >= patience {
                let ended = told.keys().filter(|key| {
                    let of = |it: &&Seen| it.process.key() == **key;
                    !left.iter().any(of)
                });
                let ended = ended.count() as u32;
                let mut left: Vec<ProgramLeft> = left
                    .iter()
                    .map(|it| ProgramLeft {
                        name: words::short(&it.line),
                        pid: Some(it.process.id),
                        why: match told.get(&it.process.key()) {
                            Some(Err(err)) => format!("Windows did not let Feresa end it: {err}"),
                            _ => "It did not end in time.".into(),
                        },
                    })
                    .collect();
                left.extend(state.may_be_from(target).map(|it| ProgramLeft {
                    name: words::short(&it.line),
                    pid: Some(it.process.id),
                    why: "Feresa did not see what started it, so it may belong to this one.".into(),
                }));
                left.extend(unsure.into_iter().map(|why| ProgramLeft {
                    name: "Something Feresa cannot see".into(),
                    pid: None,
                    why,
                }));
                return ProgramStopped { name, ended, left };
            }
            for it in left {
                let key = it.process.key();
                if !matches!(told.get(&key), Some(Ok(()))) {
                    // It needs CPU time to end, and below normal a full CPU gives it none for
                    // seconds.
                    let lowered = it.process.priority() == BELOW_NORMAL_PRIORITY_CLASS;
                    if lowered {
                        it.process.set_priority(NORMAL_PRIORITY_CLASS);
                    }
                    let asked = it.process.terminate();
                    if lowered && asked.is_err() {
                        lower(&it.process);
                    }
                    told.insert(key, asked);
                }
            }
            drop(state);
            sleep(LOOK_EVERY);
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }
}

/// Nearly always at once; a few programs have none, or do not let it be read.
fn wait_for_line(process: &Process) {
    let begun = Instant::now();
    while process.command_line().is_none_or(|it| it.is_empty())
        && process.running()
        && begun.elapsed() < LINE_WITHIN
    {
        sleep(LINE_EVERY);
    }
}

pub(super) fn ticks(it: Duration) -> u64 {
    it.as_nanos() as u64 / 100
}

/// Tells a program from a later one with its process id.
fn mark(started: u64) -> u64 {
    (started / 10_000) & 0xffff
}

/// As fine as it is shown, so that a list in which nothing happened stays the same.
fn rounded(percent: f32) -> f32 {
    (percent * 10.0).round() / 10.0
}

fn whole_mb(bytes: u64) -> u64 {
    const MB: u64 = 1 << 20;
    (bytes + MB / 2) / MB * MB
}

fn shown(state: &State) -> Vec<Program> {
    let mut groups: HashMap<Key, Vec<&Seen>> = HashMap::new();
    let mut ended = Vec::new();
    let running: HashSet<Key> = state.running().map(|it| it.process.key()).collect();
    for it in state.seen.values().filter(|it| it.of.is_some()) {
        let key = it.process.key();
        if running.contains(&key) {
            let top = it.above.iter().rev().find(|above| running.contains(above));
            groups.entry(*top.unwrap_or(&key)).or_default().push(it);
        } else if !it.is_console() && !it.above.iter().any(|above| running.contains(above)) {
            ended.push(it);
        }
    }
    ended.sort_by_key(|it| std::cmp::Reverse(it.process.ended()));
    let long = |it: &Seen| {
        let end = it.end().map_or(0, |end| end.at_ms);
        end - it.started_ms() >= RAN_LONG
    };
    let ended = ended.iter().enumerate();
    let ended = ended.filter(|(at, it)| *at < ENDED_SHOWN || long(it));
    let mut programs: Vec<Program> = ended
        .filter_map(|(_, it)| program(it, Vec::new(), (None, 0)))
        .collect();
    for (top, members) in groups {
        let Some(it) = state.seen.get(&top) else {
            continue;
        };
        let used = |it: &Seen| state.cpu.get(&it.process.key()).copied();
        let cpu = members
            .iter()
            .filter_map(|it| used(it))
            .reduce(|a, b| a + b);
        let mut inside: Vec<ProgramInside> = members
            .iter()
            .filter(|it| !it.is_console() && !words::is_tools_shell(&it.line))
            .map(|it| ProgramInside {
                id: it.id(),
                pid: it.process.id,
                name: words::short(&it.line),
                cpu: used(it).map(rounded),
                ram: whole_mb(it.process.memory()),
            })
            .collect();
        inside.sort_by(|a, b| {
            let cpu = |it: &ProgramInside| it.cpu.unwrap_or(0.0);
            cpu(b).total_cmp(&cpu(a)).then(b.ram.cmp(&a.ram))
        });
        let ram = members.iter().map(|it| it.process.memory()).sum();
        programs.extend(program(it, inside, (cpu, ram)));
    }
    programs.sort_by_key(|it| (it.started_ms, it.pid));
    programs
}

fn program(
    it: &Seen,
    inside: Vec<ProgramInside>,
    (cpu, ram): (Option<f32>, u64),
) -> Option<Program> {
    let label = it.of.as_ref()?;
    let (kind, name, command, from) = if it.is_command() {
        let command = label.command.clone();
        (ProgramKind::Command, label.name.clone(), command, None)
    } else {
        let from = (!it.lost).then(|| label.name.clone());
        (ProgramKind::Background, it.own_name(label), None, from)
    };
    Some(Program {
        id: it.id(),
        pid: Some(it.process.id),
        device: None,
        kind,
        name,
        command,
        title: label.command.is_some().then(|| label.name.clone()),
        from,
        item_id: label.item.clone(),
        started_ms: it.started_ms(),
        ended: it.end(),
        cpu: cpu.map(rounded),
        ram: whole_mb(ram),
        inside,
    })
}

impl Hears for Follower {
    fn started(&self, id: u32) {
        // Another program can have its id by now.
        let process = Process::open(id).filter(|it| self.family.holds(it));
        let Some(process) = process else {
            self.state().miss(None);
            return;
        };
        if behind::is_named(&process, CONSOLE) {
            behind::tell_of_console(process.started);
        }
        wait_for_line(&process);
        let mut state = self.state();
        match &mut state.early {
            Some(early) => early.push(process),
            None => self.add(&mut state, process),
        }
    }

    fn ended(&self, id: u32) {
        let mut state = self.state();
        let Some(it) = state.by_id(id) else { return };
        let key = it.process.key();
        if it.is_to_mac() || it.app.is_some() {
            changed();
        }
        let unread = it.line.is_empty() && !it.is_console();
        let started = it.process.started;
        if unread {
            state.miss(Some(started));
        }
        let ran = state.count_ended(key);
        state.ending.push(key);
        state.forget_ended();
        drop(state);
        if let (Some(tell), Some(ran)) = (&self.on_end, ran) {
            tell(ran);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::Path;
    use std::ptr;

    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        AdjustTokenPrivileges, DACL_SECURITY_INFORMATION, LookupPrivilegeValueW, SE_DEBUG_NAME,
        SetKernelObjectSecurity, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
    };
    use windows_sys::Win32::System::Threading::{
        ABOVE_NORMAL_PRIORITY_CLASS, GetCurrentProcess, IDLE_PRIORITY_CLASS, OpenProcessToken,
        PROCESS_ALL_ACCESS,
    };

    use super::*;
    use crate::load::open_process;
    use crate::load::tree::tests::{Agent, in_time, wait_until};
    use crate::programs::behind::tests::{nobody_on_screen, only_one_asking};

    const NESTED: &str = "ping -n 600 127.0.0.1";

    fn find(follower: &Follower, name: &str) -> Option<Program> {
        let now = follower.list();
        assert_eq!(now.unsure, [] as [&str; 0]);
        now.programs.into_iter().find(|it| it.name.contains(name))
    }

    /// The script's first command is held back until the agent is followed. One that ends soon waits
    /// too, as Windows' word on it may come only after it is gone.
    fn followed(script: &str) -> (Agent, Arc<Follower>) {
        let agent = Agent::run(&format!("set /p x= & {script}"));
        let follower = Follower::of(agent.id(), "", &[], None).unwrap();
        (agent, follower)
    }

    #[test]
    fn a_command_is_listed_with_what_it_started_and_ends_with_all_of_it() {
        let (mut agent, follower) = followed(&format!("cmd /d /c cmd /d /c {NESTED} & set /p x="));
        follower.asked("call", NESTED, Some("Wait long"), true);
        assert!(find(&follower, "Wait").is_none());
        agent.step();
        let mut command = None;
        wait_until("all of the command runs", || {
            command = find(&follower, "Wait long").filter(|it| it.inside.len() == 3);
            command.is_some()
        });
        let command = command.unwrap();
        assert_eq!(command.kind, ProgramKind::Command);
        assert_eq!(command.command.as_deref(), Some(NESTED));
        assert_eq!(command.item_id, Some(ItemId("call".into())));
        assert_eq!(command.ended, None);
        assert!(command.ram > 0);

        // Held open, so that what is asked below is about these and no others.
        let inside: Vec<Process> = command
            .inside
            .iter()
            .map(|it| Process::open(it.pid).unwrap())
            .collect();
        assert!(inside.iter().all(Process::running));
        let stopped = follower.stop(&command.id.0).unwrap();
        assert_eq!(stopped.left, []);
        assert!(stopped.ended >= 3, "{stopped:?}");
        assert!(!inside.iter().any(Process::running));
        // Lowered, a full CPU would have kept them from ending.
        let normal = |it: &Process| it.priority() == NORMAL_PRIORITY_CLASS;
        assert!(inside.iter().all(normal));
        assert!(!follower.family().ended());

        let ended = find(&follower, "Wait long").unwrap();
        assert_eq!(ended.ended.unwrap().code, Some(1));
        let again = follower.stop(&command.id.0).unwrap();
        assert_eq!((again.ended, again.left), (0, vec![]));
    }

    #[test]
    fn what_an_agent_starts_runs_below_normal_and_the_agent_does_not() {
        let raised = "start /b /wait /normal cmd /d /c";
        let (mut agent, follower) = followed(&format!(
            "start /b /low {NESTED} & cmd /d /s /c \"{raised} {NESTED}\""
        ));
        // A Feresa this test runs in lowers what is at normal, the agent too.
        let shell = Process::open(agent.id()).unwrap();
        assert!(shell.set_priority(ABOVE_NORMAL_PRIORITY_CLASS));
        agent.step();
        let now = || {
            let members = follower.family().members(&Tree::read().unwrap());
            let mut now: Vec<(String, u32)> = members
                .iter()
                .filter_map(|(it, _)| {
                    Some((words::stem(&it.file()?).to_lowercase(), it.priority()))
                })
                .filter(|(name, _)| name != CONSOLE)
                .collect();
            now.sort();
            now
        };
        let low = BELOW_NORMAL_PRIORITY_CLASS;
        let wanted = [
            ("cmd", low),
            ("cmd", low),
            ("ping", IDLE_PRIORITY_CLASS),
            ("ping", low),
        ];
        wait_until("all of it runs, and low", || {
            now()
                .iter()
                .map(|(name, class)| (name.as_str(), *class))
                .eq(wanted)
        });
        assert_eq!(shell.priority(), ABOVE_NORMAL_PRIORITY_CLASS);
        assert!(shell.at_full_speed());
        wait_until("all of it runs at full speed", || {
            let members = follower.family().members(&Tree::read().unwrap());
            members.iter().all(|(it, _)| it.at_full_speed())
        });
    }

    #[test]
    fn what_ran_before_an_agent_was_followed_is_lowered_too() {
        for job_first in [true, false] {
            let mut agent = Agent::run(&format!("set /p x= & {NESTED}"));
            let shell = Process::open(agent.id()).unwrap();
            assert!(shell.set_priority(ABOVE_NORMAL_PRIORITY_CLASS));
            // The job a core before this one made, or none.
            let before = job_first.then(|| Family::of(agent.id()).unwrap());
            agent.step();
            let ping = || {
                let mut under = Tree::read().unwrap().under(shell.key()).into_iter();
                under.find(|it| {
                    it.file()
                        .is_some_and(|file| words::stem(&file).eq_ignore_ascii_case("ping"))
                })
            };
            wait_until("the command runs", || ping().is_some());
            let _follower = Follower::of(agent.id(), "", &[], None).unwrap();
            assert_eq!(ping().unwrap().priority(), BELOW_NORMAL_PRIORITY_CLASS);
            drop(before);
        }
    }

    #[test]
    fn a_commands_connection_to_the_mac_is_told_of_until_it_ends() {
        let dir = tempfile::tempdir().unwrap();
        let ssh = dir.path().join("ssh.exe");
        // It waits for input with that word in it, as a connection waits for the Mac.
        let waits = Path::new(&std::env::var("SystemRoot").unwrap()).join("System32/findstr.exe");
        std::fs::copy(waits, &ssh).unwrap();
        let ssh = ssh.display();
        let (mut agent, follower) = followed(&format!("cmd /d /c \"{ssh} mac & rem {NESTED}\""));
        let mut changes = changes();
        follower.asked("call", NESTED, Some("Take pictures"), true);
        assert_eq!(follower.to_mac(), []);
        agent.step();
        wait_until(
            "the connection is told of",
            || matches!(&follower.to_mac()[..], [(_, what)] if what == "Take pictures"),
        );
        assert!(changes.has_changed().unwrap());
        changes.mark_unchanged();
        let command = find(&follower, "Take pictures").unwrap();
        follower.stop(&command.id.0).unwrap();
        wait_until("its end is told of", || {
            changes.has_changed().unwrap() && follower.to_mac().is_empty()
        });
    }

    #[test]
    fn a_godot_a_command_starts_is_told_of_also_to_the_next_core() {
        let dir = tempfile::tempdir().unwrap();
        let godot = dir.path().join("Godot_v4.7.1-stable_win64_console.exe");
        // It waits for input, as a game goes on until it is closed.
        let waits = Path::new(&std::env::var("SystemRoot").unwrap()).join("System32/findstr.exe");
        std::fs::copy(waits, &godot).unwrap();
        let run = godot.display();
        let (mut agent, follower) = followed(&format!("cmd /d /c \"{run} mac & rem {NESTED}\""));
        let mut changes = changes();
        follower.asked("call", NESTED, Some("Run the game"), true);
        assert_eq!(follower.apps(), []);
        agent.step();
        let is_told = |follower: &Follower| match &follower.apps()[..] {
            [(_, AppKind::Godot, file, _)] => Path::new(file).file_name() == godot.file_name(),
            _ => false,
        };
        wait_until("it is told of", || is_told(&follower));
        assert_eq!(follower.apps()[0].3, "Run the game");
        assert!(changes.has_changed().unwrap());

        let earlier = Earlier {
            call: ItemId("call".into()),
            command: NESTED.into(),
            description: Some("Run the game".into()),
        };
        let next = Follower::of(agent.id(), "", &[earlier], None).unwrap();
        assert!(is_told(&next));
        assert_eq!(next.apps(), follower.apps());
        changes.mark_unchanged();
        let command = find(&follower, "Run the game").unwrap();
        follower.stop(&command.id.0).unwrap();
        wait_until("its end is told of", || {
            changes.has_changed().unwrap() && follower.apps().is_empty()
        });
    }

    #[test]
    fn a_godot_that_another_feresa_starts_is_left_to_that_one() {
        let dir = tempfile::tempdir().unwrap();
        let system = Path::new(&std::env::var("SystemRoot").unwrap()).join("System32");
        let godot = dir.path().join("godot.exe");
        std::fs::copy(system.join("findstr.exe"), &godot).unwrap();
        let run = godot.display();
        for (starter, is_told) in [("other.exe", true), ("feresa.exe", false)] {
            let starter = dir.path().join(starter);
            std::fs::copy(system.join("cmd.exe"), &starter).unwrap();
            let starter = starter.display();
            let line = format!("{starter} /d /c \"{run} mac & rem {NESTED}\"");
            let (mut agent, follower) = followed(&line);
            follower.asked("call", NESTED, Some("Run the check"), true);
            agent.step();
            wait_until("the game runs", || {
                let state = follower.state();
                state.running().any(|it| it.name() == "godot")
            });
            assert_eq!(!follower.apps().is_empty(), is_told, "{starter}");
        }
    }

    #[test]
    fn a_command_that_ends_is_told_of_with_the_cpu_time_of_all_it_started() {
        for heard_late in [false, true] {
            // Windows counts CPU time in steps of some 16 ms and misses some on a busy PC.
            let work = "for /l %i in (1,1,1000000) do @rem";
            let mut agent = Agent::run(&format!(
                "set /p x= & cmd /d /c cmd /d /c \"set /p x= & {work}\" & set /p x="
            ));
            let (tell, told) = std::sync::mpsc::channel();
            let on_end: OnEnd = Box::new(move |ran| {
                let _ = tell.send(ran);
            });
            let follower = Follower::of(agent.id(), "", &[], Some(on_end)).unwrap();
            follower.asked("call", work, Some("Work"), true);
            agent.step();
            let mut command = None;
            wait_until("all of the command runs", || {
                command = find(&follower, "Work").filter(|it| it.inside.len() == 2);
                command.is_some()
            });
            let command = Process::open(command.unwrap().pid.unwrap()).unwrap();
            let _screen = heard_late.then(nobody_on_screen);
            // Windows' word on an end waits for this.
            let state = heard_late.then(|| follower.state());
            agent.step();
            wait_until("the command ends", || !command.running());
            drop(state);

            let mut ran = None;
            wait_until("its end is told of", || {
                ran = told.try_recv().ok();
                ran.is_some()
            });
            let ran = ran.unwrap();
            assert_eq!((ran.command.as_str(), ran.shell), (work, Shell::Bash));
            // The outer one only waits.
            assert!(ran.cpu >= 500_000, "heard late: {heard_late}, {ran:?}");
            assert!(ran.took >= 500_000, "{ran:?}");
            assert!(follower.state().used.is_empty());
        }
    }

    #[test]
    fn one_inside_a_command_ends_alone() {
        // One that ends by itself has another after it, so the command goes on all the same.
        let (mut agent, follower) =
            followed(&format!("cmd /d /c \"for /l %i in (1,1,600) do {NESTED}\""));
        follower.asked("call", NESTED, None, true);
        agent.step();
        let ping = |but: Option<&ProgramId>| {
            let command = find(&follower, NESTED)?;
            let mut inside = command.inside.into_iter();
            inside.find(|it| it.name.to_lowercase().starts_with("ping") && Some(&it.id) != but)
        };
        let mut first = None;
        let runs = in_time(|| {
            first = ping(None);
            first.is_some()
        });
        assert!(runs, "the first does not run: {:#?}", follower.list());
        let first = first.unwrap().id;
        let stopped = follower.stop(&first.0).unwrap();
        assert_eq!((stopped.ended, stopped.left), (1, vec![]));
        let goes_on = in_time(|| ping(Some(&first)).is_some());
        assert!(goes_on, "no other after {first:?}: {:#?}", follower.list());
    }

    #[test]
    fn a_program_that_outlives_its_command_is_background_also_for_the_next_core() {
        let left = "start /b ping -n 600 127.0.0.1";
        let (mut agent, follower) = followed(&format!(
            "cmd /d /c \"set /p x= & {left}\" & set /p x= & cmd /d /c \"set /p x= & exit 7\" & set /p x="
        ));
        follower.asked("call", left, Some("Start it"), true);
        agent.step();
        wait_until("the command is seen", || {
            find(&follower, "Start it").is_some()
        });
        agent.step();
        let background = |follower: &Follower| {
            let programs = follower.list().programs.into_iter();
            let mut programs = programs.filter(|it| it.ended.is_none());
            programs.find(|it| it.kind == ProgramKind::Background)
        };
        let mut program = None;
        wait_until("the program is left alone", || {
            program = background(&follower);
            program.is_some()
        });
        let program = program.unwrap();
        assert_eq!(program.from.as_deref(), Some("Start it"));
        assert_eq!(program.title.as_deref(), Some("Start it"));
        drop(follower);

        let next = Follower::of(agent.id(), "", &[], None).unwrap();
        let still = background(&next).unwrap();
        assert_eq!((still.pid, &still.name), (program.pid, &program.name));
        assert_eq!((still.from, still.title), (None, None));

        next.asked("other", "exit 7", Some("Fail"), true);
        agent.step();
        wait_until("the next core hears of new programs", || {
            find(&next, "Fail").is_some()
        });
        agent.step();
        wait_until("it hears of their end", || {
            let end = find(&next, "Fail").and_then(|it| it.ended);
            end.is_some_and(|end| end.code == Some(7))
        });
        let stopped = next.stop(&program.pid.unwrap().to_string()).unwrap();
        assert_eq!((stopped.ended, stopped.left), (1, vec![]));
        assert!(background(&next).is_none());
    }

    #[test]
    fn a_command_that_is_just_ending_does_not_hide_what_it_leaves_from_the_next_core() {
        let (mut agent, follower) = followed(&format!(
            "cmd /d /c \"set /p x= & start /b {NESTED}\" & set /p x="
        ));
        follower.asked("call", NESTED, Some("Start it"), true);
        agent.step();
        let mut command = None;
        wait_until("the command is seen", || {
            command = find(&follower, "Start it");
            command.is_some()
        });
        let command = Process::open(command.unwrap().pid.unwrap()).unwrap();
        agent.step();
        let left = || {
            let mut programs = follower.list().programs.into_iter();
            programs.find(|it| it.kind == ProgramKind::Background)
        };
        wait_until("the program is left alone", || left().is_some());
        let program = Process::open(left().unwrap().pid.unwrap()).unwrap();
        assert!(!command.running());

        // As a core that has only just begun to follow, while Windows still names the command.
        *follower.state() = State::default();
        follower.add_older(vec![(command, true), (program, true)], &[]);
        assert!(left().is_some());
    }

    #[test]
    fn a_script_whose_start_the_next_core_did_not_see_is_named_when_its_command_is_stopped() {
        let command = "cmd /d /c set /p x= ^& start /b ping -n 600 127.0.0.1 & set /p x=";
        let (mut agent, follower) = followed(&format!("cmd /d /c \"{command}\""));
        follower.asked("call", command, Some("Run it"), true);
        agent.step();
        wait_until("what starts the script is seen", || {
            find(&follower, "Run it").is_some_and(|it| it.inside.len() == 2)
        });
        agent.step();
        let ping = |it: &ProgramInside| it.name.to_lowercase().starts_with("ping");
        wait_until("only the command and the script are left", || {
            find(&follower, "Run it")
                .is_some_and(|it| it.inside.len() == 2 && it.inside.iter().any(ping))
        });
        drop(follower);

        let earlier = Earlier {
            call: ItemId("call".into()),
            command: command.into(),
            description: Some("Run it".into()),
        };
        let next = Follower::of(agent.id(), "", &[earlier], None).unwrap();
        let whole = find(&next, "Run it").unwrap();
        assert_eq!(whole.kind, ProgramKind::Command);
        assert_eq!(whole.item_id, Some(ItemId("call".into())));
        let script = next.list().programs.into_iter();
        let mut script = script.filter(|it| it.kind == ProgramKind::Background);
        let script = script.next().unwrap();

        let stopped = next.stop(&whole.id.0).unwrap();
        assert_eq!(stopped.ended, 1);
        let [left] = &stopped.left[..] else {
            panic!("{stopped:?}");
        };
        assert_eq!(left.pid, script.pid);
        let stopped = next.stop(&script.id.0).unwrap();
        assert_eq!((stopped.ended, stopped.left), (1, vec![]));
        let other = format!("{}-{:x}", script.pid.unwrap(), 0x1_0000);
        assert!(!next.knows(&other));
    }

    #[test]
    fn a_program_that_ended_before_it_was_looked_at_may_have_asked_windows() {
        let _screen = nobody_on_screen();
        let _asking = only_one_asking();
        let (mut agent, follower) = followed(&format!("cmd /d /c exit & cmd /d /c {NESTED}"));
        let (mut other, others) = followed(NESTED);
        let runs = |follower: &Follower| {
            let members = follower.family().members(&Tree::read().unwrap());
            let file = |(it, _): &(Process, bool)| it.file();
            let mut names = members.iter().filter_map(file);
            names.any(|file| words::stem(&file).eq_ignore_ascii_case("ping"))
        };
        port::catch_up();
        assert!(!follower.may_have_asked(clock()));
        // What tells of programs waits for this one, and so comes too late for the next.
        let held = others.state();
        other.step();
        wait_until("the one it waits for", || runs(&others));
        agent.step();
        wait_until("the one after the short one", || runs(&follower));
        drop(held);
        port::catch_up();
        let at = clock();
        assert!(follower.may_have_asked(at));
        assert!(!others.may_have_asked(at));
        assert!(!follower.may_have_asked(at + ticks(2 * HANDED_WITHIN)));
    }

    #[test]
    fn a_program_whose_line_comes_late_is_known_to_ask_windows() {
        let _asking = only_one_asking();
        let asks = "set /p x= & schtasks /run /tn none";
        let agent = Agent::run("set /p x=");
        let follower = Follower::of(agent.id(), "", &[], None).unwrap();
        let add_without_line = |id| {
            let process = Process::open(id).unwrap();
            let started = process.started;
            follower.add_with(&mut follower.state(), process, None);
            started
        };
        let late = Agent::run(asks);
        let started = add_without_line(late.id());
        assert!(follower.asked_windows(started).is_some());

        // One that ends before its line was there.
        let short = Agent::run(asks);
        let (id, started) = (short.id(), add_without_line(short.id()));
        assert!(!follower.may_have_asked(started));
        drop(short);
        follower.ended(id);
        assert!(follower.may_have_asked(started));
    }

    #[test]
    fn agents_followed_at_the_same_moment_are_all_heard_of() {
        for _ in 0..10 {
            let mut agents = [(); 4].map(|()| Agent::run(&format!("set /p x= & {NESTED}")));
            let ids = agents.each_ref().map(Agent::id);
            let together = std::sync::Barrier::new(ids.len());
            let followers = std::thread::scope(|scope| {
                let follow = |id| {
                    together.wait();
                    Follower::of(id, "", &[], None).unwrap()
                };
                let threads = ids.map(|id| scope.spawn(move || follow(id)));
                threads.map(|it| it.join().unwrap())
            });
            agents.iter_mut().for_each(Agent::step);
            for follower in followers {
                wait_until("Windows' word on its command", || {
                    let state = follower.state();
                    state.running().any(|it| it.line.contains("600"))
                });
            }
        }
    }

    #[test]
    fn what_claude_code_runs_for_itself_is_neither_listed_nor_stopped() {
        let (mut agent, follower) = followed(NESTED);
        agent.step();
        let mut id = None;
        wait_until("it runs", || {
            follower.look();
            let state = follower.state();
            id = state
                .running()
                .find(|it| !it.is_console())
                .map(|it| it.process.id);
            id.is_some()
        });
        assert_eq!(follower.list().programs, []);
        let id = id.unwrap().to_string();
        assert!(follower.knows(&id));
        assert_eq!(follower.stop(&id), None);
        assert!(!follower.knows(&std::process::id().to_string()));
    }

    #[test]
    fn a_program_windows_does_not_let_end_is_named() {
        let (mut agent, follower) = followed(NESTED);
        follower.asked("call", NESTED, Some("Wait"), true);
        agent.step();
        let mut command = None;
        wait_until("it runs", || {
            command = find(&follower, "Wait");
            command.is_some()
        });
        let command = command.unwrap();
        let id = command.pid.unwrap();
        cannot_be_ended(id);
        let stopped = follower.stop(&command.id.0).unwrap();
        assert_eq!(stopped.ended, 0);
        let [left] = &stopped.left[..] else {
            panic!("{stopped:?}");
        };
        assert_eq!(left.pid, Some(id));
        assert!(
            left.why.starts_with("Windows did not let Feresa end it"),
            "{left:?}"
        );
        assert!(find(&follower, "Wait").unwrap().ended.is_none());
    }

    /// Everyone may do anything with it but end it.
    fn cannot_be_ended(id: u32) {
        without_debug_privilege();
        let process = open_process(id, PROCESS_ALL_ACCESS).unwrap();
        let rules: Vec<u16> = "D:(D;;0x1;;;WD)(A;;0x1ffffe;;;WD)\0"
            .encode_utf16()
            .collect();
        let mut rules_read = ptr::null_mut();
        // SAFETY: `rules` ends with a null; what is read from it is kept for the test's whole run.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                rules.as_ptr(),
                SDDL_REVISION_1,
                &mut rules_read,
                ptr::null_mut(),
            )
        };
        assert!(ok != 0, "{}", io::Error::last_os_error());
        // SAFETY: the process is open with every right, and `rules_read` was filled above.
        let ok = unsafe {
            SetKernelObjectSecurity(
                process.as_raw_handle(),
                DACL_SECURITY_INFORMATION,
                rules_read,
            )
        };
        assert!(ok != 0, "{}", io::Error::last_os_error());
    }

    /// An administrator with it, as on CI, may end a process whatever its rules say.
    fn without_debug_privilege() {
        let mut token = ptr::null_mut();
        // SAFETY: the process' own handle is always valid, and `token` is a live out pointer.
        let ok =
            unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token) };
        assert!(ok != 0, "{}", io::Error::last_os_error());
        // SAFETY: `token` was opened above and is owned by nothing else.
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut off = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            ..Default::default()
        };
        // SAFETY: the name is a constant that ends with a null, and the out pointer is live.
        let ok = unsafe {
            LookupPrivilegeValueW(ptr::null(), SE_DEBUG_NAME, &mut off.Privileges[0].Luid)
        };
        assert!(ok != 0, "{}", io::Error::last_os_error());
        // SAFETY: the token is open for this, and `off` holds the one privilege it counts.
        let ok = unsafe {
            AdjustTokenPrivileges(
                token.as_raw_handle(),
                0,
                &off,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        assert!(ok != 0, "{}", io::Error::last_os_error());
    }
}
