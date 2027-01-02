//! One phone and several devices, each reached by itself.

mod common;

use std::path::Path;
use std::time::Duration;

use common::{Off, OnAnswer, Pc, TestPhone, reply, session, soon, until};
use feresa_phone::{LinkState, NewFile, NewPicture, NewVideos, PhoneError, SessionPicks, new_key};
use feresa_phone_protocol::{Event, Group, HomeSession, NotifyTrouble, Request, RowBody};
use tempfile::tempdir;

const HERE: &str = "chat";
const THERE: &str = "laptop-chat";

/// A laptop with one session, whose chat is `THERE`, that knows no phone yet.
async fn laptop() -> Pc {
    let laptop = Pc::new().await;
    {
        let mut said = laptop.said();
        said.name = "Laptop".into();
        said.home = vec![on_the_laptop(5)];
        said.chats = [(THERE.into(), vec![reply("r", "from the laptop")])].into();
    }
    laptop
}

fn on_the_laptop(at_ms: i64) -> HomeSession {
    HomeSession {
        thread_id: THERE.into(),
        at_ms,
        ..session("two", Group::Working, Vec::new())
    }
}

/// A phone that read the PC's code and knows the laptop from there.
async fn with_both(dir: &Path, key: &[u8]) -> (TestPhone, Pc, Pc) {
    let (pc, laptop) = (Pc::new().await, laptop().await);
    pc.said().others = vec![laptop.as_other()];
    let phone = TestPhone::paired(dir, key, &pc).await;
    let id = pc.said().paired[0];
    laptop.said().paired.push(id);
    soon(phone.connect()).await;
    all_there(&phone).await;
    (phone, pc, laptop)
}

async fn all_there(phone: &TestPhone) {
    until("both devices told their Home", || {
        let devices = phone.devices();
        devices.len() == 2 && devices.iter().all(|device| device.current)
    })
    .await;
}

fn names(phone: &TestPhone) -> Vec<String> {
    let devices = phone.devices().into_iter();
    devices.map(|device| device.name).collect()
}

fn sessions(phone: &TestPhone) -> Vec<String> {
    let sessions = phone.home().sessions.into_iter();
    sessions.map(|session| session.session_id).collect()
}

fn sent_to(pc: &Pc) -> Vec<String> {
    let said = pc.said();
    said.messages
        .iter()
        .map(|(_, text, _)| text.clone())
        .collect()
}

fn on_that(device: &Pc) -> SessionPicks {
    SessionPicks {
        device: Some(device.endpoint.id().to_string()),
        project_id: "project".into(),
        project: "Feresa".into(),
        worktree: false,
        issue: None,
        model: None,
        effort: None,
        mode: None,
    }
}

#[tokio::test]
async fn every_device_is_reached_by_itself_and_home_is_one_list() {
    let dir = tempdir().unwrap();
    let (phone, pc, laptop) = with_both(dir.path(), &new_key()).await;
    let home = phone.home();
    assert_eq!(names(&phone), ["Desk", "Laptop"]);
    assert_eq!(
        home.devices.iter().map(|it| it.laptop).collect::<Vec<_>>(),
        [false, true]
    );
    assert_eq!(sessions(&phone), ["one", "two"]);
    assert_eq!(home.on["one"], pc.endpoint.id().to_string());
    assert_eq!(home.on["two"], laptop.endpoint.id().to_string());
    let cards = phone.cards();
    let of: Vec<&str> = cards.iter().map(|card| &*card.device).collect();
    assert_eq!(of, [&*home.on["one"], &*home.on["two"]]);

    soon(phone.open_chat(THERE.into())).await.unwrap();
    assert_eq!(phone.row_texts(THERE), ["from the laptop"]);
    assert_eq!(phone.device_of(THERE.into()).unwrap().name, "Laptop");
    soon(phone.send(THERE.into(), "there".into(), Vec::new(), None, 10_000))
        .await
        .unwrap();
    soon(phone.send(HERE.into(), "here".into(), Vec::new(), None, 10_000))
        .await
        .unwrap();
    assert_eq!(
        (sent_to(&pc), sent_to(&laptop)),
        (vec!["here".to_owned()], vec!["there".to_owned()])
    );
    soon(phone.start(on_that(&laptop), "begin".into(), Vec::new(), None))
        .await
        .unwrap();
    until("the laptop starts it", || laptop.said().starts.len() == 1).await;
    assert!(pc.said().starts.is_empty());
}

#[tokio::test]
async fn why_a_session_did_not_start_names_its_device() {
    let dir = tempdir().unwrap();
    let (phone, _pc, laptop) = with_both(dir.path(), &new_key()).await;
    laptop.said().on_send = OnAnswer::Refuse;
    let picks = on_that(&laptop);
    let thread_id = soon(phone.start(picks, "begin".into(), Vec::new(), None))
        .await
        .unwrap();
    let refused = || phone.waiting_messages(thread_id.clone())[0].refused.clone();
    until("the laptop refuses it", || refused().is_some()).await;
    assert_eq!(refused().unwrap(), "Update Feresa on Laptop to do this.");
}

#[tokio::test]
async fn a_message_for_a_device_that_is_off_waits_for_that_one() {
    let (dir, key) = (tempdir().unwrap(), new_key());
    let (phone, pc, laptop) = with_both(dir.path(), &key).await;
    drop(phone);
    let laptop_id = laptop.endpoint.id();
    let off = laptop.off().await;

    let phone = TestPhone::new(dir.path(), &key);
    assert_eq!(sessions(&phone), ["one", "two"], "both are kept");
    soon(phone.connect()).await;
    until("the laptop is away and the PC is not", || {
        let devices = phone.devices();
        devices[0].current && devices[1].link == LinkState::Away
    })
    .await;
    let sent = phone.send(THERE.into(), "later".into(), Vec::new(), None, 100);
    let error = soon(sent).await.unwrap_err();
    let device = Some("Laptop".to_owned());
    assert_eq!(error, PhoneError::OutOfReach { device });
    assert_eq!(error.to_string(), "Laptop can't be reached right now.");
    let waiting = phone.home().waiting;
    assert_eq!(waiting[0].device, laptop_id.to_string());
    assert!(matches!(phone.home().link, LinkState::Connected { .. }));

    let laptop = off.on().await;
    soon(phone.connect()).await;
    until("the laptop has it", || sent_to(&laptop) == ["later"]).await;
    assert!(sent_to(&pc).is_empty());
}

fn off(phone: &TestPhone) -> Vec<bool> {
    let devices = phone.devices().into_iter();
    devices.map(|device| device.off).collect()
}

#[tokio::test]
async fn a_device_that_is_off_is_known_to_be_from_the_start() {
    let (dir, key) = (tempdir().unwrap(), new_key());
    let (phone, _pc, laptop) = with_both(dir.path(), &key).await;
    assert_eq!(off(&phone), [false, false]);
    drop(phone);
    let gone = laptop.off().await;
    let phone = TestPhone::new(dir.path(), &key);
    soon(phone.connect()).await;
    until("the laptop is off", || off(&phone) == [false, true]).await;
    drop(phone);

    let phone = TestPhone::new(dir.path(), &key);
    assert_eq!(phone.devices()[1].link, LinkState::Connecting);
    assert_eq!(off(&phone), [false, true]);
    let _laptop = gone.on().await;
    soon(phone.connect()).await;
    all_there(&phone).await;
    assert_eq!(off(&phone), [false, false]);
    drop(phone);
    let phone = TestPhone::new(dir.path(), &key);
    assert_eq!(off(&phone), [false, false]);
}

#[tokio::test]
async fn each_device_says_why_it_cannot_notify_this_phone() {
    let dir = tempdir().unwrap();
    let (pc, laptop) = (Pc::new().await, laptop().await);
    pc.said().others = vec![laptop.as_other()];
    pc.said().trouble = Some(Some(NotifyTrouble::NoKey));
    laptop.said().trouble = Some(Some(NotifyTrouble::AppleAway));
    let phone = TestPhone::paired(dir.path(), &new_key(), &pc).await;
    let id = pc.said().paired[0];
    laptop.said().paired.push(id);
    soon(phone.connect()).await;
    let troubles = || {
        let devices = phone.devices().into_iter();
        let troubles = devices.map(|device| device.notify_trouble);
        troubles.collect::<Vec<_>>()
    };
    let both = [Some(NotifyTrouble::NoKey), Some(NotifyTrouble::AppleAway)];
    until("both said why", || troubles() == both).await;

    pc.tell(Event::Notify { trouble: None });
    until("the PC can", || troubles() == [None, both[1]]).await;
    until("the listener knows", || {
        let homes = phone.ears.homes.lock().unwrap();
        homes.last().is_some_and(|home| {
            let devices = home.devices.iter();
            let troubles = devices.map(|device| device.notify_trouble);
            troubles.eq([None, both[1]])
        })
    })
    .await;

    // Put back to a Feresa that says nothing of it.
    laptop.said().trouble = None;
    phone.sleep_for(Duration::from_secs(60));
    until("the laptop says nothing", || troubles() == [both[0], None]).await;
}

#[tokio::test]
async fn a_device_nobody_tells_of_any_more_goes_with_its_chats() {
    let dir = tempdir().unwrap();
    let (phone, pc, laptop) = with_both(dir.path(), &new_key()).await;
    soon(phone.open_chat(THERE.into())).await.unwrap();
    let kept = || {
        std::fs::read_dir(dir.path().join("devices"))
            .unwrap()
            .count()
    };
    assert_eq!(kept(), 1);
    pc.tell(Event::Devices {
        devices: Vec::new(),
    });
    until("the laptop is gone", || names(&phone) == ["Desk"]).await;
    until("its chat is closed", || {
        *phone.ears.gone.lock().unwrap() == [THERE]
    })
    .await;
    until("the listener knows", || {
        let homes = phone.ears.homes.lock().unwrap();
        homes.last().is_some_and(|home| home.devices.len() == 1)
    })
    .await;
    assert_eq!((sessions(&phone), kept()), (vec!["one".to_owned()], 0));
    until("its connection is over", || laptop.said().open_now == 0).await;
    assert_eq!(laptop.count(|r| *r == Request::Unpair {}), 0);

    pc.tell(Event::Devices {
        devices: vec![laptop.as_other()],
    });
    all_there(&phone).await;
}

#[tokio::test]
async fn a_device_that_does_not_know_the_phone_goes_alone() {
    let dir = tempdir().unwrap();
    let (phone, pc, laptop) = with_both(dir.path(), &new_key()).await;
    laptop.said().paired.clear();
    phone.sleep_for(Duration::from_secs(60));
    until("the laptop is gone", || names(&phone) == ["Desk"]).await;
    until("the PC is back", || phone.devices()[0].current).await;
    assert!(pc.said().connections >= 2);
}

#[tokio::test]
async fn removed_where_its_code_was_read_the_phone_is_paired_with_none() {
    let dir = tempdir().unwrap();
    let (phone, pc, laptop) = with_both(dir.path(), &new_key()).await;
    let _off = laptop.off().await;
    pc.said().paired.clear();
    phone.sleep_for(Duration::from_secs(60));
    until("both are gone", || !phone.is_paired()).await;
    until("the app offers to pair anew", || {
        let homes = phone.ears.homes.lock().unwrap();
        homes.last().unwrap().link == LinkState::Unpaired
    })
    .await;
    assert!(phone.devices().is_empty() && phone.home().sessions.is_empty());
}

#[tokio::test]
async fn after_a_pause_every_device_is_connected_anew_once() {
    let dir = tempdir().unwrap();
    let (phone, pc, laptop) = with_both(dir.path(), &new_key()).await;
    phone.sleep_for(Duration::from_secs(60));
    until("both have a new connection", || {
        pc.said().connections == 2 && laptop.said().connections == 2
    })
    .await;
    all_there(&phone).await;
    feresa_testing::pause(
        Duration::from_secs(1),
        "a second new connection would only come later",
    )
    .await;
    assert_eq!((pc.said().connections, laptop.said().connections), (2, 2));
}

#[tokio::test]
async fn unpairing_tells_every_device_and_leaves_nothing() {
    let (dir, key) = (tempdir().unwrap(), new_key());
    let (phone, pc, laptop) = with_both(dir.path(), &key).await;
    assert!(soon(phone.unpair()).await);
    for one in [&pc, &laptop] {
        assert_eq!(one.count(|r| *r == Request::Unpair {}), 1);
    }
    assert!(!phone.is_paired() && phone.home().sessions.is_empty());
    drop(phone);
    let again = TestPhone::new(dir.path(), &key);
    assert!(!again.is_paired() && again.devices().is_empty());
}

#[tokio::test]
async fn a_notification_says_which_device_a_new_chat_is_on() {
    let dir = tempdir().unwrap();
    let (phone, _pc, laptop) = with_both(dir.path(), &new_key()).await;
    let new = "new-chat";
    let row = reply("n", "just begun");
    laptop.said().chats.insert(new.into(), vec![row]);
    let id = laptop.endpoint.id().to_string();
    phone.is_on(new.into(), id, None);
    let page = soon(phone.open_chat(new.into())).await.unwrap();
    assert!(matches!(&page.rows[0].body, RowBody::Reply { text, .. } if text == "just begun"));
}

/// The PC's session, in the group and as many moves later.
fn moved(group: Group, moved_to: Option<&str>, epoch: u64) -> HomeSession {
    HomeSession {
        moved_to: moved_to.map(Into::into),
        epoch: Some(epoch),
        ..session("one", group, Vec::new())
    }
}

/// The session of the PC runs on the laptop from now on.
fn arrive(laptop: &Pc) {
    let mut said = laptop.said();
    said.home.push(moved(Group::Working, None, 1));
    let rows = vec![reply("a", "one"), reply("c", "on the laptop")];
    said.chats.insert(HERE.into(), rows);
}

/// A phone that was away as the PC's session went to the laptop and the PC was shut down. It
/// holds the PC's last word from before that.
async fn away_for_a_move(dir: &Path, key: &[u8]) -> (TestPhone, Off, String, Pc) {
    let (phone, pc, laptop) = with_both(dir, key).await;
    pc.tell(Event::Home {
        changed: vec![moved(Group::Working, None, 0)],
        removed: Vec::new(),
    });
    until("the phone has the PC's last word", || {
        let home = phone.home();
        home.sessions.iter().any(|it| it.epoch == Some(0))
    })
    .await;
    soon(phone.open_chat(HERE.into())).await.unwrap();
    phone.close_chat(HERE.into());
    drop(phone);
    let pc_id = pc.endpoint.id().to_string();
    let off = pc.off().await;
    arrive(&laptop);
    (TestPhone::new(dir, key), off, pc_id, laptop)
}

#[tokio::test]
async fn a_session_that_moved_while_the_phone_was_away_is_on_its_new_device() {
    let (dir, key) = (tempdir().unwrap(), new_key());
    let (phone, _off, pc_id, laptop) = away_for_a_move(dir.path(), &key).await;
    let laptop_id = laptop.endpoint.id().to_string();
    assert_eq!(phone.home().on["one"], pc_id, "nobody has told yet");

    // As from a tap on a notification of before the move.
    phone.is_on(HERE.into(), pc_id, Some(1));
    soon(phone.connect()).await;
    until("the laptop told its Home", || phone.devices()[1].current).await;
    let home = phone.home();
    assert_eq!(home.on["one"], laptop_id);
    assert_eq!(sessions(&phone).len(), 2, "it is listed once");
    assert_eq!(phone.device_of(HERE.into()).unwrap().name, "Laptop");
    soon(phone.open_chat(HERE.into())).await.unwrap();
    assert_eq!(phone.row_texts(HERE), ["one", "on the laptop"]);
    soon(phone.send(HERE.into(), "go on".into(), Vec::new(), None, 10_000))
        .await
        .unwrap();
    assert_eq!(sent_to(&laptop), ["go on"]);
    drop(phone);

    let phone = TestPhone::new(dir.path(), &key);
    assert_eq!(phone.home().on["one"], laptop_id, "it is kept");
}

/// The same, once the app has shown the session on the laptop and it was deleted there.
async fn deleted_after_a_move(dir: &Path, key: &[u8]) -> (TestPhone, Off, Pc) {
    let (phone, pc, _, laptop) = away_for_a_move(dir, key).await;
    let laptop_id = laptop.endpoint.id().to_string();
    soon(phone.connect()).await;
    until("the app shows it on the laptop", || {
        let homes = phone.ears.homes.lock().unwrap();
        let on = homes.last().and_then(|home| home.on.get("one"));
        on == Some(&laptop_id)
    })
    .await;
    laptop.said().home.retain(|it| it.session_id != "one");
    laptop.tell(Event::Home {
        changed: Vec::new(),
        removed: vec!["one".into()],
    });
    until("the laptop has it no more", || {
        phone.home().on.get("one") != Some(&laptop_id)
    })
    .await;
    (phone, pc, laptop)
}

#[tokio::test]
async fn a_session_deleted_where_it_went_does_not_come_back_where_it_was() {
    let (dir, key) = (tempdir().unwrap(), new_key());
    let (phone, pc, laptop) = deleted_after_a_move(dir.path(), &key).await;
    assert_eq!(sessions(&phone), ["two"]);
    assert_eq!(soon(phone.delete_session("one".into())).await, Ok(None));
    drop(phone);
    let phone = TestPhone::new(dir.path(), &key);
    assert_eq!(sessions(&phone), ["two"], "it is back after a start");

    // The PC goes on listing what has left it.
    let pc = pc.on().await;
    pc.said().home = vec![moved(Group::Quiet, Some("Laptop"), 1)];
    soon(phone.connect()).await;
    all_there(&phone).await;
    drop(phone);
    let _laptop = laptop.off().await;
    let phone = TestPhone::new(dir.path(), &key);
    soon(phone.connect()).await;
    until("only the PC is there", || {
        phone.devices()[0].current && off(&phone) == [false, true]
    })
    .await;
    assert_eq!(sessions(&phone), ["two"], "the PC brought it back");

    pc.tell(Event::Home {
        changed: vec![moved(Group::Quiet, Some("Third"), 3)],
        removed: Vec::new(),
    });
    until("it was back and went on", || sessions(&phone).len() == 2).await;
}

#[tokio::test]
async fn a_session_its_device_has_counts_whatever_was_seen_elsewhere() {
    let (dir, key) = (tempdir().unwrap(), new_key());
    let (phone, pc, _laptop) = deleted_after_a_move(dir.path(), &key).await;
    assert_eq!(sessions(&phone), ["two"]);
    let pc = pc.on().await;
    pc.said().home = vec![moved(Group::Quiet, None, 0)];
    soon(phone.connect()).await;
    until("the PC tells of it", || sessions(&phone).len() == 2).await;
}

#[tokio::test]
async fn a_notification_tells_of_a_move_before_home_does() {
    let (dir, key) = (tempdir().unwrap(), new_key());
    let (phone, _off, _, laptop) = away_for_a_move(dir.path(), &key).await;
    assert_eq!(phone.device_of(HERE.into()).unwrap().name, "Desk");
    phone.sleep_for(Duration::from_secs(1));
    phone.is_on(HERE.into(), laptop.endpoint.id().to_string(), None);
    assert_eq!(phone.device_of(HERE.into()).unwrap().name, "Laptop");
    soon(phone.open_chat(HERE.into())).await.unwrap();
    assert_eq!(phone.row_texts(HERE), ["one", "on the laptop"]);
}

#[tokio::test]
async fn an_open_chat_goes_on_from_the_device_its_session_moved_to() {
    goes_on(HERE).await;
}

#[tokio::test]
async fn so_does_an_open_chat_that_home_does_not_name() {
    goes_on("beside").await;
}

/// The chat is one of the PC's session, whose row on Home names `HERE`.
async fn goes_on(chat: &str) {
    let dir = tempdir().unwrap();
    let (phone, pc, laptop) = with_both(dir.path(), &new_key()).await;
    let rows = vec![reply("a", "one")];
    pc.said().chats.insert(chat.into(), rows);
    soon(phone.open_chat(chat.into())).await.unwrap();
    arrive(&laptop);
    let rows = vec![reply("a", "one"), reply("c", "on the laptop")];
    laptop.said().chats.insert(chat.into(), rows);
    laptop.tell(Event::Home {
        changed: vec![moved(Group::Working, None, 1)],
        removed: Vec::new(),
    });
    pc.tell(Event::Home {
        changed: vec![moved(Group::Quiet, Some("Laptop"), 1)],
        removed: Vec::new(),
    });
    let laptop_id = laptop.endpoint.id().to_string();
    // It is on neither once the PC has told and the laptop has not.
    until("Home says so", || {
        phone.home().on.get("one") == Some(&laptop_id)
    })
    .await;
    soon(phone.open_chat(chat.into())).await.unwrap();
    assert_eq!(phone.device_of(chat.into()).unwrap().name, "Laptop");
    assert_eq!(phone.row_texts(chat), ["one", "on the laptop"]);
    soon(phone.send(chat.into(), "go on".into(), Vec::new(), None, 10_000))
        .await
        .unwrap();
    assert_eq!((sent_to(&pc).len(), sent_to(&laptop).len()), (0, 1));
    let closed = Request::CloseChat {
        thread_id: chat.into(),
    };
    until("the PC need not tell of it", || {
        pc.count(|r| *r == closed) == 1
    })
    .await;
}

#[tokio::test]
async fn a_session_that_moved_shows_only_until_its_new_device_has_told() {
    let (dir, key) = (tempdir().unwrap(), new_key());
    let (phone, pc, laptop) = with_both(dir.path(), &key).await;
    pc.tell(Event::Home {
        changed: vec![moved(Group::Quiet, Some("Laptop"), 1)],
        removed: Vec::new(),
    });
    until("the laptop says it has no such session", || {
        sessions(&phone) == ["two"]
    })
    .await;
    assert!(!phone.home().on.contains_key("one"), "it is on none");
    drop(phone);

    let _off = laptop.off().await;
    pc.said().home = vec![moved(Group::Quiet, Some("Laptop"), 1)];
    let phone = TestPhone::new(dir.path(), &key);
    soon(phone.connect()).await;
    until("the PC told its Home", || phone.devices()[0].current).await;
    assert_eq!(sessions(&phone), ["two", "one"], "where it went is unknown");
}

/// Keeps a message for the chat while its device is out of reach.
async fn keep(phone: &TestPhone, text: &str, pictures: Vec<NewPicture>) {
    let sent = phone.send(HERE.into(), text.into(), pictures, None, 0);
    soon(sent).await.unwrap_err();
}

fn sends(pc: &Pc) -> usize {
    pc.count(|r| matches!(r, Request::Send { .. }))
}

/// What waits, with the device it waits for.
fn waiting(phone: &TestPhone) -> Vec<(String, String)> {
    let waiting = phone.home().waiting.into_iter();
    waiting.map(|it| (it.text, it.device)).collect()
}

#[tokio::test]
async fn messages_for_a_device_their_session_has_left_go_to_its_new_one() {
    let (dir, key) = (tempdir().unwrap(), new_key());
    let (phone, off, pc_id, laptop) = away_for_a_move(dir.path(), &key).await;
    let picture = NewPicture {
        media_type: "image/png".into(),
        data: vec![7; 300_000],
    };
    keep(&phone, "first", vec![picture.clone()]).await;
    keep(&phone, "second", Vec::new()).await;
    keep(&phone, "third", Vec::new()).await;
    let for_the_pc = |text: &str| (text.to_owned(), pc_id.clone());
    let all = ["first", "second", "third"].map(for_the_pc);
    assert_eq!(waiting(&phone), all);
    drop(phone);

    let phone = TestPhone::new(dir.path(), &key);
    soon(phone.connect()).await;
    until("the laptop has them", || sent_to(&laptop).len() == 3).await;
    assert_eq!(sent_to(&laptop), ["first", "second", "third"]);
    assert_eq!(laptop.said().messages[0].2, [picture.data]);
    until("none waits", || waiting(&phone).is_empty()).await;

    let pc = off.on().await;
    soon(phone.connect()).await;
    until("the PC is back", || phone.devices()[0].current).await;
    assert_eq!((sends(&pc), sends(&laptop)), (0, 3));
}

#[tokio::test]
async fn a_message_the_old_device_may_have_goes_to_that_one_alone() {
    let dir = tempdir().unwrap();
    let (phone, pc, laptop) = with_both(dir.path(), &new_key()).await;
    let pc_id = pc.endpoint.id().to_string();
    pc.said().on_send = OnAnswer::Nothing;
    keep(&phone, "maybe", Vec::new()).await;
    until("the PC was sent it", || sends(&pc) == 1).await;
    keep(&phone, "after", Vec::new()).await;
    let off = pc.off().await;
    arrive(&laptop);
    laptop.tell(Event::Home {
        changed: vec![moved(Group::Working, None, 1)],
        removed: Vec::new(),
    });
    until("the laptop has the other", || sent_to(&laptop) == ["after"]).await;
    let old = [("maybe".to_owned(), pc_id)];
    until("only the PC's own waits", || waiting(&phone) == old).await;

    let pc = off.on().await;
    pc.said().on_send = OnAnswer::Confirm;
    soon(phone.connect()).await;
    until("the PC has it", || sent_to(&pc) == ["maybe"]).await;
    until("none waits", || waiting(&phone).is_empty()).await;
    assert_eq!(sent_to(&laptop), ["after"]);
}

#[tokio::test]
async fn a_message_waits_for_the_device_the_old_one_names() {
    let (dir, key) = (tempdir().unwrap(), new_key());
    let (phone, pc, laptop) = with_both(dir.path(), &key).await;
    drop(phone);
    pc.said().home = vec![moved(Group::Quiet, Some("Laptop"), 1)];
    arrive(&laptop);
    let laptop_id = laptop.endpoint.id().to_string();
    let off = laptop.off().await;

    let phone = TestPhone::new(dir.path(), &key);
    keep(&phone, "go on", Vec::new()).await;
    soon(phone.connect()).await;
    let there = [("go on".to_owned(), laptop_id)];
    until("it waits for the laptop", || waiting(&phone) == there).await;
    let back = phone.take_back(phone.home().waiting[0].send_id.clone());
    assert_eq!(back.unwrap().text, "go on");
    assert!(waiting(&phone).is_empty());

    drop(phone);
    let phone = TestPhone::new(dir.path(), &key);
    keep(&phone, "changed", Vec::new()).await;
    let laptop = off.on().await;
    soon(phone.connect()).await;
    until("the laptop has it", || sent_to(&laptop) == ["changed"]).await;
    assert_eq!(sends(&pc), 0);
}

#[tokio::test]
async fn the_videos_of_a_message_go_along_to_its_new_device() {
    let (dir, key) = (tempdir().unwrap(), new_key());
    let (phone, _off, _, laptop) = away_for_a_move(dir.path(), &key).await;
    let path = dir.path().join("clip");
    std::fs::write(&path, "moving pictures").unwrap();
    let send_id = "0193a7f0-aaaa-7bbb-8ccc-0123456789ab";
    let videos = NewVideos {
        send_id: send_id.into(),
        again: Vec::new(),
        files: vec![NewFile {
            path: path.to_str().unwrap().into(),
            name: "clip.mov".into(),
            modified_ms: None,
        }],
    };
    let sent = phone.send(HERE.into(), "look".into(), Vec::new(), Some(videos), 0);
    soon(sent).await.unwrap_err();
    soon(phone.connect()).await;
    let brought = |r: &Request| matches!(r, Request::BringVideos { .. });
    until("the laptop is offered them", || laptop.count(brought) == 1).await;
    // This laptop is too old to take any, so the message comes to rest there.
    until("it is refused", || {
        let waiting = phone.home().waiting;
        waiting.first().is_some_and(|it| it.refused.is_some())
    })
    .await;
    drop(phone);
    let phone = TestPhone::new(dir.path(), &key);
    let back = phone.take_back(send_id.into()).unwrap();
    assert_eq!(back.videos[0].name, "clip.mov");
    let video = std::fs::read_to_string(&back.videos[0].path).unwrap();
    std::fs::remove_file(&back.videos[0].path).unwrap();
    assert_eq!(video, "moving pictures");
}

#[tokio::test]
async fn a_message_kept_at_both_as_the_app_ended_goes_once() {
    let (dir, key) = (tempdir().unwrap(), new_key());
    let (phone, _off, _, laptop) = away_for_a_move(dir.path(), &key).await;
    keep(&phone, "once", Vec::new()).await;
    drop(phone);
    let kept = std::fs::read_to_string(dir.path().join("messages.json")).unwrap();
    let mut kept: serde_json::Value = serde_json::from_str(&kept).unwrap();
    kept[0]["handed_over"] = 1.into();
    let others = std::fs::read_dir(dir.path().join("devices")).unwrap();
    let there = others.flatten().next().unwrap().path();
    std::fs::write(there.join("messages.json"), kept.to_string()).unwrap();

    let phone = TestPhone::new(dir.path(), &key);
    let laptop_id = laptop.endpoint.id().to_string();
    assert_eq!(waiting(&phone), [("once".to_owned(), laptop_id)]);
    soon(phone.connect()).await;
    until("none waits", || waiting(&phone).is_empty()).await;
    assert_eq!((sent_to(&laptop), sends(&laptop)), (vec!["once".into()], 1));
}

#[tokio::test]
async fn a_session_is_deleted_on_the_device_it_is_on() {
    let dir = tempdir().unwrap();
    let (phone, pc, laptop) = with_both(dir.path(), &new_key()).await;
    let asked = |device: &Pc| {
        let said = device.said();
        let deletes = said
            .requests
            .iter()
            .filter_map(|(_, request)| match request {
                Request::DeleteSession { session_id } => Some(session_id.clone()),
                _ => None,
            });
        deletes.collect::<Vec<_>>()
    };
    let refusal = "Something is still running in it.";
    laptop.said().keeps_session = Some(refusal.into());
    let refused = soon(phone.delete_session("two".into())).await;
    assert_eq!(refused.unwrap_err().to_string(), refusal);
    assert_eq!(sessions(&phone), ["one", "two"]);

    laptop.said().keeps_session = None;
    let note = soon(phone.delete_session("two".into())).await.unwrap();
    assert_eq!(note.as_deref(), Some("Its branch stays."));
    assert_eq!((asked(&pc), asked(&laptop).len()), (Vec::new(), 2));
    laptop.tell(Event::Home {
        changed: Vec::new(),
        removed: vec!["two".into()],
    });
    until("it leaves Home", || sessions(&phone) == ["one"]).await;
    // Nobody is asked of one that is gone.
    assert_eq!(soon(phone.delete_session("two".into())).await, Ok(None));
    assert_eq!(asked(&laptop).len(), 2);
}

#[tokio::test]
async fn a_deleted_session_that_moved_names_the_device_with_its_old_files() {
    let dir = tempdir().unwrap();
    let (phone, pc, laptop) = with_both(dir.path(), &new_key()).await;
    let left = HomeSession {
        moved_to: Some("Laptop".into()),
        ..on_the_laptop(1)
    };
    pc.tell(Event::Home {
        changed: vec![moved(Group::Working, None, 7), left],
        removed: Vec::new(),
    });
    until("the phone heard the PC", || {
        let home = phone.home();
        home.sessions.iter().any(|it| it.epoch == Some(7))
    })
    .await;
    let note = soon(phone.delete_session("two".into())).await.unwrap();
    let name = pc.said().name.clone();
    let stays = format!("Its files from before it moved are still on {name}. Delete them there.");
    assert_eq!(note, Some(format!("Its branch stays.\n{stays}")));
    assert!(laptop.said().home.iter().all(|it| it.session_id != "two"));
}
