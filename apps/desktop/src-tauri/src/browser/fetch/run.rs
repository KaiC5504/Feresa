//! One download from its first connection to its final name. A thread of its own decides; every
//! connection is a thread that fetches one part and says how that ended.

use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use tauri::Url;

use super::ask::{self, Trouble};
use super::crew::{Crew, backoff};
use super::files::{self, Files, Side};
use super::plan::Plan;
use super::round::{Outcome, Round};
use super::{Cookies, Fetch, Pace, Progress, Request, Stage, State, lock, proxy};

/// How often the server may have another version of the file before the download gives up.
const MOST_VERSIONS: u32 = 5;

const SPEED_OVER: Duration = Duration::from_secs(3);
/// A longer time between two looks at the clock means the PC was asleep.
const ASLEEP: Duration = Duration::from_secs(10);

const NO_SPACE: &str = "There is not enough space on the disk.";
const NOT_WRITTEN: &str = "The file could not be written.";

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
}

impl Stop {
    fn fail(reason: &str) -> Stop {
        Stop::Fail(reason.to_string())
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
    let stage = Arc::new(Mutex::new(Stage::Running));
    let fetch = Fetch {
        events: sender.clone(),
        stage: stage.clone(),
    };
    thread::spawn(move || {
        let (side, target, files) = match job {
            Job::New { side, target } => (side, target, None),
            Job::Left { side, files } => (side, files.target.clone(), Some(files)),
        };
        let mut run = Run {
            side,
            target,
            cookies,
            pace,
            events,
            sender,
            next_worker: 0,
            report: Box::new(report),
        };
        run.report(run.side.received(), 0, State::Running);
        let end = match files {
            Some(files) => run.go_on(&files).map_err(|stop| (stop, Some(files))),
            None => run.start(),
        };
        run.leave(end, &stage);
    });
    fetch
}

struct Run {
    side: Side,
    target: PathBuf,
    cookies: Arc<dyn Cookies>,
    pace: Pace,
    events: Receiver<Event>,
    sender: Sender<Event>,
    next_worker: u64,
    report: Box<dyn Fn(Progress) + Send>,
}

impl Run {
    fn report(&self, received: u64, bytes_per_second: u64, state: State) {
        (self.report)(Progress {
            received,
            total: self.side.size,
            bytes_per_second,
            state,
        });
    }

    fn start(&mut self) -> Result<PathBuf, (Stop, Option<Files>)> {
        if !Files::have_room_for(&self.target, self.side.size) {
            return Err((Stop::fail(NO_SPACE), None));
        }
        let files = Files::reserve(&self.target).map_err(|err| (Stop::disk(&err), None))?;
        let laid_out = files.claim().and_then(|part| {
            files.save(&self.side)?;
            files::lay_out(&part, self.side.size)?;
            Ok(part)
        });
        let done = match laid_out {
            Ok(part) => self.fetch(&files, part),
            Err(err) => match Stop::disk(&err) {
                Stop::Fail(reason) => Err(Stop::Refuse(reason)),
                other => Err(other),
            },
        };
        done.map_err(|stop| (stop, Some(files)))
    }

    fn go_on(&mut self, files: &Files) -> Result<PathBuf, Stop> {
        let part = files.claim().or_else(|err| match err.kind() {
            // Its data is gone, and the side file alone is enough to start over.
            io::ErrorKind::NotFound => {
                self.side.void();
                File::create_new(files.part()).and_then(|_| files.claim())
            }
            _ => Err(err),
        });
        let part = part.map_err(|err| Stop::disk(&err))?;
        if self.side.left.is_empty() {
            return self.finish(files, part);
        }
        if self.side.check.is_none() {
            self.start_over(files, &part)?;
        } else {
            let url = self.request()?.url;
            if self.aside(move || proxy::applies(&url))? {
                return Err(Stop::fail(
                    "Windows now uses a proxy. Start this download again from its page.",
                ));
            }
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
        let found = loop {
            let (request, cookies) = (request.clone(), self.cookies.clone());
            let pace = self.pace.clone();
            match self.aside(move || ask::look(&request, &*cookies, &pace))? {
                Ok(found) => break found,
                Err(Trouble::Unusable) => {
                    return Err(Stop::fail(
                        "The server no longer sends this file. Start it again from its page.",
                    ));
                }
                Err(_) if since.elapsed() >= self.pace.lost => return Err(Stop::Pause),
                Err(_) => self.wait(backoff(since))?,
            }
        };
        if found.check.is_some() && found.check == self.side.check && found.size == self.side.size {
            return Ok(());
        }
        self.side.size = found.size;
        self.side.void();
        self.side.check = found.check;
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
        working
            .join()
            .map_err(|_| Stop::fail("The download stopped unexpectedly."))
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
        let plan = Plan::from_left(&self.side.left, self.side.size);
        let plan = match plan {
            Some(plan) if self.side.received() > 0 => plan,
            _ => Plan::even(self.side.size, start),
        };
        let request = self.request()?;
        let round = Arc::new(Round::new(
            request,
            self.cookies.clone(),
            self.side.check.clone(),
            files.clone(),
            files.open().map_err(|err| Stop::disk(&err))?,
            plan,
        ));
        let mut crew = Crew::new(start, self.pace.more, most);
        let mut saving = None;
        let end = self.watch_over(&round, &mut crew, &mut saving);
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
                    let outcome = round.work(worker, place, &agent, &events);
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
                                return Err(Stop::Fail(format!("The server answered {status}.")));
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
        let fine = (self.pace.mark)(&files.part(), &name.to_string_lossy(), source);
        // A scanner may have taken the file away and said nothing.
        if !fine || !files.part().exists() {
            return Err(Stop::Refuse("Windows blocked this file.".to_string()));
        }
        while let Ok(event) = self.events.try_recv() {
            if let Event::Cancel = event {
                return Err(Stop::Cancel);
            }
        }
        let path = files.take_name().map_err(|err| Stop::disk(&err))?;
        drop(watching);
        files.remove_side();
        Ok(path)
    }

    /// Reports the end once nothing here touches the files any more.
    fn leave(&self, end: Result<PathBuf, (Stop, Option<Files>)>, stage: &Mutex<Stage>) {
        let mut stage = lock(stage);
        let cancelled = self
            .events
            .try_iter()
            .any(|event| matches!(event, Event::Cancel));
        let received = self.side.received();
        let (files, state) = match end {
            Ok(path) => (None, Some(State::Done(path))),
            Err((stop, files)) => {
                let (keep, state) = match stop {
                    Stop::Pause => (true, Some(State::Paused)),
                    Stop::Cancel => (false, None),
                    Stop::Fail(reason) => (true, Some(State::Failed(reason))),
                    Stop::Refuse(reason) => (false, Some(State::Failed(reason))),
                };
                match files {
                    Some(files) if !keep || cancelled => {
                        files.remove();
                        (None, state.filter(|_| !cancelled))
                    }
                    files => (files, state.filter(|_| !cancelled)),
                }
            }
        };
        *stage = files.map_or(Stage::Over, Stage::Left);
        drop(stage);
        if let Some(state) = state {
            self.report(received, 0, state);
        }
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
