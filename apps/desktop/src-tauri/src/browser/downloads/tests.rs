use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::*;

#[derive(Clone)]
pub struct Heard {
    said: Rc<RefCell<Vec<&'static str>>>,
    pub finished: Rc<Cell<bool>>,
    pub received: Rc<Cell<u64>>,
    pub total: Rc<Cell<Option<u64>>>,
    can_resume: Rc<Cell<bool>>,
    refused: Rc<Cell<bool>>,
    fast_target: Rc<RefCell<PathBuf>>,
}

impl Default for Heard {
    fn default() -> Self {
        Heard {
            said: Rc::default(),
            finished: Rc::default(),
            received: Rc::default(),
            total: Rc::new(Cell::new(Some(SIZE))),
            can_resume: Rc::new(Cell::new(true)),
            refused: Rc::default(),
            fast_target: Rc::new(RefCell::new(target())),
        }
    }
}

struct Own(Heard);
struct Ours(Heard);

impl Heard {
    fn hear(&self, what: &'static str) {
        self.said.borrow_mut().push(what);
    }

    pub fn take(&self) -> Vec<&'static str> {
        std::mem::take(&mut *self.said.borrow_mut())
    }
}

impl Browsers for Own {
    fn pause(&self) {
        self.0.hear("browser's paused");
    }

    fn resume(&self) -> bool {
        self.0.hear("browser's resumed");
        self.0.can_resume.get()
    }

    fn cancel(&self) {
        self.0.hear("browser's cancelled");
    }

    fn received(&self) -> u64 {
        self.0.received.get()
    }

    fn total(&self) -> Option<u64> {
        self.0.total.get()
    }

    fn has_finished(&self) -> bool {
        self.0.finished.get()
    }

    fn refusal(&self) -> Option<String> {
        self.0.refused.get().then(|| BLOCKED.into())
    }
}

impl Fast for Ours {
    fn pause(&self) {
        self.0.hear("fast paused");
    }

    fn cancel(&self) {
        self.0.hear("fast cancelled");
    }

    fn target(&self) -> PathBuf {
        self.0.fast_target.borrow().clone()
    }
}

pub const SIZE: u64 = 8_000_000;
const BLOCKED: &str = "Windows blocked it as unsafe.";

fn from_page(host: &str) -> Start {
    Start {
        page: host.into(),
        host: host.into(),
        url: "https://a.com/a.zip".into(),
        addresses: vec![Url::parse("https://a.com/a.zip").unwrap()],
        from: Some("https://a.com/list?of=files".into()),
        is_top: true,
        total: Some(SIZE),
    }
}

/// A download that WebView2 has, as `a.zip`.
pub fn begun() -> (Downloads, Heard) {
    let (mut downloads, heard) = (Downloads::default(), Heard::default());
    assert!(downloads.start("d", from_page("p")));
    downloads.begin("d", target(), work(), Box::new(Own(heard.clone())));
    (downloads, heard)
}

#[test]
fn the_interface_gets_an_address_without_the_name_and_password_in_it() {
    for (address, told) in [
        ("https://name:pw@a.com/a.zip", "https://a.com/a.zip"),
        ("https://name:pw@xn--a.example/a.zip", "about:blank"),
    ] {
        let mut downloads = Downloads::default();
        let mut start = from_page("p");
        start.url = address.into();
        downloads.start("d", start);
        downloads.begin("d", target(), work(), Box::new(Own(Heard::default())));
        assert_eq!(downloads.unfinished()[0].url, told);
    }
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
    has_tried_for(&mut downloads, 1);
    downloads.fast_report("d", 1, at(1_000_000, State::Running));
    downloads.take_next();
    heard.take();
    (downloads, heard)
}

fn has_tried_for(downloads: &mut Downloads, seconds: u64) {
    if let Engine::Browser(_, Some(trial)) = &mut downloads.all.get_mut("d").unwrap().engine {
        trial.has_run(Duration::from_secs(seconds));
    }
}

fn failed(cause: Cause) -> BrowserState {
    BrowserState::Failed(cause, BLOCKED.into())
}

fn interrupted(cause: Cause) -> BrowserState {
    BrowserState::Interrupted(cause, "It stopped.".into())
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
        refused: false,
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
        again: false,
    };
    assert_eq!(next.last(), Some(&moves));
    downloads.moved("d", Ok(target()));
    assert_eq!(states(&mut downloads), [Shown::Done]);
    assert_eq!(heard.take(), [""; 0]);
}

#[test]
fn taking_over_shows_one_download_not_two() {
    let (mut downloads, heard) = on_trial();
    downloads.fast_report("d", 1, at(500_000, State::Running));
    assert_eq!(heard.take(), [""; 0], "it is not clear yet");
    has_tried_for(&mut downloads, 1);
    downloads.fast_report("d", 1, at(1_000_000, State::Running));
    assert_eq!(heard.take(), ["browser's cancelled"]);
    // WebView2 still says how its own ended.
    downloads.browser_state("d", failed(Cause::Connection));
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
    heard.received.set(SIZE);
    downloads.browser_state("d", BrowserState::Finished);
    assert_eq!(heard.take(), ["fast cancelled"]);
    downloads.moved("d", Ok(target()));
    downloads.take_next();
    let second = PathBuf::from(r"C:\down\a (1).zip");
    downloads.fast_report("d", 1, at(SIZE, State::Done(second.clone())));
    assert_eq!(downloads.take_next(), [Next::Remove(second)]);
}

#[test]
fn a_fast_one_that_is_not_faster_or_is_turned_away_leaves_and_is_not_tried_again() {
    for (seconds, refused) in [(6, false), (0, true)] {
        let (mut downloads, heard) = on_trial();
        *heard.fast_target.borrow_mut() = r"C:\down\a (1).zip".into();
        has_tried_for(&mut downloads, seconds);
        heard.received.set(SIZE / 2);
        let progress = at(1_000_000, State::Running);
        downloads.fast_report(
            "d",
            1,
            Progress {
                refused,
                ..progress
            },
        );
        assert_eq!(heard.take(), ["fast cancelled"]);
        let gone = Next::AwaitGone(r"C:\down\a (1).zip".into());
        assert_eq!(downloads.take_next(), [gone]);
        assert!(!downloads.unfinished()[0].resumes);
        downloads.browser_state("d", BrowserState::Paused);
        downloads.browser_state("d", BrowserState::Running);
        let next = downloads.take_next();
        assert!(!next.iter().any(|it| matches!(it, Next::Probe { .. })));
    }
}

#[test]
fn a_fast_one_with_another_number_is_found_again_after_a_pause() {
    let (mut downloads, heard) = on_trial();
    let other = PathBuf::from(r"C:\down\a (1).zip");
    *heard.fast_target.borrow_mut() = other.clone();
    has_tried_for(&mut downloads, 1);
    downloads.fast_report("d", 1, at(1_000_000, State::Running));
    assert_eq!(downloads.path("d"), Some(other.clone()));
    let next = downloads.take_next();
    let kept = next.iter().find_map(|next| match next {
        Next::Record(Change::Keep(known)) => Some(known),
        _ => None,
    });
    let kept = kept.unwrap();
    assert_eq!((&kept.path, kept.is_top), (&other, true));
    assert_eq!(kept.from.as_deref(), Some("https://a.com"));
}

#[test]
fn one_that_takes_over_before_it_has_its_name_tells_it_later() {
    let (mut downloads, heard) = on_trial();
    downloads.browser_state("d", interrupted(Cause::Connection));
    let other = PathBuf::from(r"C:\down\a (1).zip");
    *heard.fast_target.borrow_mut() = other.clone();
    downloads.fast_report("d", 1, at(5, State::Running));
    assert_eq!(downloads.path("d"), Some(other));
}

/// The download as the owner sees it, and what is said, after `next`.
fn refused(downloads: &mut Downloads) -> Vec<Next> {
    let next = downloads.take_next();
    assert_eq!(downloads.state("d"), Some(Shown::Failed));
    let says = Next::Say(format!("a.zip: {BLOCKED}"));
    assert_eq!(next.last(), Some(&says));
    let left = |it: &Next| matches!(it, Next::Tell(it) if it.state == Shown::Done);
    assert!(!next.iter().any(left));
    next
}

#[test]
fn what_windows_refuses_is_not_fetched_by_the_other() {
    let (mut downloads, heard) = on_trial();
    downloads.browser_state("d", failed(Cause::Refusal));
    assert!(heard.take().contains(&"fast cancelled"));
    let next = refused(&mut downloads);
    assert!(next.contains(&Next::AwaitGone(target())) && next.contains(&Next::Clear(work())));
    downloads.fast_report("d", 1, at(SIZE, State::Done(target())));
    assert_eq!(downloads.take_next(), [Next::Remove(target())]);
    assert_eq!(downloads.state("d"), Some(Shown::Failed));
}

#[test]
fn a_refusal_counts_before_it_is_told() {
    let done = || at(SIZE, State::Done(target()));
    let ahead = || at(SIZE / 2, State::Running);
    for report in [done, ahead] {
        let (mut downloads, heard) = on_trial();
        has_tried_for(&mut downloads, 1);
        heard.refused.set(true);
        downloads.fast_report("d", 1, report());
        let next = refused(&mut downloads);
        let is_done = report().state != State::Running;
        assert_eq!(next.contains(&Next::Remove(target())), is_done);
        downloads.browser_state("d", failed(Cause::Refusal));
        assert_eq!(downloads.take_next(), [], "said once");
    }
}

#[test]
fn a_refusal_that_is_told_after_the_other_took_over_still_counts() {
    let (mut downloads, heard) = taken_over();
    downloads.browser_state("d", failed(Cause::Refusal));
    assert_eq!(heard.take(), ["fast cancelled"]);
    assert!(refused(&mut downloads).contains(&Next::AwaitGone(target())));

    let (mut downloads, _) = taken_over();
    downloads.fast_report("d", 1, at(SIZE, State::Done(target())));
    downloads.take_next();
    downloads.browser_state("d", failed(Cause::Refusal));
    assert!(refused(&mut downloads).contains(&Next::Remove(target())));

    let (mut downloads, _) = taken_over();
    downloads.fast_report("d", 1, at(5, State::Paused(None)));
    downloads.take_next();
    downloads.browser_state("d", failed(Cause::Refusal));
    let next = refused(&mut downloads);
    assert!(next.contains(&Next::AwaitGone(target())));
}

#[test]
fn only_a_lost_connection_is_taken_over() {
    for state in [failed, interrupted] {
        let (mut downloads, heard) = on_trial();
        downloads.browser_state("d", state(Cause::Connection));
        assert_eq!(heard.take(), ["browser's cancelled"]);
        assert_eq!(downloads.state("d"), Some(Shown::Running));

        let (mut downloads, heard) = on_trial();
        downloads.browser_state("d", state(Cause::File));
        assert_eq!(heard.take(), ["fast cancelled"]);
        assert_ne!(downloads.state("d"), Some(Shown::Running));
    }
}

#[test]
fn one_that_has_every_byte_is_webview2s_alone() {
    let whole = || {
        let (downloads, heard) = on_trial();
        heard.received.set(SIZE);
        (downloads, heard)
    };
    for state in [State::Done(target()), State::Running] {
        let (mut downloads, heard) = whole();
        let is_done = state != State::Running;
        downloads.fast_report("d", 1, at(SIZE - 1, state));
        assert_eq!(heard.take(), ["fast cancelled"]);
        let next = downloads.take_next();
        assert_eq!(next.contains(&Next::Remove(target())), is_done);
        assert!(!downloads.unfinished()[0].resumes);
    }
    let (mut downloads, heard) = whole();
    downloads.browser_progress("d", SIZE);
    assert_eq!(heard.take(), ["fast cancelled"]);
    let (mut downloads, heard) = whole();
    downloads.look_for_held(None, |_| true);
    assert_eq!(
        heard.take(),
        ["fast cancelled"],
        "its last bytes were not told"
    );
    let (mut downloads, heard) = whole();
    downloads.browser_died();
    assert_eq!(heard.take(), ["fast cancelled"]);
    let (mut downloads, heard) = begun();
    heard.received.set(SIZE);
    downloads.try_fast("d", 1, Box::new(Ours(heard.clone())));
    assert_eq!(heard.take(), ["fast cancelled"]);
}

#[test]
fn a_pause_in_webview2s_own_window_ends_the_trial() {
    let (mut downloads, heard) = on_trial();
    downloads.browser_state("d", BrowserState::Paused);
    assert_eq!(heard.take(), ["fast cancelled"]);
    has_tried_for(&mut downloads, 1);
    downloads.fast_report("d", 1, at(SIZE / 2, State::Running));
    assert_eq!(downloads.state("d"), Some(Shown::Paused));
}

#[test]
fn a_pause_nobody_asked_for_says_why() {
    let (mut downloads, _) = taken_over();
    downloads.fast_report("d", 1, at(5, State::Paused(Some("Too busy.".into()))));
    let next = downloads.take_next();
    assert_eq!(next.last(), Some(&Next::Say("a.zip: Too busy.".into())));
    assert_eq!(downloads.state("d"), Some(Shown::Paused));
}

#[test]
fn a_whole_file_somebody_holds_is_moved_later_and_never_given_up() {
    let (mut downloads, _) = begun();
    downloads.browser_state("d", BrowserState::Finished);
    downloads.take_next();
    let not_moved = |is_held| {
        Err(NotMoved {
            why: "Try later.".into(),
            is_held,
        })
    };
    assert!(!downloads.is_at_rest());
    downloads.moved("d", not_moved(true));
    let next = downloads.take_next();
    assert!(matches!(
        &next[..],
        [Next::Record(Change::Keep(it)), Next::Say(_), Next::Move { again: true, .. }] if it.goes_on
    ));
    assert!(downloads.is_at_rest(), "the next start can do it");
    downloads.moved("d", not_moved(true));
    assert!(matches!(
        downloads.take_next()[..],
        [Next::Move { again: true, .. }]
    ));
    assert!(downloads.cancel("d").is_err());
    downloads.moved("d", not_moved(false));
    let next = downloads.take_next();
    let [
        Next::Record(Change::Keep(kept)),
        Next::Tell(it),
        Next::Say(_),
    ] = &next[..]
    else {
        panic!("{next:?}");
    };
    assert_eq!((kept.goes_on, it.state), (true, Shown::Failed));
}

#[test]
fn a_download_that_cannot_go_on_says_so() {
    let (mut downloads, heard) = begun();
    downloads.browser_state("d", BrowserState::Paused);
    heard.can_resume.set(false);
    assert!(downloads.resume("d").is_err());
    heard.can_resume.set(true);
    assert_eq!(downloads.resume("d"), Ok(()));
}

#[test]
fn only_what_has_ended_is_forgotten() {
    let (mut downloads, _) = begun();
    for (id, state) in [("done", Shown::Done), ("failed", Shown::Failed)] {
        let entry = Entry::new("u".into(), "p".into(), Engine::Over, state);
        downloads.all.insert(id.into(), entry);
    }
    downloads.take_next();
    downloads.forget_ended();
    let forgets = Next::Record(Change::ForgetEnded(vec!["d".into()]));
    assert_eq!(downloads.take_next(), [forgets]);
    assert_eq!(downloads.all.keys().collect::<Vec<_>>(), ["d"]);
}

/// Whether the record says that the next start can go on with it.
fn goes_on(downloads: &mut Downloads) -> Option<bool> {
    let next = downloads.take_next().into_iter();
    next.rev().find_map(|next| match next {
        Next::Record(Change::Keep(known)) => Some(known.goes_on),
        _ => None,
    })
}

#[test]
fn the_record_says_which_ones_the_next_start_goes_on_with() {
    let (mut downloads, heard) = begun();
    assert_eq!(goes_on(&mut downloads), Some(false));
    downloads.try_fast("d", 1, Box::new(Ours(heard.clone())));
    downloads.browser_state("d", failed(Cause::Connection));
    assert_eq!(goes_on(&mut downloads), Some(true));

    let (mut downloads, _) = begun();
    downloads.browser_state("d", BrowserState::Finished);
    downloads.take_next();
    let why = "Try later.".into();
    let is_held = false;
    downloads.moved("d", Err(NotMoved { why, is_held }));
    assert_eq!(goes_on(&mut downloads), Some(true), "it waits for its name");
}

#[test]
fn one_on_trial_that_gives_up_changes_nothing() {
    for state in [State::Paused(None), State::Failed("no".into())] {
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
    downloads.cancel("d").unwrap();
    assert_eq!(heard.take(), ["fast cancelled"]);
    assert_eq!(states(&mut downloads), [Shown::Cancelled]);
    downloads.fast_report("d", 1, at(5, State::Paused(None)));
    downloads.fast_report("d", 1, at(5, State::Failed("no".into())));
    assert_eq!(downloads.take_next(), []);
    downloads.fast_report("d", 1, at(SIZE, State::Done(target())));
    assert_eq!(states(&mut downloads), [Shown::Done]);
}

#[test]
fn a_pause_while_the_server_is_asked_keeps_it_with_webview2_until_it_goes_on() {
    let (mut downloads, heard) = begun();
    downloads.pause("d").unwrap();
    downloads.browser_state("d", BrowserState::Paused);
    let paused = downloads.unfinished();
    assert_eq!((paused[0].state, paused[0].resumes), (Shown::Paused, false));
    assert!(downloads.holds("p"), "a restart would lose it");
    downloads.try_fast("d", 1, Box::new(Ours(heard.clone())));
    assert_eq!(heard.take(), ["browser's paused", "fast cancelled"]);
    downloads.take_next();
    downloads.resume("d").unwrap();
    downloads.browser_state("d", BrowserState::Running);
    let next = downloads.take_next();
    assert!(matches!(next.last(), Some(Next::Probe { run: 2.., .. })));
}

#[test]
fn a_paused_fast_one_goes_on_once_however_often_it_is_asked() {
    let (mut downloads, heard) = taken_over();
    downloads.pause("d").unwrap();
    downloads.fast_report("d", 1, at(2_000_000, State::Paused(None)));
    assert_eq!(states(&mut downloads), [Shown::Paused]);
    assert!(!downloads.holds("p") && downloads.is_at_rest());
    downloads.resume("d").unwrap();
    downloads.resume("d").unwrap();
    let next = downloads.take_next();
    let ups = next.iter().filter(|it| matches!(it, Next::TakeUp(_)));
    assert_eq!(ups.count(), 1);
    assert_eq!(downloads.takes_up("d"), Some(2));
    downloads.took_up("d", target(), Box::new(Ours(heard)));
    downloads.fast_report("d", 1, at(5, State::Paused(None)));
    assert_eq!(downloads.take_next(), [], "from before the pause");
    downloads.fast_report("d", 2, at(SIZE, State::Done(target())));
    assert_eq!(states(&mut downloads), [Shown::Done]);
}

#[test]
fn one_cancelled_while_it_is_taken_up_is_not_started_again() {
    let (mut downloads, _) = taken_over();
    downloads.pause("d").unwrap();
    downloads.fast_report("d", 1, at(2_000_000, State::Paused(None)));
    downloads.resume("d").unwrap();
    downloads.take_next();
    downloads.cancel("d").unwrap();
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
        is_top: false,
        goes_on: false,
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
    let url = "https://a.com/";
    let entry = Entry::new(url.into(), "p".into(), Engine::Over, Shown::Failed);
    assert_eq!(
        serde_json::to_value(entry.shown("d", Some(5))).unwrap(),
        serde_json::json!({
            "id": "d", "page": "", "url": url, "path": "p", "received": 0, "state": "failed",
        })
    );
    let entry = Entry::new(url.into(), "p".into(), Engine::Left, Shown::Running);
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
        let next = downloads.take_next();
        assert!(!next.iter().any(|it| matches!(it, Next::Probe { .. })));
    }
}
