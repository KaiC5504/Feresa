use feresa_phone_protocol::AppleService;

use super::*;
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
    for _ in 0..3000 {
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
        assert_eq!(phones.awake.is_on(), awake);
    }
    running.stop(Stop::Quit).await;
}
