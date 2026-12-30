//! Why a phone cannot be notified, as its window and the phone itself hear it.

use std::time::Duration;

use feresa_phone_protocol::{Event, NotifyLeave, NotifyTrouble as Why, PushSetup, Reply, Request};
use feresa_protocol::*;

use super::lab::{Lab, Link, permission};
use super::pushes::{give_key, lab_that_waits, notes_only, ready_in, setup, tell_pc};

async fn watch(link: &mut Link) -> Option<Why> {
    match link.ask(Request::WatchNotify {}).await {
        Reply::Notify { trouble } => trouble,
        other => panic!("not told: {other:?}"),
    }
}

/// What the phone is told next.
async fn told(link: &mut Link) -> Option<Why> {
    loop {
        if let Event::Notify { trouble } = link.event().await {
            return trouble;
        }
    }
}

async fn shown(lab: &mut Lab) -> Option<NotifyTrouble> {
    lab.status().await.phones[0].notify_trouble
}

#[tokio::test]
async fn the_window_and_the_phone_hear_why_and_when_it_is_mended() {
    let (mut lab, apple) = lab_that_waits(Duration::from_secs(5)).await;
    let (_phone, mut link) = lab.phone().await;
    assert_eq!(watch(&mut link).await, Some(Why::NoKey));
    assert_eq!(shown(&mut lab).await, Some(NotifyTrouble::NoKey));

    give_key(&mut lab).await;
    assert_eq!(told(&mut link).await, Some(Why::NoToken));
    assert_eq!(shown(&mut lab).await, Some(NotifyTrouble::NoToken));

    let with = |leave| PushSetup {
        leave: Some(leave),
        ..setup()
    };
    let off = PushSetup {
        notify: false,
        ..setup()
    };
    for (push, why, window) in [
        (
            with(NotifyLeave::NotAsked),
            Why::NotAsked,
            NotifyTrouble::NotAsked,
        ),
        (
            with(NotifyLeave::Denied),
            Why::Denied,
            NotifyTrouble::Denied,
        ),
        (off, Why::SwitchedOff, NotifyTrouble::SwitchedOff),
    ] {
        tell_pc(&mut link, push).await;
        assert_eq!(told(&mut link).await, Some(why));
        assert_eq!(shown(&mut lab).await, Some(window));
    }
    tell_pc(&mut link, setup()).await;
    assert_eq!(told(&mut link).await, None);
    assert_eq!(shown(&mut lab).await, None);

    apple.will_answer(403, "InvalidProviderToken");
    let refused = lab.window.call::<PhoneTestPush>(Empty {}).await;
    refused.unwrap_err();
    assert_eq!(told(&mut link).await, Some(Why::KeyRefused));
    assert_eq!(shown(&mut lab).await, Some(NotifyTrouble::KeyRefused));
    give_key(&mut lab).await;
    assert_eq!(told(&mut link).await, None);
    lab.stop().await;
}

#[tokio::test]
async fn apple_is_away_after_a_few_tries_and_back_with_nothing_left_to_send() {
    let lab = lab_that_waits(Duration::from_millis(50)).await;
    let (mut lab, mut apple, _phone, mut link) = ready_in(lab, notes_only()).await;
    let (_thread, agent) = lab.chat("Queue").await;
    assert_eq!(watch(&mut link).await, None);

    for _ in 0..2 {
        apple.will_answer(503, "ServiceUnavailable");
    }
    agent.put(permission("one", Decision::Pending)).await;
    agent.status(ThreadStatus::NeedsApproval).await;
    for _ in 0..3 {
        apple.next().await;
    }
    // Two misses were not worth a word: this is the first the phone hears.
    let denied = PushSetup {
        leave: Some(NotifyLeave::Denied),
        ..notes_only()
    };
    tell_pc(&mut link, denied).await;
    assert_eq!(told(&mut link).await, Some(Why::Denied));
    tell_pc(&mut link, notes_only()).await;
    assert_eq!(told(&mut link).await, None);

    apple.is_away(true);
    agent.put(permission("two", Decision::Pending)).await;
    assert_eq!(told(&mut link).await, Some(Why::AppleAway));
    assert_eq!(shown(&mut lab).await, Some(NotifyTrouble::AppleAway));

    for item in ["one", "two"] {
        agent.put(permission(item, Decision::Allowed)).await;
    }
    let mut home = link.watch_home().await;
    link.home_until(&mut home, |home| {
        home.iter()
            .all(|session| session.waiting().next().is_none())
    })
    .await;
    apple.is_away(false);
    assert_eq!(told(&mut link).await, None);
    assert_eq!(shown(&mut lab).await, None);
    lab.stop().await;
}
