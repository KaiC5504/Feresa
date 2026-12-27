mod changing;
mod server;

use std::fs;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::{Condvar, OnceLock};
use std::time::Instant;

use tempfile::TempDir;

use self::server::{Asked, Habits, Served, Server};
use super::files::Marked;
use super::*;

const MB: usize = 1024 * 1024;
const ETAG: &str = "ETag: \"one\"";
const ZIP: &str = "Content-Type: application/zip";

fn noise(len: usize) -> Vec<u8> {
    static NOISE: OnceLock<Vec<u8>> = OnceLock::new();
    let noise = NOISE.get_or_init(|| {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        (0..64 * MB / 8)
            .flat_map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                seed.to_le_bytes()
            })
            .collect()
    });
    noise[..len].to_vec()
}

struct NoCookies;

impl Cookies for NoCookies {
    fn header(&self, _: &Url) -> Result<Option<String>, Unanswered> {
        Ok(None)
    }
}

fn request(server: &Server) -> Request {
    let size = server.site.file.lock().unwrap().bytes.len() as u64;
    Request {
        url: server.url(),
        referer: Some("http://example.com/downloads?from=here".to_string()),
        user_agent: "Mozilla/5.0 Test".to_string(),
        size: server.site.habits.claims_size.unwrap_or(size),
    }
}

/// The owner's Windows does not need to scan every file the tests make.
fn unscanned(_: &Path, _: &str, _: &[String]) -> Marked {
    Marked::Fine
}

fn pace(connections: usize) -> Pace {
    Pace {
        start: connections,
        most: connections,
        tick: Duration::from_millis(50),
        mark: unscanned,
        ..Pace::default()
    }
}

/// A download under test and everything it reported.
struct Watched {
    fetch: Fetch,
    seen: Arc<(Mutex<Vec<Progress>>, Condvar)>,
}

fn watched(job: Job, cookies: Arc<dyn Cookies>, pace: Pace) -> Watched {
    let seen = Arc::new((Mutex::new(Vec::new()), Condvar::new()));
    let told = seen.clone();
    let fetch = run::begin(job, cookies, pace, move |progress| {
        lock(&told.0).push(progress);
        told.1.notify_all();
    });
    Watched { fetch, seen }
}

fn begun(server: &Server, folder: &TempDir, pace: Pace) -> Watched {
    let ready = probe(&request(server), &NoCookies).expect("the server sends parts");
    watched(new_job(ready, folder), Arc::new(NoCookies), pace)
}

/// Nothing is received before every connection is open: one that opens late would find its part
/// already taken by another.
#[track_caller]
fn begun_together(server: &Server, folder: &TempDir, pace: Pace) -> Watched {
    let ready = probe(&request(server), &NoCookies).expect("the server sends parts");
    server.site.holds_back.store(true, SeqCst);
    let (peak, connections) = (pace.peak.clone(), pace.start);
    let download = watched(new_job(ready, folder), Arc::new(NoCookies), pace);
    feresa_testing::until_blocking("every connection open", || peak.load(SeqCst) >= connections);
    server.site.holds_back.store(false, SeqCst);
    download
}

fn new_job(ready: Ready, folder: &TempDir) -> Job {
    Job::new(ready, folder.path().join("setup.zip"))
}

fn resumed(folder: &TempDir, pace: Pace) -> Watched {
    let mut left = unfinished(folder.path());
    assert_eq!(left.len(), 1);
    watched(left.remove(0).into(), Arc::new(NoCookies), pace)
}

impl Watched {
    fn until(&self, wanted: impl Fn(&Progress) -> bool) -> Progress {
        let mut seen = lock(&self.seen.0);
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(found) = seen.iter().find(|progress| wanted(progress)) {
                return found.clone();
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "never came: {:?}", seen.last());
            seen = self.seen.1.wait_timeout(seen, left).unwrap().0;
        }
    }

    fn end(&self) -> Progress {
        self.until(|progress| progress.state != State::Running)
    }

    fn pause(&self) -> Progress {
        self.fetch.pause();
        let paused = self.end();
        assert_eq!(paused.state, State::Paused(None));
        paused
    }

    /// The finished file's bytes.
    #[track_caller]
    fn done(&self) -> Vec<u8> {
        match self.end().state {
            State::Done(path) => fs::read(path).unwrap(),
            other => panic!("not done: {other:?}"),
        }
    }
}

fn names(folder: &TempDir) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(folder.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[track_caller]
fn emptied(folder: &TempDir) {
    soon(|| names(folder).is_empty());
}

#[track_caller]
fn soon(happens: impl Fn() -> bool) {
    let started = Instant::now();
    while !happens() {
        assert!(started.elapsed() < Duration::from_secs(20), "never came");
        feresa_testing::look_again_blocking();
    }
}

/// Without the message, which would print megabytes.
#[track_caller]
fn assert_same(got: &[u8], wanted: &[u8]) {
    assert_eq!(got.len(), wanted.len());
    let first_wrong = got
        .iter()
        .zip(wanted)
        .position(|(got, wanted)| got != wanted);
    assert_eq!(first_wrong, None);
}

#[test]
fn parts_make_the_same_file() {
    let bytes = noise(40 * MB);
    for connections in [1, 8, 32] {
        let server = Server::start(
            Served::new(bytes.clone(), &[ETAG]),
            Habits {
                each: Some((64 * MB / connections) as u64),
                ..Habits::default()
            },
        );
        let folder = TempDir::new().unwrap();
        let pace = pace(connections);
        let download = begun_together(&server, &folder, pace.clone());
        assert_same(&download.done(), &bytes);
        assert_eq!(names(&folder), ["setup.zip"]);
        assert_eq!(pace.peak.load(SeqCst), connections);
        let end = download.end();
        assert_eq!((end.received, end.total), (40 * MB as u64, 40 * MB as u64));
    }
}

#[test]
fn connections_are_added_only_while_speed_rises() {
    let sampled = || Pace {
        most: 32,
        sample: Duration::from_millis(250),
        ..pace(8)
    };
    let (rises, stays) = (sampled(), sampled());
    let file = || Served::new(noise(64 * MB), &[ETAG]);
    let rising = Server::start(
        file(),
        Habits {
            each: Some(MB as u64 / 4),
            ..Habits::default()
        },
    );
    let level = Server::start(
        file(),
        Habits {
            together: Some(8 * MB as u64),
            ..Habits::default()
        },
    );
    let folders = [TempDir::new().unwrap(), TempDir::new().unwrap()];
    let climbing = begun(&rising, &folders[0], rises.clone());
    let flat = begun(&level, &folders[1], stays.clone());

    flat.until(|progress| progress.received > 40 * MB as u64);
    assert!(stays.peak.load(SeqCst) <= 12);

    let started = Instant::now();
    while rises.peak.load(SeqCst) < 16 {
        assert!(started.elapsed() < Duration::from_secs(30));
        feresa_testing::look_again_blocking();
    }
    climbing.fetch.cancel();
    flat.fetch.cancel();
}

#[test]
fn a_server_that_refuses_more_than_two_still_finishes() {
    let bytes = noise(16 * MB);
    let server = Server::start(
        Served::new(bytes.clone(), &[ETAG]),
        Habits {
            most_connections: Some(2),
            each: Some(4 * MB as u64),
            ..Habits::default()
        },
    );
    let folder = TempDir::new().unwrap();
    let download = begun(&server, &folder, pace(8));
    assert_same(&download.done(), &bytes);
    assert_eq!(server.site.peak.load(SeqCst), 2);
    let refused = server.site.refused.load(SeqCst);
    assert!((1..12).contains(&refused), "refused {refused} times");
    download.until(|progress| progress.refused && progress.state == State::Running);
}

#[test]
fn nothing_is_asked_before_the_server_said_to_come_back() {
    let bytes = noise(8 * MB);
    let server = Server::start(Served::new(bytes.clone(), &[ETAG]), Habits::default());
    let folder = TempDir::new().unwrap();
    let ready = probe(&request(&server), &NoCookies).unwrap();
    server.site.status.store(429, SeqCst);
    let job = new_job(ready, &folder);
    let download = watched(job, Arc::new(NoCookies), pace(1));
    let started = Instant::now();
    while server.site.refused.load(SeqCst) == 0 {
        assert!(started.elapsed() < Duration::from_secs(10));
        feresa_testing::look_again_blocking();
    }
    server.site.status.store(0, SeqCst);
    assert_same(&download.done(), &bytes);
    let asked = server.asked();
    let [.., refused, after] = &asked[..] else {
        panic!("asked {} times", asked.len());
    };
    assert!(after.at - refused.at >= Duration::from_millis(990));
}

#[test]
fn a_server_without_parts_is_left_to_the_browser() {
    let cases: [Habits; 4] = [
        Habits {
            without_parts: true,
            ..Habits::default()
        },
        Habits {
            distrusts_if_range: true,
            ..Habits::default()
        },
        Habits {
            extra: vec!["Content-Encoding: gzip".to_string()],
            ..Habits::default()
        },
        Habits {
            moved_to: Some("/files/setup.zip".to_string()),
            ..Habits::default()
        },
    ];
    for habits in cases {
        let server = Server::start(Served::new(noise(5 * MB), &[ETAG]), habits);
        assert!(probe(&request(&server), &NoCookies).is_none());
    }
    let unmarked = Server::start(Served::new(noise(5 * MB), &[]), Habits::default());
    assert!(probe(&request(&unmarked), &NoCookies).is_none());
    let server = Server::start(Served::new(noise(5 * MB), &[ETAG]), Habits::default());
    assert!(probe(&request(&server), &NoCookies).is_some());
    let mut secure = request(&server);
    secure.url.set_scheme("https").unwrap();
    assert!(probe(&secure, &NoCookies).is_none());
    server.site.status.store(401, SeqCst);
    assert!(probe(&request(&server), &NoCookies).is_none());
}

#[test]
fn another_size_is_left_to_the_browser() {
    let server = Server::start(Served::new(noise(5 * MB), &[ETAG]), Habits::default());
    let mut request = request(&server);
    request.size += 1;
    assert!(probe(&request, &NoCookies).is_none());

    let small = Server::start(Served::new(noise(4 * MB - 1), &[ETAG]), Habits::default());
    assert!(probe(&self::request(&small), &NoCookies).is_none());
    assert_eq!(small.asked().len(), 0);
}

#[test]
fn a_pause_and_a_restart_go_on_where_they_were() {
    let bytes = noise(16 * MB);
    let server = Server::start(
        Served::new(bytes.clone(), &[ETAG]),
        Habits {
            each: Some(2 * MB as u64),
            ..Habits::default()
        },
    );
    let folder = TempDir::new().unwrap();
    let download = begun(&server, &folder, pace(4));
    download.until(|progress| progress.received > 4 * MB as u64);
    assert_eq!(
        unfinished(folder.path()).len(),
        0,
        "a download at work is not offered"
    );
    let paused = download.pause();
    assert!(paused.received < 12 * MB as u64);
    assert_eq!(names(&folder), ["setup.zip.part", "setup.zip.part.json"]);

    let left = unfinished(folder.path());
    assert_eq!(left[0].received, paused.received);
    assert_eq!(left[0].target, folder.path().join("setup.zip"));
    assert_eq!(left[0].url, server.url().as_str());
    assert_eq!(left[0].total, 16 * MB as u64);

    let asked_before = server.asked().len();
    let again = resumed(&folder, pace(4));
    assert_same(&again.done(), &bytes);
    assert!(
        lock(&again.seen.0)
            .iter()
            .all(|progress| progress.received >= paused.received)
    );
    let asked = server.asked();
    assert!(
        asked[asked_before..]
            .iter()
            .all(|asked| asked.from() > Some(0))
    );
    assert_eq!(names(&folder), ["setup.zip"]);
}

#[test]
fn bytes_the_side_file_does_not_know_are_fetched_again() {
    let bytes = noise(8 * MB);
    let server = Server::start(
        Served::new(bytes.clone(), &[ETAG]),
        Habits {
            each: Some(2 * MB as u64),
            ..Habits::default()
        },
    );
    let folder = TempDir::new().unwrap();
    let download = begun(&server, &folder, pace(2));
    download.until(|progress| progress.received > 2 * MB as u64);
    download.pause();
    // As after a power cut: the side file is there and the data is not.
    let part = folder.path().join("setup.zip.part");
    fs::write(&part, b"").unwrap();
    assert_eq!(unfinished(folder.path())[0].received, 0);
    assert_same(&resumed(&folder, pace(2)).done(), &bytes);
}

#[test]
fn a_file_changed_on_the_server_starts_over() {
    let old = noise(12 * MB);
    let new: Vec<u8> = old.iter().map(|byte| !byte).collect();
    let longer = [&new[..], &old[..MB]].concat();
    let modified = "Last-Modified: Tue, 01 Dec 2026 10:00:00 GMT";
    let later = "Last-Modified: Wed, 02 Dec 2026 10:00:00 GMT";
    type Case<'a> = (&'a [&'a str], &'a [u8], &'a [&'a str], bool);
    let cases: [Case; 5] = [
        (&[ETAG], &new, &["ETag: \"two\""], false),
        (&[ETAG], &new, &["ETag: \"two\""], true),
        (&[ETAG, ZIP], &longer, &["ETag: \"two\"", ZIP], false),
        (&["ETag: W/\"weak\"", modified], &new, &[later], false),
        // A weak one may stay the same, so nothing received before a restart can be trusted.
        (&["ETag: W/\"weak\""], &new, &["ETag: W/\"weak\""], false),
    ];
    for (version, bytes, new_version, ignores_if_range) in cases {
        let server = Server::start(
            Served::new(old.clone(), version),
            Habits {
                each: Some(4 * MB as u64),
                ignores_if_range,
                ..Habits::default()
            },
        );
        let folder = TempDir::new().unwrap();
        let download = begun(&server, &folder, pace(4));
        download.until(|progress| progress.received > 3 * MB as u64);
        download.pause();
        *server.site.file.lock().unwrap() = Served::new(bytes.to_vec(), new_version);
        assert_same(&resumed(&folder, pace(4)).done(), bytes);
        assert_eq!(names(&folder), ["setup.zip"]);
    }
}

#[test]
fn a_file_replaced_while_it_downloads_is_never_a_mix() {
    let old = noise(12 * MB);
    let new: Vec<u8> = old.iter().map(|byte| !byte).collect();
    let date = "Date: Tue, 01 Dec 2026 10:00:00 GMT";
    let modified = "Last-Modified: Tue, 01 Dec 2026 10:00:00 GMT";
    let later = "Last-Modified: Wed, 02 Dec 2026 10:00:00 GMT";
    let cases: [(&[&str], &[&str]); 4] = [
        (&["ETag: W/\"a\""], &["ETag: W/\"b\""]),
        (&[modified, date], &[later, date]),
        (&[ETAG], &[later]),
        (&[ETAG], &["ETag: \"two\""]),
    ];
    for (version, new_version) in cases {
        let server = Server::start(
            Served::new(old.clone(), version),
            Habits {
                each: Some(8 * MB as u64),
                cut_after: Some(MB),
                ignores_if_range: true,
                ..Habits::default()
            },
        );
        let folder = TempDir::new().unwrap();
        let download = begun(&server, &folder, pace(3));
        download.until(|progress| progress.received > 3 * MB as u64);
        *server.site.file.lock().unwrap() = Served::new(new.clone(), new_version);
        assert_same(&download.done(), &new);
    }
}

#[test]
fn a_time_that_only_says_now_is_left_to_the_browser() {
    let now = |second| {
        Served::new(
            noise(5 * MB),
            &[
                &format!("Last-Modified: Tue, 01 Dec 2026 10:00:{second} GMT"),
                &format!("Date: Tue, 01 Dec 2026 10:00:{second} GMT"),
            ],
        )
    };
    let server = Server::start(now(10), Habits::default());
    let site = server.site.clone();
    let clock = std::thread::spawn(move || {
        while site.asked.lock().unwrap().is_empty() {
            feresa_testing::look_again_blocking();
        }
        feresa_testing::pause_blocking(
            Duration::from_millis(300),
            "the file changes while the download goes on",
        );
        *site.file.lock().unwrap() = now(11);
    });
    assert!(probe(&request(&server), &NoCookies).is_none());
    clock.join().unwrap();
}

#[test]
fn a_list_from_before_is_not_believed() {
    let bytes = noise(16 * MB);
    let server = Server::start(
        Served::new(bytes.clone(), &[ETAG]),
        Habits {
            each: Some(4 * MB as u64),
            ..Habits::default()
        },
    );
    let folder = TempDir::new().unwrap();
    let first = begun(&server, &folder, pace(4));
    first.until(|progress| progress.received > 8 * MB as u64);
    first.pause();
    let old = unfinished(folder.path()).remove(0);
    let gone = unfinished(folder.path()).remove(0);
    first.fetch.cancel();
    emptied(&folder);

    let never = watched(gone.into(), Arc::new(NoCookies), pace(4));
    let reason = State::Failed("This download is no longer there.".to_string());
    assert_eq!(never.end().state, reason);
    assert_eq!(names(&folder), [""; 0]);

    let second = begun(&server, &folder, pace(4));
    second.until(|progress| progress.received > MB as u64);
    second.pause();
    let resumed = watched(old.into(), Arc::new(NoCookies), pace(4));
    assert_same(&resumed.done(), &bytes);
}

#[test]
fn a_server_that_sends_the_whole_file_from_its_start_still_finishes() {
    let bytes = noise(8 * MB);
    let server = Server::start(
        Served::new(bytes.clone(), &[ETAG]),
        Habits {
            whole_from_the_start: true,
            each: Some(2 * MB as u64),
            ..Habits::default()
        },
    );
    let folder = TempDir::new().unwrap();
    let pace = pace(4);
    let download = begun_together(&server, &folder, pace.clone());
    assert_same(&download.done(), &bytes);
    assert_eq!(pace.peak.load(SeqCst), 4);
}

#[test]
fn starting_over_waits_for_a_busy_server() {
    let bytes = noise(6 * MB);
    let server = Server::start(
        Served::new(bytes.clone(), &["ETag: W/\"weak\""]),
        Habits {
            each: Some(4 * MB as u64),
            ..Habits::default()
        },
    );
    for status in [503, 429, 500, 0] {
        let folder = TempDir::new().unwrap();
        let download = begun(&server, &folder, pace(2));
        download.until(|progress| progress.received > MB as u64);
        download.pause();
        let refused = server.site.refused.load(SeqCst);
        server.site.status.store(status, SeqCst);
        if status == 0 {
            server.site.taking_turns.store(2, SeqCst);
        }
        let again = resumed(&folder, pace(2));
        if status != 0 {
            soon(|| server.site.refused.load(SeqCst) > refused);
        }
        server.site.status.store(0, SeqCst);
        assert_same(&again.done(), &bytes);
    }
}

#[test]
fn a_wait_without_end_pauses_and_can_be_cancelled() {
    let server = Server::start(Served::new(noise(6 * MB), &[ETAG]), Habits::default());
    let folder = TempDir::new().unwrap();
    let ready = probe(&request(&server), &NoCookies).unwrap();
    *server.site.retry_after.lock().unwrap() = u64::MAX.to_string();
    server.site.status.store(503, SeqCst);
    let impatient = Pace {
        lost: Duration::from_secs(1),
        ..pace(2)
    };
    let download = watched(new_job(ready, &folder), Arc::new(NoCookies), impatient);
    let end = download.end();
    let why = "The server asks to come back later, so it is paused.";
    assert_eq!(end.state, State::Paused(Some(why.into())));
    assert!(end.refused);
    download.fetch.cancel();
    emptied(&folder);
}

#[test]
fn a_panic_ends_in_a_failure_that_can_be_cancelled() {
    let server = Server::start(
        Served::new(noise(6 * MB), &[ETAG]),
        Habits {
            each: Some(MB as u64),
            ..Habits::default()
        },
    );
    let folder = TempDir::new().unwrap();
    let ready = probe(&request(&server), &NoCookies).unwrap();
    let (told, ended) = std::sync::mpsc::channel();
    let job = new_job(ready, &folder);
    let fetch = run::begin(job, Arc::new(NoCookies), pace(2), move |progress| {
        if progress.state != State::Running {
            told.send(progress.state).unwrap();
        } else if progress.received > 0 {
            // Quieter than `panic!`, which prints.
            std::panic::resume_unwind(Box::new(()));
        }
    });
    let state = ended.recv_timeout(Duration::from_secs(20)).unwrap();
    let reason = "The download stopped unexpectedly.".to_string();
    assert_eq!(state, State::Failed(reason));
    assert_eq!(unfinished(folder.path()).len(), 1);
    fetch.cancel();
    emptied(&folder);
}

#[test]
fn a_side_file_without_a_name_is_no_download() {
    let folder = TempDir::new().unwrap();
    let side = Side {
        url: "http://127.0.0.1/a".to_string(),
        referer: None,
        user_agent: String::new(),
        size: 1,
        check: None,
        kind: None,
        left: Vec::new(),
        sources: Vec::new(),
    };
    fs::write(folder.path().join(".part"), b"x").unwrap();
    let text = serde_json::to_vec(&side).unwrap();
    fs::write(folder.path().join(".part.json"), text).unwrap();
    assert_eq!(unfinished(folder.path()).len(), 0);
}

#[test]
fn a_path_too_long_for_windows_is_said_before_anything_is_fetched() {
    let server = Server::start(Served::new(noise(5 * MB), &[ETAG]), Habits::default());
    let folder = TempDir::new().unwrap();
    let deep = folder.path().join("d".repeat(120)).join("e".repeat(80));
    fs::create_dir_all(&deep).unwrap();
    for target in [
        deep.join(format!("{}.zip", "n".repeat(60))),
        folder.path().join(format!("{}.zip", "n".repeat(242))),
    ] {
        let ready = probe(&request(&server), &NoCookies).unwrap();
        let asked = server.asked().len();
        let job = Job::new(ready, target.clone());
        let scanned = Pace {
            mark: files::mark,
            ..pace(2)
        };
        let download = watched(job, Arc::new(NoCookies), scanned);
        let reason = "The file's name is too long for this folder.".to_string();
        assert_eq!(download.end().state, State::Failed(reason));
        assert_eq!(server.asked().len(), asked);
    }
}

#[test]
fn a_file_windows_did_not_check_keeps_its_unfinished_name() {
    let bytes = noise(6 * MB);
    let server = Server::start(Served::new(bytes.clone(), &[ETAG]), Habits::default());
    let folder = TempDir::new().unwrap();
    let unchecked = Pace {
        mark: |_, _, _| Marked::Unchecked,
        ..pace(4)
    };
    let download = begun(&server, &folder, unchecked);
    let reason = "Windows could not check this file, so it keeps its unfinished name.".to_string();
    assert_eq!(download.end().state, State::Failed(reason));
    assert_eq!(names(&folder), ["setup.zip.part", "setup.zip.part.json"]);

    server.site.status.store(404, SeqCst);
    assert_same(&resumed(&folder, pace(4)).done(), &bytes);
}

#[test]
fn a_path_windows_cannot_scan_is_not_a_blocked_file() {
    let folder = TempDir::new().unwrap();
    let folder = folder.path().join("d".repeat(120)).join("e".repeat(100));
    fs::create_dir_all(&folder).unwrap();
    let part = folder.join("setup.zip.part");
    let part = part.with_file_name(format!("{}.part", "n".repeat(60)));
    fs::write(&part, b"x").unwrap();
    let marked = files::mark(&part, "setup.zip", &["http://example.com/setup.zip".into()]);
    assert_eq!(marked, Marked::Unchecked);
}

#[test]
fn the_longest_name_that_fits_is_finished() {
    let bytes = noise(5 * MB);
    let server = Server::start(Served::new(bytes.clone(), &[ETAG]), Habits::default());
    let folder = TempDir::new().unwrap();
    let base = folder.path().as_os_str().len() + 1;
    let named = |len: usize| folder.path().join(format!("{}.zip", "n".repeat(len - 4)));
    let longest = 249 - base;
    assert!(fits(&named(longest)));
    assert!(!fits(&named(longest + 1)));
    let deep = folder.path().join("n".repeat(237));
    assert!(!fits(&deep));

    let ready = probe(&request(&server), &NoCookies).unwrap();
    let scanned = Pace {
        mark: files::mark,
        ..pace(4)
    };
    let job = Job::new(ready, named(longest));
    let download = watched(job, Arc::new(NoCookies), scanned);
    assert_same(&download.done(), &bytes);
}

#[test]
fn a_file_held_for_a_moment_is_waited_for() {
    let bytes = noise(6 * MB);
    let server = Server::start(
        Served::new(bytes.clone(), &[ETAG]),
        Habits {
            each: Some(4 * MB as u64),
            ..Habits::default()
        },
    );
    let folder = TempDir::new().unwrap();
    let download = begun(&server, &folder, pace(2));
    download.until(|progress| progress.received > 0);
    // As a scanner does: nobody may replace or delete the side file meanwhile.
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(folder.path().join("setup.zip.part.json"))
        .unwrap();
    // Long enough for the last byte to have come.
    feresa_testing::pause_blocking(
        Duration::from_secs(2),
        "the last byte has come, which nothing shows while the file is held",
    );
    drop(held);
    assert_same(&download.done(), &bytes);

    let folder = TempDir::new().unwrap();
    let paused = begun(&server, &folder, pace(2));
    paused.until(|progress| progress.received > 0);
    paused.pause();
    // As `unfinished` does while it looks.
    let held = Files::of(folder.path().join("setup.zip")).claim_unwritten();
    let asked = Instant::now();
    paused.fetch.cancel();
    assert!(asked.elapsed() < Duration::from_millis(100));
    feresa_testing::pause_blocking(Duration::from_millis(300), "the file is held for a while");
    drop(held);
    emptied(&folder);
}

/// Where the process that gets killed downloads from and to.
const KILLED: &str = "FERESA_FETCH_TEST";

#[test]
#[ignore = "run by `a_killed_feresa_leaves_a_download_that_can_go_on`"]
fn downloads_until_it_is_killed() {
    let Ok(told) = std::env::var(KILLED) else {
        return;
    };
    let (url, folder) = told.split_once('|').unwrap();
    let often = Pace {
        save: Duration::from_millis(100),
        ..pace(4)
    };
    let job = match unfinished(Path::new(folder)).pop() {
        Some(left) => left.into(),
        None => {
            let request = Request {
                url: Url::parse(url).unwrap(),
                referer: None,
                user_agent: "Mozilla/5.0 Test".to_string(),
                size: 24 * MB as u64,
            };
            let ready = probe(&request, &NoCookies).unwrap();
            Job::new(ready, Path::new(folder).join("setup.zip"))
        }
    };
    let _download = watched(job, Arc::new(NoCookies), often);
    feresa_testing::pause_blocking(
        Duration::from_secs(60),
        "it is killed from outside before this ends",
    );
}

#[test]
fn a_killed_feresa_leaves_a_download_that_can_go_on() {
    let bytes = noise(24 * MB);
    let server = Server::start(
        Served::new(bytes.clone(), &[ETAG]),
        Habits {
            each: Some(2 * MB as u64),
            ..Habits::default()
        },
    );
    let folder = TempDir::new().unwrap();
    let side = folder.path().join("setup.zip.part.json");
    let received = || {
        let side = serde_json::from_slice::<Side>(&fs::read(&side).ok()?).ok()?;
        Some(side.received())
    };
    for least in [4 * MB as u64, 10 * MB as u64] {
        let mut feresa = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "--ignored"])
            .arg("browser::fetch::tests::downloads_until_it_is_killed")
            .env(
                KILLED,
                format!("{}|{}", server.url(), folder.path().display()),
            )
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        soon(|| received() > Some(least));
        feresa.kill().unwrap();
        feresa.wait().unwrap();
        assert!(unfinished(folder.path())[0].received > least);
    }
    assert_same(&resumed(&folder, pace(4)).done(), &bytes);
}

#[test]
fn a_cut_connection_is_asked_again_from_its_place() {
    let bytes = noise(12 * MB);
    for habits in [
        Habits {
            cut_after: Some(MB),
            ..Habits::default()
        },
        Habits {
            silent_after: Some(MB),
            each: Some(16 * MB as u64),
            ..Habits::default()
        },
    ] {
        let server = Server::start(Served::new(bytes.clone(), &[ETAG]), habits);
        let folder = TempDir::new().unwrap();
        let impatient = Pace {
            stall: Duration::from_millis(1500),
            ..pace(2)
        };
        assert_same(&begun(&server, &folder, impatient).done(), &bytes);
        let places: Vec<_> = server.asked()[2..].iter().filter_map(Asked::from).collect();
        assert!(places.len() > 2, "nothing was asked again");
        let from_the_start = places.iter().filter(|place| **place == 0).count();
        assert_eq!(from_the_start, 1);
    }
}

#[test]
fn a_lost_server_pauses_the_download_by_itself() {
    let bytes = noise(12 * MB);
    let server = Server::start(
        Served::new(bytes, &[ETAG]),
        Habits {
            each: Some(MB as u64),
            ..Habits::default()
        },
    );
    let folder = TempDir::new().unwrap();
    let impatient = Pace {
        lost: Duration::from_secs(1),
        connect: Duration::from_millis(500),
        ..pace(4)
    };
    let download = begun(&server, &folder, impatient);
    download.until(|progress| progress.received > MB as u64);
    drop(server);
    let why = "Nothing came from the server for a while, so it is paused.";
    assert_eq!(download.end().state, State::Paused(Some(why.into())));
    assert!(unfinished(folder.path())[0].received > MB as u64);
}

/// One cookie for each address, and what was asked for.
#[derive(Default)]
struct Jar {
    asked: Mutex<Vec<String>>,
}

impl Cookies for Jar {
    fn header(&self, url: &Url) -> Result<Option<String>, Unanswered> {
        lock(&self.asked).push(url.to_string());
        Ok(url.port().map(|port| format!("sign-in=for-{port}")))
    }
}

#[test]
fn cookies_go_only_to_their_own_site_through_a_redirect() {
    let bytes = noise(6 * MB);
    let files = Server::start(Served::new(bytes.clone(), &[ETAG]), Habits::default());
    let site = Server::start(
        Served::new(bytes.clone(), &[]),
        Habits {
            moved_to: Some(files.url().to_string()),
            ..Habits::default()
        },
    );
    let folder = TempDir::new().unwrap();
    let jar = Arc::new(Jar::default());
    let ready = probe(&request(&site), &*jar).unwrap();
    assert!(!format!("{ready:?}").contains("for-"));
    let job = new_job(ready, &folder);
    let download = watched(job, jar.clone(), pace(4));
    assert_same(&download.done(), &bytes);

    for server in [&site, &files] {
        let asked = server.asked();
        assert!(!asked.is_empty());
        for asked in asked {
            let own = format!("sign-in=for-{}", server.url().port().unwrap());
            assert_eq!(asked.headers["cookie"], own);
            assert_eq!(asked.headers["user-agent"], "Mozilla/5.0 Test");
            assert_eq!(asked.headers["referer"], "http://example.com/");
        }
    }
}

#[test]
fn a_cookie_never_reaches_the_disk() {
    let server = Server::start(
        Served::new(noise(6 * MB), &[ETAG]),
        Habits {
            each: Some(MB as u64),
            ..Habits::default()
        },
    );
    let folder = TempDir::new().unwrap();
    let ready = probe(&request(&server), &Jar::default()).unwrap();
    let job = new_job(ready, &folder);
    let download = watched(job, Arc::new(Jar::default()), pace(2));
    download.until(|progress| progress.received > 0);
    download.pause();
    let side = fs::read_to_string(folder.path().join("setup.zip.part.json")).unwrap();
    assert!(side.contains("setup.zip") && !side.contains("sign-in"));
}

#[test]
fn a_failed_or_refused_file_never_has_the_final_name() {
    let server = Server::start(Served::new(noise(6 * MB), &[ETAG]), Habits::default());
    let folder = TempDir::new().unwrap();
    let refusing = Pace {
        mark: |part, name, _| {
            assert!(part.to_string_lossy().ends_with(".part") && name == "setup.zip");
            Marked::Refused
        },
        ..pace(4)
    };
    let refused = begun(&server, &folder, refusing);
    let reason = State::Failed("Windows blocked this file.".to_string());
    assert_eq!(refused.end().state, reason);
    assert_eq!(names(&folder), [""; 0]);

    let ready = probe(&request(&server), &NoCookies).unwrap();
    server.site.status.store(404, SeqCst);
    let job = new_job(ready, &folder);
    let failed = watched(job, Arc::new(NoCookies), pace(4));
    let reason = State::Failed("The server answered 404.".to_string());
    assert_eq!(failed.end().state, reason);
    assert_eq!(names(&folder), ["setup.zip.part", "setup.zip.part.json"]);
    failed.fetch.cancel();
    emptied(&folder);
}

#[test]
fn a_full_disk_says_so() {
    let server = Server::start(
        Served::new(noise(MB), &[ETAG]),
        Habits {
            claims_size: Some(1 << 60),
            ..Habits::default()
        },
    );
    let folder = TempDir::new().unwrap();
    // The last byte of such a file is not there to be sent, so the probe is skipped.
    let job = Job::New {
        side: Side::new(&request(&server), None, None),
        target: folder.path().join("setup.zip"),
    };
    let download = watched(job, Arc::new(NoCookies), pace(4));
    let reason = State::Failed("There is not enough space on the disk.".to_string());
    assert_eq!(download.end().state, reason);
    assert_eq!(names(&folder), [""; 0]);
    assert_eq!(server.asked().len(), 0);
}

#[test]
fn a_finished_file_is_marked_as_downloaded() {
    let bytes = noise(5 * MB);
    let server = Server::start(Served::new(bytes.clone(), &[ETAG]), Habits::default());
    let folder = TempDir::new().unwrap();
    let ready = probe(&request(&server), &NoCookies).unwrap();
    let target = folder.path().join("setup.zip");
    let (told, ended) = std::sync::mpsc::channel();
    let _fetch = start(
        ready,
        target.clone(),
        Arc::new(NoCookies),
        move |progress| {
            if progress.state != State::Running {
                told.send(progress.state).unwrap();
            }
        },
    );
    let state = ended.recv_timeout(Duration::from_secs(60)).unwrap();
    assert_eq!(state, State::Done(target.clone()));
    assert_same(&fs::read(&target).unwrap(), &bytes);
    let mark = fs::read_to_string(folder.path().join("setup.zip:Zone.Identifier")).unwrap();
    assert!(mark.contains("ZoneId=3"), "{mark}");

    const SPARSE: u32 = 0x200;
    let attributes = fs::metadata(&target).unwrap().file_attributes();
    assert_eq!(attributes & SPARSE, 0, "an ordinary file again");
}

/// A server for the file at an address Windows trusts, and what Windows wrote on the file.
fn mark_after_a_redirect_from(host: &str) -> Option<String> {
    let bytes = noise(5 * MB);
    let files = Server::start(Served::new(bytes.clone(), &[ETAG]), Habits::default());
    let site = Server::start(
        Served::new(bytes, &[]),
        Habits {
            moved_to: Some(files.url().to_string()),
            ..Habits::default()
        },
    );
    let mut request = request(&site);
    request.url.set_host(Some(host)).unwrap();
    let folder = TempDir::new().unwrap();
    let job = new_job(probe(&request, &NoCookies).unwrap(), &folder);
    let scanned = Pace {
        mark: files::mark,
        ..pace(2)
    };
    watched(job, Arc::new(NoCookies), scanned).done();
    fs::read_to_string(folder.path().join("setup.zip:Zone.Identifier")).ok()
}

#[test]
fn the_address_that_sent_the_file_marks_it() {
    let mark = mark_after_a_redirect_from("localhost").unwrap();
    assert!(mark.contains("ZoneId=3"), "{mark}");
}

#[test]
fn a_file_from_an_address_nobody_can_read_is_marked_as_from_the_internet() {
    let folder = TempDir::new().unwrap();
    let file = folder.path().join("setup.zip");
    fs::write(&file, "x").unwrap();
    // The browser opens it, and Windows alone would take it for the owner's own network.
    files::mark(&file, "setup.zip", &["http://xn--a/setup.zip".into()]);
    let mark = fs::read_to_string(folder.path().join("setup.zip:Zone.Identifier")).unwrap();
    assert!(mark.contains("ZoneId=3"), "{mark}");
}

#[test]
fn a_download_that_is_resumed_remembers_who_sent_its_first_part() {
    let bytes = noise(6 * MB);
    let habits = || Habits {
        each: Some(MB as u64),
        ..Habits::default()
    };
    let outside = Server::start(Served::new(bytes.clone(), &[ETAG]), habits());
    let folder = TempDir::new().unwrap();
    let first = begun(&outside, &folder, pace(2));
    first.until(|progress| progress.received > 0);
    first.pause();
    let side = fs::read_to_string(folder.path().join("setup.zip.part.json")).unwrap();
    let mut side: Side = serde_json::from_str(&side).unwrap();
    assert_eq!(side.sources, [outside.url().to_string()]);

    // The rest comes from this PC, where Windows warns about nothing.
    side.url = outside.url().to_string().replace("127.0.0.1", "localhost");
    let left = serde_json::to_vec(&side).unwrap();
    fs::write(folder.path().join("setup.zip.part.json"), left).unwrap();
    let scanned = Pace {
        mark: files::mark,
        ..pace(2)
    };
    assert_same(&resumed(&folder, scanned).done(), &bytes);
    let mark = fs::read_to_string(folder.path().join("setup.zip:Zone.Identifier")).unwrap();
    assert!(mark.contains("ZoneId=3"), "{mark}");
}

/// Cookies that cannot be had at first.
struct Late(AtomicUsize);

impl Cookies for Late {
    fn header(&self, _: &Url) -> Result<Option<String>, Unanswered> {
        let late = self
            .0
            .try_update(SeqCst, SeqCst, |left| left.checked_sub(1));
        late.map_or(Ok(Some("sign-in=yes".into())), |_| Err(Unanswered))
    }
}

#[test]
fn nothing_is_asked_without_the_cookies() {
    let bytes = noise(6 * MB);
    let server = Server::start(Served::new(bytes.clone(), &[ETAG]), Habits::default());
    assert!(probe(&request(&server), &Late(AtomicUsize::new(1))).is_none());
    let folder = TempDir::new().unwrap();
    let ready = probe(&request(&server), &Late(AtomicUsize::new(0))).unwrap();
    let late = Arc::new(Late(AtomicUsize::new(3)));
    assert_same(
        &watched(new_job(ready, &folder), late, pace(2)).done(),
        &bytes,
    );
    let asked = server.asked();
    assert!(
        asked
            .iter()
            .all(|asked| asked.headers["cookie"] == "sign-in=yes")
    );
}

#[test]
fn a_file_that_took_the_name_meanwhile_is_kept() {
    let bytes = noise(6 * MB);
    let server = Server::start(
        Served::new(bytes.clone(), &[ETAG]),
        Habits {
            each: Some(MB as u64),
            ..Habits::default()
        },
    );
    let folder = TempDir::new().unwrap();
    let first = begun(&server, &folder, pace(2));
    first.until(|progress| progress.received > 0);
    let second = begun(&server, &folder, pace(2));
    fs::write(folder.path().join("setup.zip"), b"mine").unwrap();
    second.until(|progress| progress.received > 0);
    assert_eq!(second.fetch.target(), folder.path().join("setup (1).zip"));
    assert_same(&first.done(), &bytes);
    assert_same(&second.done(), &bytes);
    assert_eq!(fs::read(folder.path().join("setup.zip")).unwrap(), b"mine");
    assert_eq!(names(&folder).len(), 3);
}

#[test]
fn a_cancelled_download_leaves_nothing() {
    let server = Server::start(
        Served::new(noise(6 * MB), &[ETAG]),
        Habits {
            each: Some(MB as u64),
            ..Habits::default()
        },
    );
    let folder = TempDir::new().unwrap();
    let running = begun(&server, &folder, pace(2));
    running.until(|progress| progress.received > 0);
    running.fetch.cancel();
    emptied(&folder);

    let paused = begun(&server, &folder, pace(2));
    paused.until(|progress| progress.received > 0);
    paused.pause();
    paused.fetch.cancel();
    emptied(&folder);

    let forgotten = begun(&server, &folder, pace(2));
    forgotten.until(|progress| progress.received > 0);
    forgotten.pause();
    assert!(unfinished(folder.path()).remove(0).remove());
    assert_eq!(names(&folder), [""; 0]);
}

#[test]
fn a_silent_server_does_not_hold_up_a_pause() {
    let server = Server::start(
        Served::new(noise(6 * MB), &[ETAG]),
        Habits {
            silent_after: Some(MB),
            ..Habits::default()
        },
    );
    let folder = TempDir::new().unwrap();
    let download = begun(&server, &folder, pace(1));
    download.until(|progress| progress.received == MB as u64);
    let asked = Instant::now();
    download.pause();
    assert!(asked.elapsed() < Duration::from_secs(2));
}

#[test]
fn only_one_can_work_on_a_download() {
    let bytes = noise(6 * MB);
    let server = Server::start(
        Served::new(bytes.clone(), &[ETAG]),
        Habits {
            each: Some(MB as u64 / 2),
            ..Habits::default()
        },
    );
    let folder = TempDir::new().unwrap();
    let download = begun(&server, &folder, pace(2));
    download.until(|progress| progress.received > MB as u64);
    download.pause();
    let mut both = [unfinished(folder.path()), unfinished(folder.path())];
    let first = watched(both[0].remove(0).into(), Arc::new(NoCookies), pace(2));
    first.until(|progress| progress.received > 2 * MB as u64);
    let (told, ended) = std::sync::mpsc::channel();
    let second = resume(both[1].remove(0), Arc::new(NoCookies), move |progress| {
        if progress.state != State::Running {
            told.send(progress.state).unwrap();
        }
    });
    let reason = State::Failed("This download is already running.".to_string());
    assert_eq!(ended.recv_timeout(Duration::from_secs(30)).unwrap(), reason);
    second.cancel();
    assert_same(&first.done(), &bytes);
}

#[test]
fn a_whole_file_only_needs_its_name() {
    let bytes = noise(6 * MB);
    let server = Server::start(Served::new(bytes.clone(), &[ETAG]), Habits::default());
    let folder = TempDir::new().unwrap();
    let whole = |folder: &TempDir| {
        let mut side = Side::new(&request(&server), None, None);
        side.left.clear();
        Files::of(folder.path().join("setup.zip"))
            .save(&side)
            .unwrap();
    };
    whole(&folder);
    fs::write(folder.path().join("setup.zip.part"), &bytes).unwrap();
    assert_same(&resumed(&folder, pace(4)).done(), &bytes);
    assert_eq!(server.asked().len(), 0);

    // Feresa closed between giving the file its name and removing the side file.
    whole(&folder);
    assert_eq!(unfinished(folder.path()).len(), 0);
    assert_eq!(names(&folder), ["setup.zip"]);
}

#[test]
#[ignore = "takes about 40 seconds"]
fn faster_where_each_connection_is_limited() {
    let bytes = noise(64 * MB);
    let took = |pace: Pace| {
        let server = Server::start(
            Served::new(bytes.clone(), &[ETAG]),
            Habits {
                each: Some(2 * MB as u64),
                ..Habits::default()
            },
        );
        let folder = TempDir::new().unwrap();
        let started = Instant::now();
        let download = begun(&server, &folder, pace);
        download.end();
        let took = started.elapsed();
        assert_same(&download.done(), &bytes);
        took
    };
    let one = took(pace(1));
    let ours = took(Pace {
        mark: unscanned,
        ..Pace::default()
    });
    let times = one.as_secs_f64() / ours.as_secs_f64();
    println!("one connection {one:.1?}, Feresa {ours:.1?}: {times:.1} times faster");
    assert!(times >= 5.0);
}
