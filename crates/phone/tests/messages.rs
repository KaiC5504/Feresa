//! Messages, pictures and what else the phone asks for in a chat, against a PC in the same
//! process.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{OnAnswer, Pc, TestPhone, soon, until};
use feresa_phone::{NewPicture, Phone, PhoneError, TakenBack, new_key};
use feresa_phone_protocol::{
    About, Event, MOST_PICTURE_BYTES, PICTURE_PART, Request, Row, RowBody,
};
use tempfile::tempdir;

fn picture(size: usize) -> NewPicture {
    NewPicture {
        media_type: "image/jpeg".into(),
        data: (0..size).map(|n| (n % 251) as u8).collect(),
    }
}

async fn get(phone: &Phone) -> Vec<u8> {
    let picture = phone.picture("chat".into(), "pic".into());
    soon(picture).await.unwrap()
}

async fn send(phone: &Phone, text: &str, within_ms: u64) -> Result<(), PhoneError> {
    soon(phone.send("chat".into(), text.into(), Vec::new(), within_ms)).await
}

fn waiting(phone: &Phone) -> Vec<String> {
    let waiting = phone.waiting_messages("chat".into());
    waiting.into_iter().map(|message| message.text).collect()
}

fn texts(pc: &Pc) -> Vec<String> {
    let said = pc.said();
    said.messages
        .iter()
        .map(|(_, text, _)| text.clone())
        .collect()
}

fn sends(pc: &Pc) -> usize {
    pc.count(|request| matches!(request, Request::Send { .. }))
}

fn shown(send_id: &str, text: &str) -> Row {
    Row {
        id: send_id.into(),
        at_ms: 1,
        title: text.into(),
        body: RowBody::You {
            text: text.into(),
            pictures: 0,
            picture_ids: Vec::new(),
            files: Vec::new(),
            queued: false,
        },
    }
}

#[tokio::test]
async fn a_message_waits_in_the_chat_until_the_page_shows_it() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    soon(phone.open_chat("chat".into())).await.unwrap();
    send(&phone, "hello", 10_000).await.unwrap();
    assert_eq!(waiting(&phone), ["hello"]);

    let send_id = pc.said().messages[0].0.clone();
    pc.tell(Event::Rows {
        thread_id: "chat".into(),
        after: Some("b".into()),
        rows: vec![shown(&send_id, "hello")],
    });
    until("the page shows it", || waiting(&phone).is_empty()).await;
    assert_eq!(phone.row_texts("chat").len(), 3);
}

#[tokio::test]
async fn the_next_message_goes_once_the_page_shows_the_first() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    soon(phone.open_chat("chat".into())).await.unwrap();
    pc.said().on_send = OnAnswer::Nothing;
    for text in ["first", "second"] {
        assert_eq!(send(&phone, text, 1).await, Err(PhoneError::OutOfReach));
    }
    until("the first is on its way", || sends(&pc) == 1).await;
    let send_id = phone.waiting_messages("chat".into())[0].send_id.clone();
    pc.said().on_send = OnAnswer::Confirm;
    pc.tell(Event::Rows {
        thread_id: "chat".into(),
        after: Some("b".into()),
        rows: vec![shown(&send_id, "first")],
    });
    until("the second went too", || texts(&pc) == ["second"]).await;
    assert_eq!(pc.said().connections, 1);
}

#[tokio::test]
async fn a_message_cut_short_goes_again_and_arrives_once() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    pc.said().on_send = OnAnswer::DecideThenBreak;
    let pictures = vec![picture(PICTURE_PART + 5), picture(3)];
    let sent = phone.send("chat".into(), "look".into(), pictures.clone(), 10_000);
    soon(sent).await.unwrap();
    assert_eq!(sends(&pc), 2);
    let said = pc.said();
    let [(_, text, got)] = &said.messages[..] else {
        panic!("it arrived {} times", said.messages.len());
    };
    assert_eq!(text, "look");
    assert!(pictures.iter().map(|picture| &picture.data).eq(got));
}

#[tokio::test]
async fn messages_kept_when_the_app_ends_go_later_in_their_order() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    let phone = TestPhone::connected(dir.path(), &key, &pc).await;
    pc.said().on_send = OnAnswer::Nothing;
    let first = phone.send("chat".into(), "first".into(), vec![picture(9)], 300);
    assert_eq!(soon(first).await, Err(PhoneError::OutOfReach));
    until("the first is on its way", || sends(&pc) == 1).await;
    assert_eq!(
        send(&phone, "second", 300).await,
        Err(PhoneError::OutOfReach)
    );
    assert_eq!(sends(&pc), 1, "the second waits for the first");
    drop(phone);

    pc.said().on_send = OnAnswer::Confirm;
    let phone = TestPhone::new(dir.path(), &key);
    assert_eq!(waiting(&phone), ["first", "second"]);
    soon(phone.connect()).await;
    until("the PC has both", || texts(&pc) == ["first", "second"]).await;
    assert_eq!(pc.said().messages[0].2, [picture(9).data]);
    until("they wait no more", || waiting(&phone).is_empty()).await;
    let left = || {
        std::fs::read_dir(dir.path().join("outgoing"))
            .unwrap()
            .count()
    };
    until("the picture is not kept", || left() == 0).await;
}

#[tokio::test]
async fn a_refused_message_is_told_and_can_be_taken_back() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    let phone = TestPhone::connected(dir.path(), &key, &pc).await;
    pc.said().on_send = OnAnswer::Refuse;
    let sent = phone.send("chat".into(), "no".into(), vec![picture(9)], 10_000);
    assert_eq!(soon(sent).await, Err(PhoneError::NotFound));
    until("the listener knows", || {
        *phone.ears.unsent.lock().unwrap() == [("chat".to_owned(), PhoneError::NotFound)]
    })
    .await;
    until("it is kept as refused", || {
        let saved = std::fs::read_to_string(dir.path().join("messages.json"));
        saved.is_ok_and(|saved| saved.contains("\"refused\""))
    })
    .await;
    drop(phone);

    let phone = TestPhone::new(dir.path(), &key);
    soon(phone.connect()).await;
    phone.wait_for_home().await;
    let kept = phone.waiting_messages("chat".into());
    assert!(kept[0].refused.is_some(), "{kept:?}");
    pc.said().on_send = OnAnswer::Confirm;
    send(&phone, "another", 10_000).await.unwrap();
    assert_eq!(texts(&pc), ["another"], "it does not go by itself");
    let back = TakenBack {
        text: "no".into(),
        pictures: vec![picture(9)],
    };
    assert_eq!(phone.take_back(kept[0].send_id.clone()), Some(back));
    assert_eq!(phone.take_back(kept[0].send_id.clone()), None);
    assert!(waiting(&phone).is_empty());
}

#[tokio::test]
async fn a_message_the_pc_is_too_busy_for_goes_again() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    pc.said().on_send = OnAnswer::Busy;
    let sent = phone.send("chat".into(), "hello".into(), vec![picture(9)], 10_000);
    soon(sent).await.unwrap();
    assert_eq!((sends(&pc), texts(&pc).len()), (2, 1));
}

#[tokio::test]
async fn a_message_a_day_old_is_not_sent_any_more() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    let phone = TestPhone::connected(dir.path(), &key, &pc).await;
    pc.said().on_send = OnAnswer::Nothing;
    assert_eq!(send(&phone, "old", 300).await, Err(PhoneError::OutOfReach));
    drop(phone);
    pc.said().on_send = OnAnswer::Confirm;
    let phone = TestPhone::new(dir.path(), &key);
    phone.sleep_for(Duration::from_secs(25 * 60 * 60));
    soon(phone.connect()).await;
    phone.wait_for_home().await;
    until("it is given up", || {
        phone.waiting_messages("chat".into())[0].refused.is_some()
    })
    .await;
    send(&phone, "new", 10_000).await.unwrap();
    assert_eq!(texts(&pc), ["new"]);
}

#[tokio::test]
async fn pictures_too_big_to_send_are_refused_at_once() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    let big = vec![picture(MOST_PICTURE_BYTES / 2), picture(MOST_PICTURE_BYTES)];
    let sent = soon(phone.send("chat".into(), "big".into(), big, 10_000)).await;
    assert!(matches!(sent, Err(PhoneError::Failed { .. })), "{sent:?}");
    assert!(waiting(&phone).is_empty());
}

#[tokio::test]
async fn a_picture_is_fetched_in_parts_and_kept() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    let phone = TestPhone::connected(dir.path(), &key, &pc).await;
    let whole = picture(2 * PICTURE_PART + 7).data;
    pc.said().picture = whole.clone();
    assert_eq!(get(&phone).await, whole);
    let asked = || pc.count(|request| matches!(request, Request::Picture { .. }));
    assert_eq!(asked(), 3);
    drop(phone);
    let phone = TestPhone::new(dir.path(), &key);
    assert_eq!(get(&phone).await, whole);
    assert_eq!(asked(), 3);

    soon(phone.unpair()).await;
    assert!(!dir.path().join("pictures").exists());
}

#[tokio::test]
async fn an_act_connects_by_itself_and_says_when_the_pc_is_gone() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    drop(TestPhone::paired(dir.path(), &key, &pc).await);
    let phone = TestPhone::new(dir.path(), &key);
    soon(phone.stop("chat".into())).await.unwrap();
    assert_eq!(pc.count(|r| matches!(r, Request::Stop { .. })), 1);
    let diff = soon(phone.diff("chat".into(), "gone.rs".into())).await;
    assert_eq!(diff, Err(PhoneError::NotFound));
    until("the connection is let go", || pc.said().open_now == 0).await;
    soon(pc.endpoint.close()).await;
    let stopped = soon(phone.stop("chat".into())).await;
    assert_eq!(stopped, Err(PhoneError::OutOfReach));
}

#[tokio::test]
async fn acts_one_after_the_other_never_meet_a_connection_being_let_go() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    drop(TestPhone::paired(dir.path(), &key, &pc).await);
    let phone = TestPhone::new(dir.path(), &key);
    for act in 1..=40 {
        let stopped = soon(phone.stop("chat".into())).await;
        assert_eq!(stopped, Ok(()), "act {act}");
    }
    assert_eq!(pc.count(|r| matches!(r, Request::Stop { .. })), 40);
}

#[tokio::test]
async fn an_act_cut_off_is_not_done_again() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    let library: Arc<Phone> = phone.phone.clone();
    pc.said().breaks_on_stop = true;
    assert_eq!(
        soon(library.stop("chat".into())).await,
        Err(PhoneError::OutOfReach)
    );
    until("it is connected again", || pc.said().connections == 2).await;
    phone.wait_for_home().await;
    send(&phone, "after", 10_000).await.unwrap();
    assert_eq!(pc.count(|r| matches!(r, Request::Stop { .. })), 1);
}

#[tokio::test]
async fn what_the_sheet_says_follows_the_pc_and_is_kept() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    let phone = TestPhone::connected(dir.path(), &key, &pc).await;
    soon(phone.open_chat("chat".into())).await.unwrap();
    let about = About {
        can_stop: true,
        model: Some("one".into()),
        ..About::default()
    };
    pc.tell(Event::ChatAbout {
        thread_id: "chat".into(),
        about: about.clone(),
    });
    let says = |phone: &TestPhone| phone.saved_chat("chat".into()).and_then(|page| page.about);
    until("the page has it", || says(&phone) == Some(about.clone())).await;
    phone.close_chat("chat".into());
    drop(phone);
    let phone = TestPhone::new(dir.path(), &key);
    assert_eq!(says(&phone), Some(about));
}
