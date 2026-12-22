use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::*;

#[derive(Clone, Default)]
struct Heard {
    said: Rc<RefCell<Vec<&'static str>>>,
    finished: Rc<Cell<bool>>,
    received: Rc<Cell<u64>>,
}

struct Own(Heard);
struct Ours(Heard);

impl Heard {
    fn hear(&self, what: &'static str) {
        self.said.borrow_mut().push(what);
    }

    fn take(&self) -> Vec<&'static str> {
        std::mem::take(&mut *self.said.borrow_mut())
    }
}

impl Browsers for Own {
    fn pause(&self) {
        self.0.hear("browser's paused");
    }

    fn resume(&self) {
        self.0.hear("browser's resumed");
    }

    fn cancel(&self) {
        self.0.hear("browser's cancelled");
    }

    fn received(&self) -> u64 {
        self.0.received.get()
    }

    fn has_finished(&self) -> bool {
        self.0.finished.get()
    }
}

impl Fast for Ours {
    fn pause(&self) {
        self.0.hear("fast paused");
    }

    fn cancel(&self) {
        self.0.hear("fast cancelled");
    }
}

const SIZE: u64 = 8_000_000;

fn from_page(host: &str) -> Start {
    Start {
        page: host.into(),
        host: host.into(),
        url: "https://a.com/a.zip".into(),
        addresses: vec![Url::parse("https://a.com/a.zip").unwrap()],
        from: Some("https://a.com".into()),
        total: Some(SIZE),
    }
}

/// A download that WebView2 has, as `a.zip`.
fn begun() -> (Downloads, Heard) {
    let (mut downloads, heard) = (Downloads::default(), Heard::default());
    assert!(downloads.start("d", from_page("p")));
    downloads.begin("d", target(), work(), Box::new(Own(heard.clone())));
    (downloads, heard)
}

/// The same with the fast one started beside it.
fn on_trial() -> (Downloads, Heard) {
    let (mut downloads, heard) = begun();
    downloads.browser_progress("d", 3_000_000);
    assert_eq!(downloads.wants_fast("d", 1), Some(target()));
    downloads.try_fast("d", 1, Box::new(Ours(heard.clone())));
    downloads.take_next();
    (downloads, heard)
}

/// The same with the fast one in charge.
fn taken_over() -> (Downloads, Heard) {
    let (mut downloads, heard) = on_trial();
    downloads.fast_report("d", 1, at(1_000_000, State::Running));
    downloads.take_next();
    heard.take();
    (downloads, heard)
}

fn target() -> PathBuf {
    r"C:\down\a.zip".into()
}

fn work() -> PathBuf {
    r"C:\down\.feresa-downloads\1-0".into()
}

fn at(received: u64, state: State) -> Progress {
    Progress {
        received,
        total: SIZE,
        bytes_per_second: 7,
        state,
    }
}

fn told(downloads: &mut Downloads) -> Vec<Download> {
    let next = downloads.take_next().into_iter();
    next.filter_map(|next| match next {
        Next::Tell(download) => Some(download),
        _ => None,
    })
    .collect()
}

fn states(downloads: &mut Downloads) -> Vec<Shown> {
    told(downloads).iter().map(|it| it.state).collect()
}

#[test]
fn a_download_the_probe_refuses_stays_with_webview2() {
    let (mut downloads, heard) = begun();
    let next = downloads.take_next();
    let probe = Next::Probe {
        id: "d".into(),
        run: 1,
    };
    assert_eq!(next.iter().filter(|it| **it == probe).count(), 1);
    // The server said no, so nothing is started.
    downloads.browser_progress("d", SIZE);
    downloads.browser_state("d", BrowserState::Finished);
    let next = downloads.take_next();
    let moves = Next::Move {
        id: "d".into(),
        work: work(),
        path: target(),
    };
    assert_eq!(next.last(), Some(&moves));
    downloads.moved("d", Ok(target()));
    assert_eq!(states(&mut downloads), [Shown::Done]);
    assert_eq!(heard.take(), [""; 0]);
}

#[test]
fn taking_over_shows_one_download_not_two() {
    let (mut downloads, heard) = on_trial();
    downloads.fast_report("d", 1, at(0, State::Running));
    assert_eq!(heard.take(), [""; 0], "it has shown nothing yet");
    downloads.fast_report("d", 1, at(1_000_000, State::Running));
    assert_eq!(heard.take(), ["browser's cancelled"]);
    // WebView2 still says how its own ended.
    downloads.browser_state("d", BrowserState::Failed("cancelled".into()));
    downloads.browser_progress("d", 5);
    downloads.fast_report("d", 1, at(5_000_000, State::Running));
    downloads.fast_report("d", 1, at(SIZE, State::Done(target())));
    let next = downloads.take_next();
    assert!(next.contains(&Next::Clear(work())));
    let told: Vec<&Download> = next
        .iter()
        .filter_map(|next| match next {
            Next::Tell(download) => Some(download),
            _ => None,
        })
        .collect();
    assert!(told.iter().all(|it| it.id == "d"));
    let received: Vec<u64> = told.iter().map(|it| it.received).collect();
    assert_eq!(
        received,
        [3_000_000, 3_000_000, 5_000_000, SIZE],
        "never a step back"
    );
    assert_eq!(told.last().unwrap().state, Shown::Done);
    assert_eq!(downloads.unfinished(), []);
}

#[test]
fn only_webview2s_own_download_ends_when_it_is_cancelled_there() {
    let (mut downloads, heard) = taken_over();
    downloads.browser_state("d", BrowserState::Cancelled);
    assert_eq!(heard.take(), [""; 0]);
    assert_eq!(downloads.state("d"), Some(Shown::Running));

    let (mut downloads, _) = begun();
    downloads.browser_state("d", BrowserState::Cancelled);
    assert_eq!(downloads.state("d"), Some(Shown::Cancelled));
}

#[test]
fn whichever_finishes_first_leaves_one_file() {
    let (mut downloads, heard) = on_trial();
    heard.finished.set(true);
    downloads.fast_report("d", 1, at(1_000_000, State::Running));
    assert_eq!(
        heard.take(),
        ["fast cancelled"],
        "WebView2's is whole already"
    );
    downloads.browser_state("d", BrowserState::Finished);
    downloads.moved("d", Ok(target()));
    downloads.take_next();
    let second = PathBuf::from(r"C:\down\a (1).zip");
    downloads.fast_report("d", 1, at(SIZE, State::Done(second.clone())));
    assert_eq!(downloads.take_next(), [Next::Remove(second)]);
}

#[test]
fn one_that_is_more_than_half_done_is_not_started_over() {
    let (mut downloads, heard) = on_trial();
    heard.received.set(SIZE / 2 + 1);
    downloads.fast_report("d", 1, at(1_000_000, State::Running));
    assert_eq!(heard.take(), ["fast cancelled"]);
    assert!(!downloads.unfinished()[0].resumes);
}

#[test]
fn one_on_trial_that_gives_up_changes_nothing() {
    for state in [State::Paused, State::Failed("no".into())] {
        let (mut downloads, heard) = on_trial();
        downloads.fast_report("d", 1, at(0, state));
        assert_eq!(heard.take(), ["fast cancelled"]);
        assert_eq!(states(&mut downloads), []);
        assert!(!downloads.unfinished()[0].resumes);
    }
}

#[test]
fn a_browser_that_dies_ends_its_downloads_and_leaves_the_fast_ones() {
    let (mut downloads, _) = begun();
    downloads.take_next();
    downloads.browser_died();
    assert_eq!(states(&mut downloads), [Shown::Failed]);

    let mut downloads = Downloads::default();
    downloads.start("d", from_page("p"));
    downloads.browser_died();
    assert_eq!(
        (downloads.take_next(), downloads.state("d")),
        (vec![], None)
    );

    let (mut downloads, _) = on_trial();
    downloads.browser_died();
    assert_eq!(states(&mut downloads), [Shown::Running]);
    assert!(downloads.unfinished()[0].resumes, "the one on trial has it");

    let (mut downloads, _) = taken_over();
    downloads.browser_died();
    assert_eq!(states(&mut downloads), []);
}

#[test]
fn after_a_cancel_only_a_finished_file_is_told() {
    let (mut downloads, heard) = taken_over();
    downloads.cancel("d");
    assert_eq!(heard.take(), ["fast cancelled"]);
    assert_eq!(states(&mut downloads), [Shown::Cancelled]);
    downloads.fast_report("d", 1, at(5, State::Paused));
    downloads.fast_report("d", 1, at(5, State::Failed("no".into())));
    assert_eq!(downloads.take_next(), []);
    downloads.fast_report("d", 1, at(SIZE, State::Done(target())));
    assert_eq!(states(&mut downloads), [Shown::Done]);
}

#[test]
fn a_pause_while_the_server_is_asked_keeps_it_with_webview2_until_it_goes_on() {
    let (mut downloads, heard) = begun();
    downloads.pause("d");
    downloads.browser_state("d", BrowserState::Paused);
    let paused = downloads.unfinished();
    assert_eq!((paused[0].state, paused[0].resumes), (Shown::Paused, false));
    assert!(downloads.holds("p"), "a restart would lose it");
    downloads.try_fast("d", 1, Box::new(Ours(heard.clone())));
    assert_eq!(heard.take(), ["browser's paused", "fast cancelled"]);
    downloads.take_next();
    downloads.resume("d");
    downloads.browser_state("d", BrowserState::Running);
    let next = downloads.take_next();
    assert!(matches!(next.last(), Some(Next::Probe { run: 3, .. })));
}

#[test]
fn a_paused_fast_one_goes_on_once_however_often_it_is_asked() {
    let (mut downloads, heard) = taken_over();
    downloads.pause("d");
    downloads.fast_report("d", 1, at(2_000_000, State::Paused));
    assert_eq!(states(&mut downloads), [Shown::Paused]);
    assert!(!downloads.holds("p") && downloads.is_at_rest());
    downloads.resume("d");
    downloads.resume("d");
    let next = downloads.take_next();
    let ups = next.iter().filter(|it| matches!(it, Next::TakeUp(_)));
    assert_eq!(ups.count(), 1);
    assert_eq!(downloads.takes_up("d"), Some(2));
    downloads.took_up("d", target(), Box::new(Ours(heard)));
    downloads.fast_report("d", 1, at(5, State::Paused));
    assert_eq!(downloads.take_next(), [], "from before the pause");
    downloads.fast_report("d", 2, at(SIZE, State::Done(target())));
    assert_eq!(states(&mut downloads), [Shown::Done]);
}

#[test]
fn one_cancelled_while_it_is_taken_up_is_not_started_again() {
    let (mut downloads, _) = taken_over();
    downloads.pause("d");
    downloads.fast_report("d", 1, at(2_000_000, State::Paused));
    downloads.resume("d");
    downloads.take_next();
    downloads.cancel("d");
    let next = downloads.take_next();
    assert!(next.contains(&Next::RemoveLeft(target())));
    assert_eq!(downloads.takes_up("d"), None);
}

#[test]
fn a_failure_with_its_files_kept_waits_for_another_try() {
    for (is_left, state) in [(true, Shown::Paused), (false, Shown::Failed)] {
        let (mut downloads, _) = taken_over();
        downloads.fast_report("d", 1, at(5, State::Failed("The server said no.".into())));
        let look = Next::LookAtLeft {
            id: "d".into(),
            why: "The server said no.".into(),
        };
        assert_eq!(downloads.take_next(), [look]);
        downloads.looked_at_left("d", is_left, "The server said no.");
        let next = downloads.take_next();
        assert!(next.contains(&Next::Say("a.zip: The server said no.".into())));
        assert_eq!(downloads.state("d"), Some(state));
    }
}

#[test]
fn a_file_that_starts_over_shows_it() {
    let (mut downloads, _) = taken_over();
    let mut received = |bytes| {
        downloads.fast_report("d", 1, at(bytes, State::Running));
        told(&mut downloads)[0].received
    };
    assert_eq!(received(2_000_000), 3_000_000);
    assert_eq!(received(0), 0);
    assert_eq!(received(1_000_000), 1_000_000);
}

#[test]
fn a_page_cannot_flood_the_folder() {
    let mut downloads = Downloads::default();
    let mut start = |id: String, host: &str| downloads.start(&id, from_page(host));
    assert!((0..MOST_AT_ONCE).all(|n| start(format!("a{n}"), "p")));
    assert!(!start("more".into(), "p"));
    assert!(start("other".into(), "q"));
    let mut downloads = Downloads::default();
    for n in 0..MOST_A_MINUTE {
        assert!(downloads.start(&n.to_string(), from_page("p")));
        downloads.could_not_begin(&n.to_string(), target(), "no");
    }
    assert!(!downloads.start("more", from_page("p")));
}

#[test]
fn progress_is_told_a_few_times_a_second() {
    let (mut downloads, _) = begun();
    downloads.take_next();
    for received in 1..1000 {
        downloads.browser_progress("d", received);
    }
    assert!(told(&mut downloads).len() <= 1);
}

#[test]
fn what_an_earlier_feresa_left_keeps_its_id_and_shows_once() {
    let mut downloads = Downloads::default();
    let known = [Known {
        id: "old".into(),
        page: "gone".into(),
        path: target(),
        from: None,
        finished: false,
        at: 0,
    }];
    let found = || {
        let one = |path: &str| Found {
            path: path.into(),
            url: "https://a.com/a.zip".into(),
            received: 5,
            total: 10,
        };
        vec![one(r"C:\Down\A.zip"), one(r"C:\down\b.zip")]
    };
    let new = downloads.found(found(), &known);
    assert_eq!((new[0].id.as_str(), new[0].page.as_str()), ("old", "gone"));
    assert_eq!((new[1].page.as_str(), new[1].resumes), ("", true));
    assert_eq!(downloads.found(found(), &known), []);
    assert_eq!(downloads.unfinished().len(), 2);
    assert!(!downloads.needs_browser());
}

#[test]
fn what_a_download_lacks_is_left_out_and_never_null() {
    let entry = Entry::new("u".into(), "p".into(), Engine::Over, Shown::Failed);
    assert_eq!(
        serde_json::to_value(entry.shown("d", Some(5))).unwrap(),
        serde_json::json!({
            "id": "d", "page": "", "url": "u", "path": "p", "received": 0, "state": "failed",
        })
    );
    let entry = Entry::new("u".into(), "p".into(), Engine::Left, Shown::Running);
    let shown = serde_json::to_value(entry.shown("d", Some(5))).unwrap();
    assert_eq!(
        (&shown["speed"], &shown["resumes"]),
        (&5.into(), &true.into())
    );
}

#[test]
fn one_without_an_address_to_ask_again_or_a_size_is_not_probed() {
    for start in [
        Start {
            addresses: Vec::new(),
            ..from_page("p")
        },
        Start {
            total: None,
            ..from_page("p")
        },
    ] {
        let mut downloads = Downloads::default();
        downloads.start("d", start);
        downloads.begin("d", target(), work(), Box::new(Own(Heard::default())));
        assert!(matches!(downloads.take_next()[..], [Next::Tell(_)]));
    }
}

#[test]
fn a_program_windows_does_not_know_is_asked_about_on_its_page() {
    let (mut downloads, heard) = begun();
    downloads.take_next();
    let mut look = |waited: Duration, front: Option<&str>, is_open: bool| {
        for entry in downloads.all.values_mut() {
            if let Some(since) = &mut entry.whole_since {
                *since = Instant::now().checked_sub(waited).unwrap();
            }
        }
        downloads.look_for_held(front, |_| is_open);
        downloads.take_next()
    };
    let asks = [Next::AskAboutHeld("p".into())];
    assert_eq!(look(HELD_AFTER, Some("p"), true), [], "not whole yet");
    heard.received.set(SIZE);
    assert_eq!(look(HELD_AFTER, Some("p"), true), [], "just whole");
    let first = look(HELD_AFTER, Some("p"), true);
    assert!(matches!(first[0], Next::Say(_)));
    assert_eq!(first[1..], asks);
    assert_eq!(look(HELD_AFTER, Some("p"), true), []);
    assert_eq!(look(HELD_AFTER, Some("q"), true), []);
    assert_eq!(look(HELD_AFTER, Some("p"), true), asks, "back at the page");
    assert_eq!(look(HELD_AFTER, None, false), []);
    let last = look(LOST_AFTER, None, false);
    assert!(
        matches!(&last[..], [Next::Clear(_), Next::Forget(_), Next::Tell(it), Next::Say(_)]
        if it.state == Shown::Failed)
    );
}
