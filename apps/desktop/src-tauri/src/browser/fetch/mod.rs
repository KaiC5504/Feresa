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

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tauri::Url;

use ask::Check;
use files::{Files, Side};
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
    fn header(&self, url: &Url) -> Option<String>;
}

/// A download the server has proved it sends in parts.
#[derive(Debug)]
pub struct Ready {
    request: Request,
    check: Option<Check>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Progress {
    pub received: u64,
    pub total: u64,
    pub bytes_per_second: u64,
    pub state: State,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Running,
    /// Its files wait for `resume`, found through `unfinished`.
    Paused,
    /// Where the file is: another number than asked for when its name was taken meanwhile.
    Done(PathBuf),
    /// Why, for the owner to read. What was received may still be there for another try with
    /// `resume`; `cancel` removes it.
    Failed(String),
}

/// `None` whenever WebView2 should keep the download. Waits for the server, so never on the main
/// thread.
pub fn probe(request: &Request, cookies: &dyn Cookies) -> Option<Ready> {
    if request.size < LEAST_SIZE {
        return None;
    }
    let found = ask::look(request, cookies, &Pace::default()).ok()?;
    (found.size == request.size).then(|| Ready {
        request: request.clone(),
        check: found.check,
    })
}

/// `target` is the name the finished file should have. After `cancel` nothing more is reported,
/// unless the file had just been finished.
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
    pub fn remove(self) {
        Files::of(self.target).remove();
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
            side: Side::new(&ready.request, ready.check),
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
    stage: Arc<Mutex<Stage>>,
}

enum Stage {
    Running,
    Left(Files),
    Over,
}

impl Fetch {
    /// `Paused` is reported once nothing touches the files any more. A download that has every byte
    /// finishes instead.
    pub fn pause(&self) {
        let _ = self.events.send(Event::Pause);
    }

    /// Stops it and removes its files, also after a pause or a failure. A finished file stays.
    pub fn cancel(&self) {
        let mut stage = lock(&self.stage);
        match &*stage {
            Stage::Running => {
                let _ = self.events.send(Event::Cancel);
            }
            Stage::Left(files) => {
                files.remove();
                *stage = Stage::Over;
            }
            Stage::Over => {}
        }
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
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
