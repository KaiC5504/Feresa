mod server;

use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::{Condvar, OnceLock};
use std::time::Instant;

use tempfile::TempDir;

use self::server::{Asked, Habits, Served, Server};
use super::*;

const MB: usize = 1024 * 1024;
const ETAG: &str = "ETag: \"one\"";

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
    fn header(&self, _: &Url) -> Option<String> {
        None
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
fn unscanned(_: &Path, _: &str, _: &str) -> bool {
    true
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
        assert_eq!(paused.state, State::Paused);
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
        let download = begun(&server, &folder, pace(connections));
        assert_same(&download.done(), &bytes);
        assert_eq!(names(&folder), ["setup.zip"]);
        assert_eq!(server.site.peak.load(SeqCst), connections);
        let end = download.end();
        assert_eq!((end.received, end.total), (40 * MB as u64, 40 * MB as u64));
    }
}

#[test]
fn connections_are_added_only_while_speed_rises() {
    let sampled = Pace {
        most: 32,
        sample: Duration::from_millis(250),
        ..pace(8)
    };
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
    let climbing = begun(&rising, &folders[0], sampled.clone());
    let flat = begun(&level, &folders[1], sampled);

    // Before its parts are whole: one that closes is counted beside the one in its place.
    flat.until(|progress| progress.received > 40 * MB as u64);
    assert!(level.site.peak.load(SeqCst) <= 12);

    let started = Instant::now();
    while rising.site.peak.load(SeqCst) < 20 {
        assert!(started.elapsed() < Duration::from_secs(30));
        std::thread::sleep(Duration::from_millis(20));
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
        std::thread::sleep(Duration::from_millis(5));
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
        (&[ETAG], &longer, &["ETag: \"two\""], false),
        (&["ETag: W/\"weak\"", modified], &new, &[later], false),
        // Nothing tells the versions apart, so nothing received before a restart can be trusted.
        (&[], &new, &[], false),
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
            stall: Duration::from_millis(400),
            ..pace(2)
        };
        assert_same(&begun(&server, &folder, impatient).done(), &bytes);
        let mut places: Vec<_> = server.asked()[2..].iter().filter_map(Asked::from).collect();
        let asked = places.len();
        places.sort();
        places.dedup();
        assert_eq!(places.len(), asked, "one place was asked twice");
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
    assert_eq!(download.end().state, State::Paused);
    assert!(unfinished(folder.path())[0].received > MB as u64);
}

/// One cookie for each address, and what was asked for.
#[derive(Default)]
struct Jar {
    asked: Mutex<Vec<String>>,
}

impl Cookies for Jar {
    fn header(&self, url: &Url) -> Option<String> {
        lock(&self.asked).push(url.to_string());
        Some(format!("sign-in=for-{}", url.port()?))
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
            false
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
    assert_eq!(names(&folder), [""; 0]);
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
        side: Side::new(&request(&server), None),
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

#[test]
fn a_file_that_took_the_name_meanwhile_is_kept() {
    let bytes = noise(6 * MB);
    let server = Server::start(
        Served::new(bytes.clone(), &[ETAG]),
        Habits {
            each: Some(4 * MB as u64),
            ..Habits::default()
        },
    );
    let folder = TempDir::new().unwrap();
    let first = begun(&server, &folder, pace(2));
    first.until(|progress| progress.received > 0);
    let second = begun(&server, &folder, pace(2));
    fs::write(folder.path().join("setup.zip"), b"mine").unwrap();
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
    let started = Instant::now();
    while !names(&folder).is_empty() {
        assert!(started.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(10));
    }

    let paused = begun(&server, &folder, pace(2));
    paused.until(|progress| progress.received > 0);
    paused.pause();
    paused.fetch.cancel();
    assert_eq!(names(&folder), [""; 0]);

    let forgotten = begun(&server, &folder, pace(2));
    forgotten.until(|progress| progress.received > 0);
    forgotten.pause();
    unfinished(folder.path()).remove(0).remove();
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
            each: Some(MB as u64),
            ..Habits::default()
        },
    );
    let folder = TempDir::new().unwrap();
    let download = begun(&server, &folder, pace(2));
    download.until(|progress| progress.received > MB as u64);
    download.pause();
    let mut both = [unfinished(folder.path()), unfinished(folder.path())];
    let first = watched(both[0].remove(0).into(), Arc::new(NoCookies), pace(4));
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
        let mut side = Side::new(&request(&server), None);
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
