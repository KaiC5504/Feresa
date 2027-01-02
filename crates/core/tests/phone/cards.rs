//! Cards in a chat on the phone: a draft as it is posted, and a command after a merge, which the
//! owner can decide there.

use feresa_core::drafts;
use feresa_phone_protocol::{
    Answer, AskState, Failure, PcCard, PcCardState, Proposal, Reply, Row, RowBody,
};
use feresa_protocol::*;
use feresa_testing::until;

use super::acts::{git, library};
use super::chats::{answered, follow, give};
use super::lab::{Agent, Lab, Window, item, within};

async fn on_github() -> Lab {
    let mut lab = Lab::new().await;
    let folder = lab.folders.path().join("hub");
    std::fs::create_dir(&folder).unwrap();
    git(&folder, &["init", "-q", "-b", "main"]).await;
    let origin = "https://github.com/cli/cli.git";
    git(&folder, &["remote", "add", "origin", origin]).await;
    let path = folder.to_str().unwrap().into();
    let added = lab.window.call::<ProjectAdd>(ProjectAddParams { path });
    lab.project = added.await.unwrap();
    lab
}

/// Suggests the command and puts its card in the chat as `item_id`, as Claude's call does.
async fn suggest(
    window: &mut Window,
    agent: &Agent,
    thread: &Thread,
    item_id: &str,
    command: &str,
) -> String {
    let card = |suggestion_id, status| {
        let body = ItemBody::AfterMergeCard {
            suggestion_id,
            command: command.into(),
            status,
        };
        item(item_id, body)
    };
    agent.put(card(None, StepStatus::Running)).await;
    let params = AfterMergeProposeParams {
        thread_id: thread.id.clone(),
        command: command.into(),
        why: "The script has a new name.".into(),
        about: None,
        app_paths: None,
        project: None,
    };
    let made = window.call::<AfterMergePropose>(params).await.unwrap();
    agent
        .put(card(Some(made.id.clone()), StepStatus::Done))
        .await;
    made.id
}

async fn runs_now(lab: &mut Lab) -> Option<String> {
    let project_id = lab.project.id.clone();
    let params = StartSettingsParams { project_id };
    let settings = lab.window.call::<ProjectStartSettings>(params).await;
    settings.unwrap().after_merge
}

fn card<'a>(rows: &'a [Row], id: &str) -> Option<&'a PcCard> {
    rows.iter().find_map(|row| match &row.body {
        RowBody::Card { card } if row.id == id => Some(card),
        _ => None,
    })
}

fn is(rows: &[Row], id: &str, state: PcCardState, note: &str) -> bool {
    card(rows, id).is_some_and(|card| card.state == state && card.note == note)
}

fn to_decide<'a>(rows: &'a [Row], id: &str) -> Option<&'a Proposal> {
    let proposal = card(rows, id)?.proposal.as_ref()?;
    proposal.id.is_some().then_some(proposal)
}

fn decides(id: &str, approve: bool) -> Answer {
    Answer::Proposal {
        id: id.into(),
        approve,
    }
}

#[tokio::test]
async fn a_draft_on_screen_changes_once_it_is_posted() {
    let mut lab = on_github().await;
    let (thread, agent) = lab.chat("Drafts").await;
    let (_phone, mut link) = lab.phone().await;
    let mut rows = link.open(&thread.id).await.rows;
    let params = DraftCreateParams {
        thread_id: thread.id.clone(),
        title: "[BUG] Uploads vanish".into(),
        body: "They should be tried again.".into(),
        labels: vec!["priority: high".into()],
        assignees: Vec::new(),
    };
    let draft = lab.window.call::<DraftCreate>(params).await.unwrap();
    let body = ItemBody::IssueDraft {
        draft_id: Some(draft.id.clone()),
        title: draft.title.clone(),
        status: StepStatus::Done,
    };
    agent.put(item("draft", body)).await;
    let drafted = |rows: &[Row]| card(rows, "draft").is_some_and(|it| it.label == "Draft issue");
    follow(&mut link, &mut rows, drafted).await;
    assert_eq!(card(&rows, "draft").unwrap().state, PcCardState::Open);

    let post = drafts::post(&lab.running.core, draft.id, |_, draft| async move {
        Ok(GithubLink {
            kind: GithubKind::Issue,
            number: 61,
            title: draft.title,
            url: "https://github.com/cli/cli/issues/61".into(),
            state: None,
            head: None,
        })
    });
    post.await.unwrap();
    let posted = |rows: &[Row]| card(rows, "draft").is_some_and(|it| it.label == "#61 Posted");
    follow(&mut link, &mut rows, posted).await;
    assert_eq!(card(&rows, "draft").unwrap().state, PcCardState::Done);
    lab.stop().await;
}

#[tokio::test]
async fn the_phone_decides_on_the_very_command_it_shows() {
    let mut lab = on_github().await;
    let (thread, agent) = lab.chat("Commands").await;
    let (_phone, mut link) = lab.phone().await;
    let mut rows = link.open(&thread.id).await.rows;

    let first = suggest(&mut lab.window, &agent, &thread, "one", "echo one").await;
    follow(&mut link, &mut rows, |rows| {
        to_decide(rows, "one").is_some()
    })
    .await;
    let shown = to_decide(&rows, "one").unwrap();
    assert_eq!(shown.id.as_ref(), Some(&first));
    assert_eq!(shown.new.command, "echo one");
    assert_eq!(shown.now, None);
    let approve = || give("a", &thread, "one", decides(&first, true));
    assert_eq!(link.ask(approve()).await, answered(AskState::Allowed, true));
    assert_eq!(runs_now(&mut lab).await.as_deref(), Some("echo one"));
    let runs = |rows: &[Row]| is(rows, "one", PcCardState::Done, "Runs after every merge");
    follow(&mut link, &mut rows, runs).await;
    // The same press again, as after a lost connection, and one that comes too late.
    assert_eq!(link.ask(approve()).await, answered(AskState::Allowed, true));
    let late = give("b", &thread, "one", decides(&first, false));
    assert_eq!(link.ask(late).await, answered(AskState::Allowed, false));

    let second = suggest(&mut lab.window, &agent, &thread, "two", "echo two").await;
    follow(&mut link, &mut rows, |rows| {
        to_decide(rows, "two").is_some()
    })
    .await;
    let now = to_decide(&rows, "two").unwrap().now.as_ref();
    assert_eq!(now.unwrap().command, "echo one");
    // Another command than the one this card shows.
    let other = give("c", &thread, "two", decides(&first, true));
    assert_eq!(link.fails(other).await, Failure::Other);
    let plain = give("d", &thread, "two", Answer::Allow);
    assert_eq!(link.fails(plain).await, Failure::Other);
    let decline = give("e", &thread, "two", decides(&second, false));
    assert_eq!(link.ask(decline).await, answered(AskState::Denied, true));
    let declined = |rows: &[Row]| is(rows, "two", PcCardState::Closed, "Declined");
    follow(&mut link, &mut rows, declined).await;
    assert_eq!(runs_now(&mut lab).await.as_deref(), Some("echo one"));
    lab.stop().await;
}

#[tokio::test]
async fn a_command_decided_elsewhere_closes_on_the_phone() {
    let mut lab = on_github().await;
    let (thread, agent) = lab.chat("Commands").await;
    let first = suggest(&mut lab.window, &agent, &thread, "one", "echo one").await;
    let (_phone, mut link) = lab.phone().await;
    let mut rows = link.open(&thread.id).await.rows;
    follow(&mut link, &mut rows, |rows| {
        to_decide(rows, "one").is_some()
    })
    .await;

    let second = suggest(&mut lab.window, &agent, &thread, "two", "echo two").await;
    let replaced = |rows: &[Row]| {
        let note = "A newer card has the latest command";
        is(rows, "one", PcCardState::Closed, note) && to_decide(rows, "two").is_some()
    };
    follow(&mut link, &mut rows, replaced).await;
    let late = give("a", &thread, "one", decides(&first, true));
    assert_eq!(link.ask(late).await, answered(AskState::Expired, false));
    assert_eq!(runs_now(&mut lab).await, None);

    let params = AfterMergeDecideParams {
        id: second.clone(),
        approve: false,
    };
    lab.window.call::<AfterMergeDecide>(params).await.unwrap();
    let declined = |rows: &[Row]| is(rows, "two", PcCardState::Closed, "Declined");
    follow(&mut link, &mut rows, declined).await;
    let late = give("b", &thread, "two", decides(&second, true));
    let reply = link.ask(late).await;
    assert!(matches!(reply, Reply::Answered(_)), "{reply:?}");
    assert_eq!(reply, answered(AskState::Denied, false));
    assert_eq!(runs_now(&mut lab).await, None);
    lab.stop().await;
}

#[tokio::test]
async fn the_apps_own_library_approves_a_command() {
    let mut lab = on_github().await;
    let (thread, agent) = lab.chat("Commands").await;
    let id = suggest(&mut lab.window, &agent, &thread, "one", "echo one").await;
    let (phone, _dir) = library(&mut lab).await;
    let chat = thread.id.0.clone();
    within("the chat", phone.open_chat(chat.clone()))
        .await
        .unwrap();
    let shows = |wanted: fn(&PcCard) -> bool| {
        let page = phone.saved_chat(chat.clone());
        page.is_some_and(|page| card(&page.rows, "one").is_some_and(wanted))
    };
    until("the card can be decided", || {
        shows(|card| card.proposal.as_ref().is_some_and(|it| it.id.is_some()))
    })
    .await;
    let answer = phone.answer(chat.clone(), "one".into(), decides(&id, true), 10_000);
    let answered = within("the answer", answer).await.unwrap();
    assert_eq!((answered.state, answered.yours), (AskState::Allowed, true));
    // At once, so the buttons cannot come back.
    assert!(shows(|card| card.state == PcCardState::Done));
    assert!(phone.unsent().is_empty());
    until("the PC's own words come", || {
        shows(|card| card.note == "Runs after every merge")
    })
    .await;
    assert_eq!(runs_now(&mut lab).await.as_deref(), Some("echo one"));
    lab.stop().await;
}
