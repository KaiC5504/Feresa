//! What paired phones are told through Apple, whose place a server on this PC takes.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use feresa_phone_protocol::{CardToken, PushSetup, Reply, Request};
use feresa_protocol::*;
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};
use serde_json::Value;
use tokio::sync::mpsc;
use ureq::http::Response;

use super::keys::{NAMED, new_key, set};
use super::lab::{Lab, Link, PUSH_KEY, Phone, permission, within};

pub const DEVICE: &str = "de01";
const START: &str = "5a01";
const CARD: &str = "ca01";
/// Long enough for a push that should not come.
const QUIET: Duration = Duration::from_millis(700);

pub struct Pushed {
    pub token: String,
    body: Value,
}

impl Pushed {
    fn event(&self) -> &str {
        self.body["aps"]["event"].as_str().unwrap_or("note")
    }

    /// The text only the phone can read.
    fn text(&self) -> String {
        let state = &self.body["aps"]["content-state"]["sealed"];
        let sealed = self.body["sealed"].as_str().or(state.as_str()).unwrap();
        let mut bytes = STANDARD.decode(sealed).unwrap();
        let mut rest = bytes.split_off(12);
        let nonce = Nonce::try_assume_unique_for_key(&bytes).unwrap();
        let key = UnboundKey::new(&CHACHA20_POLY1305, &PUSH_KEY).unwrap();
        let text = LessSafeKey::new(key).open_in_place(nonce, Aad::empty(), &mut rest);
        String::from_utf8(text.unwrap().to_vec()).unwrap()
    }
}

/// Answers each push with the next of its answers, then with 200.
pub struct FakeApple {
    pub base: String,
    pushed: mpsc::UnboundedReceiver<Pushed>,
    answers: Arc<Mutex<VecDeque<(u16, &'static str)>>>,
}

impl FakeApple {
    pub async fn start() -> FakeApple {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (tell, pushed) = mpsc::unbounded_channel();
        let answers: Arc<Mutex<VecDeque<(u16, &str)>>> = Arc::default();
        let next = answers.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let (tell, next) = (tell.clone(), next.clone());
                tokio::spawn(async move {
                    let mut connection = h2::server::handshake(socket).await.unwrap();
                    while let Some(Ok((request, mut reply))) = connection.accept().await {
                        let (tell, next) = (tell.clone(), next.clone());
                        tokio::spawn(async move {
                            let (head, mut stream) = request.into_parts();
                            let mut body = Vec::new();
                            while let Some(Ok(part)) = stream.data().await {
                                body.extend_from_slice(&part);
                            }
                            let token = head.uri.path().rsplit('/').next().unwrap().to_owned();
                            let body = serde_json::from_slice(&body).unwrap();
                            let _ = tell.send(Pushed { token, body });
                            let (status, reason) =
                                next.lock().unwrap().pop_front().unwrap_or((200, ""));
                            let head = Response::builder().status(status).body(()).unwrap();
                            let mut body = reply.send_response(head, false).unwrap();
                            let text = format!(r#"{{"reason":"{reason}"}}"#);
                            body.send_data(text.into(), true).unwrap();
                        });
                    }
                });
            }
        });
        FakeApple {
            base,
            pushed,
            answers,
        }
    }

    fn will_answer(&self, status: u16, reason: &'static str) {
        self.answers.lock().unwrap().push_back((status, reason));
    }

    pub async fn next(&mut self) -> Pushed {
        within("nothing was pushed", self.pushed.recv())
            .await
            .unwrap()
    }

    /// Passes over changes to a card that make no sound.
    async fn next_that(&mut self, wanted: impl Fn(&Pushed) -> bool) -> Pushed {
        loop {
            let pushed = self.next().await;
            if wanted(&pushed) {
                return pushed;
            }
        }
    }

    pub async fn is_quiet(&mut self) {
        if let Ok(Some(pushed)) = tokio::time::timeout(QUIET, self.pushed.recv()).await {
            panic!("pushed {} to {}", pushed.event(), pushed.token);
        }
    }
}

async fn lab() -> (Lab, FakeApple) {
    let apple = FakeApple::start().await;
    let base = apple.base.clone();
    let lab = Lab::with(|config| config.apple_push = Some(base)).await;
    (lab, apple)
}

pub fn setup() -> PushSetup {
    PushSetup {
        device_token: Some(DEVICE.into()),
        start_token: Some(START.into()),
        card: None,
        cards_allowed: true,
        notify: true,
        sound: true,
        show_card: true,
    }
}

pub async fn tell_pc(link: &mut Link, push: PushSetup) {
    assert_eq!(link.ask(Request::SetPush { push }).await, Reply::Done {});
}

async fn give_key(lab: &mut Lab) {
    let folder = lab.folders.path();
    set(&mut lab.window, folder, NAMED, &new_key(), None)
        .await
        .unwrap();
}

async fn ready(push: PushSetup) -> (Lab, FakeApple, Phone, Link) {
    let (mut lab, apple) = lab().await;
    give_key(&mut lab).await;
    let (phone, mut link) = lab.phone().await;
    tell_pc(&mut link, push).await;
    (lab, apple, phone, link)
}

#[tokio::test]
async fn a_card_starts_with_an_ask_and_ends_with_its_phone() {
    let (mut lab, mut apple, phone, mut link) = ready(setup()).await;
    let (thread, agent) = lab.chat("Queue").await;
    apple.is_quiet().await;

    agent.put(permission("one", Decision::Pending)).await;
    agent.status(ThreadStatus::NeedsApproval).await;
    let start = apple.next().await;
    assert_eq!((start.event(), &*start.token), ("start", START));
    assert!(start.text().contains("run one"), "{}", start.text());
    assert!(!start.body.to_string().contains("run one"));
    let id = start.body["aps"]["attributes"]["id"].as_str().unwrap();

    let card = CardToken {
        card_id: id.into(),
        token: CARD.into(),
        started_ms: 1,
    };
    let push = PushSetup {
        card: Some(card),
        ..setup()
    };
    tell_pc(&mut link, push).await;
    agent.put(permission("two", Decision::Pending)).await;
    let update = apple.next_that(|push| !push.body["aps"]["alert"].is_null());
    let update = update.await;
    assert_eq!((update.event(), &*update.token), ("update", CARD));

    for item in ["one", "two"] {
        lab.window
            .decide(&thread.id, item, Decision::Allowed)
            .await
            .unwrap();
    }
    let phone_id = phone.id();
    let removed = PhoneRemoveParams { phone_id };
    lab.window.call::<PhoneRemove>(removed).await.unwrap();
    let end = apple.next_that(|push| push.event() == "end").await;
    assert_eq!(end.token, CARD);
    lab.stop().await;
}

#[tokio::test]
async fn a_dead_token_is_dropped_and_told_another_way() {
    let (mut lab, mut apple, _phone, _link) = ready(setup()).await;
    let (thread, agent) = lab.chat("Queue").await;
    apple.will_answer(410, "Unregistered");
    agent.put(permission("one", Decision::Pending)).await;
    agent.status(ThreadStatus::NeedsApproval).await;
    assert_eq!(apple.next().await.token, START);
    let note = apple.next().await;
    assert_eq!((note.event(), &*note.token), ("note", DEVICE));
    assert_eq!(note.body["thread"], thread.id.0);
    assert_eq!(note.body["item"], "one");
    assert!(note.text().contains("run one"), "{}", note.text());

    agent.put(permission("two", Decision::Pending)).await;
    let note = apple.next().await;
    assert_eq!((note.event(), &*note.token), ("note", DEVICE));
    apple.is_quiet().await;
    lab.stop().await;
}

#[tokio::test]
async fn an_ask_is_told_once_there_is_a_key_apple_takes() {
    let (mut lab, mut apple) = lab().await;
    let (_phone, mut link) = lab.phone().await;
    let push = PushSetup {
        show_card: false,
        ..setup()
    };
    tell_pc(&mut link, push).await;
    let (_thread, agent) = lab.chat("Queue").await;
    agent.put(permission("one", Decision::Pending)).await;
    agent.status(ThreadStatus::NeedsApproval).await;
    apple.is_quiet().await;

    apple.will_answer(403, "InvalidProviderToken");
    give_key(&mut lab).await;
    apple.next().await;
    let problem = |status: &PhoneStatus| {
        let key = status.push_key.as_ref();
        key.is_some_and(|key| key.problem.is_some())
    };
    lab.window.event::<OnPhoneChanged>(problem).await;
    apple.is_quiet().await;

    give_key(&mut lab).await;
    let note = apple.next().await;
    assert_eq!((note.event(), &*note.token), ("note", DEVICE));
    apple.is_quiet().await;
    assert!(!problem(&lab.status().await));
    lab.stop().await;
}

#[tokio::test]
async fn a_push_apple_could_not_take_is_sent_again() {
    let push = PushSetup {
        show_card: false,
        ..setup()
    };
    let (mut lab, mut apple, _phone, _link) = ready(push).await;
    let (_thread, agent) = lab.chat("Queue").await;
    apple.will_answer(503, "ServiceUnavailable");
    agent.put(permission("one", Decision::Pending)).await;
    agent.status(ThreadStatus::NeedsApproval).await;
    for _ in 0..2 {
        assert_eq!(apple.next().await.token, DEVICE);
    }
    apple.is_quiet().await;
    lab.stop().await;
}

#[tokio::test]
async fn the_owner_can_try_a_notification() {
    let (mut lab, mut apple, _phone, mut link) = ready(PushSetup::default()).await;
    let none = lab.window.call::<PhoneTestPush>(Empty {}).await;
    let err = none.unwrap_err();
    assert!(err.message.contains("allow notifications"), "{err:?}");

    tell_pc(&mut link, setup()).await;
    lab.window.call::<PhoneTestPush>(Empty {}).await.unwrap();
    let note = apple.next().await;
    assert_eq!(note.token, DEVICE);
    assert!(note.text().contains("arrive"), "{}", note.text());

    apple.will_answer(403, "InvalidProviderToken");
    let refused = lab.window.call::<PhoneTestPush>(Empty {}).await;
    let err = refused.unwrap_err();
    assert_eq!(err.code, ErrorCode::Unavailable);
    let problem = lab.status().await.push_key.unwrap().problem;
    assert_eq!(problem, Some(err.message));
    lab.stop().await;
}
