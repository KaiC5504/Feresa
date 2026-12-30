//! The iPhone app's own library against a real core.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use feresa_agents::Input;
use feresa_phone::{
    HomeView, LinkState, Listener, PagePicture, PagesView, Phone, PhoneError, Surroundings,
    TerminalsView, Transfer, new_key,
};
use feresa_phone_protocol::{Answer, AskState, ChatPage, HomeSession, RowBody};
use feresa_protocol::*;
use feresa_testing::until;

use super::lab::{Lab, app, permission, text, within};

pub struct NoEars;

impl Listener for NoEars {
    fn home_changed(&self, _: HomeView) {}
    fn chat_changed(&self, _: ChatPage) {}
    fn chat_gone(&self, _: String) {}
    fn link_changed(&self, _: LinkState) {}
    fn answer_refused(&self, _: String, _: String, _: PhoneError) {}
    fn message_refused(&self, _: String, _: PhoneError) {}
    fn transfers_changed(&self, _: Vec<Transfer>) {}
    fn terminals_changed(&self, _: TerminalsView) {}
    fn pages_changed(&self, _: PagesView) {}
    fn picture_changed(&self, _: Option<PagePicture>) {}
}

#[tokio::test]
async fn the_apps_own_library_pairs_answers_and_follows_a_chat() {
    let mut lab = Lab::new().await;
    let (thread, mut agent) = lab.chat("Queue").await;
    agent.put(permission("one", Decision::Pending)).await;
    agent.status(ThreadStatus::NeedsApproval).await;

    let dir = feresa_testing::tempdir().unwrap();
    let surroundings = Surroundings {
        local: true,
        far: tokio::sync::watch::channel(false).1,
        goodbye: Duration::from_secs(60),
        clock: Arc::new(SystemTime::now),
    };
    let dir = dir.path().to_str().unwrap().to_owned();
    let phone = Phone::within(
        surroundings,
        dir,
        new_key(),
        new_key(),
        app(),
        Arc::new(NoEars),
    );
    let phone = phone.unwrap();
    let code = lab.code().await.to_text();
    let pairing = phone.pair(code, "Test phone".into());
    within("pairing", pairing).await.unwrap();
    phone.connect().await;
    until("the ask is on Home", || {
        let home = phone.home();
        home.sessions.iter().flat_map(HomeSession::waiting).count() == 1
    })
    .await;

    let id = thread.id.0.clone();
    let answer = phone.answer(id.clone(), "one".into(), Answer::Allow, 10_000);
    let decides = async {
        let given = agent.answer().await;
        assert!(matches!(given, Input::Approval { decision, .. } if decision == Decision::Allowed));
        agent.put(permission("one", Decision::Allowed)).await;
    };
    let (answered, ()) = within("the answer", async { tokio::join!(answer, decides) }).await;
    assert_eq!(answered.unwrap().state, AskState::Allowed);

    within("the chat", phone.open_chat(id.clone()))
        .await
        .unwrap();
    agent.put(text("said", "Do", true)).await;
    agent.put(text("said", "Done now", false)).await;
    let says = |page: ChatPage| {
        page.rows
            .iter()
            .any(|row| matches!(&row.body, RowBody::Reply { text, .. } if text == "Done now"))
    };
    until("the reply streams in", || {
        phone.saved_chat(id.clone()).is_some_and(says)
    })
    .await;

    within("unpairing", phone.unpair()).await;
    let nobody = |status: &PhoneStatus| status.phones.is_empty();
    lab.window.event::<OnPhoneChanged>(nobody).await;
    assert!(!phone.is_paired());
    lab.stop().await;
}
