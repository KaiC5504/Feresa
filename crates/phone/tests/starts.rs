//! Sessions started from the phone, against a PC in the same process.

mod common;

use common::{OnAnswer, Pc, TestPhone, soon, start_options, until};
use feresa_phone::{NewPicture, Phone, PhoneError, SessionPicks, new_key};
use feresa_phone_protocol::{IssueLink, Request, RowBody};
use tempfile::tempdir;

fn picks() -> SessionPicks {
    SessionPicks {
        device: None,
        project_id: "project".into(),
        project: "Feresa".into(),
        worktree: true,
        issue: Some(IssueLink {
            number: 7,
            title: "Seven".into(),
            url: "https://example.com/7".into(),
        }),
        model: Some("opus".into()),
        effort: Some("high".into()),
        mode: Some("auto".into()),
    }
}

async fn start(phone: &Phone, text: &str, pictures: Vec<NewPicture>) -> String {
    let started = phone.start(picks(), text.into(), pictures, None);
    soon(started).await.unwrap()
}

fn starts(pc: &Pc) -> usize {
    pc.count(|request| matches!(request, Request::Start { .. }))
}

fn said(phone: &TestPhone, thread_id: &str) -> Vec<String> {
    let page = phone.saved_chat(thread_id.into()).unwrap();
    page.rows
        .into_iter()
        .filter_map(|row| match row.body {
            RowBody::You { text, .. } => Some(text),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_start_cut_short_goes_again_and_makes_one_session() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    pc.said().on_send = OnAnswer::DecideThenBreak;
    let picture = NewPicture {
        media_type: "image/jpeg".into(),
        data: vec![1, 2, 3],
    };
    let thread_id = start(&phone, "go", vec![picture]).await;
    let opened = soon(phone.open_chat(thread_id.clone())).await.unwrap();
    assert_eq!(opened.thread_id, thread_id);
    until("the chat is there", || said(&phone, &thread_id) == ["go"]).await;
    assert!(phone.waiting_messages(thread_id.clone()).is_empty());
    assert_eq!(starts(&pc), 2);
    let pc = pc.said();
    let [(_, session, text)] = &pc.starts[..] else {
        panic!("{} sessions were made", pc.starts.len());
    };
    assert_eq!((&*session.thread_id, &**text), (&*thread_id, "go"));
    let wanted = picks();
    assert_eq!(session.project_id, wanted.project_id);
    assert_eq!((session.worktree, &session.issue), (true, &wanted.issue));
    assert_eq!(session.model, wanted.model);
    assert_eq!(session.effort, wanted.effort);
    assert_eq!(session.mode, wanted.mode);
}

#[tokio::test]
async fn a_session_being_made_shows_its_message_and_holds_up_no_other_chat() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    pc.said().makes_slowly = true;
    let thread_id = start(&phone, "go", Vec::new()).await;
    until("the PC is asked", || starts(&pc) == 1).await;
    let page = phone.saved_chat(thread_id.clone()).unwrap();
    assert_eq!((&*page.title, &*page.project), ("New session", "Feresa"));
    let waiting = phone.waiting_messages(thread_id.clone());
    assert_eq!((&*waiting[0].text, waiting[0].starts), ("go", true));

    let sent = phone.send("chat".into(), "meanwhile".into(), Vec::new(), None, 10_000);
    soon(sent).await.unwrap();
    assert_eq!(pc.said().messages.len(), 1);
    let asked = |request: &Request| matches!(request, Request::OpenChat { thread_id: id, .. } if *id == thread_id);
    assert_eq!(pc.count(asked), 0, "the PC does not have that chat yet");
}

#[tokio::test]
async fn a_start_the_pc_refuses_comes_back_as_it_was() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    pc.said().on_send = OnAnswer::Refuse;
    let thread_id = start(&phone, "go", Vec::new()).await;
    let told = (thread_id.clone(), PhoneError::UpdatePc { device: None });
    until("the owner is told", || {
        phone.ears.unsent.lock().unwrap().contains(&told)
    })
    .await;
    let waiting = phone.waiting_messages(thread_id.clone());
    assert_eq!(
        waiting[0].refused,
        Some(PhoneError::UpdatePc { device: None }.to_string())
    );
    let back = phone.take_back(waiting[0].send_id.clone()).unwrap();
    let same = SessionPicks {
        device: Some(pc.endpoint.id().to_string()),
        ..picks()
    };
    assert_eq!((&*back.text, back.picks), ("go", Some(same)));
    assert!(phone.home().waiting.is_empty());
    assert_eq!(starts(&pc), 1);
}

#[tokio::test]
async fn a_session_left_while_the_pc_is_away_starts_once_it_is_back() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    let phone = TestPhone::connected(dir.path(), &key, &pc).await;
    soon(pc.endpoint.close()).await;
    until("the PC is gone", || !phone.is_connected()).await;
    let thread_id = start(&phone, "later", Vec::new()).await;
    assert!(phone.home().waiting[0].can_change);
    drop(phone);
    let phone = TestPhone::new(dir.path(), &key);
    assert_eq!(phone.home().waiting[0].thread_id, thread_id);
    let pc = pc.again().await;
    assert!(soon(phone.deliver(15_000)).await, "it still waits");
    assert_eq!(pc.said().starts.len(), 1);
    assert_eq!(pc.said().starts[0].2, "later");
}

#[tokio::test]
async fn what_a_session_can_start_with_is_kept_until_the_phone_is_unpaired() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    let phone = TestPhone::connected(dir.path(), &key, &pc).await;
    assert_eq!(phone.saved_start_options(None), None);
    assert_eq!(soon(phone.start_options(None)).await, Ok(start_options()));
    let found = soon(phone.issues(None, "project".into(), "red".into())).await;
    assert_eq!(found.unwrap()[0].title, "red");
    drop(phone);
    let phone = TestPhone::new(dir.path(), &key);
    assert_eq!(phone.saved_start_options(None), Some(start_options()));
    soon(phone.unpair()).await;
    assert_eq!(phone.saved_start_options(None), None);
}
