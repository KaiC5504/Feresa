//! The downloads, and which of two downloaders has each: the browser's own, or Feresa's once it has
//! proved itself beside it. Whoever has it, the interface sees one download under one id.

pub mod desk;
mod entry;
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

use super::fetch::{Progress, State};
use entry::{Engine, Entry};
use kept::{Change, Known};
pub use trial::MEASURED_OVER;
use trial::{Trial, Verdict};

/// How often the interface hears how far one is.
pub const TOLD_EVERY: Duration = Duration::from_millis(250);

/// A page can start them in a loop.
const MOST_AT_ONCE: usize = 10;
const MOST_A_MINUTE: usize = 30;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Shown {
    #[default]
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

    fn one<'a>(&'a mut self, id: &'a str) -> Option<One<'a>> {
        let (entry, next) = (self.all.get_mut(id)?, &mut self.next);
        Some(One { id, entry, next })
    }

    pub fn begin(&mut self, id: &str, path: PathBuf, work: PathBuf, own: Box<dyn Browsers>) {
        let Some(mut one) = self.one(id) else { return };
        one.entry.path = path;
        one.entry.work = work;
        one.entry.engine = Engine::Browser(own, None);
        one.next.push(one.entry.kept(id, false));
        one.tell(None);
        one.probe();
    }

    /// It never got a file.
    pub fn could_not_begin(&mut self, id: &str, path: PathBuf, why: &str) {
        if let Some(mut one) = self.one(id) {
            one.entry.path = path;
            one.fail(why);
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

    pub fn browser_progress(&mut self, id: &str, received: u64) {
        let Some(mut one) = self.one(id) else { return };
        let entry = &mut *one.entry;
        if !matches!(entry.engine, Engine::Browser(..)) || entry.state != Shown::Running {
            return;
        }
        entry.received = received;
        if received > 0 {
            entry.first.get_or_insert((Instant::now(), received));
        }
        one.next.extend(entry.read_total());
        if entry.told.is_none_or(|at| at.elapsed() >= TOLD_EVERY) {
            let speed = entry.measure();
            one.tell(Some(speed));
        }
        one.judge();
    }

    pub fn browser_state(&mut self, id: &str, state: BrowserState) {
        use Cause::{Connection, Refusal};
        let Some(mut one) = self.one(id) else { return };
        if let BrowserState::Interrupted(Refusal, why) | BrowserState::Failed(Refusal, why) = state
        {
            return one.refuse(&why);
        }
        let Engine::Browser(_, trial) = &one.entry.engine else {
            return;
        };
        let can_take_over = trial.is_some() && !one.entry.has_every_byte();
        match state {
            BrowserState::Cancelled => {
                let _ = one.cancel();
            }
            BrowserState::Running => {
                let was = std::mem::replace(&mut one.entry.state, Shown::Running);
                if was != Shown::Running {
                    one.entry.first = None;
                    one.tell(None);
                    one.probe();
                }
            }
            BrowserState::Paused => {
                one.entry.state = Shown::Paused;
                one.end_trial();
                one.tell(None);
            }
            BrowserState::Finished => {
                one.end_trial();
                one.move_into_place(false);
            }
            // The one on trial has every chance the browser's had, and may do better.
            BrowserState::Interrupted(Connection, _) | BrowserState::Failed(Connection, _)
                if can_take_over =>
            {
                one.take_over();
            }
            BrowserState::Interrupted(_, why) => {
                one.end_trial();
                one.stop(Shown::Paused, &why);
            }
            BrowserState::Failed(_, why) => {
                one.next.push(Next::Clear(one.entry.work.clone()));
                one.end_trial();
                one.fail(&why);
            }
        }
    }

    /// The browser's file is at its name, or could not be moved there yet.
    pub fn moved(&mut self, id: &str, to: Result<PathBuf, NotMoved>) {
        let Some(mut one) = self.one(id) else { return };
        match to {
            Ok(path) => one.finish(path),
            Err(NotMoved { is_held: true, .. }) => {
                if !matches!(one.entry.engine, Engine::Moving(true)) {
                    one.next.push(one.entry.kept(id, false));
                    one.say("It is whole, but another program holds it. Feresa keeps trying.");
                }
                one.move_into_place(true);
            }
            Err(NotMoved { why, .. }) => {
                one.next.push(one.entry.kept(id, false));
                one.entry.engine = Engine::Over;
                one.stop(Shown::Failed, &why);
            }
        }
    }

    pub fn fast_report(&mut self, id: &str, run: u64, progress: Progress) {
        let Some(mut one) = self.one(id) else { return };
        if one.entry.state == Shown::Cancelled || one.entry.run != run {
            if let State::Done(path) = progress.state {
                // Cancelled just as it finished: the file is there, so the list says so.
                if one.entry.state == Shown::Cancelled {
                    one.finish(path);
                } else {
                    one.next.push(Next::Remove(path));
                }
            }
            return;
        }
        let is_browsers_own = one.entry.has_every_byte();
        let refusal = one.entry.refusal();
        if let Engine::Browser(_, Some(trial)) = &mut one.entry.engine {
            trial.received = progress.received;
            trial.refused |= progress.refused;
            match &progress.state {
                State::Running => {
                    one.judge();
                    if !matches!(one.entry.engine, Engine::Fast(_)) {
                        return;
                    }
                }
                State::Done(path) if is_browsers_own || refusal.is_some() => {
                    one.next.push(Next::Remove(path.clone()));
                    return match refusal {
                        Some(why) => one.refuse(&why),
                        None => one.end_trial(),
                    };
                }
                State::Done(_) => one.take_over(),
                State::Paused(_) | State::Failed(_) => return one.end_trial(),
            }
        }
        let entry = &mut *one.entry;
        if let Engine::Fast(fast) = &entry.engine
            && entry.path != fast.target()
        {
            // It had not taken its name yet when it took over from a browser's that failed.
            entry.path = fast.target();
            one.next.push(entry.kept(id, false));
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
            State::Running => one.tell(Some(progress.bytes_per_second)),
            State::Paused(None) => {
                entry.state = Shown::Paused;
                one.tell(None);
            }
            State::Paused(Some(why)) => one.stop(Shown::Paused, &why),
            State::Done(path) => one.finish(path),
            State::Failed(why) => one.next.push(Next::LookAtLeft { id: id.into(), why }),
        }
    }

    /// After a failure: with its files still there it waits for another try instead.
    pub fn looked_at_left(&mut self, id: &str, is_left: bool, why: &str) {
        let one = self.one(id).filter(|one| one.entry.state == Shown::Running);
        let Some(mut one) = one else { return };
        if is_left {
            one.stop(Shown::Paused, why);
        } else {
            one.fail(why);
        }
    }

    pub fn pause(&mut self, id: &str) -> Result<(), String> {
        let one = self.one(id).filter(|one| one.entry.state == Shown::Running);
        let Some(mut one) = one else { return Ok(()) };
        match &one.entry.engine {
            Engine::Browser(own, _) => {
                own.pause();
                one.end_trial();
            }
            Engine::Fast(fast) => fast.pause(),
            Engine::Starting | Engine::Left | Engine::Moving(_) | Engine::Over => {}
        }
        Ok(())
    }

    pub fn resume(&mut self, id: &str) -> Result<(), String> {
        let one = self.one(id).filter(|one| one.entry.state == Shown::Paused);
        let Some(mut one) = one else { return Ok(()) };
        match &one.entry.engine {
            Engine::Browser(own, _) => {
                if !own.resume() {
                    return Err("It cannot go on. Start it again from its page.".into());
                }
            }
            Engine::Fast(_) | Engine::Left => {
                one.entry.engine = Engine::Left;
                one.entry.state = Shown::Running;
                one.entry.had = 0;
                one.next.push(Next::TakeUp(id.into()));
                one.tell(None);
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
        self.one(id).map_or(Ok(()), |mut one| one.cancel())
    }

    /// The finished, failed and cancelled ones, here and in the record. No file goes.
    pub fn forget_ended(&mut self) {
        self.all.retain(|_, it| it.is_unfinished());
        let open = self.all.keys().cloned().collect();
        self.next.push(Next::Record(Change::ForgetEnded(open)));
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
        let Some(mut one) = self.one(&id) else { return };
        match left.path {
            Ok(path) => one.finish(path),
            Err(why) => one.stop(Shown::Failed, &why),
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

    /// Whether one is under way that only this list can bring to its end.
    pub fn is_at_work(&self) -> bool {
        self.all.values().any(|it| match it.engine {
            Engine::Left | Engine::Over => false,
            Engine::Fast(_) => it.state == Shown::Running,
            _ => true,
        })
    }

    pub fn state(&self, id: &str) -> Option<Shown> {
        self.all.get(id).map(|it| it.state)
    }

    pub fn path(&self, id: &str) -> Option<PathBuf> {
        self.all.get(id).map(|it| it.path.clone())
    }

    pub fn entry(&self, id: &str) -> Option<&Entry> {
        self.all.get(id)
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
}

/// One of them, and where what is to be done for it goes.
struct One<'a> {
    id: &'a str,
    entry: &'a mut Entry,
    next: &'a mut Vec<Next>,
}

impl One<'_> {
    fn tell(&mut self, speed: Option<u64>) {
        self.entry.told = Some(Instant::now());
        if self.entry.state != Shown::Running {
            self.entry.seen.clear();
        }
        self.next.push(Next::Tell(self.entry.shown(self.id, speed)));
    }

    fn say(&mut self, why: &str) {
        let text = format!("{}: {why}", self.entry.name());
        self.next.push(Next::Say(text));
    }

    fn stop(&mut self, state: Shown, why: &str) {
        self.entry.state = state;
        self.tell(None);
        self.say(why);
    }

    fn end(&mut self, state: Shown) {
        self.entry.engine = Engine::Over;
        self.entry.state = state;
        self.next.push(Next::Record(Change::Forget(self.id.into())));
        self.tell(None);
    }

    fn fail(&mut self, why: &str) {
        self.end(Shown::Failed);
        self.say(why);
    }

    fn finish(&mut self, path: PathBuf) {
        self.entry.path = path;
        self.entry.engine = Engine::Over;
        self.entry.state = Shown::Done;
        self.entry.received = self.entry.total.unwrap_or(self.entry.received);
        self.next.push(self.entry.kept(self.id, true));
        self.tell(None);
    }

    fn move_into_place(&mut self, again: bool) {
        self.entry.engine = Engine::Moving(again);
        self.next.push(Next::Move {
            id: self.id.into(),
            work: self.entry.work.clone(),
            path: self.entry.path.clone(),
            again,
        });
    }

    fn probe(&mut self) {
        let entry = &mut *self.entry;
        if entry.total.is_some() && !entry.addresses.is_empty() && !entry.tried {
            entry.run += 1;
            let (id, run) = (self.id.into(), entry.run);
            self.next.push(Next::Probe { id, run });
        }
    }

    /// Ends a trial whose outcome is clear.
    fn judge(&mut self) {
        let entry = &*self.entry;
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
            Verdict::Wins => self.take_over(),
            Verdict::Loses => {
                self.entry.tried = true;
                self.end_trial();
            }
        }
    }

    /// Leaves the download with the browser. Whatever else comes from the fast one is old.
    fn end_trial(&mut self) {
        self.entry.run += 1;
        if let Engine::Browser(_, trial) = &mut self.entry.engine
            && let Some(Trial { fast, .. }) = trial.take()
        {
            fast.cancel();
            self.next.push(Next::AwaitGone(fast.target()));
        }
    }

    /// The fast one has the download from here on.
    fn take_over(&mut self) {
        if let Some(why) = self.entry.refusal() {
            return self.refuse(&why);
        }
        let entry = &mut *self.entry;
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
        self.next.push(Next::Clear(entry.work.clone()));
        self.next.push(entry.kept(self.id, false));
        self.tell(None);
    }

    /// Whoever has the download by now, nothing of it stays. The refusal can come after the other
    /// took over, or even finished.
    fn refuse(&mut self, why: &str) {
        self.entry.run += 1;
        if matches!(self.entry.engine, Engine::Over) && self.entry.state == Shown::Done {
            self.next.push(Next::Remove(self.entry.path.clone()));
        } else if !self.drop_started() {
            return;
        }
        self.fail(why);
    }

    /// Stops whoever has the download, and has what is there of it removed. False when nobody has it.
    fn drop_started(&mut self) -> bool {
        match &self.entry.engine {
            Engine::Browser(own, _) => {
                own.cancel();
                self.next.push(Next::Clear(self.entry.work.clone()));
                self.end_trial();
            }
            Engine::Fast(fast) => {
                fast.cancel();
                self.next.push(Next::AwaitGone(fast.target()));
            }
            Engine::Left => {
                let path = self.entry.path.clone();
                self.next.push(Next::RemoveLeft(path));
            }
            Engine::Starting | Engine::Moving(_) | Engine::Over => return false,
        }
        true
    }

    fn cancel(&mut self) -> Result<(), String> {
        if !self.entry.is_unfinished() {
            return Ok(());
        }
        if let Engine::Moving(_) = self.entry.engine {
            return Err("It is whole and is getting its name.".into());
        }
        if self.drop_started() {
            self.end(Shown::Cancelled);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
