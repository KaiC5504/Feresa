//! Drives the downloads of a browser that is told what to do by messages. The list has a thread of
//! its own, which waits for nothing, so the window's main thread may wait for it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use std::{fs, thread};

use serde_json::Value;
use url::Url;

use super::kept::{Change, Record};
use super::{
    BrowserState, Browsers, Download, DownloadAction, Downloads, Next, Shown, Start, names, steps,
    work,
};
use crate::browser::cookies;
use crate::browser::fetch::{self, Cookies, Progress, Unanswered};
use crate::lock as locked;

const COOKIES_WITHIN: Duration = Duration::from_secs(10);
const REST_EVERY: Duration = Duration::from_millis(50);

/// What the browser's own download is asked to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wanted {
    Pause,
    Resume,
    Cancel,
}

/// The browser's side. Called on any thread, and never waited for.
pub trait Window: Send + Sync + 'static {
    fn tell(&self, download: Download);
    fn say(&self, text: String);
    fn ask(&self, id: &str, wanted: Wanted);
    /// Wants every cookie of the address, by `Desk::cookies_are`.
    fn wants_cookies(&self, ask: u64, url: &Url);
}

/// How the browser's own download is.
#[derive(Clone, Copy, Debug, Default)]
pub struct Told {
    pub received: u64,
    /// 0 when the server did not say.
    pub total: u64,
    pub can_resume: bool,
    pub has_finished: bool,
}

struct Own {
    id: String,
    told: Arc<Mutex<Told>>,
    window: Arc<dyn Window>,
}

impl Browsers for Own {
    fn pause(&self) {
        self.window.ask(&self.id, Wanted::Pause);
    }

    fn resume(&self) -> bool {
        let can = locked(&self.told).can_resume;
        if can {
            self.window.ask(&self.id, Wanted::Resume);
        }
        can
    }

    fn cancel(&self) {
        self.window.ask(&self.id, Wanted::Cancel);
    }

    fn received(&self) -> u64 {
        locked(&self.told).received
    }

    fn total(&self) -> Option<u64> {
        Some(locked(&self.told).total).filter(|total| *total > 0)
    }

    fn has_finished(&self) -> bool {
        locked(&self.told).has_finished
    }

    fn refusal(&self) -> Option<String> {
        None
    }
}

/// Hands the browser's cookies to the fast downloader's threads.
struct Jar {
    waiting: Arc<Waiting>,
    window: Arc<dyn Window>,
    sender: cookies::Sender,
}

#[derive(Default)]
struct Waiting {
    last: AtomicU64,
    asks: Mutex<HashMap<u64, Sender<Value>>>,
}

impl Cookies for Jar {
    fn header(&self, url: &Url) -> Result<Option<String>, Unanswered> {
        let ask = self.waiting.last.fetch_add(1, Ordering::Relaxed);
        let (answer, answered) = channel();
        locked(&self.waiting.asks).insert(ask, answer);
        self.window.wants_cookies(ask, url);
        let all = answered.recv_timeout(COOKIES_WITHIN);
        locked(&self.waiting.asks).remove(&ask);
        let all = all.map_err(|_| Unanswered)?;
        cookies::header(&all, url, &self.sender).map_err(|_| Unanswered)
    }
}

type Turn = Box<dyn FnOnce(&mut Work) + Send>;

struct Work {
    turns: Sender<Turn>,
    window: Arc<dyn Window>,
    waiting: Arc<Waiting>,
    record: Arc<Record>,
    user_agent: String,
    downloads: Downloads,
    owns: HashMap<String, Arc<Mutex<Told>>>,
    /// Cancelled ones whose files are still being removed.
    going: Vec<PathBuf>,
    /// The files of an ended Feresa are being moved to their names.
    taking_left: bool,
    has_ended: bool,
}

/// Where a new download is to be written, by its id.
pub struct Begun {
    pub id: String,
    pub file: PathBuf,
}

pub struct Desk {
    turns: Sender<Turn>,
    waiting: Arc<Waiting>,
    record: Arc<Record>,
    folder: PathBuf,
}

impl Desk {
    /// `folder` is where the owner's downloads go.
    pub fn new(
        record: PathBuf,
        folder: PathBuf,
        user_agent: String,
        window: Arc<dyn Window>,
    ) -> Self {
        let (turns, all) = channel::<Turn>();
        let waiting = Arc::new(Waiting::default());
        let record = Arc::new(Record::new(record));
        let (own, asks, kept) = (turns.clone(), waiting.clone(), record.clone());
        thread::spawn(move || {
            let mut work = Work {
                turns: own,
                window,
                waiting: asks,
                record: kept,
                user_agent,
                downloads: Downloads::default(),
                owns: HashMap::new(),
                going: Vec::new(),
                taking_left: false,
                has_ended: false,
            };
            for turn in all {
                turn(&mut work);
                if work.has_ended {
                    break;
                }
            }
        });
        Self {
            turns,
            waiting,
            record,
            folder,
        }
    }

    fn turn(&self, turn: impl FnOnce(&mut Work) + Send + 'static) {
        let _ = self.turns.send(Box::new(turn));
    }

    fn ask<T: Send + 'static>(
        &self,
        ask: impl FnOnce(&mut Work) -> T + Send + 'static,
    ) -> Option<T> {
        let (answer, answered) = channel();
        self.turn(move |work| {
            let _ = answer.send(ask(work));
        });
        answered.recv().ok()
    }

    /// The browser may write this one. Otherwise why not, unless the owner was told already.
    pub fn start(&self, start: Start, called: String) -> Result<Begun, Option<String>> {
        let folder = self.folder.clone();
        let told = Told {
            total: start.total.unwrap_or_default(),
            ..Told::default()
        };
        let begun = self.ask(move |work| work.start(start, folder, &called, told));
        begun.unwrap_or(Err(None))
    }

    pub fn told(&self, id: String, told: Told, state: BrowserState) {
        self.turn(move |work| {
            if let Some(own) = work.owns.get(&id) {
                *locked(own) = told;
            }
            let is_over = matches!(
                state,
                BrowserState::Finished | BrowserState::Cancelled | BrowserState::Failed(..)
            );
            work.change(|all| {
                all.browser_progress(&id, told.received);
                all.browser_state(&id, state);
            });
            if is_over {
                work.owns.remove(&id);
            }
        });
    }

    /// In the shape of the DevTools protocol's own answer, or null.
    pub fn cookies_are(&self, ask: u64, all: Value) {
        if let Some(answer) = locked(&self.waiting.asks).remove(&ask) {
            let _ = answer.send(all);
        }
    }

    /// Whether an update would lose one that this page started.
    pub fn holds(&self, page: String) -> bool {
        self.ask(move |work| work.downloads.holds(&page))
            .unwrap_or_default()
    }

    /// Every download that is not finished, also what an earlier Feresa left. Waits for the disk.
    pub fn list(&self) -> Vec<Download> {
        self.find_left();
        self.ask(|work| work.downloads.unfinished())
            .unwrap_or_default()
    }

    fn find_left(&self) {
        let left = steps::find_left(&self.record, self.folder.clone());
        self.ask(move |work| {
            let folders = left.folders;
            work.downloads.found(left.found, &left.known);
            if std::mem::replace(&mut work.taking_left, true) {
                return;
            }
            work.aside(
                move || steps::take_left(&folders),
                |work, left| {
                    work.taking_left = false;
                    work.change(|all| left.into_iter().for_each(|it| all.take_left(it)));
                },
            );
        });
    }

    /// Waits for the disk. `Open` and `Show` are for `file`.
    pub fn act(&self, id: &str, action: DownloadAction) -> Result<(), String> {
        let is_known = |id: String| self.ask(move |work| work.downloads.state(&id).is_some());
        if is_known(id.into()) == Some(false) {
            // An earlier Feresa may have left it.
            self.find_left();
        }
        let id = id.to_string();
        let done = self.ask(move |work| {
            if work.downloads.state(&id).is_none() {
                return Err(steps::FORGOTTEN.into());
            }
            work.change(|all| match action {
                DownloadAction::Pause => all.pause(&id),
                DownloadAction::Resume => all.resume(&id),
                DownloadAction::Cancel => all.cancel(&id),
                DownloadAction::Open | DownloadAction::Show => Ok(()),
            })
        });
        done.unwrap_or_else(|| Err(steps::FORGOTTEN.into()))
    }

    /// Where a finished one is.
    pub fn file(&self, id: &str) -> Result<PathBuf, String> {
        let own = id.to_string();
        let known = self.ask(move |work| (work.downloads.state(&own), work.downloads.path(&own)));
        let (state, path) = known.unwrap_or_default();
        if state.is_some_and(|state| state != Shown::Done) {
            return Err(steps::NOT_FINISHED.into());
        }
        let path = path.or_else(|| steps::finished(&self.record, id));
        path.filter(|path| path.is_file())
            .ok_or_else(|| steps::NO_FILE.into())
    }

    /// Returns once the file no longer names them.
    pub fn forget(&self) -> Result<(), String> {
        self.ask(|work| work.change(Downloads::forget_ended));
        self.record
            .save()
            .map_err(|err| format!("The list of downloads could not be cleared: {err}"))
    }

    /// Whether something is under way that another desk could not go on with.
    pub fn is_at_work(&self) -> bool {
        self.ask(|work| work.taking_left || !work.going.is_empty() || work.downloads.is_at_work())
            .unwrap_or_default()
    }

    /// For good: another desk has the list from here on.
    pub fn end(&self) {
        self.turn(|work| work.has_ended = true);
        let _ = self.record.save();
    }

    /// Before an exit: until each fast one has paused and each cancelled one has gone, or `within`
    /// is over.
    pub fn rest(&self, within: Duration) {
        let begun = Instant::now();
        self.ask(|work| work.downloads.leave());
        loop {
            let left = self.ask(|work| (work.downloads.is_at_rest(), work.going.clone()));
            let (is_at_rest, going) = left.unwrap_or_default();
            if is_at_rest && !going.iter().any(|path| names::has_parts(path)) {
                break;
            }
            if begun.elapsed() >= within {
                break;
            }
            thread::sleep(REST_EVERY);
        }
        let _ = self.record.save();
    }
}

impl Work {
    fn aside<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut Self, T) + Send + 'static,
    ) {
        let turns = self.turns.clone();
        thread::spawn(move || {
            let done = work();
            let _ = turns.send(Box::new(move |work| then(work, done)));
        });
    }

    fn start(
        &mut self,
        start: Start,
        folder: PathBuf,
        called: &str,
        told: Told,
    ) -> Result<Begun, Option<String>> {
        let id = uuid::Uuid::now_v7().to_string();
        if !self.downloads.start(&id, start) {
            return Err(Some(steps::TOO_MANY.into()));
        }
        let Some(mut note) = self.downloads.note(&id) else {
            return Err(None);
        };
        let work = match steps::name(&folder, called, &mut note, &self.downloads.paths()) {
            Ok(work) => work,
            Err(err) => {
                let path = folder.join(called);
                let why = format!("Your downloads folder could not be used: {err}");
                self.change(|all| all.could_not_begin(&id, path, &why));
                return Err(None);
            }
        };
        let file = work::file_in(&work, &note.path);
        let told = Arc::new(Mutex::new(told));
        self.owns.insert(id.clone(), told.clone());
        let own = Box::new(Own {
            id: id.clone(),
            told,
            window: self.window.clone(),
        });
        self.change(|all| all.begin(&id, note.path, work, own));
        Ok(Begun { id, file })
    }

    /// Changes the downloads and does what follows from it.
    fn change<T>(&mut self, change: impl FnOnce(&mut Downloads) -> T) -> T {
        let changed = change(&mut self.downloads);
        loop {
            let next = self.downloads.take_next();
            if next.is_empty() {
                return changed;
            }
            for next in next {
                self.follow(next);
            }
        }
    }

    fn follow(&mut self, next: Next) {
        match next {
            Next::Tell(download) => self.window.tell(download),
            Next::Say(text) => self.window.say(text),
            Next::Move {
                id,
                work,
                path,
                again,
            } => self.aside(
                move || steps::move_to_name(&work, &path, again),
                move |work, moved| work.change(|all| all.moved(&id, moved)),
            ),
            Next::NoteTotal(work, total) => {
                thread::spawn(move || work::write_total(&work, total));
            }
            Next::Clear(work) => {
                thread::spawn(move || work::remove(&work));
            }
            Next::Remove(path) => {
                thread::spawn(move || fs::remove_file(path));
            }
            Next::Probe { id, run } => self.probe(id, run),
            Next::TakeUp(id) => self.take_up(id),
            Next::LookAtLeft { id, why } => {
                let path = self.downloads.path(&id).unwrap_or_default();
                self.aside(
                    move || steps::left_at(&path).is_some(),
                    move |work, is_left| {
                        work.change(|all| all.looked_at_left(&id, is_left, &why));
                    },
                );
            }
            Next::RemoveLeft(path) => {
                self.going.push(path.clone());
                thread::spawn(move || steps::left_at(&path).map(fetch::Unfinished::remove));
            }
            Next::AwaitGone(path) => self.going.push(path),
            Next::Record(change) => self.record(change),
        }
    }

    fn record(&self, change: Change) {
        self.record.add(change);
        let record = self.record.clone();
        thread::spawn(move || {
            let _ = record.save();
        });
    }

    fn jar(&self, id: &str) -> Arc<Jar> {
        let entry = self.downloads.entry(id);
        Arc::new(Jar {
            waiting: self.waiting.clone(),
            window: self.window.clone(),
            sender: cookies::Sender {
                from: entry.and_then(|it| it.starter()),
                is_top: entry.is_some_and(|it| it.is_top),
            },
        })
    }

    fn reports(&self, id: &str, run: u64) -> impl Fn(Progress) + Send + 'static {
        let (turns, id) = (self.turns.clone(), id.to_string());
        move |progress| {
            let id = id.clone();
            let _ = turns.send(Box::new(move |work| {
                work.change(|all| all.fast_report(&id, run, progress));
            }));
        }
    }

    fn probe(&mut self, id: String, run: u64) {
        let entry = self.downloads.entry(&id);
        let Some(entry) = entry.filter(|it| fetch::fits(&it.path)) else {
            return;
        };
        let Some(size) = entry.total else { return };
        let from = entry.starter().map(String::from);
        let addresses = entry.addresses.iter();
        let requests: Vec<fetch::Request> = addresses
            .map(|url| fetch::Request {
                url: url.clone(),
                referer: from.clone(),
                user_agent: self.user_agent.clone(),
                size,
            })
            .collect();
        let jar = self.jar(&id);
        let asks = jar.clone();
        self.aside(
            move || steps::probe(&requests, &*asks),
            move |work, ready| {
                let Some(ready) = ready else { return };
                let Some(path) = work.downloads.wants_fast(&id, run) else {
                    return;
                };
                let fast = fetch::start(ready, path, jar, work.reports(&id, run));
                work.change(|all| all.try_fast(&id, run, Box::new(fast)));
            },
        );
    }

    fn take_up(&mut self, id: String) {
        let path = self.downloads.path(&id).unwrap_or_default();
        self.aside(
            move || steps::left_at(&path),
            move |work, left| {
                let Some(run) = work.downloads.takes_up(&id) else {
                    return;
                };
                let (jar, reports) = (work.jar(&id), work.reports(&id, run));
                work.change(|all| match left {
                    Some(left) => {
                        let path = left.target.clone();
                        let fast = fetch::resume(left, jar, reports);
                        all.took_up(&id, path, Box::new(fast));
                    }
                    None => all.looked_at_left(&id, false, steps::GONE),
                });
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::Receiver;

    use super::*;
    use crate::browser::downloads::Cause;

    #[derive(Debug, PartialEq)]
    enum Heard {
        Tell(Shown, String),
        Say(String),
        Ask(Wanted),
    }

    struct Ear(Mutex<Sender<Heard>>);

    impl Window for Ear {
        fn tell(&self, it: Download) {
            let _ = locked(&self.0).send(Heard::Tell(it.state, it.path));
        }

        fn say(&self, text: String) {
            let _ = locked(&self.0).send(Heard::Say(text));
        }

        fn ask(&self, _: &str, wanted: Wanted) {
            let _ = locked(&self.0).send(Heard::Ask(wanted));
        }

        fn wants_cookies(&self, _: u64, _: &Url) {}
    }

    struct Trial {
        folder: tempfile::TempDir,
        desk: Desk,
        heard: Receiver<Heard>,
    }

    fn trial() -> Trial {
        let folder = tempfile::tempdir().unwrap();
        let (told, heard) = channel();
        let record = folder.path().join("downloads.json");
        let into = folder.path().join("Downloads");
        let window = Arc::new(Ear(Mutex::new(told)));
        let desk = Desk::new(record, into, "Test".into(), window);
        Trial {
            folder,
            desk,
            heard,
        }
    }

    impl Trial {
        fn start(&self) -> Result<Begun, Option<String>> {
            let start = Start {
                page: "p".into(),
                host: "p".into(),
                url: "blob:x".into(),
                addresses: Vec::new(),
                from: None,
                is_top: false,
                total: Some(3),
            };
            self.desk.start(start, "a.txt".into())
        }

        fn hear(&self) -> Heard {
            self.heard.recv_timeout(Duration::from_secs(10)).unwrap()
        }

        fn told(&self, id: &str, received: u64, state: BrowserState) {
            let told = Told {
                received,
                total: 3,
                can_resume: true,
                has_finished: matches!(state, BrowserState::Finished),
            };
            self.desk.told(id.into(), told, state);
        }
    }

    #[test]
    fn a_whole_file_gets_its_name_and_outlives_the_list() {
        let it = trial();
        let begun = it.start().unwrap();
        let path = it.folder.path().join("Downloads").join("a.txt");
        let shown = path.display().to_string();
        assert_eq!(it.hear(), Heard::Tell(Shown::Running, shown.clone()));
        assert!(it.desk.holds("p".into()) && !it.desk.holds("q".into()));
        assert_eq!(it.desk.file(&begun.id), Err(steps::NOT_FINISHED.into()));
        assert!(begun.file != path && !path.exists());
        fs::write(&begun.file, "abc").unwrap();
        it.told(&begun.id, 3, BrowserState::Finished);
        loop {
            match it.hear() {
                Heard::Tell(Shown::Done, at) => break assert_eq!(at, shown),
                Heard::Tell(Shown::Running, _) => {}
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(fs::read(&path).unwrap(), b"abc");
        assert_eq!(it.desk.file(&begun.id).unwrap(), path);
        it.desk.rest(Duration::from_secs(5));
        let record = Record::new(it.folder.path().join("downloads.json"));
        assert_eq!(steps::finished(&record, &begun.id), Some(path));
        it.desk.forget().unwrap();
        assert_eq!(it.desk.file(&begun.id), Err(steps::NO_FILE.into()));
    }

    #[test]
    fn the_browser_does_what_the_owner_wants_and_a_lost_one_waits() {
        let it = trial();
        let id = it.start().unwrap().id;
        assert!(matches!(it.hear(), Heard::Tell(Shown::Running, _)));
        it.told(&id, 1, BrowserState::Running);
        it.desk.act(&id, DownloadAction::Pause).unwrap();
        while it.hear() != Heard::Ask(Wanted::Pause) {}
        it.told(&id, 1, BrowserState::Paused);
        assert!(matches!(it.hear(), Heard::Tell(Shown::Paused, _)));
        it.desk.act(&id, DownloadAction::Resume).unwrap();
        assert_eq!(it.hear(), Heard::Ask(Wanted::Resume));
        it.told(&id, 1, BrowserState::Running);
        assert!(matches!(it.hear(), Heard::Tell(Shown::Running, _)));
        let lost = BrowserState::Interrupted(Cause::Connection, "Lost.".into());
        it.told(&id, 1, lost);
        assert!(matches!(it.hear(), Heard::Tell(Shown::Paused, _)));
        assert!(matches!(it.hear(), Heard::Say(_)));
        it.desk.act(&id, DownloadAction::Cancel).unwrap();
        assert_eq!(it.hear(), Heard::Ask(Wanted::Cancel));
        assert!(matches!(it.hear(), Heard::Tell(Shown::Cancelled, _)));
        let unknown = it.desk.act("other", DownloadAction::Cancel);
        assert_eq!(unknown, Err(steps::FORGOTTEN.into()));
    }

    #[test]
    fn a_page_cannot_start_them_without_end() {
        let it = trial();
        let all = (0..20).map(|_| it.start().err());
        let refused = all.flatten().collect::<Vec<_>>();
        assert_eq!(refused, vec![Some(steps::TOO_MANY.to_string()); 10]);
    }
}
