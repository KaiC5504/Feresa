//! The downloads, and which of two downloaders has each: the browser's own, or Feresa's once it has
//! proved itself beside it. Whoever has it, the interface sees one download under one id.

pub mod desk;
mod entry;
mod held;
pub mod kept;
pub mod names;
pub mod steps;
mod trial;
pub mod work;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use url::Url;

use super::fetch::{Fetch, Progress, State};
use entry::{Engine, Entry};
use kept::{Change, Known};
pub use trial::MEASURED_OVER;
use trial::{Trial, Verdict};

/// How often the interface hears how far one is.
pub const TOLD_EVERY: Duration = Duration::from_millis(250);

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

/// The browser's own download.
pub trait Browsers {
    fn pause(&self);
    /// False when it cannot go on.
    fn resume(&self) -> bool;
    fn cancel(&self);
    fn received(&self) -> u64;
    /// Some servers do not say, and then it is known only at the end.
    fn total(&self) -> Option<u64>;
    fn has_finished(&self) -> bool;
    /// Why it was refused, also when that was not told yet.
    fn refusal(&self) -> Option<String>;
}

/// Feresa's.
pub trait Fast {
    fn pause(&self);
    fn cancel(&self);
    /// It can take another number of the name than it was given.
    fn target(&self) -> PathBuf;
}

impl Fast for Fetch {
    fn pause(&self) {
        Fetch::pause(self);
    }

    fn cancel(&self) {
        Fetch::cancel(self);
    }

    fn target(&self) -> PathBuf {
        Fetch::target(self)
    }
}

/// What stopped the browser's own download.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cause {
    /// The server or the way to it. Another try may do better.
    Connection,
    /// The disk, or something that holds or takes the file there.
    File,
    /// Windows, a policy or a security check does not want the owner to have it.
    Refusal,
}

pub enum BrowserState {
    Running,
    Paused,
    Finished,
    /// It can go on when the owner resumes it.
    Interrupted(Cause, String),
    /// By the owner in the browser's own window, or by Feresa itself.
    Cancelled,
    Failed(Cause, String),
}

/// What has to be done outside of here, in this order.
#[derive(Debug, PartialEq)]
pub enum Next {
    Tell(Download),
    Say(String),
    /// Moves the browser's finished file, after a moment if somebody held it just now.
    Move {
        id: String,
        work: PathBuf,
        path: PathBuf,
        again: bool,
    },
    /// The size of the one in this folder is known now.
    NoteTotal(PathBuf, u64),
    /// The browser told no size, and no more bytes come.
    LookWhetherWhole {
        id: String,
        work: PathBuf,
        path: PathBuf,
    },
    /// The one in this folder is whole, but still the browser's.
    KeepWhole {
        id: String,
        work: PathBuf,
        path: PathBuf,
    },
    /// The browser needs its folder no more.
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
    Record(Change),
    /// Only WebView2 itself can ask the owner about it.
    AskAboutHeld(String),
    /// Makes the kept window a page again, beside the one that started its download.
    OpenAgain {
        host: String,
        beside: String,
    },
}

/// Why a whole file is not at its name yet.
pub struct NotMoved {
    pub why: String,
    /// Somebody else has it open, which ends.
    pub is_held: bool,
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
    pub is_top: bool,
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
            is_top: start.is_top,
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
        let known = entry.known(id, false);
        self.next.push(Next::Record(Change::Keep(known)));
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
            && !entry.tried
        {
            entry.run += 1;
            let (id, run) = (id.to_string(), entry.run);
            self.next.push(Next::Probe { id, run });
        }
    }

    /// Where the fast downloader should put it, if it is still to have it.
    pub fn wants_fast(&self, id: &str, run: u64) -> Option<PathBuf> {
        let entry = self.all.get(id)?;
        let waits = matches!(entry.engine, Engine::Browser(_, None)) && !entry.has_every_byte();
        let wants = waits && entry.run == run && entry.state == Shown::Running;
        wants.then(|| entry.path.clone())
    }

    /// Lets the fast one run beside the browser's until it is clear which is over first.
    pub fn try_fast(&mut self, id: &str, run: u64, fast: Box<dyn Fast>) {
        let wanted = self.wants_fast(id, run).is_some();
        match self.all.get_mut(id) {
            Some(Entry {
                engine: Engine::Browser(own, trial),
                first,
                ..
            }) if wanted => {
                let had = own.received();
                let alone = first.map_or(0.0, |(since, before)| {
                    let time = since.elapsed().max(MEASURED_OVER / 2);
                    had.saturating_sub(before) as f64 / time.as_secs_f64()
                });
                *trial = Some(Trial::new(fast, had, alone));
            }
            _ => fast.cancel(),
        }
    }

    /// Ends a trial whose outcome is clear.
    fn judge(&mut self, id: &str) {
        let Some(entry) = self.all.get_mut(id) else {
            return;
        };
        let (Engine::Browser(own, Some(trial)), Some(total)) = (&entry.engine, entry.total) else {
            return;
        };
        // Windows checks a whole file, and can leave it to the owner to decide.
        let verdict = if entry.has_every_byte() {
            Verdict::Loses
        } else {
            trial.verdict(own.received(), total)
        };
        match verdict {
            Verdict::Wait => {}
            Verdict::Wins => self.take_over(id),
            Verdict::Loses => {
                entry.tried = true;
                self.end_trial(id);
            }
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
        if received > 0 {
            entry.first.get_or_insert((Instant::now(), received));
        }
        let note = entry.read_total();
        self.next.extend(note);
        self.tell_now_and_then(id);
        self.judge(id);
    }

    pub fn browser_state(&mut self, id: &str, state: BrowserState) {
        use Cause::{Connection, Refusal};
        if let BrowserState::Interrupted(Refusal, why) | BrowserState::Failed(Refusal, why) = state
        {
            return self.refuse(id, &why);
        }
        let Some(entry) = self.all.get_mut(id) else {
            return;
        };
        let Engine::Browser(_, trial) = &entry.engine else {
            return;
        };
        let can_take_over = trial.is_some() && !entry.has_every_byte();
        match state {
            BrowserState::Cancelled => {
                let _ = self.cancel(id);
            }
            BrowserState::Running => {
                let was = std::mem::replace(&mut entry.state, Shown::Running);
                if was != Shown::Running {
                    entry.first = None;
                    self.tell(id);
                    self.probe(id);
                }
            }
            BrowserState::Paused => {
                entry.state = Shown::Paused;
                self.end_trial(id);
                self.tell(id);
            }
            BrowserState::Finished => {
                self.end_trial(id);
                self.move_into_place(id, false);
            }
            // The one on trial has every chance the browser's had, and may do better.
            BrowserState::Interrupted(Connection, _) | BrowserState::Failed(Connection, _)
                if can_take_over =>
            {
                self.take_over(id);
            }
            BrowserState::Interrupted(_, why) => {
                entry.state = Shown::Paused;
                self.end_trial(id);
                self.tell(id);
                self.say(id, &why);
            }
            BrowserState::Failed(_, why) => {
                self.next.push(Next::Clear(entry.work.clone()));
                self.end_trial(id);
                self.fail(id, &why);
            }
        }
    }

    /// Whoever has the download by now, nothing of it stays. The refusal can come after the other
    /// took over, or even finished.
    fn refuse(&mut self, id: &str, why: &str) {
        let Some(entry) = self.all.get_mut(id) else {
            return;
        };
        entry.run += 1;
        match &entry.engine {
            Engine::Browser(own, _) => {
                own.cancel();
                self.next.push(Next::Clear(entry.work.clone()));
                self.end_trial(id);
            }
            Engine::Fast(fast) => {
                fast.cancel();
                self.next.push(Next::AwaitGone(fast.target()));
            }
            Engine::Left => self.next.push(Next::RemoveLeft(entry.path.clone())),
            Engine::Over if entry.state == Shown::Done => {
                self.next.push(Next::Remove(entry.path.clone()));
            }
            Engine::Starting | Engine::Moving(_) | Engine::Over => return,
        }
        self.fail(id, why);
    }

    /// Leaves the download with the browser. Whatever else comes from the fast one is old.
    fn end_trial(&mut self, id: &str) {
        if let Some(entry) = self.all.get_mut(id) {
            entry.run += 1;
            if let Engine::Browser(_, trial) = &mut entry.engine
                && let Some(Trial { fast, .. }) = trial.take()
            {
                fast.cancel();
                self.next.push(Next::AwaitGone(fast.target()));
            }
        }
    }

    fn move_into_place(&mut self, id: &str, again: bool) {
        if let Some(entry) = self.all.get_mut(id) {
            entry.engine = Engine::Moving(again);
            self.next.push(Next::Move {
                id: id.into(),
                work: entry.work.clone(),
                path: entry.path.clone(),
                again,
            });
        }
    }

    /// The browser's file is at its name, or could not be moved there yet.
    pub fn moved(&mut self, id: &str, to: Result<PathBuf, NotMoved>) {
        let Some(entry) = self.all.get_mut(id) else {
            return;
        };
        match to {
            Ok(path) => self.finish(id, path),
            Err(NotMoved { is_held: true, .. }) => {
                if !matches!(entry.engine, Engine::Moving(true)) {
                    let known = entry.known(id, false);
                    self.next.push(Next::Record(Change::Keep(known)));
                    self.say(
                        id,
                        "It is whole, but another program holds it. Feresa keeps trying.",
                    );
                }
                self.move_into_place(id, true);
            }
            Err(NotMoved { why, .. }) => {
                let known = entry.known(id, false);
                entry.engine = Engine::Over;
                entry.state = Shown::Failed;
                self.next.push(Next::Record(Change::Keep(known)));
                self.tell(id);
                self.say(id, &why);
            }
        }
    }

    /// The fast one has the download from here on.
    fn take_over(&mut self, id: &str) {
        let Some(entry) = self.all.get_mut(id) else {
            return;
        };
        if let Some(why) = entry.refusal() {
            return self.refuse(id, &why);
        }
        match std::mem::replace(&mut entry.engine, Engine::Over) {
            Engine::Browser(own, Some(Trial { fast, received, .. })) => {
                own.cancel();
                entry.path = fast.target();
                entry.engine = Engine::Fast(fast);
                entry.fast = received;
            }
            other => {
                entry.engine = other;
                return;
            }
        }
        entry.state = Shown::Running;
        entry.had = entry.received;
        let (known, work) = (entry.known(id, false), entry.work.clone());
        self.next.push(Next::Clear(work));
        self.next.push(Next::Record(Change::Keep(known)));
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
        let is_browsers_own = entry.has_every_byte();
        let refusal = entry.refusal();
        if let Engine::Browser(_, Some(trial)) = &mut entry.engine {
            trial.received = progress.received;
            trial.refused |= progress.refused;
            match &progress.state {
                State::Running => {
                    self.judge(id);
                    let taken = self.all.get(id).map(|it| &it.engine);
                    if !matches!(taken, Some(Engine::Fast(_))) {
                        return;
                    }
                }
                State::Done(path) if is_browsers_own || refusal.is_some() => {
                    self.next.push(Next::Remove(path.clone()));
                    return match refusal {
                        Some(why) => self.refuse(id, &why),
                        None => self.end_trial(id),
                    };
                }
                State::Done(_) => self.take_over(id),
                State::Paused(_) | State::Failed(_) => return self.end_trial(id),
            }
        }
        let Some(entry) = self.all.get_mut(id) else {
            return;
        };
        if let Engine::Fast(fast) = &entry.engine
            && entry.path != fast.target()
        {
            // It had not taken its name yet when it took over from a browser's that failed.
            entry.path = fast.target();
            let known = entry.known(id, false);
            self.next.push(Next::Record(Change::Keep(known)));
        }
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
            State::Paused(why) => {
                entry.state = Shown::Paused;
                self.tell(id);
                if let Some(why) = why {
                    self.say(id, &why);
                }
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

    pub fn pause(&mut self, id: &str) -> Result<(), String> {
        if self.ask_again(id) {
            return Err("Every byte of it is here. Its page asks whether to keep it.".into());
        }
        let Some(entry) = self.all.get(id) else {
            return Ok(());
        };
        if entry.state != Shown::Running {
            return Ok(());
        }
        match &entry.engine {
            Engine::Browser(own, _) => {
                own.pause();
                self.end_trial(id);
            }
            Engine::Fast(fast) => fast.pause(),
            Engine::Starting | Engine::Left | Engine::Moving(_) | Engine::Over => {}
        }
        Ok(())
    }

    pub fn resume(&mut self, id: &str) -> Result<(), String> {
        let Some(entry) = self.all.get_mut(id) else {
            return Ok(());
        };
        if entry.state != Shown::Paused {
            return Ok(());
        }
        match &entry.engine {
            Engine::Browser(own, _) => {
                if !own.resume() {
                    return Err("It cannot go on. Start it again from its page.".into());
                }
            }
            Engine::Fast(_) | Engine::Left => {
                entry.engine = Engine::Left;
                entry.state = Shown::Running;
                entry.had = 0;
                self.next.push(Next::TakeUp(id.into()));
                self.tell(id);
            }
            Engine::Starting | Engine::Moving(_) | Engine::Over => {}
        }
        Ok(())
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

    pub fn cancel(&mut self, id: &str) -> Result<(), String> {
        let Some(entry) = self.all.get(id) else {
            return Ok(());
        };
        if !entry.is_unfinished() {
            return Ok(());
        }
        match &entry.engine {
            Engine::Browser(own, _) => {
                own.cancel();
                self.next.push(Next::Clear(entry.work.clone()));
                self.end_trial(id);
            }
            Engine::Fast(fast) => {
                fast.cancel();
                self.next.push(Next::AwaitGone(fast.target()));
            }
            Engine::Left => self.next.push(Next::RemoveLeft(entry.path.clone())),
            Engine::Moving(_) => return Err("It is whole and is getting its name.".into()),
            Engine::Starting | Engine::Over => return Ok(()),
        }
        if let Some(entry) = self.all.get_mut(id) {
            entry.engine = Engine::Over;
            entry.state = Shown::Cancelled;
        }
        self.next.push(Next::Record(Change::Forget(id.into())));
        self.tell(id);
        Ok(())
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
        self.next.push(Next::Record(Change::Keep(known)));
        self.tell(id);
    }

    fn fail(&mut self, id: &str, why: &str) {
        let Some(entry) = self.all.get_mut(id) else {
            return;
        };
        entry.engine = Engine::Over;
        entry.state = Shown::Failed;
        self.next.push(Next::Record(Change::Forget(id.into())));
        self.tell(id);
        self.say(id, why);
    }

    /// The finished, failed and cancelled ones, here and in the record. No file goes.
    pub fn forget_ended(&mut self) {
        self.all.retain(|_, it| it.is_unfinished());
        let open = self.all.keys().cloned().collect();
        self.next.push(Next::Record(Change::ForgetEnded(open)));
    }

    /// The browser says nothing more about any of its downloads.
    pub fn browser_died(&mut self) {
        const WHY: &str = "The browser stopped.";
        let ids: Vec<String> = self.all.keys().cloned().collect();
        for id in ids {
            match self.all[&id].engine {
                Engine::Browser(..) => {
                    if !self.leave_held(&id) {
                        self.browser_state(
                            &id,
                            BrowserState::Failed(Cause::Connection, WHY.into()),
                        );
                    }
                }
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
            let works = matches!(it.engine, Engine::Fast(_) | Engine::Moving(false));
            it.state == Shown::Running && works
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
                is_top: known.is_some_and(|it| it.is_top),
                received: found.received,
                total: Some(found.total),
                ..Entry::new(found.url, found.path, Engine::Left, Shown::Paused)
            };
            new.push(entry.shown(&id, None));
            self.all.insert(id, entry);
        }
        new
    }

    /// A whole file that an ended Feresa had not moved to its name.
    pub fn take_left(&mut self, left: work::Left) {
        let work::Note {
            id,
            page,
            url,
            path,
            total,
            ..
        } = left.note;
        if self.all.get(&id).is_some_and(Entry::is_unfinished) {
            return;
        }
        if left.path.is_err() && !left.waits {
            self.next.push(Next::Record(Change::Forget(id.clone())));
        }
        let entry = Entry {
            page,
            received: total.unwrap_or_default(),
            total,
            ..Entry::new(url, path, Engine::Over, Shown::Failed)
        };
        self.all.insert(id.clone(), entry);
        match left.path {
            Ok(path) => self.finish(&id, path),
            Err(why) => {
                self.tell(&id);
                self.say(&id, &why);
            }
        }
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

    pub fn is_top(&self, id: &str) -> bool {
        self.all.get(id).is_some_and(|it| it.is_top)
    }

    /// The window of this page is another's now.
    pub fn rehost(&mut self, from: &str, to: &str) {
        let hosted = self.all.values_mut().filter(|it| it.host == from);
        hosted.for_each(|it| it.host = to.into());
    }

    pub fn total(&self, id: &str) -> Option<u64> {
        self.all.get(id)?.total
    }

    /// What its folder says about it, but for its place.
    pub fn note(&self, id: &str) -> Option<work::Note> {
        self.all.get(id).map(|it| work::Note {
            id: id.into(),
            page: it.page.clone(),
            url: it.url.clone(),
            path: PathBuf::new(),
            total: it.total,
            held: false,
            whole: false,
        })
    }

    /// Whether an update would lose one that this page started.
    pub fn holds(&self, page: &str) -> bool {
        let mut all = self.all.values().filter(|it| it.page == page);
        all.any(|it| match it.state {
            Shown::Running => !matches!(it.engine, Engine::Moving(true)),
            Shown::Paused => !it.outlives_feresa(),
            _ => false,
        })
    }

    /// WebView2 tells nothing about a download once its page's window is gone.
    pub fn needs_window(&self, host: &str) -> bool {
        let mut all = self.all.values().filter(|it| it.host == host);
        all.any(|it| it.is_unfinished() && it.is_browsers())
    }

    /// The browser's own end with it, and the fast ones ask it for cookies.
    pub fn needs_browser(&self) -> bool {
        let mut all = self.all.values().filter(|it| it.is_unfinished());
        all.any(|it| it.is_browsers() || it.state == Shown::Running)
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

#[cfg(test)]
mod tests;
