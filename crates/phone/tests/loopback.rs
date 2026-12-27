//! The phone against a PC in the same process, over real connections without relays or lookups.

mod common;

use std::fs;
use std::time::{Duration, Instant};

use common::{Ears, OnAnswer, Pc, TestPhone, ask, reply, session, soon, until};
use feresa_phone::{LinkPath, LinkState, PhoneError, new_key};
use feresa_phone_protocol::{
    Answer, AskState, Event, Group, LogLevel, Mark, PairCode, PushSetup, Request, Row, RowBody,
};
use tempfile::tempdir;

fn is_answer(request: &Request) -> bool {
    matches!(request, Request::Answer { .. })
}

fn is_open(request: &Request) -> bool {
    matches!(request, Request::OpenChat { .. })
}

fn answer_ids(pc: &Pc) -> Vec<String> {
    let said = pc.said();
    said.requests
        .iter()
        .filter_map(|(_, request)| match request {
            Request::Answer { answer_id, .. } => Some(answer_id.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_phone_pairs_connects_and_shows_home() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::new(dir.path(), &new_key());
    assert!(!phone.is_paired());
    assert_eq!(phone.home().link, LinkState::Unpaired);
    soon(phone.connect()).await;

    let name = soon(phone.pair(pc.code(), "Pocket".into())).await.unwrap();
    assert_eq!((name.as_str(), phone.is_paired()), ("Desk", true));
    phone.wait_for_home().await;

    let home = phone.home();
    assert_eq!(home.pc_name, "Desk");
    let path = LinkPath::SameNetwork;
    assert_eq!(home.link, LinkState::Connected { path });
    assert_eq!(phone.cards().remove(0).card.unwrap().item_id, "item");
    let said = pc.said();
    assert_eq!(said.pair_requests[0].name, "Pocket");
    assert!(matches!(said.requests[0], (1, Request::Hello { .. })));
}

#[tokio::test]
async fn a_code_that_is_not_on_screen_is_refused() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::new(dir.path(), &new_key());
    let pair = |code: String| soon(phone.pair(code, "Pocket".into()));

    for nonsense in ["https://example.com", "feresa:!!"] {
        assert_eq!(pair(nonsense.into()).await, Err(PhoneError::NotACode));
    }
    let mut code = PairCode::parse(&pc.code()).unwrap();
    code.secret = "an older one".into();
    assert_eq!(pair(code.to_text()).await, Err(PhoneError::CodeRefused));

    pc.endpoint
        .set_alpns(vec![feresa_phone_protocol::PHONE_ALPN.to_vec()]);
    assert_eq!(pair(pc.code()).await, Err(PhoneError::CodeRefused));
    assert!(!phone.is_paired());
}

#[tokio::test]
async fn an_answer_is_confirmed_and_home_knows_it_at_once() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    let answered = phone.allow(10_000).await.unwrap();
    assert_eq!((answered.state, answered.yours), (AskState::Allowed, true));
    let home = phone.home();
    assert_eq!(home.sessions[0].asks[0].state, AskState::Allowed);
    let card = phone.cards().remove(0).card.unwrap();
    assert_eq!((card.waiting, card.working), (0, 1));
    assert!(phone.unsent().is_empty());
}

#[tokio::test]
async fn an_answer_works_with_the_app_in_the_background_and_lets_go_after() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    drop(TestPhone::paired(dir.path(), &key, &pc).await);
    let phone = TestPhone::new(dir.path(), &key);
    assert!(phone.allow(10_000).await.unwrap().yours);
    until("the connection is let go", || pc.said().open_now == 0).await;
    feresa_testing::pause(
        Duration::from_millis(1500),
        "no other link may open in this time",
    )
    .await;
    assert_eq!(pc.said().connections, 1);
}

#[tokio::test]
async fn an_answer_cut_short_goes_again_with_its_id() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    pc.said().on_answer = OnAnswer::DecideThenBreak;
    let answered = phone.allow(10_000).await.unwrap();
    assert!(answered.yours);
    let ids = answer_ids(&pc);
    assert_eq!(ids.len(), 2);
    assert_eq!(ids[0], ids[1]);
    assert_eq!(pc.said().decided, 1);
}

#[tokio::test]
async fn an_answer_kept_when_the_app_ends_goes_again_with_its_id() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    let phone = TestPhone::connected(dir.path(), &key, &pc).await;
    pc.said().on_answer = OnAnswer::Nothing;
    assert_eq!(
        phone.allow(300).await,
        Err(PhoneError::OutOfReach { device: None })
    );
    drop(phone);

    pc.said().on_answer = OnAnswer::Confirm;
    let phone = TestPhone::new(dir.path(), &key);
    assert_eq!(phone.unsent()[0].item_id, "item");
    soon(phone.connect()).await;
    until("the PC confirms it", || phone.unsent().is_empty()).await;
    let ids = answer_ids(&pc);
    assert_eq!((ids.len(), &ids[0]), (2, &ids[1]));
    assert_eq!(pc.said().decided, 1);
}

#[tokio::test]
async fn an_answer_gives_up_in_time_and_stays() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    pc.said().on_answer = OnAnswer::Nothing;
    let start = Instant::now();
    let answer = tokio::spawn({
        let phone = phone.phone.clone();
        async move {
            phone
                .answer("chat".into(), "item".into(), Answer::Deny, 1_000)
                .await
        }
    });
    until("it is on its way", || pc.count(is_answer) == 1).await;
    assert_eq!(phone.unsent()[0].answer, Answer::Deny);
    let waiting = phone.home().sessions[0].asks[0].state;
    assert_eq!(waiting, AskState::Pending);
    assert_eq!(
        soon(answer).await.unwrap(),
        Err(PhoneError::OutOfReach { device: None })
    );
    // Room for a busy machine, and still far from never giving up.
    assert!(start.elapsed() < Duration::from_secs(8));
    assert_eq!(phone.unsent().len(), 1);
}

#[tokio::test]
async fn an_answer_gives_up_in_time_with_the_pc_gone() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    drop(TestPhone::paired(dir.path(), &key, &pc).await);
    soon(pc.endpoint.close()).await;
    let phone = TestPhone::new(dir.path(), &key);
    let start = Instant::now();
    assert_eq!(
        phone.allow(1_000).await,
        Err(PhoneError::OutOfReach { device: None })
    );
    assert!(start.elapsed() < Duration::from_secs(8));
    assert_eq!(phone.unsent().len(), 1);
}

#[tokio::test]
async fn an_answer_the_pc_is_too_busy_for_goes_again() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    pc.said().on_answer = OnAnswer::Busy;
    assert!(phone.allow(10_000).await.unwrap().yours);
    assert_eq!(pc.said().connections, 1);
}

#[tokio::test]
async fn an_answer_given_twice_is_sent_once() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    let (one, two) = tokio::join!(phone.allow(10_000), phone.allow(10_000));
    let (one, two) = (one.unwrap(), two.unwrap());
    assert_eq!(
        (one.state, two.state),
        (AskState::Allowed, AskState::Allowed)
    );
    // The second may come once the first is settled, and then decides nothing.
    assert!(one.yours || two.yours);
    assert_eq!(pc.count(is_answer), 1);
}

#[tokio::test]
async fn an_answer_to_something_settled_is_not_sent() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    phone.allow(10_000).await.unwrap();
    let late = soon(phone.answer("chat".into(), "item".into(), Answer::Deny, 10_000));
    let late = late.await.unwrap();
    assert_eq!((late.state, late.yours), (AskState::Allowed, false));
    assert_eq!(pc.count(is_answer), 1);
}

#[tokio::test]
async fn an_answer_a_day_old_is_not_sent_any_more() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    drop(TestPhone::paired(dir.path(), &key, &pc).await);
    soon(pc.endpoint.close()).await;
    let phone = TestPhone::new(dir.path(), &key);
    assert_eq!(
        phone.allow(200).await,
        Err(PhoneError::OutOfReach { device: None })
    );
    drop(phone);

    let outbox = dir.path().join("outbox.json");
    let old = fs::read_to_string(&outbox).unwrap();
    let mut kept: serde_json::Value = serde_json::from_str(&old).unwrap();
    kept[0]["at_ms"] = 1.into();
    fs::write(&outbox, kept.to_string()).unwrap();
    assert!(TestPhone::new(dir.path(), &key).unsent().is_empty());
}

#[tokio::test]
async fn a_paused_connection_is_replaced() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    assert_eq!(pc.said().connections, 1);
    phone.sleep_for(Duration::from_secs(60));
    until("a new connection is there", || pc.said().connections == 2).await;
    until("the phone is connected", || phone.is_connected()).await;
    assert!(phone.allow(5_000).await.unwrap().yours);
    until("the old one is gone", || pc.said().open_now == 1).await;
}

#[tokio::test]
async fn an_answer_gets_through_when_its_connection_has_died_without_a_word() {
    let far = tokio::runtime::Runtime::new().unwrap();
    let pc = far.spawn(Pc::new()).await.unwrap();
    let dir = tempdir().unwrap();
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    feresa_testing::pause(Duration::from_secs(6), "longer than a link counts as new").await;
    far.shutdown_background();
    feresa_testing::pause(
        Duration::from_millis(500),
        "the phone hears nothing more; it need not know yet",
    )
    .await;
    let pc = pc.again().await;

    assert!(phone.is_connected(), "it has noticed by itself");
    assert!(phone.allow(10_000).await.unwrap().yours);
    let said = pc.said();
    assert_eq!((said.connections, said.decided), (2, 1));
}

#[tokio::test]
async fn a_pc_that_comes_back_is_found_without_being_asked() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    soon(pc.endpoint.close()).await;
    until("the PC is called away", || {
        phone.home().link == LinkState::Away
    })
    .await;
    let pc = pc.again().await;
    until("it is found", || {
        pc.said().connections == 2 && phone.is_connected()
    })
    .await;
}

#[tokio::test]
async fn two_calls_share_one_connection() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::paired(dir.path(), &new_key(), &pc).await;
    let (_, page, answered, push) = soon(async {
        tokio::join!(
            phone.connect(),
            phone.open_chat("chat".into()),
            phone.allow(10_000),
            phone.set_push(PushSetup::default(), Vec::new()),
        )
    })
    .await;
    assert_eq!(page.unwrap().rows.len(), 2);
    assert!(answered.unwrap().yours);
    push.unwrap();
    assert_eq!(pc.said().connections, 1);
}

#[tokio::test]
async fn home_is_not_seen_before_the_pc_has_told_it() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    pc.said().tells_home = false;
    let phone = TestPhone::paired(dir.path(), &new_key(), &pc).await;
    soon(phone.connect()).await;
    until("the phone is connected", || phone.is_connected()).await;
    let home = phone.home();
    assert_eq!((home.seen_ms, home.current), (None, false));
}

#[tokio::test]
async fn a_saved_home_is_not_current_until_the_pc_has_told_it_again() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    let phone = TestPhone::connected(dir.path(), &key, &pc).await;
    assert!(phone.home().current);
    drop(phone);
    pc.said().tells_home = false;
    let phone = TestPhone::new(dir.path(), &key);
    soon(phone.connect()).await;
    until("the phone is connected", || phone.is_connected()).await;
    let home = phone.home();
    assert_eq!((home.sessions.len(), home.current), (1, false));
}

#[tokio::test]
async fn a_chat_is_not_opened_while_nobody_looks() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    soon(phone.open_chat("chat".into())).await.unwrap();
    phone.rest();
    until("the connection is let go", || pc.said().open_now == 0).await;
    let closed = |r: &Request| matches!(r, Request::CloseChat { .. });
    soon(phone.set_push(PushSetup::default(), Vec::new()))
        .await
        .unwrap();
    phone.allow(10_000).await.unwrap();
    assert_eq!((pc.count(is_open), pc.said().connections > 1), (1, true));
    assert!(pc.count(closed) <= 1);

    let more = vec![reply("a", "one"), reply("b", "2"), reply("c", "3")];
    pc.said().chats.insert("chat".into(), more);
    soon(phone.connect()).await;
    until("the chat is there again", || {
        phone.row_texts("chat") == ["one", "2", "3"]
    })
    .await;
    assert_eq!(pc.count(is_open), 2);
}

#[tokio::test]
async fn a_kept_answer_the_pc_refuses_is_told() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    pc.said().on_answer = OnAnswer::Refuse;
    assert_eq!(phone.allow(5_000).await, Err(PhoneError::NotFound));
    assert!(phone.ears.refused.lock().unwrap().is_empty());

    pc.said().on_answer = OnAnswer::Nothing;
    assert_eq!(
        phone.allow(300).await,
        Err(PhoneError::OutOfReach { device: None })
    );
    pc.said().on_answer = OnAnswer::Refuse;
    phone.sleep_for(Duration::from_secs(60));
    until("the listener knows", || {
        *phone.ears.refused.lock().unwrap() == [("item".to_owned(), PhoneError::NotFound)]
    })
    .await;
    assert!(phone.unsent().is_empty());
}

#[tokio::test]
async fn home_is_readable_with_the_pc_away() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    let phone = TestPhone::connected(dir.path(), &key, &pc).await;
    soon(phone.open_chat("chat".into())).await.unwrap();
    phone.close_chat("chat".into());
    drop(phone);
    soon(pc.endpoint.close()).await;

    let phone = TestPhone::new(dir.path(), &key);
    let home = phone.home();
    assert_eq!((home.sessions.len(), home.pc_name.as_str()), (1, "Desk"));
    assert!(home.seen_ms.is_some());
    assert_eq!(phone.row_texts("chat"), ["one", "two"]);

    soon(phone.connect()).await;
    until("the PC is called away", || {
        phone.home().link == LinkState::Away
    })
    .await;
    assert_eq!(phone.home().sessions.len(), 1);
    assert_eq!(phone.home().seen_ms, home.seen_ms);
}

#[tokio::test]
async fn a_damaged_save_is_started_over() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    let phone = TestPhone::connected(dir.path(), &key, &pc).await;
    drop(phone);
    let unknown = r#"[{"answer_id":"x","thread_id":"chat","item_id":"i","answer":{"type":"later"},"at_ms":9999999999999},
        {"answer_id":"y","thread_id":"chat","item_id":"j","answer":{"type":"deny"},"at_ms":9999999999999}]"#;
    fs::write(dir.path().join("outbox.json"), unknown).unwrap();
    assert_eq!(TestPhone::new(dir.path(), &key).unsent()[0].item_id, "j");
    for file in ["home.json", "outbox.json", "push.json"] {
        fs::write(dir.path().join(file), b"{\"sessions\": [{").unwrap();
    }
    let phone = TestPhone::new(dir.path(), &key);
    assert!(phone.is_paired());
    assert!(phone.home().sessions.is_empty());
    soon(phone.connect()).await;
    phone.wait_for_home().await;
    // It would save its home again.
    drop(phone);

    fs::write(dir.path().join("pairing.json"), b"\0\0\0").unwrap();
    assert!(!TestPhone::new(dir.path(), &key).is_paired());

    fs::remove_file(dir.path().join("pairing.json")).unwrap();
    drop(TestPhone::new(dir.path(), &key));
    assert!(!dir.path().join("home.json").exists());
}

#[tokio::test]
async fn nothing_waits_for_a_close() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    let mut quickest = Duration::MAX;
    for round in 2..5 {
        let start = Instant::now();
        phone.rest();
        until("the PC sees it go", || pc.said().open_now == 0).await;
        soon(phone.connect()).await;
        until("the phone is back", || {
            pc.said().connections == round && phone.is_connected()
        })
        .await;
        quickest = quickest.min(start.elapsed());
    }
    // A busy machine can be slow in one round; a wait for the close would be in all of them.
    assert!(quickest < Duration::from_secs(2), "{quickest:?}");
}

#[tokio::test]
async fn after_a_break_home_and_open_chats_are_asked_for_again() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    let chats = [("chat", 2), ("other", 1)];
    let rows = vec![reply("x", "first")];
    pc.said().chats.insert("other".into(), rows.clone());
    pc.said().chats.insert("closed".into(), rows);
    for (id, len) in chats {
        let page = soon(phone.open_chat(id.into())).await.unwrap();
        assert_eq!(page.rows.len(), len);
    }
    soon(phone.open_chat("closed".into())).await.unwrap();
    phone.close_chat("closed".into());

    pc.said().on_answer = OnAnswer::DecideThenBreak;
    pc.said().home.push(session("two", Group::Working, vec![]));
    pc.said()
        .chats
        .get_mut("chat")
        .unwrap()
        .push(reply("c", "meanwhile"));
    phone.allow(10_000).await.unwrap();
    until("everything is there again", || {
        phone.home().sessions.len() == 2 && phone.row_texts("chat").len() == 3
    })
    .await;
    let said = pc.said();
    let again: Vec<&Request> = said
        .requests
        .iter()
        .filter(|(connection, _)| *connection == 2)
        .map(|(_, request)| request)
        .collect();
    assert!(matches!(again[0], Request::Hello { .. }));
    assert!(again.contains(&&Request::WatchHome {}));
    assert_eq!(again.iter().filter(|r| is_open(r)).count(), 2);
}

#[tokio::test]
async fn an_open_chat_follows_the_pc() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    soon(phone.open_chat("chat".into())).await.unwrap();
    let rows = |after: Option<&str>, rows: Vec<Row>| Event::Rows {
        thread_id: "chat".into(),
        after: after.map(Into::into),
        rows,
    };
    let append = |row_id: &str, text: &str| Event::Append {
        thread_id: "chat".into(),
        row_id: row_id.into(),
        text: text.into(),
    };
    let shows = |texts: &'static [&'static str]| {
        let phone = &phone;
        async move {
            until(&format!("the chat shows {texts:?}"), || {
                phone.row_texts("chat") == texts
            })
            .await
        }
    };

    pc.tell(rows(Some("a"), vec![reply("b", "2"), reply("c", "3")]));
    pc.tell(append("c", " and"));
    pc.tell(append("c", " more"));
    shows(&["one", "2", "3 and more"]).await;
    pc.tell(rows(None, vec![reply("z", "all new")]));
    shows(&["all new"]).await;
    assert_eq!(pc.count(is_open), 1);

    // Out of step: the whole chat is asked for again.
    pc.tell(rows(Some("never seen"), vec![reply("y", "lost")]));
    shows(&["one", "two"]).await;
    pc.tell(append("never seen", "lost"));
    until("it is asked for again", || pc.count(is_open) == 3).await;
    shows(&["one", "two"]).await;

    pc.tell(Event::ChatMark {
        thread_id: "chat".into(),
        title: "Renamed".into(),
        mark: Mark::Finished,
    });
    until("the listener has the new name", || {
        let pages = phone.ears.pages.lock().unwrap();
        pages
            .last()
            .is_some_and(|(_, page)| page.title == "Renamed")
    })
    .await;

    pc.tell(Event::ChatGone {
        thread_id: "chat".into(),
    });
    until("the listener knows it is gone", || {
        *phone.ears.gone.lock().unwrap() == ["chat"]
    })
    .await;
    until("nothing of it stays", || {
        phone.saved_chat("chat".into()).is_none()
    })
    .await;
}

#[tokio::test]
async fn streaming_is_told_at_most_thirty_times_a_second() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    soon(phone.open_chat("chat".into())).await.unwrap();
    let start = Instant::now();
    for _ in 0..200 {
        pc.tell(Event::Append {
            thread_id: "chat".into(),
            row_id: "b".into(),
            text: ".".into(),
        });
        feresa_testing::pause(
            Duration::from_millis(2),
            "text that comes in one piece after another",
        )
        .await;
    }
    let last = |ears: &Ears| {
        let pages = ears.pages.lock().unwrap();
        let row = pages.last().unwrap().1.rows.last().unwrap().clone();
        matches!(row.body, RowBody::Reply { text, .. } if text.len() == 203)
    };
    until("the last page has it all", || last(&phone.ears)).await;
    let told = phone.ears.pages.lock().unwrap().len() as u128;
    let most = start.elapsed().as_millis() / 33 + 3;
    assert!((3..=most).contains(&told), "{told} of at most {most}");
}

#[tokio::test]
async fn earlier_rows_come_in_front() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let rows = (0..100).map(|n| reply(&n.to_string(), &n.to_string()));
    pc.said().chats.insert("long".into(), rows.collect());
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    let older = || soon(phone.older("long".into()));
    assert_eq!(older().await, Err(PhoneError::NotFound));
    let page = soon(phone.open_chat("long".into())).await.unwrap();
    assert_eq!((page.first_item, page.rows.len()), (40, 60));
    let page = older().await.unwrap();
    assert_eq!((page.first_item, page.rows.len()), (0, 100));
    assert_eq!(page.rows[0].id, "0");
    assert_eq!(older().await.unwrap(), page);
}

#[tokio::test]
async fn home_follows_the_pc_in_its_order() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let phone = TestPhone::connected(dir.path(), &new_key(), &pc).await;
    pc.tell(Event::Home {
        changed: vec![
            session("quiet", Group::Quiet, vec![]),
            session("older", Group::NeedsYou, vec![ask("first", 1)]),
        ],
        removed: vec![],
    });
    let order = || -> Vec<String> {
        let home = phone.home();
        home.sessions.into_iter().map(|s| s.session_id).collect()
    };
    until("both are in", || order() == ["older", "one", "quiet"]).await;
    pc.tell(Event::Home {
        changed: vec![],
        removed: vec!["older".into()],
    });
    until("it left", || order() == ["one", "quiet"]).await;
    until("the listener knows", || {
        let homes = phone.ears.homes.lock().unwrap();
        homes.last().is_some_and(|home| home.sessions.len() == 2)
    })
    .await;
}

#[tokio::test]
async fn the_push_setup_goes_again_until_the_pc_has_it() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    let phone = TestPhone::new(dir.path(), &key);
    let push = PushSetup {
        device_token: Some("ab".into()),
        ..PushSetup::default()
    };
    assert_eq!(
        soon(phone.set_push(push.clone(), Vec::new())).await,
        Err(PhoneError::NotPaired)
    );
    soon(phone.connect()).await;
    soon(phone.pair(pc.code(), "Pocket".into())).await.unwrap();
    let pushes = || pc.count(|r| matches!(r, Request::SetPush { .. }));
    until("the PC has it", || pushes() == 1).await;
    phone.wait_for_home().await;

    phone.sleep_for(Duration::from_secs(60));
    until("a new connection is there", || pc.said().connections == 2).await;
    phone.wait_for_home().await;
    assert_eq!(pushes(), 1);
    soon(phone.set_push(push, Vec::new())).await.unwrap();
    assert_eq!(pushes(), 2);
}

#[tokio::test]
async fn unpairing_tells_the_pc_and_forgets_everything() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    let phone = TestPhone::connected(dir.path(), &key, &pc).await;
    soon(phone.open_chat("chat".into())).await.unwrap();
    assert!(soon(phone.unpair()).await);
    assert_eq!(pc.count(|r| *r == Request::Unpair {}), 1);
    assert!(!phone.is_paired() && phone.home().sessions.is_empty());
    until("the listener knows", || {
        phone.ears.links.lock().unwrap().last() == Some(&LinkState::Unpaired)
    })
    .await;
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    assert_eq!(phone.allow(500).await, Err(PhoneError::NotPaired));
}

#[tokio::test]
async fn unpairing_does_not_wait_long_for_a_pc_that_is_gone() {
    let (dir, pc) = (tempdir().unwrap(), Pc::new().await);
    let key = new_key();
    drop(TestPhone::paired(dir.path(), &key, &pc).await);
    soon(pc.endpoint.close()).await;
    let phone = TestPhone::with_goodbye(dir.path(), &key, Duration::from_millis(500));
    let start = Instant::now();
    assert!(!soon(phone.unpair()).await);
    assert!(start.elapsed() < Duration::from_secs(8));
    assert!(!phone.is_paired());
}

#[tokio::test]
async fn unpairing_says_whether_the_pc_still_lists_the_phone() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    let phone = TestPhone::connected(dir.path(), &key, &pc).await;
    pc.said().lets_go = false;
    assert!(!soon(phone.unpair()).await);
    drop(phone);

    drop(TestPhone::paired(dir.path(), &key, &pc).await);
    pc.said().paired.clear();
    let phone = TestPhone::new(dir.path(), &key);
    assert!(soon(phone.unpair()).await);
}

#[tokio::test]
async fn a_chat_given_up_on_is_not_opened_with_the_app_away() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    let phone = TestPhone::paired(dir.path(), &key, &pc).await;
    soon(pc.endpoint.close()).await;
    let opened = soon(phone.open_chat("chat".into())).await;
    assert_eq!(opened.unwrap_err(), PhoneError::OutOfReach { device: None });

    let pc = pc.again().await;
    soon(phone.set_push(PushSetup::default(), Vec::new()))
        .await
        .unwrap();
    phone.allow(10_000).await.unwrap();
    assert_eq!(pc.count(is_open), 0);
}

#[tokio::test]
async fn a_phone_removed_on_the_pc_forgets_it() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    drop(TestPhone::paired(dir.path(), &key, &pc).await);
    pc.said().paired.clear();
    let phone = TestPhone::new(dir.path(), &key);
    soon(phone.connect()).await;
    until("the phone knows", || {
        phone.home().link == LinkState::Unpaired
    })
    .await;
    assert!(!phone.is_paired());
}

fn note(phone: &TestPhone, text: &str) {
    phone.log(LogLevel::Info, "test".into(), text.into(), None);
}

fn logged(pc: &Pc) -> Vec<String> {
    let said = pc.said();
    let mine = said.log.iter().filter(|line| line.part == "test");
    mine.map(|line| line.text.clone()).collect()
}

#[tokio::test]
async fn the_log_goes_to_a_pc_on_the_same_network_by_itself() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    let phone = TestPhone::connected(dir.path(), &key, &pc).await;
    phone.keep_log(true, "1 (7)".into());
    note(&phone, "one");
    until("the PC has it", || logged(&pc) == ["one"]).await;
    let line = pc.said().log.last().cloned().unwrap();
    assert_eq!(line.version, "1 (7)");
    let parts: Vec<String> = pc.said().log.iter().map(|line| line.part.clone()).collect();
    assert!(parts.contains(&"link".into()) && parts.contains(&"home".into()));
}

#[tokio::test]
async fn a_log_written_while_away_goes_once_when_the_pc_is_near() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    {
        let phone = TestPhone::paired(dir.path(), &key, &pc).await;
        note(&phone, "before the app ended");
    }
    let phone = TestPhone::new(dir.path(), &key);
    note(&phone, "after");
    phone.far.send_replace(true);
    soon(phone.connect()).await;
    phone.wait_for_home().await;
    // The PC answers in order, so by now a log sent with these would be there.
    soon(phone.open_chat("chat".into())).await.unwrap();
    assert!(phone.allow(5000).await.is_ok());
    feresa_testing::pause(
        Duration::from_secs(1),
        "nothing may be sent; a slow PC only sends less",
    )
    .await;
    assert_eq!(pc.count(|r| matches!(r, Request::Log { .. })), 0);

    phone.far.send_replace(false);
    let both = ["before the app ended", "after"];
    until("the PC has it", || logged(&pc) == both).await;
}

#[tokio::test]
async fn a_log_on_its_way_does_not_follow_the_phone_out_of_the_network() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    let phone = TestPhone::connected(dir.path(), &key, &pc).await;
    let hellos = |pc: &Pc| pc.count(|r| matches!(r, Request::Hello { .. }));
    let logs = |pc: &Pc| pc.count(|r| matches!(r, Request::Log { .. }));
    pc.said().holds_log = Some("one".into());
    note(&phone, "one");
    until("it is on its way", || logged(&pc) == ["one"]).await;
    let (hellos_before, logs_before) = (hellos(&pc), logs(&pc));
    phone.far.send_replace(true);
    until("the phone connects anew", || hellos(&pc) > hellos_before).await;
    pc.said().holds_log = None;
    soon(phone.open_chat("chat".into())).await.unwrap();
    feresa_testing::pause(
        Duration::from_secs(1),
        "nothing may be sent; a slow PC only sends less",
    )
    .await;
    assert_eq!(logs(&pc), logs_before);

    phone.far.send_replace(false);
    until("it goes again", || logs(&pc) > logs_before).await;
    assert_eq!(logged(&pc), ["one"]);
}

#[tokio::test]
async fn a_log_cut_short_goes_again() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    let phone = TestPhone::connected(dir.path(), &key, &pc).await;
    pc.said().breaks_on_log = Some("one".into());
    note(&phone, "one");
    until("the connection broke", || pc.said().connections == 2).await;
    note(&phone, "two");
    until("the PC has both", || logged(&pc) == ["one", "two"]).await;
    let of_one = |r: &Request| matches!(r, Request::Log { lines } if lines.iter().any(|line| line.text == "one"));
    assert_eq!(pc.count(of_one), 2);
}

#[tokio::test]
async fn the_rest_of_the_log_goes_as_the_app_leaves() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    let phone = TestPhone::connected(dir.path(), &key, &pc).await;
    note(&phone, "leaving");
    phone.rest();
    soon(phone.finish_log()).await;
    assert_eq!(logged(&pc), ["leaving"]);
    until("the connection is gone", || pc.said().open_now == 0).await;
}

#[tokio::test]
async fn a_pc_too_old_for_a_log_is_asked_once() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    pc.said().takes_log = false;
    let phone = TestPhone::connected(dir.path(), &key, &pc).await;
    let sent = || pc.count(|r| matches!(r, Request::Log { .. }));
    until("it was asked", || sent() == 1).await;
    note(&phone, "one");
    assert!(phone.allow(5000).await.is_ok());
    phone.rest();
    soon(phone.finish_log()).await;
    assert_eq!(sent(), 1);
}

#[tokio::test]
async fn a_log_turned_off_is_gone() {
    let (dir, pc, key) = (tempdir().unwrap(), Pc::new().await, new_key());
    let file = dir.path().join("log.jsonl");
    {
        let phone = TestPhone::paired(dir.path(), &key, &pc).await;
        note(&phone, "one");
        until("it is on disk", || file.exists()).await;
        phone.keep_log(false, "1".into());
        until("it is gone", || !file.exists()).await;
        note(&phone, "two");
    }
    assert!(!file.exists());
    let phone = TestPhone::new(dir.path(), &key);
    note(&phone, "three");
    soon(phone.connect()).await;
    until("the PC has it", || !logged(&pc).is_empty()).await;
    assert_eq!(logged(&pc), ["three"]);
}
