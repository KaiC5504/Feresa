//! Servers whose answers do not agree with each other, and files that others hold.

use super::*;

const MODIFIED: &str = "Last-Modified: Tue, 01 Dec 2026 10:00:00 GMT";

fn slow(rate: usize) -> Habits {
    Habits {
        each: Some(rate as u64),
        ..Habits::default()
    }
}

/// As a scanner does; 0 shares nothing, 1 lets others read.
fn hold(folder: &TempDir, share: u32) -> fs::File {
    let side = folder.path().join("setup.zip.part.json");
    // A save may be moving it in just now.
    files::patiently(files::PATIENCE, || {
        fs::OpenOptions::new()
            .read(true)
            .share_mode(share)
            .open(&side)
    })
    .unwrap()
}

#[test]
fn another_weak_etag_with_the_same_time_starts_over() {
    let old = noise(12 * MB);
    let new: Vec<u8> = old.iter().map(|byte| !byte).collect();
    let server = Server::start(Served::new(old, &["ETag: W/\"a\"", MODIFIED]), slow(4 * MB));
    let folder = TempDir::new().unwrap();
    let download = begun(&server, &folder, pace(4));
    download.until(|progress| progress.received > 3 * MB as u64);
    download.pause();
    *server.site.file.lock().unwrap() = Served::new(new.clone(), &["ETag: W/\"b\"", MODIFIED]);
    assert_same(&resumed(&folder, pace(4)).done(), &new);
}

#[test]
fn servers_that_name_the_same_file_differently_still_finish() {
    let bytes = noise(12 * MB);
    for servers in [
        vec![
            vec!["ETag: W/\"a\"", MODIFIED],
            vec!["ETag: W/\"b\"", MODIFIED],
        ],
        vec![
            vec!["ETag: \"a\""],
            vec!["ETag: \"b\""],
            vec!["ETag: \"c\""],
        ],
    ] {
        let server = Server::start(
            Served::new(bytes.clone(), &[]),
            Habits {
                servers,
                ..slow(16 * MB)
            },
        );
        let folder = TempDir::new().unwrap();
        assert_same(&begun(&server, &folder, pace(4)).done(), &bytes);
        assert_eq!(names(&folder), ["setup.zip"]);
    }
}

#[test]
fn a_server_that_ignores_some_ranges_still_finishes() {
    let bytes = noise(12 * MB);
    for every in [1, 2, 4] {
        let server = Server::start(Served::new(bytes.clone(), &[ETAG]), slow(8 * MB));
        let folder = TempDir::new().unwrap();
        let ready = probe(&request(&server), &NoCookies).unwrap();
        server.site.whole_every.store(every, SeqCst);
        let job = new_job(ready, &folder);
        assert_same(&watched(job, Arc::new(NoCookies), pace(4)).done(), &bytes);
    }
}

/// A server where no two connections name the same version, so that only one answer for the whole
/// file can finish the download.
fn never_agreeing(bytes: Vec<u8>, habits: Habits) -> Server {
    let servers = vec![
        vec!["ETag: \"a\""],
        vec!["ETag: \"b\""],
        vec!["ETag: \"c\""],
    ];
    Server::start(Served::new(bytes, &[]), Habits { servers, ..habits })
}

fn asked_for_the_whole(server: &Server) -> bool {
    times_asked_for_the_whole(server) > 0
}

fn times_asked_for_the_whole(server: &Server) -> usize {
    let asked = server.asked();
    asked
        .iter()
        .filter(|asked| !asked.headers.contains_key("range"))
        .count()
}

#[test]
fn one_answer_for_the_whole_file_is_paused_truthfully() {
    let bytes = noise(12 * MB);
    let server = never_agreeing(bytes.clone(), slow(4 * MB));
    let folder = TempDir::new().unwrap();
    let download = begun(&server, &folder, pace(1));
    soon(|| asked_for_the_whole(&server));
    feresa_testing::pause_blocking(
        Duration::from_millis(500),
        "nothing may be received in this time",
    );
    assert_eq!(download.pause().received, 0);
    assert_eq!(unfinished(folder.path())[0].received, 0);

    let new: Vec<u8> = bytes.iter().map(|byte| !byte).collect();
    *server.site.file.lock().unwrap() = Served::new(new.clone(), &[]);
    assert_same(&resumed(&folder, pace(1)).done(), &new);
}

#[test]
fn one_answer_that_is_cut_starts_from_the_first_byte() {
    let old = noise(12 * MB);
    let new: Vec<u8> = old.iter().map(|byte| !byte).collect();
    let server = never_agreeing(
        old,
        Habits {
            silent_after: Some(8 * MB),
            ..slow(8 * MB)
        },
    );
    let folder = TempDir::new().unwrap();
    let impatient = Pace {
        stall: Duration::from_millis(1500),
        ..pace(1)
    };
    let download = begun(&server, &folder, impatient);
    soon(|| asked_for_the_whole(&server));
    *server.site.file.lock().unwrap() = Served::new(new.clone(), &[]);
    assert_same(&download.done(), &new);
}

#[test]
fn a_server_that_always_cuts_the_one_answer_is_not_asked_for_ever() {
    let server = never_agreeing(
        noise(12 * MB),
        Habits {
            cut_after: Some(2 * MB),
            ..slow(16 * MB)
        },
    );
    let folder = TempDir::new().unwrap();
    // Long enough for the waits between two attempts to become as long as they get.
    let patient = Pace {
        lost: Duration::from_secs(30),
        ..pace(1)
    };
    let end = begun(&server, &folder, patient).end();
    let why = "The server breaks off every time, so it is paused.";
    let paused = State::Paused(Some(why.into()));
    assert_eq!((end.state, end.received), (paused, 0));
    // The one that got furthest, and five that got no further.
    assert_eq!(times_asked_for_the_whole(&server), 6);
}

#[test]
fn one_answer_that_is_cut_late_has_the_time_to_come_again() {
    let bytes = noise(12 * MB);
    let server = never_agreeing(
        bytes.clone(),
        Habits {
            silent_after: Some(11 * MB),
            ..slow(3 * MB)
        },
    );
    let folder = TempDir::new().unwrap();
    let impatient = Pace {
        stall: Duration::from_millis(500),
        lost: Duration::from_millis(2500),
        ..pace(1)
    };
    assert_same(&begun(&server, &folder, impatient).done(), &bytes);
    assert_eq!(times_asked_for_the_whole(&server), 2);
}

const PAGE: [&str; 2] = ["ETag: \"page\"", "Content-Type: text/html; charset=utf-8"];

#[test]
fn a_page_in_place_of_the_file_is_not_the_file() {
    let bytes = noise(12 * MB);
    for sends_parts in [false, true] {
        let file = Served::new(bytes.clone(), &[ETAG, ZIP]);
        let server = Server::start(file.clone(), slow(4 * MB));
        let folder = TempDir::new().unwrap();
        let download = begun(&server, &folder, pace(2));
        download.until(|progress| progress.received > MB as u64);
        let received = download.pause().received;
        *server.site.file.lock().unwrap() = Served::new(noise(3000), &PAGE);
        let whole_every = if sends_parts { 0 } else { 1 };
        server.site.whole_every.store(whole_every, SeqCst);
        let end = resumed(&folder, pace(2)).end();
        assert!(matches!(end.state, State::Failed(_)), "{end:?}");
        assert_eq!(names(&folder), ["setup.zip.part", "setup.zip.part.json"]);
        if sends_parts {
            assert_eq!(end.received, received);
            // Signed in again.
            *server.site.file.lock().unwrap() = file;
            let sent = server.site.sent.load(SeqCst);
            assert_same(&resumed(&folder, pace(2)).done(), &bytes);
            let again = server.site.sent.load(SeqCst) - sent;
            assert!(again < bytes.len() as u64, "sent {again} bytes");
        }
    }
}

#[test]
fn a_page_in_place_of_the_one_answer_is_not_the_file() {
    let server = never_agreeing(noise(12 * MB), slow(4 * MB));
    server.site.file.lock().unwrap().version = vec![ZIP.to_string()];
    let folder = TempDir::new().unwrap();
    let download = begun(&server, &folder, pace(1));
    soon(|| asked_for_the_whole(&server));
    download.pause();
    *server.site.file.lock().unwrap() = Served::new(noise(3000), &PAGE[1..]);
    let end = resumed(&folder, pace(1)).end();
    assert!(matches!(end.state, State::Failed(_)), "{end:?}");
    assert_eq!(names(&folder), ["setup.zip.part", "setup.zip.part.json"]);
}

#[test]
fn a_side_file_nobody_can_read_is_not_a_missing_one() {
    let bytes = noise(6 * MB);
    let server = Server::start(Served::new(bytes.clone(), &[ETAG]), slow(2 * MB));
    let folder = TempDir::new().unwrap();
    let download = begun(&server, &folder, pace(2));
    download.until(|progress| progress.received > MB as u64);
    download.pause();
    let left = || unfinished(folder.path()).remove(0);
    let (first, second) = (left(), left());

    let held = hold(&folder, 0);
    let unread = watched(first.into(), Arc::new(NoCookies), pace(2));
    let reason = State::Failed("The download's files could not be read.".to_string());
    assert_eq!(unread.end().state, reason);

    let again = watched(second.into(), Arc::new(NoCookies), pace(2));
    feresa_testing::pause_blocking(Duration::from_millis(300), "the file is held for a while");
    drop(held);
    again.until(|progress| progress.received > 2 * MB as u64);
    again.pause();
    unread.fetch.cancel();
    emptied(&folder);
}

#[test]
fn a_held_side_file_does_not_hold_up_pause_or_cancel() {
    let server = Server::start(Served::new(noise(12 * MB), &[ETAG]), slow(MB / 2));
    let often = Pace {
        save: Duration::from_millis(100),
        ..pace(2)
    };
    let folder = TempDir::new().unwrap();
    let download = begun(&server, &folder, often.clone());
    let side = folder.path().join("setup.zip.part.json");
    soon(|| {
        let saved = fs::read(&side).ok();
        let saved = saved.and_then(|text| serde_json::from_slice::<Side>(&text).ok());
        saved.is_some_and(|side| side.received() > 0)
    });
    let held = hold(&folder, 1);
    feresa_testing::pause_blocking(
        Duration::from_millis(500),
        "the download meets the held file",
    );
    let asked = Instant::now();
    let paused = download.pause();
    // Two seconds for whoever holds it, and the rest for a busy disk.
    assert!(asked.elapsed() < Duration::from_secs(8));
    drop(held);
    // What it says is what the last side file says that could be written.
    let known = unfinished(folder.path())[0].received;
    assert!(known > 0);
    assert_eq!(paused.received, known);

    let folder = TempDir::new().unwrap();
    let download = begun(&server, &folder, often);
    download.until(|progress| progress.received > 0);
    let held = hold(&folder, 1);
    feresa_testing::pause_blocking(
        Duration::from_millis(500),
        "the download meets the held file",
    );
    let asked = Instant::now();
    download.fetch.cancel();
    soon(|| !folder.path().join("setup.zip.part").exists());
    assert!(asked.elapsed() < Duration::from_secs(3));
    drop(held);
    emptied(&folder);
    feresa_testing::pause_blocking(
        Duration::from_millis(500),
        "the files may not come back in this time",
    );
    emptied(&folder);
}

#[test]
fn a_wait_longer_than_the_patience_left_is_not_cut_short() {
    let server = Server::start(
        Served::new(noise(6 * MB), &["ETag: W/\"weak\""]),
        slow(2 * MB),
    );
    let folder = TempDir::new().unwrap();
    let download = begun(&server, &folder, pace(1));
    download.until(|progress| progress.received > 0);
    download.pause();
    *server.site.retry_after.lock().unwrap() = "60".to_string();
    server.site.status.store(503, SeqCst);
    let asked = Instant::now();
    let impatient = Pace {
        lost: Duration::from_secs(4),
        ..pace(1)
    };
    let end = resumed(&folder, impatient).end();
    assert!(matches!(end.state, State::Paused(Some(_))));
    assert_eq!(server.site.refused.load(SeqCst), 1);
    assert!(asked.elapsed() < Duration::from_secs(3));
}
