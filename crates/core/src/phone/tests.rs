use std::time::Instant;

use feresa_phone_protocol::{AppleService, Reply, Request};
use futures_util::FutureExt;
use tokio::sync::oneshot;

use super::*;
use crate::meanwhile::{Moment, meanwhile};
use crate::{CoreConfig, RunningCore, Stop, base_router};

const ID: &str = "phone";

fn phone() -> Known {
    let app = AppInfo {
        bundle_id: "app".into(),
        team_id: "team".into(),
        apple: AppleService::Test,
        version: "1".into(),
    };
    Known {
        phone: store::Phone {
            id: ID.into(),
            name: "iPhone".into(),
            app,
            push: PushSetup::default(),
            paired_ms: 1,
            last_seen_ms: None,
        },
        standing: Standing::Paired,
        conns: Vec::new(),
        missed: 0,
    }
}

/// A core with the link closed, and one phone it knows.
async fn core(data_dir: &std::path::Path) -> RunningCore {
    let config = CoreConfig::new(data_dir.to_owned(), true);
    let Ok(running) = crate::start(config, base_router()).await else {
        panic!("the core did not start");
    };
    let phones = &running.core.phones;
    let secrets = phones.secrets().unwrap();
    secrets.set_push_key(ID, Key([1; 32])).unwrap();
    phones.lock().phones.push(phone());
    running
}

#[tokio::test(flavor = "multi_thread")]
async fn what_changes_at_once_is_kept_as_it_ends() {
    let dir = tempfile::tempdir().unwrap();
    let running = core(dir.path()).await;
    for turn in 0..20 {
        let core = running.core.clone();
        let busy = tokio::spawn(async move {
            let wait = |_: &mut _| {
                feresa_testing::pause_blocking(Duration::from_millis(10), "a store that is busy");
                Ok(())
            };
            core.store.call(wait).await
        });
        let mut changes = JoinSet::new();
        for change in 0..16 {
            let core = running.core.clone();
            changes.spawn(async move {
                let change = |phone: &mut store::Phone| phone.last_seen_ms = Some(change);
                core.phones.change_phone(&core, ID, change).await;
            });
        }
        changes.join_all().await;
        busy.await.unwrap().unwrap();
        let kept = running.core.store.call(|db| store::list(db)).await.unwrap();
        let now = running.core.phones.lock().phones[0].phone.clone();
        assert_eq!(kept, [now], "turn {turn}");
    }
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_removed_phone_never_returns_to_the_push_list() {
    let dir = tempfile::tempdir().unwrap();
    let running = core(dir.path()).await;
    let phones = &running.core.phones;
    let began = Instant::now();
    // By the clock, as a busy machine takes several times as long over each try.
    while began.elapsed() < Duration::from_secs(5) {
        phones.lock().phones = vec![phone()];
        let together = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                together.wait();
                phones.tell_pushes();
            });
            together.wait();
            phones.lock().phones.clear();
            phones.tell_pushes();
        });
        assert!(phones.push_to.borrow().phones.is_empty());
    }
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_link_that_is_not_wanted_has_no_problem() {
    let dir = tempfile::tempdir().unwrap();
    let running = core(dir.path()).await;
    let phones = &running.core.phones;
    phones.lock().phones.clear();
    phones.lock().link_problem = Some("It keeps trying.".into());
    phones.settle(&running.core).await;
    assert_eq!(phones.status().problem, None);
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn only_a_paired_phone_keeps_the_pc_awake() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = CoreConfig::new(dir.path().to_owned(), true);
    config.phone_net = PhoneNet::Local;
    let Ok(running) = crate::start(config, base_router()).await else {
        panic!("the core did not start");
    };
    let phones = &running.core.phones;
    for (standing, awake) in [
        (Standing::Paired, true),
        (Standing::NoKey, false),
        (Standing::Paired, true),
        (Standing::Removing, false),
    ] {
        phones.lock().phones = vec![Known {
            standing,
            ..phone()
        }];
        phones.settle(&running.core).await;
        assert_eq!(phones.awake.is_wanted(), awake);
    }
    running.stop(Stop::Quit).await;
}

/// A batch of one file that is all here, for a folder of its own.
async fn all_here(core: &Arc<Core>, folder: &std::path::Path, batch_id: &str) {
    let request = |request| {
        let doing = files::ask(core, ID, request, &mut None);
        doing.expect("not about files")
    };
    let info = feresa_phone_protocol::FileInfo {
        name: "a.txt".into(),
        bytes: 3,
        modified_ms: None,
    };
    let held = request(Request::BringFiles {
        batch_id: batch_id.into(),
        folder: Some(folder.to_str().unwrap().into()),
        files: vec![info],
    });
    assert!(matches!(held.await, Reply::Held { .. }));
    let part = request(Request::FilePart {
        batch_id: batch_id.into(),
        file: 0,
        at: 0,
        data: "b25l".into(),
    });
    assert_eq!(part.await, Reply::Done {});
}

#[tokio::test]
async fn a_batch_going_into_place_is_called_off_only_before_it_begins() {
    const BATCH: &str = "0193a7f0-aaaa-7bbb-8ccc-0123456789ab";
    let dir = tempfile::tempdir().unwrap();
    let there = tempfile::tempdir().unwrap();
    let running = core(dir.path()).await;
    let core = &running.core;
    let count = || std::fs::read_dir(there.path()).unwrap().count();
    // Called off at the first moment, then at the second.
    for (nth, placed) in [(1, false), (2, true)] {
        all_here(core, there.path(), BATCH).await;
        let (asked, mut moments) = (core.clone(), 0);
        let act = move |moment| {
            if moment == Moment::Placing {
                moments += 1;
                if moments == nth {
                    let is_off = asked.phones.files.let_go(ID, BATCH);
                    assert_eq!(is_off, !placed);
                }
            }
        };
        let reply = meanwhile(act, files::place(core, ID, BATCH.into())).await;
        assert_eq!(
            matches!(reply, Reply::Placed { placed: 1, .. }),
            placed,
            "{reply:?}"
        );
        assert_eq!(count(), usize::from(placed));
    }
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_new_batch_leaves_the_one_going_into_place_alone() {
    const FIRST: &str = "0193a7f0-aaaa-7bbb-8ccc-0123456789ab";
    const SECOND: &str = "0193a7f0-aaaa-7bbb-8ccc-0123456789ac";
    let dir = tempfile::tempdir().unwrap();
    let there = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let running = core(dir.path()).await;
    let core = &running.core;
    all_here(core, there.path(), FIRST).await;
    let (began, begins) = oneshot::channel();
    let (go, goes) = std::sync::mpsc::channel::<()>();
    let (mut began, working) = (Some(began), core.clone());
    // On a thread of its own, as its moment waits for the second batch.
    let placing = std::thread::spawn(move || {
        let mut moments = 0;
        let act = move |moment| {
            moments += usize::from(moment == Moment::Placing);
            if moments == 2
                && let Some(began) = began.take()
            {
                began.send(()).unwrap();
                goes.recv().unwrap();
            }
        };
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(meanwhile(act, files::place(&working, ID, FIRST.into())))
    });
    begins.await.unwrap();
    all_here(core, other.path(), SECOND).await;
    go.send(()).unwrap();
    let first = tokio::task::spawn_blocking(move || placing.join().unwrap()).await;
    assert!(
        matches!(first, Ok(Reply::Placed { placed: 1, .. })),
        "{first:?}"
    );
    let second = files::place(core, ID, SECOND.into()).await;
    assert!(
        matches!(second, Reply::Placed { placed: 1, .. }),
        "{second:?}"
    );
    for folder in [&there, &other] {
        assert_eq!(std::fs::read(folder.path().join("a.txt")).unwrap(), b"one");
    }
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn videos_called_off_while_they_go_into_place_do_not_stay() {
    const BATCH: &str = "0193a7f0-aaaa-7bbb-8ccc-0123456789ab";
    let dir = tempfile::tempdir().unwrap();
    let running = core(dir.path()).await;
    let core = &running.core;
    let ask = |core: &Arc<Core>, request| {
        let doing = files::ask(core, ID, request, &mut None);
        doing.expect("not about files")
    };
    let bring = Request::BringVideos {
        send_id: BATCH.into(),
        thread_id: BATCH.into(),
        files: vec![feresa_phone_protocol::FileInfo {
            name: "a.mov".into(),
            bytes: 3,
            modified_ms: None,
        }],
    };
    assert!(matches!(ask(core, bring).await, Reply::Held { .. }));
    let part = Request::FilePart {
        batch_id: BATCH.into(),
        file: 0,
        at: 0,
        data: "b25l".into(),
    };
    assert_eq!(ask(core, part).await, Reply::Done {});

    let (over, is_over) = oneshot::channel::<()>();
    let placing = is_over.map(|_| Reply::Done {}).boxed().shared();
    let key = files::placing_key(ID, BATCH);
    lock(&core.phones.doing).insert(key, placing);
    let (calls, called) = std::sync::mpsc::channel();
    let (asked, mut moments) = (core.clone(), 0);
    let act = move |moment| {
        moments += usize::from(moment == Moment::Placing);
        if moments == 2 {
            let batch_id = BATCH.into();
            let mut off = ask(&asked, Request::DropFiles { batch_id });
            assert_eq!((&mut off).now_or_never(), None, "it did not wait");
            calls.send(off).unwrap();
        }
    };
    let reply = meanwhile(act, files::place(core, ID, BATCH.into())).await;
    assert!(
        matches!(reply, Reply::Placed { placed: 1, .. }),
        "{reply:?}"
    );
    let video = dir
        .path()
        .join("videos")
        .join(BATCH)
        .join(BATCH)
        .join("a.mov");
    assert!(video.exists());
    over.send(()).unwrap();
    assert_eq!(called.recv().unwrap().await, Reply::Done {});
    assert!(!video.exists());
    running.stop(Stop::Quit).await;
}
