//! Feresa's own downloader: one file over several connections, written into one `.part` file that
//! gets its real name only once it is whole and Windows has checked it.

mod ask;
mod crew;
mod files;
mod plan;
mod proxy;
mod round;
mod run;
#[cfg(test)]
mod tests;

use std::mem;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use url::Url;

use ask::Check;
use files::{Files, Side};
pub use files::{
    Mark, Marked, PATIENCE, held, mark, move_into_place, numbered, patiently, with_ending,
};
use run::{Event, Job};

/// Smaller files are over before more connections help.
const LEAST_SIZE: u64 = 4 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Request {
    pub url: Url,
    pub referer: Option<String>,
    pub user_agent: String,
    pub size: u64,
}

/// Asked for every address, redirects included, from the downloader's own threads. The value signs
/// the owner in: it only ever goes into the request.
pub trait Cookies: Send + Sync {
    /// `Err` when they cannot be had now: the address is asked again later, never without them.
    fn header(&self, url: &Url) -> Result<Option<String>, Unanswered>;
}

#[derive(Debug)]
pub struct Unanswered;

/// A download the server has proved it sends in parts.
#[derive(Debug)]
pub struct Ready {
    request: Request,
    check: Check,
    kind: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    pub received: u64,
    pub total: u64,
    pub bytes_per_second: u64,
    /// The server has turned a connection of it away since it was started.
    pub refused: bool,
    pub state: State,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Running,
    /// Its files wait for `resume`, found through `unfinished`. With a reason for the owner to read
    /// when nobody asked for it.
    Paused(Option<String>),
    /// Where the file is: another number than asked for when its name was taken meanwhile.
    Done(PathBuf),
    /// Why, for the owner to read. What was received may still be there for another try with
    /// `resume`; `cancel` removes it.
    Failed(String),
}

/// `None` whenever the browser should keep the download. Waits for the server, so never on the main
/// thread.
pub fn probe(request: &Request, cookies: &dyn Cookies) -> Option<Ready> {
    if request.size < LEAST_SIZE {
        return None;
    }
    let found = ask::look(request, cookies, &Pace::default()).ok()?;
    (found.size == request.size).then(|| Ready {
        request: request.clone(),
        check: found.check,
        kind: found.kind,
    })
}

/// Whether the finished file and its working files can have this name in this folder. Ask before
/// the browser's download is dropped: `start` fails when it does not fit.
pub fn fits(target: &Path) -> bool {
    Files::fit(target)
}

/// `target` is the name the finished file should have. After `cancel` nothing more is reported,
/// except that the file had just been finished and what was already on its way to `report`.
pub fn start(
    ready: Ready,
    target: PathBuf,
    cookies: Arc<dyn Cookies>,
    report: impl Fn(Progress) + Send + 'static,
) -> Fetch {
    run::begin(Job::new(ready, target), cookies, Pace::default(), report)
}

/// A download that was paused, or that Feresa closed on.
#[derive(Debug)]
pub struct Unfinished {
    pub target: PathBuf,
    pub url: String,
    pub received: u64,
    pub total: u64,
    side: Side,
}

impl Unfinished {
    /// Can wait seconds for a scanner to let go of the files. False when a Feresa works on them.
    pub fn remove(self) -> bool {
        Files::of(self.target).remove()
    }
}

/// The downloads in the folder that nothing is working on, in this Feresa or another.
pub fn unfinished(folder: &Path) -> Vec<Unfinished> {
    files::left_in(folder)
        .into_iter()
        .map(|(files, side)| Unfinished {
            target: files.target,
            url: side.url.clone(),
            received: side.received(),
            total: side.size,
            side,
        })
        .collect()
}

pub fn resume(
    unfinished: Unfinished,
    cookies: Arc<dyn Cookies>,
    report: impl Fn(Progress) + Send + 'static,
) -> Fetch {
    run::begin(Job::from(unfinished), cookies, Pace::default(), report)
}

impl Job {
    fn new(ready: Ready, target: PathBuf) -> Self {
        Job::New {
            side: Side::new(&ready.request, Some(ready.check), ready.kind),
            target,
        }
    }
}

impl From<Unfinished> for Job {
    fn from(unfinished: Unfinished) -> Self {
        Job::Left {
            side: unfinished.side,
            files: Files::of(unfinished.target),
        }
    }
}

/// A download at work. Dropping this does not stop it.
pub struct Fetch {
    events: Sender<Event>,
    standing: Arc<Mutex<Standing>>,
}

struct Standing {
    stage: Stage,
    target: PathBuf,
    cancelled: bool,
}

enum Stage {
    Running,
    Left(Files),
    Over,
}

impl Fetch {
    /// Where the file will be: another number than asked for when the name was taken. Settled
    /// before the first byte is reported.
    pub fn target(&self) -> PathBuf {
        lock(&self.standing).target.clone()
    }

    /// `Paused` is reported once nothing touches the files any more. A download that has every byte
    /// finishes instead.
    pub fn pause(&self) {
        let _ = self.events.send(Event::Pause);
    }

    /// Stops it and removes its files, also after a pause or a failure. A finished file stays. The
    /// files go on another thread, so this never waits.
    pub fn cancel(&self) {
        let mut standing = lock(&self.standing);
        standing.cancelled = true;
        match mem::replace(&mut standing.stage, Stage::Over) {
            Stage::Running => {
                standing.stage = Stage::Running;
                let _ = self.events.send(Event::Cancel);
            }
            Stage::Left(files) => {
                let standing = self.standing.clone();
                thread::spawn(move || clear(files, &standing));
            }
            Stage::Over => {}
        }
    }
}

/// Files that could not be removed stay for the next `cancel`.
fn clear(files: Files, standing: &Mutex<Standing>) {
    if !files.remove() {
        lock(standing).stage = Stage::Left(files);
    }
}

/// How many, how long and how often; tests shorten it.
#[derive(Clone)]
struct Pace {
    start: usize,
    more: usize,
    most: usize,
    /// How long one sample of the speed takes.
    sample: Duration,
    tick: Duration,
    save: Duration,
    connect: Duration,
    /// How long a connection may send nothing.
    stall: Duration,
    /// How long nothing at all may arrive before the download pauses by itself.
    lost: Duration,
    mark: files::Mark,
    /// The most connections that were receiving at once. A server cannot count them: it notices
    /// only at its next write that one was closed.
    #[cfg(test)]
    peak: Arc<AtomicUsize>,
}

impl Default for Pace {
    fn default() -> Self {
        Pace {
            start: 8,
            more: 4,
            most: 32,
            sample: Duration::from_secs(1),
            tick: Duration::from_millis(250),
            save: Duration::from_secs(3),
            connect: Duration::from_secs(15),
            stall: Duration::from_secs(30),
            lost: Duration::from_secs(120),
            mark: files::mark,
            #[cfg(test)]
            peak: Arc::default(),
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
