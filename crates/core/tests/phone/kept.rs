//! Who is paired, and what is kept of them when something goes wrong.

use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;

use feresa_core::{Core, DB_FILE, backup};
use feresa_phone_protocol::{Failure, PushSetup, Request, VERSION};
use feresa_protocol::*;

use super::lab::{Lab, Phone, app, within};
use super::{KEYS_FILE, NOT_PAIRED, is_let_go, keys};

/// How long a request that did get there may take to show.
const HEARD: Duration = Duration::from_millis(100);

async fn remove(lab: &mut Lab, phone: &Phone) -> Result<PhoneStatus, RpcError> {
    let phone_id = phone.id();
    let removed = PhoneRemoveParams { phone_id };
    lab.window.call::<PhoneRemove>(removed).await
}

async fn is_a_stranger(phone: &Phone) {
    assert_eq!(phone.turned_away().await, NOT_PAIRED);
}

async fn sql(core: &Core, sql: &'static str) {
    let done = core.store.call(move |db| Ok(db.execute_batch(sql)?)).await;
    done.unwrap();
}

/// Keeps the keys from being written.
fn block_keys(data_dir: &Path) {
    fs::create_dir(data_dir.join("phone.keys.tmp")).unwrap();
}

#[tokio::test]
async fn a_phone_that_cannot_be_forgotten_is_cut_off_all_the_same() {
    let mut lab = Lab::new().await;
    let (_other, mut kept) = lab.phone().await;
    let (phone, link) = lab.phone().await;
    block_keys(lab.dir.path());
    let failed = remove(&mut lab, &phone).await.unwrap_err();
    assert_eq!(failed.code, ErrorCode::Internal);
    assert_eq!(link.closed().await, NOT_PAIRED);
    is_a_stranger(&phone).await;
    let status = lab.status().await;
    assert_eq!(status.phones.len(), 2, "it can no longer be removed");
    assert_eq!(status.phones[1].link, PhoneLink::Away);

    fs::remove_dir(lab.dir.path().join("phone.keys.tmp")).unwrap();
    let status = remove(&mut lab, &phone).await.unwrap();
    assert_eq!(status.phones.len(), 1);
    kept.watch_home().await;
    lab.stop().await;
}

#[tokio::test]
async fn a_phone_half_forgotten_stays_away_after_a_restart() {
    let mut lab = Lab::new().await;
    let (mut phone, _link) = lab.phone().await;
    let keep = "CREATE TRIGGER keep BEFORE DELETE ON phones BEGIN SELECT RAISE(FAIL, 'kept'); END";
    sql(&lab.running.core, keep).await;
    remove(&mut lab, &phone).await.unwrap_err();
    let mut lab = lab.restart().await;
    phone.moved_to(&lab.code().await);
    is_a_stranger(&phone).await;
    sql(&lab.running.core, "DROP TRIGGER keep").await;
    assert!(remove(&mut lab, &phone).await.unwrap().phones.is_empty());

    let (mut phone, _link) = lab.phone().await;
    block_keys(lab.dir.path());
    remove(&mut lab, &phone).await.unwrap_err();
    let (mut lab, ()) = lab
        .restart_after(|dir| fs::remove_dir(dir.join("phone.keys.tmp")).unwrap())
        .await;
    assert!(lab.status().await.phones.is_empty());
    phone.moved_to(&lab.code().await);
    is_a_stranger(&phone).await;
    lab.stop().await;
}

#[tokio::test]
async fn a_database_put_back_brings_no_removed_phone_back() {
    let mut lab = Lab::new().await;
    let (_other, _link) = lab.phone().await;
    let (mut phone, _link) = lab.phone().await;
    let db = lab.dir.path().join(DB_FILE);
    let old = backup::snapshot_file(&db, lab.folders.path()).unwrap();
    remove(&mut lab, &phone).await.unwrap();
    let put_back = |_: &Path| fs::copy(old, db).unwrap();
    let (mut lab, _) = lab.restart_after(put_back).await;
    let status = lab.status().await;
    assert_eq!(status.phones.len(), 2);
    assert!(status.problem.unwrap().contains("Remove it here"));
    phone.moved_to(&lab.code().await);
    is_a_stranger(&phone).await;
    let status = remove(&mut lab, &phone).await.unwrap();
    assert_eq!(status.problem, None);
    lab.stop().await;
}

#[tokio::test]
async fn phones_whose_keys_are_gone_are_said_to_need_pairing_again() {
    let mut lab = Lab::new().await;
    let (phone, _link) = lab.phone().await;
    let lose = |dir: &Path| fs::remove_file(dir.join(KEYS_FILE)).unwrap();
    let (mut lab, ()) = lab.restart_after(lose).await;
    let status = lab.status().await;
    assert_eq!(status.phones[0].link, PhoneLink::Away);
    assert!(status.problem.unwrap().contains("Remove it here"));

    let code = lab.code().await;
    let mut again = phone;
    again.moved_to(&code);
    assert!(again.pair(&code).await.is_some(), "the phone was refused");
    let status = lab.status().await;
    assert_eq!((status.phones.len(), status.problem), (1, None));
    again.link().await.watch_home().await;
    lab.stop().await;
}

#[tokio::test]
async fn keys_that_cannot_be_read_yet_are_waited_for() {
    let mut lab = Lab::new().await;
    let (mut phone, _link) = lab.phone().await;
    let folder = lab.folders.path().to_owned();
    let key = keys::new_key();
    keys::set(&mut lab.window, &folder, keys::NAMED, &key, None)
        .await
        .unwrap();
    let before = lab.code().await;
    let hold = |dir: &Path| {
        let mut options = fs::OpenOptions::new();
        options.read(true).share_mode(0);
        options.open(dir.join(KEYS_FILE)).unwrap()
    };
    let (mut lab, held) = lab.restart_after(hold).await;
    let status = lab.status().await;
    assert_eq!(status.phones.len(), 1);
    assert!(status.problem.unwrap().contains("keeps trying"));
    let refused = lab.window.call::<PhonePairStart>(Empty {}).await;
    assert_eq!(refused.unwrap_err().code, ErrorCode::Unavailable);

    drop(held);
    let read = |status: &PhoneStatus| status.problem.is_none();
    let status = lab.window.event::<OnPhoneChanged>(read).await;
    assert_eq!(status.push_key.unwrap().file_name, keys::NAMED);
    let code = lab.code().await;
    assert_eq!(code.pc, before.pc, "the PC became someone else");
    phone.moved_to(&code);
    phone.link().await.watch_home().await;
    lab.stop().await;
}

/// Whether nothing is left open is up to which of the two the PC takes in first, so they are
/// sent close together a few times over.
#[tokio::test(flavor = "multi_thread")]
async fn a_phone_that_unpairs_and_goes_leaves_nothing_open() {
    let mut lab = Lab::new().await;
    for _ in 0..6 {
        let (phone, mut link) = lab.phone().await;
        let code = lab.code().await;
        lab.window.call::<PhonePairStop>(Empty {}).await.unwrap();
        link.fire(Request::Unpair {}).await;
        feresa_testing::pause(
            Duration::from_micros(300),
            "the link closes at some time while the request is out",
        )
        .await;
        link.conn.close(0u32.into(), b"");
        feresa_testing::pause(
            HEARD,
            "time for the request to be heard; both outcomes are fine",
        )
        .await;
        if !lab.status().await.phones.is_empty()
            && let Err(err) = remove(&mut lab, &phone).await
        {
            assert_eq!(err.code, ErrorCode::NotFound, "{err:?}");
        }
        is_let_go(&code).await;
    }
    lab.stop().await;
}

#[tokio::test]
async fn a_phone_says_hello_once_and_keeps_it_short() {
    let mut lab = Lab::new().await;
    let (phone, mut link) = lab.phone().await;
    let version = VERSION;
    let hello = Request::Hello {
        version,
        app: app(),
    };
    assert_eq!(link.fails(hello).await, Failure::Other);

    let long = || "x".repeat(5000);
    let push = PushSetup {
        start_token: Some(long()),
        ..PushSetup::default()
    };
    assert_eq!(link.fails(Request::SetPush { push }).await, Failure::Other);
    let answer = Request::Answer {
        answer_id: long(),
        thread_id: "t".into(),
        item_id: "i".into(),
        answer: feresa_phone_protocol::Answer::Allow,
    };
    assert_eq!(link.fails(answer).await, Failure::Other);
    let mut wordy = phone.silent_link().await;
    let mut app = app();
    app.version = long();
    let hello = Request::Hello { version, app };
    assert_eq!(wordy.fails(hello).await, Failure::Other);
    assert_eq!(wordy.fails(Request::WatchHome {}).await, Failure::Other);
    within("the phone's own connection was hurt", link.watch_home()).await;
    lab.stop().await;
}
