//! What the app logs for the PC: kept until the PC has it, and sent only while the two are on
//! the same network. Nothing here logs about sending the log, which would never end.

use std::collections::VecDeque;
use std::panic::PanicHookInfo;
use std::sync::{Mutex, Once, PoisonError};
use std::time::{Duration, SystemTime};

use feresa_phone_protocol::{LOG_LINES, LOG_TEXT, LogLevel, LogLine};
use tokio::time::Instant;
use uuid::Uuid;

use crate::state::{Clock, Due, ms};

/// What waits for the PC; the oldest goes first.
const KEPT_BYTES: usize = 2 << 20;
/// Lines on disk that are gone from here are only cleared away once they are this much.
const STALE_BYTES: usize = 512 << 10;
const BATCH_BYTES: usize = 64 << 10;
/// About what a line takes besides its text.
const LINE_BYTES: usize = 140;
/// How long a line waits for more to go with it.
const GATHER: Duration = Duration::from_millis(300);
/// When to look again whether the PC is near.
const FAR: Duration = Duration::from_secs(5);
/// When to try a PC again that would not take it: each try sends a whole batch.
const LATER: Duration = Duration::from_secs(30);

pub struct Log {
    on: bool,
    clock: Clock,
    run: String,
    next: u64,
    version: String,
    /// What the PC has not confirmed, oldest first.
    lines: VecDeque<LogLine>,
    bytes: usize,
    /// How many of `lines`, from the front, are in the file.
    on_disk: usize,
    /// What the file holds besides those.
    stale: usize,
    rewrite: bool,
    /// The last line of the batch that is on its way.
    sent: Option<(String, u64)>,
    due: Due,
    /// The PC is too old to take a log.
    unwanted: bool,
}

pub enum Unwritten {
    /// After what the file holds.
    More(Vec<u8>),
    /// Instead of it; nothing at all removes the file.
    All(Vec<u8>),
}

impl Log {
    /// `saved` is the file as it was left; a line that was cut off is passed over.
    pub fn new(saved: &[u8], version: String, clock: Clock) -> Self {
        listen_for_panics();
        let parts = saved.split(|byte| *byte == b'\n');
        let mut damaged = saved.last().is_some_and(|last| *last != b'\n');
        let mut lines = VecDeque::new();
        for part in parts.filter(|part| !part.is_empty()) {
            match serde_json::from_slice(part) {
                Ok(line) => lines.push_back(line),
                Err(_) => damaged = true,
            }
        }
        Self {
            on: true,
            clock,
            run: Uuid::now_v7().simple().to_string()[20..].to_owned(),
            next: 1,
            version,
            bytes: lines.iter().map(size).sum(),
            on_disk: lines.len(),
            lines,
            stale: 0,
            rewrite: damaged,
            sent: None,
            due: Due::Done,
            unwanted: false,
        }
    }

    pub fn set(&mut self, on: bool, version: String) {
        self.version = version;
        self.on = on;
        if !on {
            self.clear();
        }
    }

    pub fn add(&mut self, at_ms: Option<i64>, level: LogLevel, part: &str, text: &str) {
        let seen = std::mem::take(&mut *panics());
        for (at, place) in seen {
            self.push(
                ms(at),
                LogLevel::Error,
                "crash",
                &format!("panic at {place}"),
            );
        }
        let at_ms = at_ms.unwrap_or_else(|| ms((self.clock)()));
        self.push(at_ms, level, part, text);
    }

    fn push(&mut self, at_ms: i64, level: LogLevel, part: &str, text: &str) {
        if !self.on {
            return;
        }
        let line = LogLine {
            run: self.run.clone(),
            seq: self.next,
            at_ms,
            level,
            part: part.to_owned(),
            version: self.version.clone(),
            text: text[..text.floor_char_boundary(LOG_TEXT)].to_owned(),
        };
        self.next += 1;
        self.bytes += size(&line);
        self.lines.push_back(line);
        while self.bytes > KEPT_BYTES {
            self.drop_first();
        }
        self.rewrite |= self.stale > STALE_BYTES;
        if self.due == Due::Done && !self.unwanted {
            self.due = Due::After(Instant::now() + GATHER);
        }
    }

    fn drop_first(&mut self) {
        let Some(line) = self.lines.pop_front() else {
            return;
        };
        self.bytes -= size(&line);
        if self.on_disk > 0 {
            self.on_disk -= 1;
            self.stale += size(&line);
        }
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.bytes = 0;
        self.sent = None;
        self.due = Due::Done;
        self.write_anew();
    }

    /// The file is gone or no longer right.
    pub fn write_anew(&mut self) {
        self.on_disk = 0;
        self.stale = 0;
        self.rewrite = true;
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn due(&self) -> Due {
        self.due
    }

    /// A new connection. A batch the last one cut short goes again.
    pub fn link_up(&mut self) {
        self.unwanted = false;
        self.sent = None;
        self.hurry();
    }

    /// What waits goes now instead of with what may follow.
    pub fn hurry(&mut self) {
        if self.sent.is_none() && !self.unwanted {
            self.due = match self.lines.is_empty() {
                true => Due::Done,
                false => Due::Now,
            };
        }
    }

    /// The PC is out of reach or too far for a log.
    pub fn wait(&mut self) {
        self.due = Due::After(Instant::now() + FAR);
    }

    pub fn batch(&mut self) -> Vec<LogLine> {
        let mut bytes = 0;
        let fits = |line: &&LogLine| {
            bytes += size(line);
            bytes <= BATCH_BYTES
        };
        let batch = self.lines.iter().take(LOG_LINES).take_while(fits);
        let batch: Vec<LogLine> = batch.cloned().collect();
        self.sent = batch.last().map(|line| (line.run.clone(), line.seq));
        self.due = Due::Sent;
        batch
    }

    /// The PC has the batch.
    pub fn confirmed(&mut self) {
        if let Some((run, seq)) = self.sent.take() {
            let is_last = |line: &LogLine| line.run == run && line.seq == seq;
            // Gone when so much was logged meanwhile that the batch was dropped as the oldest.
            if let Some(at) = self.lines.iter().position(is_last) {
                for _ in 0..=at {
                    self.drop_first();
                }
            }
            self.rewrite |= self.stale > 0;
        }
        self.hurry();
    }

    /// `later` when the PC may take it another time.
    pub fn not_taken(&mut self, later: bool) {
        self.sent = None;
        self.unwanted = !later;
        self.due = match later {
            true => Due::After(Instant::now() + LATER),
            false => Due::Done,
        };
    }

    pub fn unwritten(&mut self) -> Unwritten {
        let whole = std::mem::take(&mut self.rewrite);
        let from = if whole { 0 } else { self.on_disk };
        let mut bytes = Vec::new();
        for line in self.lines.iter().skip(from) {
            if serde_json::to_writer(&mut bytes, line).is_ok() {
                bytes.push(b'\n');
            }
        }
        self.on_disk = self.lines.len();
        match whole {
            true => {
                self.stale = 0;
                Unwritten::All(bytes)
            }
            false => Unwritten::More(bytes),
        }
    }
}

fn size(line: &LogLine) -> usize {
    line.text.len() + line.part.len() + line.version.len() + LINE_BYTES
}

static PANICS: Mutex<Vec<(SystemTime, String)>> = Mutex::new(Vec::new());

fn panics() -> std::sync::MutexGuard<'static, Vec<(SystemTime, String)>> {
    PANICS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A panic is caught before Swift sees it, so the log is the only place that tells of one. Only
/// its place is kept, as its message can quote anything, and the next line takes it along: the
/// log itself may be locked while it happens.
fn listen_for_panics() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info: &PanicHookInfo<'_>| {
            if let Some(place) = info.location() {
                let place = format!("{}:{}", place.file(), place.line());
                panics().push((SystemTime::now(), place));
            }
            before(info);
        }));
    });
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn log(saved: &[u8]) -> Log {
        Log::new(saved, "1".into(), Arc::new(SystemTime::now))
    }

    fn note(log: &mut Log, text: &str) {
        log.push(1, LogLevel::Info, "test", text);
    }

    fn texts(log: &Log) -> Vec<&str> {
        log.lines.iter().map(|line| line.text.as_str()).collect()
    }

    /// The file after what `unwritten` says is done to it.
    fn write(file: &mut Vec<u8>, log: &mut Log) {
        match log.unwritten() {
            Unwritten::More(more) => file.extend(more),
            Unwritten::All(all) => *file = all,
        }
    }

    #[test]
    fn the_oldest_goes_first_when_there_is_too_much() {
        let mut log = log(b"");
        note(&mut log, "first");
        let long = "x".repeat(LOG_TEXT);
        for _ in 0..KEPT_BYTES / LOG_TEXT {
            note(&mut log, &long);
        }
        assert!(log.bytes <= KEPT_BYTES);
        assert!(log.lines.len() > 900 && !texts(&log).contains(&"first"));
    }

    #[test]
    fn what_is_on_disk_is_what_waits() {
        let (mut file, mut log) = (Vec::new(), log(b""));
        note(&mut log, "one");
        write(&mut file, &mut log);
        note(&mut log, "two");
        write(&mut file, &mut log);
        assert_eq!(
            texts(&super::Log::new(&file, "1".into(), log.clock.clone())),
            ["one", "two"]
        );

        let batch = log.batch();
        assert_eq!(batch.len(), 2);
        note(&mut log, "three");
        log.confirmed();
        write(&mut file, &mut log);
        let again = super::Log::new(&file, "1".into(), log.clock.clone());
        assert_eq!(texts(&again), ["three"]);
        assert_ne!(again.run, log.run);

        log.set(false, "1".into());
        note(&mut log, "four");
        write(&mut file, &mut log);
        assert!(file.is_empty());
    }

    #[test]
    fn a_line_cut_off_halfway_harms_no_other() {
        let (mut file, mut before) = (Vec::new(), log(b""));
        note(&mut before, "one");
        note(&mut before, "two");
        write(&mut file, &mut before);
        file.truncate(file.len() - 9);
        let mut after = log(&file);
        assert_eq!(texts(&after), ["one"]);
        note(&mut after, "three");
        write(&mut file, &mut after);
        assert_eq!(texts(&log(&file)), ["one", "three"]);
    }

    #[test]
    fn a_text_is_cut_between_letters() {
        let mut log = log(b"");
        note(&mut log, &"é".repeat(LOG_TEXT));
        assert_eq!(log.lines[0].text.len(), LOG_TEXT);
        note(&mut log, &format!("a{}", "é".repeat(LOG_TEXT)));
        assert_eq!(log.lines[1].text.len(), LOG_TEXT - 1);
    }
}
