//! One download from its first connection to its final name. A thread of its own decides; every
//! connection is a thread that fetches one part and says how that ended.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
#[cfg(test)]
use std::sync::atomic::Ordering::SeqCst;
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

/// How many rounds may end with another version of the file before it is fetched in one answer.
const MOST_ROUNDS: u32 = 3;
/// How many such answers in a row may end no further than the best one.
const MOST_IN_VAIN: u32 = 5;

const SPEED_OVER: Duration = Duration::from_secs(3);
/// A longer time between two looks at the clock means the PC was asleep.
const ASLEEP: Duration = Duration::from_secs(10);

const NO_SPACE: &str = "There is not enough space on the disk.";
const NOT_WRITTEN: &str = "The file could not be written.";
const TOO_LONG: &str = "The file's name is too long for this folder.";
const NOT_READ: &str = "The download's files could not be read.";
const NOT_THE_FILE: &str =
    "The server no longer sends this file as it did. Start it again from its page.";
const UNEXPECTED: &str = "The download stopped unexpectedly.";
const SILENT: &str = "Nothing came from the server for a while, so it is paused.";
const CUT_SHORT: &str = "The server breaks off every time, so it is paused.";
const BUSY: &str = "The server asks to come back later, so it is paused.";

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
    /// With the reason when nobody asked for it.
    Pause(Option<&'static str>),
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
    let target = match &job {
        Job::New { target, .. } => target.clone(),
        Job::Left { files, .. } => files.target.clone(),
    };
    let standing = Arc::new(Mutex::new(Standing {
        stage: Stage::Running,
        target: target.clone(),
        cancelled: false,
    }));
    let fetch = Fetch {
        events: sender.clone(),
        standing: standing.clone(),
    };
    thread::spawn(move || {
        let (side, files) = match job {
            Job::New { side, .. } => (side, None),
            Job::Left { side, files } => (side, Some(files)),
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
            refused: false,
            busy: false,
            report: Box::new(report),
        };
        // The caller's own `report` runs in here too, and `cancel` has to work after any panic.
        let end = guarded(|| run.whole());
        run.leave(end);
    });
    fetch
}

fn guarded<T>(work: impl FnOnce() -> Result<T, Stop>) -> Result<T, Stop> {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|_| Err(Stop::fail(UNEXPECTED)))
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
    refused: bool,
    /// The server turned the last connection away because it has too much to do.
    busy: bool,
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
            refused: self.refused,
            state,
        });
    }

    fn turned_away(&mut self, busy: bool) {
        self.refused = true;
        self.busy = busy;
    }

    fn why_nothing_comes(&self) -> &'static str {
        if self.busy { BUSY } else { SILENT }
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
        lock(&self.standing).target = files.target.clone();
        let laid_out = files.claim().and_then(|part| {
            files::patiently(files::PATIENCE, || files.save(&self.side))?;
            files::lay_out(&part, self.side.size)?;
            Ok(part)
        });
        match laid_out {
            Ok(part) => self.fetch(&files, part, true),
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
        self.side = match files.load() {
            Ok(side) if side.url == self.side.url => side,
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(Stop::fail(NOT_READ)),
            _ => return Err(Stop::Gone),
        };
        if self.side.left.is_empty() {
            return self.finish(files, part);
        }
        let url = self.request()?.url;
        if self.aside(move || proxy::applies(&url))? {
            return Err(Stop::fail(
                "Windows now uses a proxy. Start this download again from its page.",
            ));
        }
        let known = self.side.check.as_ref().is_some_and(Check::lasts);
        self.fetch(files, part, known)
    }

    /// With `known`, the server's version of the file is the one in the side file.
    fn fetch(&mut self, files: &Files, part: File, mut known: bool) -> Result<PathBuf, Stop> {
        let mut rounds = 0;
        while rounds < MOST_ROUNDS {
            let had = self.side.received();
            if known && self.connect(files)? {
                return self.finish(files, part);
            }
            known = self.start_over(files, &part)?;
            // A round that got further with the same version costs nothing.
            if self.side.received() <= had {
                rounds += 1;
            }
        }
        self.fetch_whole(files, &part)?;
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
    /// False when its answers do not agree with each other.
    fn start_over(&mut self, files: &Files, part: &File) -> Result<bool, Stop> {
        let Some(found) = self.insist(Instant::now(), ask::look)? else {
            return Ok(false);
        };
        let same = |check: &Check| check.lasts() && check.agrees(&found.check);
        if !self.side.check.as_ref().is_some_and(same) || found.size != self.side.size {
            self.can_be_the_file(found.size, &found.kind)?;
            let mut side = self.side.clone();
            side.size = found.size;
            side.void();
            side.check = Some(found.check);
            side.kind = side.kind.or(found.kind);
            self.empty(files, part, side)?;
        }
        Ok(true)
    }

    /// A page to sign in on is an answer too, and it can have a version and parts like any file.
    fn can_be_the_file(&self, size: u64, kind: &Option<String>) -> Result<(), Stop> {
        let same_kind = kind.is_some() && *kind == self.side.kind;
        if size == self.side.size || same_kind {
            Ok(())
        } else {
            Err(Stop::fail(NOT_THE_FILE))
        }
    }

    /// For servers whose answers never agree, such as several that name the same file differently.
    /// Whatever they say, one answer is one version. The side file says that nothing was received,
    /// since no other answer can go on with it.
    fn fetch_whole(&mut self, files: &Files, part: &File) -> Result<(), Stop> {
        let mut pulse = Pulse::new(0);
        let (mut best, mut got_further, mut in_vain) = (0, Instant::now(), 0);
        loop {
            let Some(whole) = self.insist(pulse.arrived, ask::whole)? else {
                return Err(Stop::fail(NOT_THE_FILE));
            };
            let size = whole.size;
            self.can_be_the_file(size, &whole.kind)?;
            let mut side = self.side.clone();
            side.size = size;
            side.void();
            side.comes_from(&whole.source);
            self.empty(files, part, side)?;
            let received = self.receive_whole(files, whole, &mut pulse)?;
            if received == size {
                return Ok(());
            }
            if received > best {
                (best, got_further, in_vain) = (received, Instant::now(), 0);
            } else {
                in_vain += 1;
            }
            if in_vain == MOST_IN_VAIN || pulse.arrived.elapsed() >= self.pace.lost {
                return Err(Stop::Pause(Some(CUT_SHORT)));
            }
            self.wait(backoff(got_further))?;
        }
    }

    /// How much came before the answer ended.
    fn receive_whole(
        &mut self,
        files: &Files,
        whole: ask::Whole,
        pulse: &mut Pulse,
    ) -> Result<u64, Stop> {
        let worker = self.next_worker;
        self.next_worker += 1;
        let mut plan = Plan::even(whole.size, 1);
        plan.take(worker);
        let round = self.round(files, whole.check, plan)?;
        let (receiving, events) = (round.clone(), self.sender.clone());
        thread::spawn(move || {
            let body = whole.body.into_body().into_reader();
            let outcome = receiving.receive(worker, 0, body);
            let _ = events.send(Event::Ended(worker, outcome.unwrap_or_else(Outcome::Disk)));
        });
        pulse.start_again();
        let end = guarded(|| {
            loop {
                match self.events.recv_timeout(pulse.next(&self.pace)) {
                    Ok(Event::Pause) => return Err(Stop::Pause(None)),
                    Ok(Event::Cancel) => return Err(Stop::Cancel),
                    Ok(Event::Ended(ended, outcome)) if ended == worker => {
                        return match outcome {
                            Outcome::Disk(err) => Err(Stop::disk(&err)),
                            _ => Ok(round.received()),
                        };
                    }
                    _ => {}
                }
                let received = round.received();
                if let Some(per_second) = pulse.tick(&self.pace, received, SILENT)? {
                    self.report(received, per_second, State::Running);
                }
            }
        });
        round.stop(HashMap::from([(worker, whole.agent)]));
        end
    }

    /// Asks until there is an answer to go on with; `None` when answers do not agree. Pauses when
    /// nothing has come since `since` for too long.
    fn insist<T: Send + 'static>(
        &mut self,
        since: Instant,
        ask: fn(&Request, &dyn Cookies, &Pace) -> Result<T, Trouble>,
    ) -> Result<Option<T>, Stop> {
        let request = self.request()?;
        let mut errors = 0;
        loop {
            let (request, cookies) = (request.clone(), self.cookies.clone());
            let pace = self.pace.clone();
            let wait = match self.aside(move || ask(&request, &*cookies, &pace))? {
                Ok(found) => {
                    self.busy = false;
                    return Ok(Some(found));
                }
                Err(Trouble::Changed | Trouble::NoPart) => return Ok(None),
                Err(Trouble::Unusable) => return Err(Stop::fail(NOT_THE_FILE)),
                Err(Trouble::Answered(status)) if (400..500).contains(&status) => {
                    self.turned_away(false);
                    errors += 1;
                    if errors >= MOST_ERRORS {
                        return Err(Stop::answered(status));
                    }
                    Duration::ZERO
                }
                Err(Trouble::Busy(wait)) => {
                    self.turned_away(true);
                    wait.unwrap_or_default()
                }
                Err(_) => Duration::ZERO,
            };
            let left = self.pace.lost.saturating_sub(since.elapsed());
            if left.is_zero() || wait > left {
                return Err(Stop::Pause(Some(self.why_nothing_comes())));
            }
            self.wait(wait.max(backoff(since)).min(left))?;
        }
    }

    /// Makes the files those of a download that has received nothing.
    fn empty(&mut self, files: &Files, part: &File, side: Side) -> Result<(), Stop> {
        // Saved first: a side file must never describe the old data as the new version's.
        self.save(files, &side, false)?;
        self.side = side;
        part.set_len(0).map_err(|err| Stop::disk(&err))?;
        if !Files::have_room_for(&files.target, self.side.size) {
            return Err(Stop::fail(NO_SPACE));
        }
        files::lay_out(part, self.side.size).map_err(|err| Stop::disk(&err))?;
        self.report(0, 0, State::Running);
        Ok(())
    }

    /// Waits for whoever holds the side file. A pause ends that, unless every byte is there.
    fn save(&mut self, files: &Files, side: &Side, finishing: bool) -> Result<(), Stop> {
        let begun = Instant::now();
        while begun.elapsed() < files::PATIENCE {
            match files.save(side) {
                Err(err) if files::held(&err) => match self.wait(files::TRY_EVERY) {
                    Err(Stop::Pause(_)) if finishing => {}
                    waited => waited?,
                },
                saved => return saved.map_err(|err| Stop::disk(&err)),
            }
        }
        files.save(side).map_err(|err| Stop::disk(&err))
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
                Ok(Event::Pause) => return Err(Stop::Pause(None)),
                Ok(Event::Cancel) => return Err(Stop::Cancel),
                // From a connection to the version before.
                Ok(Event::Opened(..) | Event::Ended(..)) => {}
                Err(_) => return Ok(()),
            }
        }
    }

    /// Fetches everything that is left; false when the server has another version of the file.
    fn connect(&mut self, files: &Files) -> Result<bool, Stop> {
        let Some(check) = self.side.check.clone() else {
            return Ok(false);
        };
        let plan = Plan::from_left(&self.side.left, self.side.size);
        let plan = match plan {
            Some(plan) if self.side.received() > 0 => plan,
            _ => Plan::even(self.side.size, self.pace.start),
        };
        let round = self.round(files, check, plan)?;
        let mut crew = Crew::new(self.pace.start, self.pace.more, self.pace.most);
        let mut saving = None;
        // The connections have to stop before anything else is done, also after a panic.
        let end = guarded(|| self.watch_over(&round, &mut crew, &mut saving));
        round.stop(crew.workers);
        if matches!(end, Err(Stop::Cancel)) {
            round.end_saving();
        } else {
            self.side.left = round.save_last(&self.side, saving);
            self.side.sources = round.sources();
        }
        end
    }

    fn round(&self, files: &Files, check: Check, plan: Plan) -> Result<Arc<Round>, Stop> {
        Ok(Arc::new(Round::new(
            self.request()?,
            self.cookies.clone(),
            check,
            files.clone(),
            files.open().map_err(|err| Stop::disk(&err))?,
            plan,
            self.side.sources.clone(),
        )))
    }

    fn watch_over(
        &mut self,
        round: &Arc<Round>,
        crew: &mut Crew,
        saving: &mut Option<JoinHandle<()>>,
    ) -> Result<bool, Stop> {
        let begun = Instant::now();
        let mut at_sample = round.received();
        let mut pulse = Pulse::new(at_sample);
        let (mut sampled, mut saved) = (begun, begun);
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

            match self.events.recv_timeout(pulse.next(&self.pace)) {
                Ok(Event::Pause) => return Err(Stop::Pause(None)),
                Ok(Event::Cancel) => return Err(Stop::Cancel),
                Ok(Event::Opened(worker, open)) => {
                    self.busy = false;
                    #[cfg(test)]
                    self.pace.peak.fetch_max(open, SeqCst);
                    crew.opened(worker, open);
                }
                Ok(Event::Ended(worker, outcome)) => {
                    if crew.workers.remove(&worker).is_none() {
                        continue;
                    }
                    let others = lock(&round.sheet).open;
                    match outcome {
                        Outcome::Finished | Outcome::Moved => {}
                        Outcome::Changed => return Ok(false),
                        Outcome::NoPart => {
                            self.turned_away(false);
                            if crew.sent_no_part() {
                                return Ok(false);
                            }
                        }
                        Outcome::Disk(err) => return Err(Stop::disk(&err)),
                        Outcome::Busy(wait) => {
                            self.turned_away(true);
                            crew.refused(wait);
                        }
                        Outcome::Refused if others > 0 => {
                            self.turned_away(false);
                            crew.refused(None);
                        }
                        Outcome::Refused | Outcome::Lost => crew.lost(),
                        Outcome::Error(status) => {
                            self.turned_away(false);
                            if crew.answered_with_error(status) {
                                return Err(Stop::answered(status));
                            }
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {}
            }

            let received = round.received();
            let why = self.why_nothing_comes();
            let Some(per_second) = pulse.tick(&self.pace, received, why)? else {
                continue;
            };
            self.report(received, per_second, State::Running);
            let now = Instant::now();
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
                    let _ = round.save(&side, files::PATIENCE);
                }));
            }
        }
    }

    fn finish(&mut self, files: &Files, part: File) -> Result<PathBuf, Stop> {
        part.sync_all().map_err(|err| Stop::disk(&err))?;
        self.side.left.clear();
        self.save(files, &self.side.clone(), true)?;
        files::set_sparse(&part, false);
        drop(part);
        let watching = files.claim_unwritten().map_err(|err| Stop::disk(&err))?;
        let name = files.target.file_name().unwrap_or_default();
        let sources = &self.side.sources;
        let marked = (self.pace.mark)(&files.part(), &name.to_string_lossy(), sources);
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
        let path = files::move_into_place(&files.part(), &files.target);
        let path = path.map_err(|err| Stop::disk(&err))?;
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
            Err(Stop::Pause(why)) => (true, State::Paused(why.map(String::from))),
            // Not reported: `report` leaves out everything after a cancel.
            Err(Stop::Cancel) => (false, State::Paused(None)),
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

/// The regular look at how much has arrived.
struct Pulse {
    ticked: Instant,
    /// When bytes last came.
    arrived: Instant,
    received: u64,
    speed: Speed,
}

impl Pulse {
    fn new(received: u64) -> Pulse {
        let now = Instant::now();
        Pulse {
            ticked: now,
            arrived: now,
            received,
            speed: Speed::new(now, received),
        }
    }

    /// For the next answer from the first byte. The time between the two was no sleep, and counts
    /// as time without bytes.
    fn start_again(&mut self) {
        *self = Pulse {
            arrived: self.arrived,
            ..Pulse::new(0)
        };
    }

    fn next(&self, pace: &Pace) -> Duration {
        (self.ticked + pace.tick).saturating_duration_since(Instant::now())
    }

    /// The speed, when it is time for a report. Pauses when nothing has come for too long.
    fn tick(&mut self, pace: &Pace, received: u64, why: &'static str) -> Result<Option<u64>, Stop> {
        let now = Instant::now();
        if now < self.ticked + pace.tick {
            return Ok(None);
        }
        if now - self.ticked > ASLEEP {
            self.arrived += now - self.ticked;
        }
        self.ticked = now;
        if received > self.received {
            self.received = received;
            self.arrived = now;
        } else if now - self.arrived >= pace.lost {
            return Err(Stop::Pause(Some(why)));
        }
        Ok(Some(self.speed.at(now, received)))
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
