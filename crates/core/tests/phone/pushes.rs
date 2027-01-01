//! What paired phones are told through Apple, whose place a server on this PC takes.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use feresa_phone_protocol::{CardToken, NotifyLeave, PushSetup, Reply, Request};
use feresa_protocol::*;
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};
use serde_json::Value;
use tokio::sync::mpsc;
use ureq::http::Response;

use super::keys::{NAMED, new_key, set};
use super::lab::{Agent, Lab, Link, PUSH_KEY, Phone, item, permission, within};

pub const DEVICE: &str = "de01";
const START: &str = "5a01";
const CARD: &str = "ca01";
/// Long enough for a push that should not come.
const QUIET: Duration = Duration::from_millis(700);

pub struct Pushed {
    pub token: String,
    pub kind: String,
    body: Value,
}

impl Pushed {
    fn event(&self) -> &str {
        self.body["aps"]["event"].as_str().unwrap_or("note")
    }

    /// It shows a banner and makes a sound.
    fn calls(&self) -> bool {
        let aps = &self.body["aps"];
        let sounds = !aps["sound"].is_null() || !aps["alert"]["sound"].is_null();
        aps["alert"]["title"].is_string() && sounds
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
    /// Those that show nothing, which every start of a core sends.
    pub wakes: mpsc::UnboundedReceiver<Pushed>,
    answers: Arc<Mutex<Answers>>,
}

#[derive(Default)]
struct Answers {
    next: VecDeque<(u16, &'static str)>,
    /// What every push to a token gets.
    always: HashMap<&'static str, (u16, &'static str)>,
    after: Duration,
    /// It has a problem of its own, whatever it is asked.
    away: bool,
}

impl Answers {
    fn to(&mut self, token: &str) -> (u16, &'static str) {
        if self.away {
            return (503, "ServiceUnavailable");
        }
        let always = self.always.get(token).copied();
        let next = || self.next.pop_front();
        always.or_else(next).unwrap_or((200, ""))
    }
}

impl FakeApple {
    pub async fn start() -> FakeApple {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (tell, pushed) = mpsc::unbounded_channel();
        let (tell_wake, wakes) = mpsc::unbounded_channel();
        let answers: Arc<Mutex<Answers>> = Arc::default();
        let next = answers.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let (tell, tell_wake, next) = (tell.clone(), tell_wake.clone(), next.clone());
                tokio::spawn(async move {
                    let mut connection = h2::server::handshake(socket).await.unwrap();
                    while let Some(Ok((request, mut reply))) = connection.accept().await {
                        let (tell, tell_wake, next) =
                            (tell.clone(), tell_wake.clone(), next.clone());
                        tokio::spawn(async move {
                            let (head, mut stream) = request.into_parts();
                            let mut body = Vec::new();
                            while let Some(Ok(part)) = stream.data().await {
                                body.extend_from_slice(&part);
                            }
                            let token = head.uri.path().rsplit('/').next().unwrap().to_owned();
                            if head.method == "GET" {
                                let away = next.lock().unwrap().away;
                                let status = if away { 503 } else { 405 };
                                let head = Response::builder().status(status).body(()).unwrap();
                                let _ = reply.send_response(head, true);
                                return;
                            }
                            let body: Value = serde_json::from_slice(&body).unwrap();
                            let kind = head.headers["apns-push-type"].to_str().unwrap().to_owned();
                            let tell = match body["aps"]["content-available"].is_null() {
                                true => tell,
                                false => tell_wake,
                            };
                            let ((status, reason), after) = {
                                let mut answers = next.lock().unwrap();
                                (answers.to(&token), answers.after)
                            };
                            let _ = tell.send(Pushed { token, kind, body });
                            feresa_testing::pause(
                                after,
                                "a push service that takes its time to answer",
                            )
                            .await;
                            let head = Response::builder().status(status).body(()).unwrap();
                            // A core that stops may not wait for the answer.
                            let Ok(mut body) = reply.send_response(head, false) else {
                                return;
                            };
                            let text = format!(r#"{{"reason":"{reason}"}}"#);
                            let _ = body.send_data(text.into(), true);
                        });
                    }
                });
            }
        });
        FakeApple {
            base,
            pushed,
            wakes,
            answers,
        }
    }

    pub fn will_answer(&self, status: u16, reason: &'static str) {
        self.answers
            .lock()
            .unwrap()
            .next
            .push_back((status, reason));
    }

    fn always_answers(&self, token: &'static str, status: u16, reason: &'static str) {
        let mut answers = self.answers.lock().unwrap();
        answers.always.insert(token, (status, reason));
    }

    pub fn answers_after(&self, wait: Duration) {
        self.answers.lock().unwrap().after = wait;
    }

    pub fn is_away(&self, away: bool) {
        self.answers.lock().unwrap().away = away;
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

/// `push_again` is how long a push that did not go waits.
pub async fn lab_that_waits(push_again: Duration) -> (Lab, FakeApple) {
    let apple = FakeApple::start().await;
    let base = apple.base.clone();
    let lab = Lab::with(|config| {
        config.apple_push = Some(base);
        config.phone_waits.push_again = push_again;
    });
    (lab.await, apple)
}

async fn lab() -> (Lab, FakeApple) {
    lab_that_waits(Duration::from_secs(5)).await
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
        leave: Some(NotifyLeave::Allowed),
    }
}

pub fn notes_only() -> PushSetup {
    PushSetup {
        show_card: false,
        ..setup()
    }
}

/// `setup` once the phone has seen the card that `start` started.
fn with_card(start: &Pushed) -> PushSetup {
    let id = start.body["aps"]["attributes"]["id"].as_str().unwrap();
    let card = CardToken {
        card_id: id.into(),
        token: CARD.into(),
        started_ms: 1,
    };
    PushSetup {
        card: Some(card),
        ..setup()
    }
}

pub async fn tell_pc(link: &mut Link, push: PushSetup) {
    assert_eq!(link.ask(Request::SetPush { push }).await, Reply::Done {});
}

pub async fn give_key(lab: &mut Lab) {
    let folder = lab.folders.path();
    set(&mut lab.window, folder, NAMED, &new_key(), None)
        .await
        .unwrap();
}

async fn ready(push: PushSetup) -> (Lab, FakeApple, Phone, Link) {
    ready_in(lab().await, push).await
}

pub async fn ready_in(lab: (Lab, FakeApple), push: PushSetup) -> (Lab, FakeApple, Phone, Link) {
    let (mut lab, apple) = lab;
    give_key(&mut lab).await;
    let (phone, mut link) = lab.phone().await;
    tell_pc(&mut link, push).await;
    (lab, apple, phone, link)
}

/// Of the ask that `permission("one", _)` makes in the session "Queue".
fn says_who_and_what_kind(push: &Pushed) {
    let text = push.text();
    for said in ["Queue", "Asks for permission"] {
        assert!(text.contains(said), "{text}");
    }
    assert!(!text.contains("run one"), "{text}");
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
    says_who_and_what_kind(&start);
    assert!(!start.body.to_string().contains("Queue"));
    tell_pc(&mut link, with_card(&start)).await;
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

const KINDS: [&str; 3] = ["permission", "question", "plan"];

/// Puts one that waits for the owner, named after its kind.
async fn put(agent: &Agent, kind: &str) {
    let state = Decision::Pending;
    let (asked, status) = match kind {
        "permission" => (permission(kind, state), ThreadStatus::NeedsApproval),
        "question" => {
            let prompt = QuestionPrompt {
                header: "Colour".into(),
                question: format!("run {kind}"),
                multi_select: false,
                options: Vec::new(),
            };
            let question = Question {
                prompts: vec![prompt],
                answers: None,
                state,
            };
            let question = item(kind, ItemBody::Question(question));
            (question, ThreadStatus::NeedsAnswer)
        }
        _ => {
            let markdown = format!("run {kind}");
            let plan = item(kind, ItemBody::PlanProposal { markdown, state });
            (plan, ThreadStatus::NeedsAnswer)
        }
    };
    agent.put(asked).await;
    agent.status(status).await;
}

#[tokio::test]
async fn every_kind_of_ask_calls_the_owner_without_a_card() {
    let (mut lab, mut apple, _phone, _link) = ready(notes_only()).await;
    let (_thread, agent) = lab.chat("Queue").await;
    for kind in KINDS {
        put(&agent, kind).await;
        let note = apple.next().await;
        assert_eq!((note.event(), &*note.token), ("note", DEVICE), "{kind}");
        assert_eq!(note.body["item"], kind);
        assert!(note.calls(), "{kind}: {}", note.body);
    }
    apple.is_quiet().await;
    lab.stop().await;
}

#[tokio::test]
async fn every_kind_of_ask_calls_the_owner_on_a_card_and_past_a_dead_one() {
    for first in 0..KINDS.len() {
        let kind = |nth: usize| KINDS[(first + nth) % KINDS.len()];
        let (mut lab, mut apple, _phone, mut link) = ready(setup()).await;
        let (_thread, agent) = lab.chat("Queue").await;

        put(&agent, kind(0)).await;
        let start = apple.next().await;
        assert_eq!((start.event(), &*start.token), ("start", START));
        assert!(start.calls(), "{}: {}", kind(0), start.body);
        tell_pc(&mut link, with_card(&start)).await;

        put(&agent, kind(1)).await;
        let update = apple.next_that(Pushed::calls).await;
        assert_eq!((update.event(), &*update.token), ("update", CARD));

        apple.always_answers(CARD, 410, "Unregistered");
        put(&agent, kind(2)).await;
        let again = apple.next_that(|push| push.calls() && push.token != CARD);
        let again = again.await;
        assert_eq!((again.event(), &*again.token), ("start", START));
        lab.stop().await;
    }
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
    says_who_and_what_kind(&note);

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
    tell_pc(&mut link, notes_only()).await;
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
    let lab = lab_that_waits(Duration::from_millis(200)).await;
    let (mut lab, mut apple, _phone, _link) = ready_in(lab, notes_only()).await;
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
async fn a_new_ask_or_setup_does_not_wait_for_a_pause_to_end() {
    let lab = lab_that_waits(Duration::from_secs(600)).await;
    let (mut lab, mut apple, _phone, mut link) = ready_in(lab, notes_only()).await;
    let (_thread, agent) = lab.chat("Queue").await;
    let item = |push: Pushed| push.body["item"].as_str().unwrap().to_owned();
    apple.will_answer(503, "ServiceUnavailable");
    agent.put(permission("one", Decision::Pending)).await;
    agent.status(ThreadStatus::NeedsApproval).await;
    assert_eq!(item(apple.next().await), "one");
    apple.is_quiet().await;

    apple.will_answer(503, "ServiceUnavailable");
    agent.put(permission("two", Decision::Pending)).await;
    assert_eq!(item(apple.next().await), "one");
    apple.is_quiet().await;

    let quieter = PushSetup {
        sound: false,
        ..notes_only()
    };
    tell_pc(&mut link, quieter).await;
    assert_eq!(item(apple.next().await), "one");
    assert_eq!(item(apple.next().await), "two");
    apple.is_quiet().await;
    lab.stop().await;
}

#[tokio::test]
async fn an_ask_whose_card_apple_refuses_comes_as_a_notification() {
    let (mut lab, mut apple, _phone, mut link) = ready(setup()).await;
    let (_thread, agent) = lab.chat("Queue").await;
    agent.put(permission("one", Decision::Pending)).await;
    agent.status(ThreadStatus::NeedsApproval).await;
    let start = apple.next().await;
    tell_pc(&mut link, with_card(&start)).await;

    apple.always_answers(CARD, 429, "TooManyRequests");
    agent.put(permission("two", Decision::Pending)).await;
    let note = apple.next_that(|push| push.event() == "note").await;
    assert_eq!(note.token, DEVICE);
    assert_eq!(note.body["item"], "two");
    apple.is_quiet().await;
    lab.stop().await;
}

#[tokio::test]
async fn an_ask_that_waited_before_the_phone_paired_is_told() {
    let (mut lab, mut apple) = lab().await;
    give_key(&mut lab).await;
    let (_thread, agent) = lab.chat("Queue").await;
    agent.put(permission("one", Decision::Pending)).await;
    agent.status(ThreadStatus::NeedsApproval).await;
    let (_phone, mut link) = lab.phone().await;
    let mut home = link.watch_home().await;
    link.home_until(&mut home, |home| {
        home.iter().any(|session| !session.asks.is_empty())
    })
    .await;
    apple.is_quiet().await;

    tell_pc(&mut link, setup()).await;
    assert_eq!(apple.next().await.token, START);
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

#[tokio::test]
async fn files_that_wait_are_told_to_a_phone_with_the_app_closed() {
    let (mut lab, mut apple, phone, link) = ready(setup()).await;
    link.conn.close(0u32.into(), b"");
    while lab.status().await.phones[0].link != PhoneLink::Away {
        feresa_testing::look_again().await;
    }
    let mut files = Vec::new();
    for name in ["a.txt", "b.txt"] {
        let file = lab.folders.path().join(name);
        std::fs::write(&file, name).unwrap();
        files.push(file.to_str().unwrap().to_owned());
    }
    let phone_id = phone.id();
    let params = PhoneSendFilesParams { phone_id, files };
    lab.window.call::<PhoneSendFiles>(params).await.unwrap();
    let note = apple.next().await;
    assert_eq!((note.event(), &*note.token), ("note", DEVICE));
    assert_eq!(note.body["files"], true);
    assert!(note.text().contains("2 files wait"), "{}", note.text());
    assert!(!note.body.to_string().contains("a.txt"));
    apple.is_quiet().await;
    lab.stop().await;
}
