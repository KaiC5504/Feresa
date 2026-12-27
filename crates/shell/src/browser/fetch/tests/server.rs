//! A small web server on 127.0.0.1 with the habits of real ones: parts or none, a limit on
//! connections or speed, connections cut or left silent.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use url::Url;

const CHUNK: usize = 16 * 1024;
/// How often a limited connection sends, so that its speed is even.
const SENDS_A_SECOND: usize = 60;

#[derive(Clone)]
pub struct Served {
    pub bytes: Arc<Vec<u8>>,
    /// Header lines that tell one version of the file from another.
    pub version: Vec<String>,
}

impl Served {
    pub fn new(bytes: Vec<u8>, version: &[&str]) -> Self {
        Served {
            bytes: Arc::new(bytes),
            version: version.iter().map(|line| line.to_string()).collect(),
        }
    }
}

#[derive(Default)]
pub struct Habits {
    pub without_parts: bool,
    /// Always answers `If-Range` with the whole file.
    pub distrusts_if_range: bool,
    /// Answers with the part asked for even when `If-Range` names another version.
    pub ignores_if_range: bool,
    /// Answers a request for everything with a plain 200.
    pub whole_from_the_start: bool,
    /// Every connection reaches the next of these servers, each with version lines of its own
    /// beside the file's.
    pub servers: Vec<Vec<&'static str>>,
    pub most_connections: Option<usize>,
    /// Bytes a second for each connection.
    pub each: Option<u64>,
    /// Bytes a second for all of them together.
    pub together: Option<u64>,
    pub cut_after: Option<usize>,
    /// The first answer longer than this goes silent after it.
    pub silent_after: Option<usize>,
    pub moved_to: Option<String>,
    pub claims_size: Option<u64>,
    pub extra: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Asked {
    pub at: Instant,
    pub headers: HashMap<String, String>,
}

impl Asked {
    pub fn from(&self) -> Option<u64> {
        let range = self.headers.get("range")?.strip_prefix("bytes=")?;
        range.split('-').next()?.parse().ok()
    }
}

pub struct Site {
    pub file: Mutex<Served>,
    pub habits: Habits,
    pub asked: Mutex<Vec<Asked>>,
    /// Any other answer than the file.
    pub status: AtomicU16,
    pub retry_after: Mutex<String>,
    /// How many more answers come from servers that each have an `ETag` of their own.
    pub taking_turns: AtomicUsize,
    /// Every so many requests for a part get the whole file; none when 0.
    pub whole_every: AtomicUsize,
    /// Answers get their head, and their bytes only once this is false again.
    pub holds_back: AtomicBool,
    parts_asked: AtomicUsize,
    connections: AtomicUsize,
    pub sent: AtomicU64,
    pub peak: AtomicUsize,
    pub refused: AtomicUsize,
    sending: AtomicUsize,
    silent: AtomicBool,
    closed: AtomicBool,
    next_slot: Mutex<Instant>,
}

pub struct Server {
    pub site: Arc<Site>,
    port: u16,
}

impl Server {
    pub fn start(file: Served, habits: Habits) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let site = Arc::new(Site {
            file: Mutex::new(file),
            habits,
            asked: Mutex::default(),
            status: AtomicU16::new(0),
            retry_after: Mutex::new("1".to_string()),
            taking_turns: AtomicUsize::new(0),
            whole_every: AtomicUsize::new(0),
            holds_back: AtomicBool::new(false),
            parts_asked: AtomicUsize::new(0),
            connections: AtomicUsize::new(0),
            sent: AtomicU64::new(0),
            peak: AtomicUsize::new(0),
            refused: AtomicUsize::new(0),
            sending: AtomicUsize::new(0),
            silent: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            next_slot: Mutex::new(Instant::now()),
        });
        let served = site.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                if served.closed.load(SeqCst) {
                    return;
                }
                let site = served.clone();
                thread::spawn(move || site.serve(stream.unwrap()));
            }
        });
        Server { site, port }
    }

    pub fn url(&self) -> Url {
        Url::parse(&format!("http://127.0.0.1:{}/files/setup.zip", self.port)).unwrap()
    }

    pub fn asked(&self) -> Vec<Asked> {
        self.site.asked.lock().unwrap().clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.site.closed.store(true, SeqCst);
        // Wakes the listener, which then lets go of the port.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

struct Sending<'a>(&'a Site);

impl Drop for Sending<'_> {
    fn drop(&mut self) {
        self.0.sending.fetch_sub(1, SeqCst);
    }
}

impl Site {
    fn serve(&self, mut stream: TcpStream) {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let connection = self.connections.fetch_add(1, SeqCst);
        while let Some(asked) = read_request(&mut reader) {
            self.asked.lock().unwrap().push(asked.clone());
            if self.answer(&mut stream, &asked, connection).is_none() {
                return;
            }
        }
    }

    /// `None` when the connection is over.
    fn answer(&self, stream: &mut TcpStream, asked: &Asked, connection: usize) -> Option<()> {
        let _sending = Sending(self);
        let sending = self.sending.fetch_add(1, SeqCst) + 1;
        if let Some(to) = &self.habits.moved_to {
            return head(stream, "302 Found", 0, &[format!("Location: {to}")]);
        }
        let status = self.status.load(SeqCst);
        let full = self
            .habits
            .most_connections
            .is_some_and(|most| sending > most);
        if status != 0 || full {
            self.refused.fetch_add(1, SeqCst);
            let status = if full { 503 } else { status };
            return head(
                stream,
                &format!("{status} No"),
                0,
                &[format!("Retry-After: {}", self.retry_after.lock().unwrap())],
            );
        }
        self.peak.fetch_max(sending, SeqCst);

        let mut file = self.file.lock().unwrap().clone();
        if !self.habits.servers.is_empty() {
            let server = &self.habits.servers[connection % self.habits.servers.len()];
            file.version
                .extend(server.iter().map(|line| line.to_string()));
        }
        let turns = |left: usize| left.checked_sub(1);
        if let Ok(turn) = self.taking_turns.try_update(SeqCst, SeqCst, turns) {
            file.version = vec![format!("ETag: \"turn {turn}\"")];
        }
        let size = self.habits.claims_size.unwrap_or(file.bytes.len() as u64);
        let same = self.habits.ignores_if_range
            || asked.headers.get("if-range").is_none_or(|wanted| {
                !self.habits.distrusts_if_range
                    && file
                        .version
                        .iter()
                        .any(|line| line.ends_with(wanted.as_str()))
            });
        let range = asked
            .headers
            .get("range")
            .filter(|_| same && !self.habits.without_parts)
            .filter(|&range| !self.habits.whole_from_the_start || range != "bytes=0-")
            .filter(|_| !self.sends_whole())
            .and_then(|range| wanted_part(range, size));
        let mut lines = file.version.clone();
        lines.extend(self.habits.extra.iter().cloned());
        let part = match range {
            Some(part) => {
                lines.push(format!(
                    "Content-Range: bytes {}-{}/{size}",
                    part.start,
                    part.end - 1
                ));
                head(stream, "206 Partial Content", part.end - part.start, &lines)?;
                part
            }
            None => {
                head(stream, "200 OK", size, &lines)?;
                0..size
            }
        };
        let end = part.end.min(file.bytes.len() as u64) as usize;
        self.send(stream, &file.bytes[(part.start as usize).min(end)..end])
    }

    fn sends_whole(&self) -> bool {
        let every = self.whole_every.load(SeqCst);
        every > 0 && (self.parts_asked.fetch_add(1, SeqCst) + 1).is_multiple_of(every)
    }

    fn send(&self, stream: &mut TcpStream, bytes: &[u8]) -> Option<()> {
        while self.holds_back.load(SeqCst) && !self.closed.load(SeqCst) {
            feresa_testing::look_again_blocking();
        }
        let started = Instant::now();
        let mut sent = 0;
        let chunk = self
            .habits
            .each
            .map_or(CHUNK, |rate| (rate as usize / SENDS_A_SECOND).min(CHUNK));
        for chunk in bytes.chunks(chunk) {
            if self.closed.load(SeqCst) || self.habits.cut_after.is_some_and(|most| sent >= most) {
                return None;
            }
            if self.habits.silent_after.is_some_and(|most| sent >= most)
                && !self.silent.swap(true, SeqCst)
            {
                while !self.closed.load(SeqCst) {
                    feresa_testing::look_again_blocking();
                }
                return None;
            }
            stream.write_all(chunk).ok()?;
            sent += chunk.len();
            self.sent.fetch_add(chunk.len() as u64, SeqCst);
            if let Some(rate) = self.habits.each {
                at_the_time(started + takes(sent, rate));
            }
            if let Some(rate) = self.habits.together {
                let slot = {
                    let mut next = self.next_slot.lock().unwrap();
                    *next = (*next).max(Instant::now()) + takes(chunk.len(), rate);
                    *next
                };
                at_the_time(slot);
            }
        }
        Some(())
    }
}

fn takes(bytes: usize, rate: u64) -> Duration {
    Duration::from_secs_f64(bytes as f64 / rate as f64)
}

fn at_the_time(at: Instant) {
    let left = at.saturating_duration_since(Instant::now());
    feresa_testing::pause_blocking(left, "a server that sends at a set pace");
}

fn head(stream: &mut TcpStream, status: &str, length: u64, lines: &[String]) -> Option<()> {
    let mut head = format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\n");
    for line in lines {
        head += line;
        head += "\r\n";
    }
    head += "\r\n";
    stream.write_all(head.as_bytes()).ok()
}

fn read_request(reader: &mut BufReader<TcpStream>) -> Option<Asked> {
    let mut first = String::new();
    if reader.read_line(&mut first).ok()? == 0 {
        return None;
    }
    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let Some((name, value)) = line.trim_end().split_once(": ") else {
            return Some(Asked {
                at: Instant::now(),
                headers,
            });
        };
        headers.insert(name.to_ascii_lowercase(), value.to_string());
    }
}

fn wanted_part(range: &str, size: u64) -> Option<Range<u64>> {
    let (from, to) = range.strip_prefix("bytes=")?.split_once('-')?;
    let from = from.parse().ok()?;
    let end = match to {
        "" => size,
        to => to.parse::<u64>().ok()? + 1,
    };
    (from < end && end <= size).then_some(from..end)
}
