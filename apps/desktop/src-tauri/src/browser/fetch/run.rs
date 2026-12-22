//! One download from its first connection to its final name. A thread of its own decides; every
//! connection is a thread that fetches one part and says how that ended.

use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use tauri::Url;

use super::ask::{self, Check, Trouble};
use super::crew::{Crew, MOST_ERRORS, backoff};
use super::files::{self, Files, Marked, Side};
use super::plan::Plan;
use super::round::{Outcome, Round};
use super::{Cookies, Fetch, Pace, Progress, Request, Stage, Standing, State, clear, lock, proxy};

/// How often the server may have another version of the file before the download gives up.
const MOST_VERSIONS: u32 = 5;

const SPEED_OVER: Duration = Duration::from_secs(3);
/// A longer time between two looks at the clock means the PC was asleep.
const ASLEEP: Duration = Duration::from_secs(10);

const NO_SPACE: &str = "There is not enough space on the disk.";
const NOT_WRITTEN: &str = "The file could not be written.";
const TOO_LONG: &str = "The file's name is too long for this folder.";
const UNEXPECTED: &str = "The download stopped unexpectedly.";

pub enum Event {
    Pause,
    Cancel,
    /// With how many are open now.
    Opened(u64, usize),
    Ended(u64, Outcome),
}

pub enum Job {
    New { side: Side, target: PathBuf },
    Left { side: Side, files: Files },
}

/// Why a download stops short of its final name.
enum Stop {
    Pause,
    Cancel,
    Fail(String),
    /// Nothing of it is worth keeping.
    Refuse(String),
    /// There is no such download any more, and what has its name now is not ours.
    Gone,
}

impl Stop {
    fn fail(reason: &str) -> Stop {
        Stop::Fail(reason.to_string())
    }

    fn answered(status: u16) -> Stop {
        Stop::Fail(format!("The server answered {status}."))
    }

    fn disk(err: &io::Error) -> Stop {
        Stop::fail(match err.kind() {
            io::ErrorKind::StorageFull => NO_SPACE,
            io::ErrorKind::WouldBlock => "This download is already running.",
            _ => NOT_WRITTEN,
        })
    }
}

pub fn begin(
    job: Job,
    cookies: Arc<dyn Cookies>,
    pace: Pace,
    report: impl Fn(Progress) + Send + 'static,
) -> Fetch {
    let (sender, events) = channel();
    let standing = Arc::new(Mutex::new(Standing {
        stage: Stage::Running,
        cancelled: false,
    }));
    let fetch = Fetch {
        events: sender.clone(),
        standing: standing.clone(),
    };
    thread::spawn(move || {
        let (side, target, files) = match job {
            Job::New { side, target } => (side, target, None),
            Job::Left { side, files } => (side, files.target.clone(), Some(files)),
        };
        let mut run = Run {
            side,
            target,
            files,
            cookies,
            pace,
            events,
            sender,
            standing,
            next_worker: 0,
            report: Box::new(report),
        };
        // The caller's own `report` runs in here too, and `cancel` has to work after any panic.
        let end = catch_unwind(AssertUnwindSafe(|| run.whole()))
            .unwrap_or_else(|_| Err(Stop::fail(UNEXPECTED)));
        run.leave(end);
    });
    fetch
}

struct Run {
    side: Side,
    target: PathBuf,
    /// Known once their name is taken.
    files: Option<Files>,
    cookies: Arc<dyn Cookies>,
    pace: Pace,
    events: Receiver<Event>,
    sender: Sender<Event>,
    standing: Arc<Mutex<Standing>>,
    next_worker: u64,
    report: Box<dyn Fn(Progress) + Send>,
}

impl Run {
    fn report(&self, received: u64, bytes_per_second: u64, state: State) {
        if self.cancelled() && !matches!(state, State::Done(_)) {
            return;
        }
        (self.report)(Progress {
            received,
            total: self.side.size,
            bytes_per_second,
            state,
        });
    }

    fn cancelled(&self) -> bool {
        lock(&self.standing).cancelled
    }

    fn whole(&mut self) -> Result<PathBuf, Stop> {
        self.report(self.side.received(), 0, State::Running);
        match self.files.clone() {
            Some(files) => self.go_on(&files),
            None => self.start(),
        }
    }

    fn start(&mut self) -> Result<PathBuf, Stop> {
        if !Files::fit(&self.target) {
            return Err(Stop::fail(TOO_LONG));
        }
        if !Files::have_room_for(&self.target, self.side.size) {
            return Err(Stop::fail(NO_SPACE));
        }
        let files = Files::reserve(&self.target).map_err(|err| Stop::disk(&err))?;
        self.files = Some(files.clone());
        let laid_out = files.claim().and_then(|part| {
            files.save(&self.side)?;
            files::lay_out(&part, self.side.size)?;
            Ok(part)
        });
        match laid_out {
            Ok(part) => self.fetch(&files, part),
            Err(err) => match Stop::disk(&err) {
                Stop::Fail(reason) => Err(Stop::Refuse(reason)),
                other => Err(other),
            },
        }
    }

    fn go_on(&mut self, files: &Files) -> Result<PathBuf, Stop> {
        let part = files.claim().or_else(|err| match err.kind() {
            // Its data is gone, and the side file alone is enough to start over.
            io::ErrorKind::NotFound if files.side().exists() => {
                File::create_new(files.part()).and_then(|_| files.claim())
            }
            _ => Err(err),
        });
        let part = part.map_err(|err| match err.kind() {
            io::ErrorKind::NotFound => Stop::Gone,
            _ => Stop::disk(&err),
        })?;
        // The caller's list can be from before the files were removed or fetched further.
        self.side = files
            .load()
            .filter(|side| side.url == self.side.url)
            .ok_or(Stop::Gone)?;
        if self.side.left.is_empty() {
            return self.finish(files, part);
        }
        let url = self.request()?.url;
        if self.aside(move || proxy::applies(&url))? {
            return Err(Stop::fail(
                "Windows now uses a proxy. Start this download again from its page.",
            ));
        }
        if !self.side.check.as_ref().is_some_and(Check::lasts) {
            self.start_over(files, &part)?;
        }
        self.fetch(files, part)
    }

    fn fetch(&mut self, files: &Files, part: File) -> Result<PathBuf, Stop> {
        for version in 1.. {
            // Versions that keep changing can be two servers taking turns: over one connection
            // the file still comes from one of them.
            let (start, most) = match version {
                1 | 2 => (self.pace.start, self.pace.most),
                _ => (1, 1),
            };
            if self.connect(files, start, most)? {
                break;
            }
            if version == MOST_VERSIONS {
                return Err(Stop::fail("The file keeps changing on the server."));
            }
            self.start_over(files, &part)?;
        }
        self.finish(files, part)
    }

    fn request(&self) -> Result<Request, Stop> {
        Ok(Request {
            url: Url::parse(&self.side.url).map_err(|_| Stop::fail("The address is not one."))?,
            referer: self.side.referer.clone(),
            user_agent: self.side.user_agent.clone(),
            size: self.side.size,
        })
    }

    /// Asks the server for the file as it is now, and drops what was received of another version.
    fn start_over(&mut self, files: &Files, part: &File) -> Result<(), Stop> {
        let request = self.request()?;
        let since = Instant::now();
        let mut errors = 0;
        let found = loop {
            let (request, cookies) = (request.clone(), self.cookies.clone());
            let pace = self.pace.clone();
            let wait = match self.aside(move || ask::look(&request, &*cookies, &pace))? {
                Ok(found) => break found,
                Err(Trouble::Unusable) => {
                    return Err(Stop::fail(
                        "The server no longer sends this file in parts. Start it again from its \
                         page.",
                    ));
                }
                Err(Trouble::Answered(status)) if (400..500).contains(&status) => {
                    errors += 1;
                    if errors >= MOST_ERRORS {
                        return Err(Stop::answered(status));
                    }
                    None
                }
                Err(Trouble::Busy(wait)) => wait,
                Err(_) => None,
            };
            let left = self.pace.lost.saturating_sub(since.elapsed());
            if left.is_zero() {
                return Err(Stop::Pause);
            }
            self.wait(wait.unwrap_or_default().max(backoff(since)).min(left))?;
        };
        let same = |check: &Check| check.surely_same(&found.check);
        if self.side.check.as_ref().is_some_and(same) && found.size == self.side.size {
            return Ok(());
        }
        self.side.size = found.size;
        self.side.void();
        self.side.check = Some(found.check);
        // Saved first: a side file must never describe the old data as the new version's.
        files
            .save(&self.side)
            .and_then(|()| part.set_len(0))
            .map_err(|err| Stop::disk(&err))?;
        if !Files::have_room_for(&files.target, found.size) {
            return Err(Stop::fail(NO_SPACE));
        }
        files::lay_out(part, found.size).map_err(|err| Stop::disk(&err))?;
        self.report(0, 0, State::Running);
        Ok(())
    }

    /// Runs something slow on another thread, so that Pause and Cancel do not wait for it.
    fn aside<T: Send + 'static>(
        &mut self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, Stop> {
        let working = thread::spawn(work);
        while !working.is_finished() {
            self.wait(Duration::from_millis(20))?;
        }
        working.join().map_err(|_| Stop::fail(UNEXPECTED))
    }

    fn wait(&mut self, time: Duration) -> Result<(), Stop> {
        let until = Instant::now() + time;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.events.recv_timeout(left) {
                Ok(Event::Pause) => return Err(Stop::Pause),
                Ok(Event::Cancel) => return Err(Stop::Cancel),
                // From a connection to the version before.
                Ok(Event::Opened(..) | Event::Ended(..)) => {}
                Err(_) => return Ok(()),
            }
        }
    }

    /// Fetches everything that is left; false when the server has another version of the file.
    fn connect(&mut self, files: &Files, start: usize, most: usize) -> Result<bool, Stop> {
        let Some(check) = self.side.check.clone() else {
            return Ok(false);
        };
        let plan = Plan::from_left(&self.side.left, self.side.size);
        let plan = match plan {
            Some(plan) if self.side.received() > 0 => plan,
            _ => Plan::even(self.side.size, start),
        };
        let request = self.request()?;
        let round = Arc::new(Round::new(
            request,
            self.cookies.clone(),
            check,
            files.clone(),
            files.open().map_err(|err| Stop::disk(&err))?,
            plan,
        ));
        let mut crew = Crew::new(start, self.pace.more, most);
        let mut saving = None;
        // Caught here, since the connections have to stop before anything else is done.
        let watching = AssertUnwindSafe(|| self.watch_over(&round, &mut crew, &mut saving));
        let end = catch_unwind(watching).unwrap_or_else(|_| Err(Stop::fail(UNEXPECTED)));
        round.stop(crew.workers);
        if let Some(saving) = saving {
            let _ = saving.join();
        }
        if !matches!(end, Err(Stop::Cancel)) {
            let left = round.save(&self.side);
            // Without a side file the data is only fetched again, so this fails nothing.
            if let Ok(left) = left {
                self.side.left = left;
            }
        }
        end
    }

    fn watch_over(
        &mut self,
        round: &Arc<Round>,
        crew: &mut Crew,
        saving: &mut Option<JoinHandle<()>>,
    ) -> Result<bool, Stop> {
        let begun = Instant::now();
        let mut speed = Speed::new(begun, round.received());
        let (mut ticked, mut sampled, mut saved, mut arrived) = (begun, begun, begun, begun);
        let mut at_sample = round.received();
        let mut last = round.received();
        loop {
            if lock(&round.sheet).plan.bytes_left() == 0 {
                return Ok(true);
            }
            while crew.wants_another() {
                let worker = self.next_worker;
                let Some(place) = lock(&round.sheet).plan.take(worker) else {
                    break;
                };
                self.next_worker += 1;
                let agent = ask::agent(&self.pace);
                crew.workers.insert(worker, agent.clone());
                let (round, events) = (round.clone(), self.sender.clone());
                thread::spawn(move || {
                    let working = AssertUnwindSafe(|| round.work(worker, place, &agent, &events));
                    let outcome = catch_unwind(working).unwrap_or(Outcome::Lost);
                    lock(&round.sheet).plan.release(worker);
                    let _ = events.send(Event::Ended(worker, outcome));
                });
            }

            let next = (ticked + self.pace.tick).saturating_duration_since(Instant::now());
            match self.events.recv_timeout(next) {
                Ok(Event::Pause) => return Err(Stop::Pause),
                Ok(Event::Cancel) => return Err(Stop::Cancel),
                Ok(Event::Opened(worker, open)) => crew.opened(worker, open),
                Ok(Event::Ended(worker, outcome)) => {
                    if crew.workers.remove(&worker).is_none() {
                        continue;
                    }
                    let others = lock(&round.sheet).open;
                    match outcome {
                        Outcome::Finished | Outcome::Moved => {}
                        Outcome::Changed => return Ok(false),
                        Outcome::Disk(err) => return Err(Stop::disk(&err)),
                        Outcome::Busy(wait) => crew.refused(wait),
                        Outcome::Refused if others > 0 => crew.refused(None),
                        Outcome::Refused | Outcome::Lost => crew.lost(),
                        Outcome::Error(status) => {
                            if crew.answered_with_error(status) {
                                return Err(Stop::answered(status));
                            }
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {}
            }

            let now = Instant::now();
            if now < ticked + self.pace.tick {
                continue;
            }
            let received = round.received();
            if now - ticked > ASLEEP {
                arrived += now - ticked;
            }
            ticked = now;
            if received != last {
                last = received;
                arrived = now;
            } else if now - arrived >= self.pace.lost {
                return Err(Stop::Pause);
            }
            self.report(received, speed.at(now, received), State::Running);
            if now - sampled >= self.pace.sample {
                let per_second = (received - at_sample) as f64 / (now - sampled).as_secs_f64();
                sampled = now;
                at_sample = received;
                crew.sampled(per_second, lock(&round.sheet).open);
            }
            let idle = saving.as_ref().is_none_or(|saving| saving.is_finished());
            if now - saved >= self.pace.save && idle {
                saved = now;
                let (round, side) = (round.clone(), self.side.clone());
                // A disk can take seconds to write everything down.
                *saving = Some(thread::spawn(move || {
                    let _ = round.save(&side);
                }));
            }
        }
    }

    fn finish(&mut self, files: &Files, part: File) -> Result<PathBuf, Stop> {
        let written = part.sync_all().and_then(|()| {
            self.side.left.clear();
            files.save(&self.side)
        });
        written.map_err(|err| Stop::disk(&err))?;
        files::set_sparse(&part, false);
        drop(part);
        let watching = files.claim_unwritten().map_err(|err| Stop::disk(&err))?;
        let name = files.target.file_name().unwrap_or_default();
        let source = &self.side.url;
        let marked = (self.pace.mark)(&files.part(), &name.to_string_lossy(), source);
        // A scanner may have taken the file away and said nothing.
        if marked == Marked::Refused || !files.part().exists() {
            return Err(Stop::Refuse("Windows blocked this file.".to_string()));
        }
        if marked == Marked::Unchecked {
            return Err(Stop::fail(
                "Windows could not check this file, so it keeps its unfinished name.",
            ));
        }
        if self.cancelled() {
            return Err(Stop::Cancel);
        }
        let path = files.take_name().map_err(|err| Stop::disk(&err))?;
        drop(watching);
        files.remove_side();
        Ok(path)
    }

    /// Reports the end once nothing here touches the files any more.
    fn leave(&mut self, end: Result<PathBuf, Stop>) {
        let received = self.side.received();
        let (keep, state) = match end {
            Ok(path) => {
                lock(&self.standing).stage = Stage::Over;
                self.report(received, 0, State::Done(path));
                return;
            }
            Err(Stop::Pause) => (true, State::Paused),
            // Not reported: `report` leaves out everything after a cancel.
            Err(Stop::Cancel) => (false, State::Paused),
            Err(Stop::Fail(reason)) => (true, State::Failed(reason)),
            Err(Stop::Refuse(reason)) => (false, State::Failed(reason)),
            Err(Stop::Gone) => {
                self.files = None;
                let reason = "This download is no longer there.";
                (true, State::Failed(reason.to_string()))
            }
        };
        let mut standing = lock(&self.standing);
        let unwanted = !keep || standing.cancelled;
        let kept = self.files.take();
        let (removed, left) = if unwanted { (kept, None) } else { (None, kept) };
        standing.stage = left.map_or(Stage::Over, Stage::Left);
        drop(standing);
        if let Some(files) = removed {
            clear(files, &self.standing);
        }
        self.report(received, 0, state);
    }
}

/// The speed over the last few seconds, for the owner to read.
struct Speed {
    seen: VecDeque<(Instant, u64)>,
}

impl Speed {
    fn new(now: Instant, received: u64) -> Speed {
        Speed {
            seen: VecDeque::from([(now, received)]),
        }
    }

    fn at(&mut self, now: Instant, received: u64) -> u64 {
        self.seen.push_back((now, received));
        while self.seen.len() > 2 && now - self.seen[1].0 >= SPEED_OVER {
            self.seen.pop_front();
        }
        let (since, before) = self.seen[0];
        let seconds = (now - since).as_secs_f64().max(0.001);
        (received.saturating_sub(before) as f64 / seconds) as u64
    }
}
