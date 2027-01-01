//! Phones over a real core and real connections, kept on this PC.

mod acts;
mod cards;
mod chats;
#[path = "../common/mod.rs"]
mod common;
mod deletes;
mod everywhere;
mod files;
mod kept;
mod keys;
mod lab;
mod library;
mod logs;
#[path = "../common/pair.rs"]
mod pair;
mod pulls;
mod pushes;
mod starts;
mod strangers;
mod terminals;
#[expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]
#[path = "../common/tools.rs"]
mod tools;
mod troubles;
mod turn_back;
mod videos;
mod web;

use std::net::UdpSocket;
use std::time::Duration;

use feresa_phone_protocol::{
    CLOSE_NOT_PAIRED, Failure, PairCode, PushSetup, Reply, Request, VERSION,
};
use feresa_protocol::*;
use lab::{Lab, Phone, Window, app, within};

const NOT_PAIRED: u64 = CLOSE_NOT_PAIRED as u64;
const KEYS_FILE: &str = "phone.keys";

#[tokio::test]
async fn a_code_pairs_one_phone_once() {
    let mut lab = Lab::new().await;
    let code = lab.code().await;
    let phone = Phone::new(&code).await;
    let (version, _) = phone.pair(&code).await.expect("the phone was refused");
    assert_eq!(version, VERSION);
    let told = lab
        .window
        .event::<OnPhoneChanged>(|status| !status.phones.is_empty())
        .await;
    assert_eq!(told.phones[0].name, "Test phone");
    assert_eq!(told.phones[0].id, phone.id());
    assert!(told.code.is_none(), "a used code still shows");

    let second = Phone::new(&code).await;
    assert!(second.pair(&code).await.is_none(), "one code paired two");
    assert_eq!(lab.status().await.phones.len(), 1);

    let _link = phone.link().await;
    let near = |status: &PhoneStatus| status.phones[0].link == PhoneLink::SameNetwork;
    lab.window.event::<OnPhoneChanged>(near).await;
    lab.stop().await;
}

#[tokio::test]
async fn an_expired_or_wrong_code_is_refused() {
    let mut lab = Lab::new().await;
    let code = lab.code().await;
    let phone = Phone::new(&code).await;
    let wrong = PairCode {
        secret: "x".repeat(code.secret.len()),
        ..code.clone()
    };
    for _ in 0..6 {
        assert!(phone.pair(&wrong).await.is_none());
    }
    assert!(
        lab.status().await.code.is_some(),
        "guessing closed the code"
    );
    assert!(phone.pair(&code).await.is_some(), "the phone was refused");
    lab.stop().await;

    let mut lab = Lab::with(|config| config.phone_code_life = Duration::from_secs(2)).await;
    let code = lab.code().await;
    let phone = Phone::new(&code).await;
    let closed = |status: &PhoneStatus| status.code.is_none();
    lab.window.event::<OnPhoneChanged>(closed).await;
    assert!(phone.pair(&code).await.is_none(), "an old code paired");
    assert!(lab.status().await.phones.is_empty());
    lab.stop().await;
}

#[tokio::test]
async fn a_new_code_replaces_the_one_before() {
    let mut lab = Lab::new().await;
    let first = lab.code().await;
    let second = lab.code().await;
    assert_eq!(first.pc, second.pc);
    let phone = Phone::new(&second).await;
    assert!(phone.pair(&first).await.is_none());
    assert!(phone.pair(&second).await.is_some());
    lab.stop().await;
}

#[tokio::test]
async fn a_code_goes_with_the_window_that_shows_it() {
    let mut lab = Lab::new().await;
    let code = lab.code().await;
    lab.window = Window::connect(&lab.running).await;
    within("the code stays", async {
        while lab.status().await.code.is_some() {
            feresa_testing::look_again().await;
        }
    })
    .await;
    is_let_go(&code).await;

    // One window going away leaves another's code alone.
    let mut other = Window::connect(&lab.running).await;
    other.call::<PhonePairStart>(Empty {}).await.unwrap();
    let code = lab.code().await;
    drop(other);
    let phone = Phone::new(&code).await;
    assert!(phone.pair(&code).await.is_some(), "the phone was refused");
    lab.stop().await;
}

#[tokio::test]
async fn a_stranger_is_refused() {
    let mut lab = Lab::new().await;
    let code = lab.code().await;
    let stranger = Phone::new(&code).await;
    assert_eq!(stranger.turned_away().await, NOT_PAIRED);

    let (_phone, mut link) = lab.phone().await;
    assert_eq!(stranger.turned_away().await, NOT_PAIRED);
    link.watch_home().await;
    assert_eq!(lab.status().await.phones.len(), 1);
    lab.stop().await;
}

#[tokio::test]
async fn a_removed_phone_is_cut_off_at_once() {
    let mut lab = Lab::new().await;
    let (removed, link) = lab.phone().await;
    let (_kept, mut kept) = lab.phone().await;
    let phone_id = removed.id();
    let params = PhoneRemoveParams { phone_id };
    let status = lab
        .window
        .call::<PhoneRemove>(params.clone())
        .await
        .unwrap();
    assert_eq!(status.phones.len(), 1);
    assert_eq!(link.closed().await, NOT_PAIRED);
    assert_eq!(removed.turned_away().await, NOT_PAIRED);
    let gone = lab.window.call::<PhoneRemove>(params).await.unwrap_err();
    assert_eq!(gone.code, ErrorCode::NotFound);
    kept.watch_home().await;
    lab.stop().await;
}

#[tokio::test]
async fn a_phone_can_unpair_itself() {
    let mut lab = Lab::new().await;
    let (_phone, mut link) = lab.phone().await;
    assert_eq!(link.ask(Request::Unpair {}).await, Reply::Done {});
    link.conn.close(0u32.into(), b"");
    let nobody = |status: &PhoneStatus| status.phones.is_empty();
    lab.window.event::<OnPhoneChanged>(nobody).await;
    lab.stop().await;
}

#[tokio::test]
async fn a_paired_phone_is_known_after_a_restart() {
    let mut lab = Lab::new().await;
    let (mut phone, mut link) = lab.phone().await;
    let push = PushSetup {
        device_token: Some("aa".into()),
        ..PushSetup::default()
    };
    assert_eq!(link.ask(Request::SetPush { push }).await, Reply::Done {});
    let first = lab.code().await;

    let mut lab = lab.restart().await;
    assert_eq!(lab.status().await.phones.len(), 1);
    let code = lab.code().await;
    assert_eq!(code.pc, first.pc, "the PC became someone else");
    phone.moved_to(&code);
    phone.link().await.watch_home().await;
    lab.stop().await;
}

#[tokio::test]
async fn a_phone_of_any_version_hears_the_pcs() {
    let mut lab = Lab::new().await;
    let (phone, _) = lab.phone().await;
    for theirs in [0, VERSION, VERSION + 7] {
        let mut link = phone.silent_link().await;
        let hello = Request::Hello {
            version: theirs,
            app: app(),
        };
        match link.ask(hello).await {
            Reply::Welcome { version, .. } => assert_eq!(version, VERSION),
            other => panic!("expected Welcome, got {other:?}"),
        }
        let id = link
            .fire_raw(serde_json::json!({ "method": "fly", "params": { "to": "the moon" } }))
            .await;
        let reply = link.reply(id).await;
        let unknown = matches!(
            reply,
            Reply::Failed {
                code: Failure::Unsupported,
                ..
            }
        );
        assert!(unknown, "{reply:?}");
        link.watch_home().await;
    }
    lab.stop().await;
}

/// The address a code names is taken exactly while the endpoint is open.
async fn is_let_go(code: &PairCode) {
    within("the endpoint stays open", async {
        while UdpSocket::bind(&code.addrs[0]).is_err() {
            feresa_testing::look_again().await;
        }
    })
    .await;
}

#[tokio::test]
async fn no_phone_means_no_endpoint() {
    let mut lab = Lab::new().await;
    assert_eq!(lab.status().await, PhoneStatus::default());
    assert!(!lab.dir.path().join(KEYS_FILE).exists());

    let code = lab.code().await;
    assert!(lab.dir.path().join(KEYS_FILE).exists());
    assert!(UdpSocket::bind(&code.addrs[0]).is_err());
    let status = lab.window.call::<PhonePairStop>(Empty {}).await.unwrap();
    assert!(status.code.is_none());
    is_let_go(&code).await;

    let (phone, _link) = lab.phone().await;
    let code = lab.code().await;
    lab.window.call::<PhonePairStop>(Empty {}).await.unwrap();
    assert!(UdpSocket::bind(&code.addrs[0]).is_err());
    let phone_id = phone.id();
    let removed = PhoneRemoveParams { phone_id };
    lab.window.call::<PhoneRemove>(removed).await.unwrap();
    is_let_go(&code).await;
    lab.stop().await;
}

#[tokio::test]
#[ignore = "goes through iroh's public relay"]
async fn a_phone_pairs_and_talks_through_the_internet() {
    let mut lab = Lab::with(|config| config.phone_net = feresa_core::PhoneNet::Internet).await;
    let code = lab.code().await;
    let phone = Phone::far_away(&code).await;
    assert!(phone.pair(&code).await.is_some(), "the phone was refused");
    phone.link().await.watch_home().await;
    assert_eq!(lab.status().await.problem, None);
    lab.stop().await;
}

#[tokio::test]
async fn a_core_without_phones_shows_no_code() {
    let mut lab = Lab::with(|config| config.phone_net = feresa_core::PhoneNet::Off).await;
    let refused = lab.window.call::<PhonePairStart>(Empty {}).await;
    assert_eq!(refused.unwrap_err().code, ErrorCode::Unavailable);
    lab.stop().await;
}
