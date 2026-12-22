//! The downloads, and which of two downloaders has each: WebView2's own, or Feresa's once it has
//! proved itself beside it. Whoever has it, the interface sees one download under one id.

pub mod kept;
pub mod names;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::Url;

use super::fetch::{Fetch, Progress, State};
use kept::Known;

/// How often the interface hears how far one is.
pub const TOLD_EVERY: Duration = Duration::from_millis(250);
const SPEED_OVER: Duration = Duration::from_secs(3);
/// WebView2 keeps a program Windows does not know until the owner decides, and says nothing. A virus
/// scanner can hold up any file for a while too.
const HELD_AFTER: Duration = Duration::from_secs(5);
const LOST_AFTER: Duration = Duration::from_secs(60);

/// A page can start them in a loop.
const MOST_AT_ONCE: usize = 10;
const MOST_A_MINUTE: usize = 30;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Shown {
    Running,
    Paused,
    Done,
    Cancelled,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Download {
    pub id: String,
    pub page: String,
    pub url: String,
    pub path: String,
    pub received: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed: Option<u64>,
    pub state: Shown,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub resumes: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadAction {
    Pause,
    Resume,
    Cancel,
    Open,
    Show,
}

/// WebView2's download.
pub trait Browsers {
    fn pause(&self);
    fn resume(&self);
    fn cancel(&self);
    fn received(&self) -> u64;
    fn has_finished(&self) -> bool;
}

/// Feresa's.
pub trait Fast {
    fn pause(&self);
    fn cancel(&self);
}

impl Fast for Fetch {
    fn pause(&self) {
        Fetch::pause(self);
    }

    fn cancel(&self) {
        Fetch::cancel(self);
    }
}

pub enum BrowserState {
    Running,
    Paused,
    Finished,
    /// It can go on when the owner resumes it.
    Interrupted(String),
    /// By the owner in WebView2's own window, or by Feresa itself.
    Cancelled,
    Failed(String),
}

enum Engine {
    /// It has no name yet.
    Starting,
    Browser(Box<dyn Browsers>, Option<Box<dyn Fast>>),
    Fast(Box<dyn Fast>),
    /// Its files wait in the folder, and nothing works on them.
    Left,
    /// WebView2 is done with the file, which moves to its name.
    Moving,
    Over,
}

struct Entry {
    page: String,
    /// The page whose window WebView2 downloads it for.
    host: String,
    url: String,
    /// Where the fast downloader could ask for it, the best first.
    addresses: Vec<Url>,
    /// The page that started it.
    from: Option<String>,
    path: PathBuf,
    /// The folder WebView2 writes it in.
    work: PathBuf,
    engine: Engine,
    /// Reports of any other try are old.
    run: u64,
    state: Shown,
    received: u64,
    total: Option<u64>,
    /// What WebView2 had when the other took over, so that the interface sees no step back.
    had: u64,
    /// What the fast one said last.
    fast: u64,
    seen: VecDeque<(Instant, u64)>,
    told: Option<Instant>,
    whole_since: Option<Instant>,
    said_held: bool,
    /// WebView2's own question is open on its page.
    asking: bool,
}

/// What has to be done outside of here, in this order.
#[derive(Debug, PartialEq)]
pub enum Next {
    Tell(Download),
    Say(String),
    /// Moves WebView2's finished file.
    Move {
        id: String,
        work: PathBuf,
        path: PathBuf,
    },
    /// WebView2 needs its folder no more.
    Clear(PathBuf),
    /// A second copy of a finished file.
    Remove(PathBuf),
    /// Asks the server whether the fast downloader can have it.
    Probe {
        id: String,
        run: u64,
    },
    /// Finds its files and goes on with them.
    TakeUp(String),
    /// Its files stay when it is worth trying again.
    LookAtLeft {
        id: String,
        why: String,
    },
    RemoveLeft(PathBuf),
    /// The fast downloader is taking its files away.
    AwaitGone(PathBuf),
    Keep(Known),
    Forget(String),
    /// Only WebView2 itself can ask the owner about it.
    AskAboutHeld(String),
}

#[derive(Default)]
pub struct Downloads {
    all: HashMap<String, Entry>,
    next: Vec<Next>,
    started: HashMap<String, VecDeque<Instant>>,
}

pub struct Start {
    pub page: String,
    pub host: String,
    pub url: String,
    pub addresses: Vec<Url>,
    pub from: Option<String>,
    pub total: Option<u64>,
}

/// One that was found in the folder.
pub struct Found {
    pub path: PathBuf,
    pub url: String,
    pub received: u64,
    pub total: u64,
}

impl Downloads {
    pub fn take_next(&mut self) -> Vec<Next> {
        std::mem::take(&mut self.next)
    }

    /// False when its page has started too many.
    pub fn start(&mut self, id: &str, start: Start) -> bool {
        let now = Instant::now();
        self.started.retain(|_, all| {
            all.retain(|at| now - *at < Duration::from_secs(60));
            !all.is_empty()
        });
        let open = self.all.values();
        let open = open.filter(|it| it.host == start.host && it.is_unfinished());
        let started = self.started.entry(start.host.clone()).or_default();
        if started.len() >= MOST_A_MINUTE || open.count() >= MOST_AT_ONCE {
            return false;
        }
        started.push_back(now);
        let entry = Entry {
            page: start.page,
            host: start.host,
            addresses: start.addresses,
            from: start.from,
            total: start.total,
            ..Entry::new(start.url, PathBuf::new(), Engine::Starting, Shown::Running)
        };
        self.all.insert(id.into(), entry);
        true
    }

    /// Every path that is not free, though there may be no file yet.
    pub fn paths(&self) -> Vec<PathBuf> {
        let unfinished = self.all.values().filter(|it| it.is_unfinished());
        unfinished.map(|it| it.path.clone()).collect()
    }

    pub fn begin(&mut self, id: &str, path: PathBuf, work: PathBuf, own: Box<dyn Browsers>) {
        let Some(entry) = self.all.get_mut(id) else {
            return;
        };
        entry.path = path;
        entry.work = work;
        entry.engine = Engine::Browser(own, None);
        self.tell(id);
        self.probe(id);
    }

    /// It never got a file.
    pub fn could_not_begin(&mut self, id: &str, path: PathBuf, why: &str) {
        if let Some(entry) = self.all.get_mut(id) {
            entry.path = path;
        }
        self.fail(id, why);
    }

    fn probe(&mut self, id: &str) {
        if let Some(entry) = self.all.get_mut(id)
            && entry.total.is_some()
            && !entry.addresses.is_empty()
        {
            entry.run += 1;
            let (id, run) = (id.to_string(), entry.run);
            self.next.push(Next::Probe { id, run });
        }
    }

    /// Where the fast downloader should put it, if it is still to have it.
    pub fn wants_fast(&self, id: &str, run: u64) -> Option<PathBuf> {
        let entry = self.all.get(id)?;
        let waits = matches!(entry.engine, Engine::Browser(_, None));
        let wants = waits && entry.run == run && entry.state == Shown::Running;
        wants.then(|| entry.path.clone())
    }

    /// Lets the fast one run beside WebView2's until its first bytes are in.
    pub fn try_fast(&mut self, id: &str, run: u64, fast: Box<dyn Fast>) {
        let wanted = self.wants_fast(id, run).is_some();
        match self.all.get_mut(id) {
            Some(Entry {
                engine: Engine::Browser(_, trial),
                ..
            }) if wanted => *trial = Some(fast),
            _ => fast.cancel(),
        }
    }

    pub fn browser_progress(&mut self, id: &str, received: u64) {
        let Some(entry) = self.all.get_mut(id) else {
            return;
        };
        if !matches!(entry.engine, Engine::Browser(..)) || entry.state != Shown::Running {
            return;
        }
        entry.received = received;
        self.tell_now_and_then(id);
    }

    pub fn browser_state(&mut self, id: &str, state: BrowserState) {
        let Some(entry) = self.all.get_mut(id) else {
            return;
        };
        let Engine::Browser(_, trial) = &mut entry.engine else {
            return;
        };
        match state {
            BrowserState::Cancelled => self.cancel(id),
            BrowserState::Running => {
                let was = std::mem::replace(&mut entry.state, Shown::Running);
                if was != Shown::Running {
                    self.tell(id);
                    self.probe(id);
                }
            }
            BrowserState::Paused => {
                entry.state = Shown::Paused;
                self.tell(id);
            }
            BrowserState::Finished => {
                self.end_trial(id);
                if let Some(entry) = self.all.get_mut(id) {
                    entry.engine = Engine::Moving;
                    self.next.push(Next::Move {
                        id: id.into(),
                        work: entry.work.clone(),
                        path: entry.path.clone(),
                    });
                }
            }
            // The one on trial has every chance WebView2's had, and may do better.
            BrowserState::Interrupted(_) | BrowserState::Failed(_) if trial.is_some() => {
                self.take_over(id);
            }
            BrowserState::Interrupted(why) => {
                entry.state = Shown::Paused;
                self.tell(id);
                self.say(id, &why);
            }
            BrowserState::Failed(why) => {
                self.next.push(Next::Clear(entry.work.clone()));
                self.fail(id, &why);
            }
        }
    }

    /// Leaves the download with WebView2. Whatever else comes from the fast one is old.
    fn end_trial(&mut self, id: &str) {
        if let Some(entry) = self.all.get_mut(id) {
            entry.run += 1;
            if let Engine::Browser(_, trial) = &mut entry.engine
                && let Some(trial) = trial.take()
            {
                trial.cancel();
                self.next.push(Next::AwaitGone(entry.path.clone()));
            }
        }
    }

    /// WebView2's file is at its name, or could not be moved there.
    pub fn moved(&mut self, id: &str, to: Result<PathBuf, String>) {
        match to {
            Ok(path) => self.finish(id, path),
            Err(why) => self.fail(id, &why),
        }
    }

    /// The fast one has the download from here on.
    fn take_over(&mut self, id: &str) {
        let Some(entry) = self.all.get_mut(id) else {
            return;
        };
        match std::mem::replace(&mut entry.engine, Engine::Over) {
            Engine::Browser(own, Some(fast)) => {
                own.cancel();
                entry.engine = Engine::Fast(fast);
            }
            other => {
                entry.engine = other;
                return;
            }
        }
        entry.state = Shown::Running;
        entry.had = entry.received;
        entry.fast = 0;
        let (known, work) = (entry.known(id, false), entry.work.clone());
        self.next.push(Next::Clear(work));
        self.next.push(Next::Keep(known));
        self.tell(id);
    }

    pub fn fast_report(&mut self, id: &str, run: u64, progress: Progress) {
        let Some(entry) = self.all.get_mut(id) else {
            return;
        };
        if entry.state == Shown::Cancelled || entry.run != run {
            if let State::Done(path) = progress.state {
                // Cancelled just as it finished: the file is there, so the list says so.
                if entry.state == Shown::Cancelled {
                    self.finish(id, path);
                } else {
                    self.next.push(Next::Remove(path));
                }
            }
            return;
        }
        if let Engine::Browser(own, _) = &entry.engine {
            let gives_up = matches!(progress.state, State::Paused | State::Failed(_));
            // The fast one starts from nothing, so past the middle it seldom wins.
            let too_late = progress.state == State::Running && own.received() > progress.total / 2;
            if gives_up || too_late || own.has_finished() {
                self.end_trial(id);
                if let State::Done(path) = progress.state {
                    self.next.push(Next::Remove(path));
                }
                return;
            }
            if progress.received == 0 {
                return;
            }
            self.take_over(id);
        }
        let Some(entry) = self.all.get_mut(id) else {
            return;
        };
        // It started over: the file on the server is another one now.
        if entry.total != Some(progress.total) || progress.received < entry.fast {
            entry.had = 0;
        }
        entry.total = Some(progress.total);
        entry.fast = progress.received;
        entry.received = match progress.state {
            State::Running => progress.received.max(entry.had),
            _ => progress.received,
        };
        match progress.state {
            State::Running => self.tell_with(id, Some(progress.bytes_per_second)),
            State::Paused => {
                entry.state = Shown::Paused;
                self.tell(id);
            }
            State::Done(path) => self.finish(id, path),
            State::Failed(why) => self.next.push(Next::LookAtLeft { id: id.into(), why }),
        }
    }

    /// After a failure: with its files still there it waits for another try instead.
    pub fn looked_at_left(&mut self, id: &str, is_left: bool, why: &str) {
        let Some(entry) = self.all.get_mut(id) else {
            return;
        };
        if entry.state != Shown::Running {
            return;
        }
        if is_left {
            entry.state = Shown::Paused;
            self.tell(id);
            self.say(id, why);
        } else {
            self.fail(id, why);
        }
    }

    pub fn pause(&mut self, id: &str) {
        let Some(entry) = self.all.get(id) else {
            return;
        };
        if entry.state != Shown::Running {
            return;
        }
        match &entry.engine {
            Engine::Browser(own, _) => {
                own.pause();
                self.end_trial(id);
            }
            Engine::Fast(fast) => fast.pause(),
            Engine::Starting | Engine::Left | Engine::Moving | Engine::Over => {}
        }
    }

    pub fn resume(&mut self, id: &str) {
        let Some(entry) = self.all.get_mut(id) else {
            return;
        };
        if entry.state != Shown::Paused {
            return;
        }
        match &entry.engine {
            Engine::Browser(own, _) => own.resume(),
            Engine::Fast(_) | Engine::Left => {
                entry.engine = Engine::Left;
                entry.state = Shown::Running;
                entry.had = 0;
                self.next.push(Next::TakeUp(id.into()));
                self.tell(id);
            }
            Engine::Starting | Engine::Moving | Engine::Over => {}
        }
    }

    /// The number its reports must carry, or `None` when it was cancelled meanwhile.
    pub fn takes_up(&mut self, id: &str) -> Option<u64> {
        let entry = self.all.get_mut(id)?;
        let waits = matches!(entry.engine, Engine::Left) && entry.state == Shown::Running;
        entry.run += u64::from(waits);
        waits.then_some(entry.run)
    }

    pub fn took_up(&mut self, id: &str, path: PathBuf, fast: Box<dyn Fast>) {
        if let Some(entry) = self.all.get_mut(id) {
            entry.path = path;
            entry.engine = Engine::Fast(fast);
        }
    }

    pub fn cancel(&mut self, id: &str) {
        let Some(entry) = self.all.get(id) else {
            return;
        };
        if !entry.is_unfinished() {
            return;
        }
        match &entry.engine {
            Engine::Browser(own, _) => {
                own.cancel();
                self.next.push(Next::Clear(entry.work.clone()));
                self.end_trial(id);
            }
            Engine::Fast(fast) => {
                fast.cancel();
                self.next.push(Next::AwaitGone(entry.path.clone()));
            }
            Engine::Left => self.next.push(Next::RemoveLeft(entry.path.clone())),
            // The file is whole and about to have its name.
            Engine::Starting | Engine::Moving | Engine::Over => return,
        }
        if let Some(entry) = self.all.get_mut(id) {
            entry.engine = Engine::Over;
            entry.state = Shown::Cancelled;
        }
        self.next.push(Next::Forget(id.into()));
        self.tell(id);
    }

    fn finish(&mut self, id: &str, path: PathBuf) {
        let Some(entry) = self.all.get_mut(id) else {
            return;
        };
        entry.path = path;
        entry.engine = Engine::Over;
        entry.state = Shown::Done;
        entry.received = entry.total.unwrap_or(entry.received);
        let known = entry.known(id, true);
        self.next.push(Next::Keep(known));
        self.tell(id);
    }

    fn fail(&mut self, id: &str, why: &str) {
        let Some(entry) = self.all.get_mut(id) else {
            return;
        };
        entry.engine = Engine::Over;
        entry.state = Shown::Failed;
        self.next.push(Next::Forget(id.into()));
        self.tell(id);
        self.say(id, why);
    }

    /// WebView2 says nothing more about any of its downloads.
    pub fn browser_died(&mut self) {
        const WHY: &str = "The browser stopped.";
        let ids: Vec<String> = self.all.keys().cloned().collect();
        for id in ids {
            match self.all[&id].engine {
                Engine::Browser(..) => self.browser_state(&id, BrowserState::Failed(WHY.into())),
                // Nobody was told of it yet.
                Engine::Starting => {
                    self.all.remove(&id);
                }
                _ => {}
            }
        }
    }

    /// Stops the fast ones where they are.
    pub fn leave(&mut self) {
        for entry in self.all.values() {
            if let Engine::Fast(fast) = &entry.engine
                && entry.state == Shown::Running
            {
                fast.pause();
            }
        }
    }

    /// Whether Feresa could exit now without losing a finished file or a place to go on from.
    pub fn is_at_rest(&self) -> bool {
        !self.all.values().any(|it| {
            it.state == Shown::Running && matches!(it.engine, Engine::Fast(_) | Engine::Moving)
        })
    }

    /// Adds what an earlier Feresa left, under the id it had there.
    pub fn found(&mut self, found: Vec<Found>, known: &[Known]) -> Vec<Download> {
        let mut new = Vec::new();
        for found in found {
            let is_its = |path: &PathBuf| names::is_among(path, std::slice::from_ref(&found.path));
            if self.all.values().any(|it| is_its(&it.path)) {
                continue;
            }
            let known = known.iter().rfind(|it| !it.finished && is_its(&it.path));
            let id = known
                .map(|it| it.id.clone())
                .filter(|id| !self.all.contains_key(id))
                .unwrap_or_else(|| uuid::Uuid::now_v7().to_string());
            let entry = Entry {
                page: known.map(|it| it.page.clone()).unwrap_or_default(),
                from: known.and_then(|it| it.from.clone()),
                received: found.received,
                total: Some(found.total),
                ..Entry::new(found.url, found.path, Engine::Left, Shown::Paused)
            };
            new.push(entry.shown(&id, None));
            self.all.insert(id, entry);
        }
        new
    }

    /// The running and the paused ones.
    pub fn unfinished(&self) -> Vec<Download> {
        let mut all: Vec<Download> = self
            .all
            .iter()
            .filter(|(_, it)| it.is_unfinished() && !matches!(it.engine, Engine::Starting))
            .map(|(id, it)| it.shown(id, None))
            .collect();
        all.sort_by(|a, b| a.id.cmp(&b.id));
        all
    }

    pub fn state(&self, id: &str) -> Option<Shown> {
        self.all.get(id).map(|it| it.state)
    }

    pub fn path(&self, id: &str) -> Option<PathBuf> {
        self.all.get(id).map(|it| it.path.clone())
    }

    pub fn addresses(&self, id: &str) -> Vec<Url> {
        let entry = self.all.get(id);
        entry.map(|it| it.addresses.clone()).unwrap_or_default()
    }

    pub fn from(&self, id: &str) -> Option<Url> {
        Url::parse(self.all.get(id)?.from.as_deref()?).ok()
    }

    pub fn total(&self, id: &str) -> Option<u64> {
        self.all.get(id)?.total
    }

    /// Whether an update would lose one that this page started.
    pub fn holds(&self, page: &str) -> bool {
        let mut all = self.all.values().filter(|it| it.page == page);
        all.any(|it| {
            it.state == Shown::Running || (it.state == Shown::Paused && !it.outlives_feresa())
        })
    }

    /// WebView2 tells nothing about a download once its page's window is gone.
    pub fn needs_window(&self, host: &str) -> bool {
        let mut all = self.all.values().filter(|it| it.host == host);
        all.any(|it| it.is_unfinished() && it.is_browsers())
    }

    /// WebView2's own end with the browser, and the fast ones ask it for cookies.
    pub fn needs_browser(&self) -> bool {
        let mut all = self.all.values().filter(|it| it.is_unfinished());
        all.any(|it| it.is_browsers() || it.state == Shown::Running)
    }

    /// Looks for those that are whole and still not finished.
    pub fn look_for_held(&mut self, front: Option<&str>, is_open: impl Fn(&str) -> bool) {
        let mut lost = Vec::new();
        for (id, entry) in &mut self.all {
            let is_whole = match &entry.engine {
                Engine::Browser(own, None) => {
                    entry.total == Some(own.received()) && !own.has_finished()
                }
                _ => false,
            };
            if !is_whole || entry.state != Shown::Running {
                entry.whole_since = None;
                entry.asking = false;
                continue;
            }
            let since = entry.whole_since.get_or_insert_with(Instant::now).elapsed();
            if !is_open(&entry.host) {
                if since >= LOST_AFTER {
                    lost.push(id.clone());
                }
                continue;
            }
            if since < HELD_AFTER {
                continue;
            }
            if !std::mem::replace(&mut entry.said_held, true) {
                let name = entry.name();
                self.next.push(Next::Say(format!(
                    "Windows does not know {name}. Its page asks whether to keep it."
                )));
            }
            let in_front = front == Some(entry.host.as_str());
            if in_front && !entry.asking {
                self.next.push(Next::AskAboutHeld(entry.host.clone()));
            }
            entry.asking = in_front;
        }
        for id in lost {
            if let Engine::Browser(own, _) = &self.all[&id].engine {
                own.cancel();
            }
            let why = "Windows does not know it, and the page that could ask about it is closed.";
            self.browser_state(&id, BrowserState::Failed(why.into()));
        }
    }

    fn say(&mut self, id: &str, why: &str) {
        if let Some(entry) = self.all.get(id) {
            let text = format!("{}: {why}", entry.name());
            self.next.push(Next::Say(text));
        }
    }

    fn tell(&mut self, id: &str) {
        self.tell_with(id, None);
    }

    fn tell_now_and_then(&mut self, id: &str) {
        let told = self.all.get(id).and_then(|it| it.told);
        if told.is_some_and(|at| at.elapsed() < TOLD_EVERY) {
            return;
        }
        let speed = self.all.get_mut(id).map(Entry::measure);
        self.tell_with(id, speed);
    }

    fn tell_with(&mut self, id: &str, speed: Option<u64>) {
        if let Some(entry) = self.all.get_mut(id) {
            entry.told = Some(Instant::now());
            if entry.state != Shown::Running {
                entry.seen.clear();
            }
            self.next.push(Next::Tell(entry.shown(id, speed)));
        }
    }
}

impl Entry {
    fn new(url: String, path: PathBuf, engine: Engine, state: Shown) -> Self {
        Self {
            page: String::new(),
            host: String::new(),
            url,
            addresses: Vec::new(),
            from: None,
            path,
            work: PathBuf::new(),
            engine,
            run: 0,
            state,
            received: 0,
            total: None,
            had: 0,
            fast: 0,
            seen: VecDeque::new(),
            told: None,
            whole_since: None,
            said_held: false,
            asking: false,
        }
    }

    fn is_unfinished(&self) -> bool {
        matches!(self.state, Shown::Running | Shown::Paused)
    }

    fn is_browsers(&self) -> bool {
        matches!(self.engine, Engine::Starting | Engine::Browser(..))
    }

    fn outlives_feresa(&self) -> bool {
        matches!(self.engine, Engine::Fast(_) | Engine::Left)
    }

    fn name(&self) -> String {
        let name = self.path.file_name().unwrap_or_default();
        name.to_string_lossy().into()
    }

    fn known(&self, id: &str, finished: bool) -> Known {
        Known {
            id: id.into(),
            page: self.page.clone(),
            path: self.path.clone(),
            from: self.from.clone().filter(|_| !finished),
            finished,
            at: 0,
        }
    }

    fn shown(&self, id: &str, speed: Option<u64>) -> Download {
        Download {
            id: id.into(),
            page: self.page.clone(),
            url: self.url.clone(),
            path: self.path.to_string_lossy().into(),
            received: self.received,
            total: self.total,
            speed: speed.filter(|_| self.state == Shown::Running),
            state: self.state,
            resumes: self.is_unfinished() && self.outlives_feresa(),
        }
    }

    /// Bytes a second over the last few seconds.
    fn measure(&mut self) -> u64 {
        let now = Instant::now();
        self.seen.push_back((now, self.received));
        while self.seen.len() > 2 && now - self.seen[1].0 >= SPEED_OVER {
            self.seen.pop_front();
        }
        let (since, before) = self.seen[0];
        let seconds = (now - since).as_secs_f64();
        if seconds < 0.1 {
            return 0;
        }
        (self.received.saturating_sub(before) as f64 / seconds) as u64
    }
}

#[cfg(test)]
mod tests;
