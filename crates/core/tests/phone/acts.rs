//! What the owner does in a chat from the phone: messages with pictures, stopping, changing how
//! it goes on, and the changed files. The app's own library, a real core and the fake claude.

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use feresa_agents::host::{LocalHost, ProcessHost};
use feresa_agents::{AgentDriver, ClaudeDriver, Input, Running, ThreadStart, find_claude};
use feresa_core::TAPES_DIR;
use feresa_phone::{NewPicture, Phone, PhoneError, Surroundings, new_key};
use feresa_phone_protocol::{
    About, ChatPage, Failure, FileChange, HomeSession, LineKind, Mark, PICTURE_PART, PlanState,
    Reply, Request, RowBody,
};
use feresa_protocol::*;
use feresa_testing::until;
use futures_util::future::BoxFuture;

use super::common::fake_claude;
use super::lab::{Lab, app, item, within};
use super::library::NoEars;

/// The app's library, paired with a core whose agent is the fake claude.
struct Desk {
    lab: Lab,
    phone: Arc<Phone>,
    thread: Thread,
    _dir: feresa_testing::TempDir,
}

impl Desk {
    async fn new() -> Desk {
        Desk::with(|claude| Arc::new(claude)).await
    }

    async fn with(driver: impl FnOnce(ClaudeDriver) -> Arc<dyn AgentDriver>) -> Desk {
        let install = find_claude(Some(fake_claude())).await.unwrap();
        let mut lab = Lab::with(move |config| {
            let host: Arc<dyn ProcessHost> = LocalHost::new(Some(config.data_dir.join(TAPES_DIR)));
            config.host = Some(host.clone());
            config
                .drivers
                .register(driver(ClaudeDriver { install, host }));
        })
        .await;
        let thread = lab.window.new_chat(&lab.project.id, "Queue").await;
        let (phone, dir) = library(&mut lab).await;
        let opened = phone.open_chat(thread.id.0.clone());
        within("the chat", opened).await.unwrap();
        Desk {
            lab,
            phone,
            thread,
            _dir: dir,
        }
    }

    fn id(&self) -> String {
        self.thread.id.0.clone()
    }

    fn page(&self) -> ChatPage {
        self.phone.saved_chat(self.id()).unwrap()
    }

    fn about(&self) -> About {
        self.page().about.unwrap()
    }

    async fn says(&self, text: &str, pictures: Vec<NewPicture>) {
        let sent = self
            .phone
            .send(self.id(), text.into(), pictures, None, 20_000);
        within("the message", sent).await.unwrap();
    }

    /// The owner's own messages, and whether each still waits for the agent.
    fn said(&self) -> Vec<(String, bool)> {
        let rows = self.page().rows.into_iter();
        rows.filter_map(|row| match row.body {
            RowBody::You { text, queued, .. } => Some((text, queued)),
            _ => None,
        })
        .collect()
    }

    fn is_told(&self, wanted: &str) -> bool {
        let rows = self.page().rows;
        rows.iter()
            .any(|row| matches!(&row.body, RowBody::Reply { text, .. } if text.contains(wanted)))
    }
}

pub async fn library(lab: &mut Lab) -> (Arc<Phone>, feresa_testing::TempDir) {
    let dir = feresa_testing::tempdir().unwrap();
    let surroundings = Surroundings {
        local: true,
        clock: Arc::new(SystemTime::now),
        far: tokio::sync::watch::channel(false).1,
        goodbye: Duration::from_secs(60),
    };
    let folder = dir.path().to_str().unwrap().to_owned();
    let ears = Arc::new(NoEars);
    let phone = Phone::within(surroundings, folder, new_key(), new_key(), app(), ears).unwrap();
    let code = lab.code().await.to_text();
    let pairing = phone.pair(code, "Test phone".into());
    within("pairing", pairing).await.unwrap();
    phone.connect().await;
    (phone, dir)
}

#[tokio::test]
async fn a_project_shows_its_own_icon() {
    let mut lab = Lab::new().await;
    let (phone, _dir) = library(&mut lab).await;
    let folders = lab.folders.path().join("other");
    std::fs::create_dir_all(folders.join("app")).unwrap();
    let blue = image::RgbImage::from_pixel(200, 200, image::Rgb([0, 0, 255]));
    blue.save(folders.join("app/icon.png")).unwrap();
    let project = lab.window.add_project(&folders).await;
    let with = lab.window.new_chat(&project.id, "With an icon").await;
    let without = lab.window.new_chat(&lab.project.id, "Without").await;

    let icon = |thread: &Thread| {
        let mut home = phone.home().sessions.into_iter();
        let session = home.find(|session| session.thread_id == thread.id.0);
        session.map(|session| session.icon)
    };
    until("the icon is found", || icon(&with).flatten().is_some()).await;
    until("the other is there", || icon(&without).is_some()).await;
    assert_eq!(icon(&without), Some(None));

    let asking = phone.project_icon(None, icon(&with).flatten().unwrap());
    let png = within("the icon", asking).await.unwrap();
    let middle = image::load_from_memory(&png).unwrap().to_rgb8();
    assert_eq!(middle.get_pixel(72, 72).0, [0, 0, 255]);
    let asking = phone.project_icon(None, "0000000000000000".into());
    let gone = within("an icon that changed", asking).await;
    assert!(matches!(gone, Err(PhoneError::Failed { .. })), "{gone:?}");

    let projects = lab
        .window
        .call::<ProjectList>(ProjectListParams {})
        .await
        .unwrap();
    let shown = |id: &ProjectId| {
        let project = projects.iter().find(|project| project.id == *id);
        project.unwrap().icon.clone()
    };
    assert!(shown(&project.id).is_some_and(|it| it.starts_with("data:image/png;base64,")));
    assert_eq!(shown(&lab.project.id), None);
}

/// Else a phone would drop its icons at every start of the PC.
#[tokio::test]
async fn a_core_that_just_started_names_the_icons_in_its_first_home() {
    let mut lab = Lab::new().await;
    let folders = lab.folders.path().join("other");
    std::fs::create_dir_all(folders.join("app")).unwrap();
    let blue = image::RgbImage::from_pixel(200, 200, image::Rgb([0, 0, 255]));
    blue.save(folders.join("app/icon.png")).unwrap();
    let project = lab.window.add_project(&folders).await;
    let found = |it: &Project| it.id == project.id && it.icon.is_some();
    lab.window.event::<OnProjectChanged>(found).await;
    lab.window.new_chat(&project.id, "With an icon").await;
    let (mut phone, link) = lab.phone().await;
    drop(link);

    // The drive is away, so no search can find the icon again.
    let away = lab.folders.path().join("away");
    std::fs::rename(&folders, &away).unwrap();
    let mut lab = lab.restart().await;
    phone.moved_to(&lab.code().await);
    let home = phone.link().await.watch_home().await;
    assert!(home.iter().any(|it| it.icon.is_some()), "{home:?}");
    lab.stop().await;
}

#[tokio::test]
async fn a_message_with_a_picture_is_answered_and_the_picture_comes_back() {
    let desk = Desk::new().await;
    let data: Vec<u8> = (0..PICTURE_PART + 9).map(|n| (n % 251) as u8).collect();
    let picture = NewPicture {
        media_type: "image/jpeg".into(),
        data: data.clone(),
    };
    desk.says("look at this", vec![picture]).await;
    until("it is answered", || desk.is_told("ok")).await;
    assert!(desk.phone.waiting_messages(desk.id()).is_empty());
    assert_eq!(desk.said(), [("look at this".to_owned(), false)]);

    let ids = desk.page().rows.into_iter().find_map(|row| match row.body {
        RowBody::You { picture_ids, .. } => Some(picture_ids),
        _ => None,
    });
    let [id] = &ids.unwrap()[..] else {
        panic!("one picture was sent");
    };
    let picture = desk.phone.picture(desk.id(), id.clone());
    assert!(within("the picture", picture).await.unwrap() == data);
    desk.lab.stop().await;
}

#[tokio::test]
async fn a_turn_is_stopped_from_the_phone() {
    let desk = Desk::new().await;
    desk.says("count to 9000 slowly", Vec::new()).await;
    until("it counts", || desk.is_told("3")).await;
    assert!(desk.about().can_stop);
    let stopping = desk.phone.stop(desk.id());
    within("stopping", stopping).await.unwrap();
    until("it has stopped", || {
        !desk.about().can_stop && desk.page().mark != Mark::Running
    })
    .await;
    desk.says("hello", Vec::new()).await;
    until("it goes on", || desk.is_told("ok")).await;
    desk.lab.stop().await;
}

#[tokio::test]
async fn a_queued_message_is_sent_now() {
    let desk = Desk::new().await;
    // The file never comes, so only sending now gets the agent past its command.
    let never = desk.lab.folders.path().join("never");
    let command = format!("run a long command until {}", never.display());
    desk.says(&command, Vec::new()).await;
    until("the command runs", || {
        let rows = desk.page().rows;
        rows.iter()
            .any(|row| matches!(row.body, RowBody::Steps { .. }))
    })
    .await;
    desk.says("and this", Vec::new()).await;
    let queued = ("and this".to_owned(), true);
    until("it waits", || desk.said().contains(&queued)).await;
    let rows = desk.page().rows;
    let row = rows
        .iter()
        .find(|row| matches!(row.body, RowBody::You { queued: true, .. }));
    let now = desk.phone.send_now(desk.id(), row.unwrap().id.clone());
    within("sending now", now).await.unwrap();
    until("the agent has it", || {
        desk.said().contains(&("and this".to_owned(), false))
    })
    .await;
    desk.lab.stop().await;
}

#[tokio::test]
async fn the_model_and_the_mode_are_changed_from_the_phone() {
    let desk = Desk::new().await;
    desk.says("hello", Vec::new()).await;
    until("its models are known", || !desk.about().models.is_empty()).await;
    let model = desk.about().models[0].clone();
    let effort = model.efforts.last().unwrap().id.clone();
    let set = desk
        .phone
        .set_model(desk.id(), model.id.clone(), Some(effort.clone()));
    within("the model", set).await.unwrap();
    until("the model is set", || {
        let about = desk.about();
        (about.model, about.effort) == (Some(model.id.clone()), Some(effort.clone()))
    })
    .await;
    let mode = desk.about().modes.last().unwrap().id.clone();
    assert_ne!(desk.about().mode.as_ref(), Some(&mode));
    let set = desk.phone.set_mode(desk.id(), mode.clone());
    within("the mode", set).await.unwrap();
    until("the mode is set", || {
        desk.about().mode.as_ref() == Some(&mode)
    })
    .await;
    desk.lab.stop().await;
}

#[expect(
    clippy::disallowed_methods,
    reason = "in a test, a pipe end one of these takes only delays a child's exit"
)]
pub async fn git(folder: &Path, args: &[&str]) {
    let done = tokio::process::Command::new("git")
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args([
            "-c",
            "init.defaultBranch=main",
            "-c",
            "maintenance.auto=false",
        ])
        .args(args)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", folder.join("no.gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .status();
    assert!(within("git", done).await.unwrap().success());
}

#[tokio::test]
async fn changed_files_and_their_diffs_are_read_on_the_phone() {
    let mut lab = Lab::new().await;
    let folder = lab.folders.path().join("app");
    std::fs::write(folder.join("a.txt"), "one\ntwo\n").unwrap();
    git(&folder, &["init", "-q"]).await;
    git(&folder, &["add", "-A"]).await;
    git(&folder, &["commit", "-q", "-m", "first"]).await;
    let thread = lab.window.new_chat(&lab.project.id, "Edits").await;
    std::fs::write(folder.join("a.txt"), "one\n2\n").unwrap();
    std::fs::write(folder.join("b.txt"), "new\n").unwrap();

    let (phone, _dir) = library(&mut lab).await;
    let files = phone.changes(thread.id.0.clone());
    let files = within("the files", files).await.unwrap();
    let told: Vec<_> = files
        .iter()
        .map(|file| (file.path.as_str(), file.change, file.added, file.removed))
        .collect();
    let (changed, added) = (FileChange::Modified, FileChange::Added);
    assert_eq!(told, [("a.txt", changed, 1, 1), ("b.txt", added, 1, 0)]);

    let diff = phone.diff(thread.id.0.clone(), "a.txt".into());
    let diff = within("the diff", diff).await.unwrap();
    let lines: Vec<_> = diff.hunks[0]
        .lines
        .iter()
        .map(|line| (line.kind, line.text.as_str()))
        .collect();
    let (same, del, add) = (LineKind::Context, LineKind::Del, LineKind::Add);
    assert_eq!(lines, [(same, "one"), (del, "two"), (add, "2")]);
    assert!(!diff.cut);
    let outside = phone.diff(thread.id.0.clone(), "..\\secret.txt".into());
    assert!(within("a diff outside", outside).await.is_err());
    lab.stop().await;
}

fn message(thread: &Thread, send_id: &str) -> Request {
    Request::Send {
        send_id: send_id.into(),
        thread_id: thread.id.0.clone(),
        text: "and this".into(),
        pictures: Vec::new(),
        videos: Vec::new(),
    }
}

#[tokio::test]
async fn the_same_message_twice_reaches_the_agent_once() {
    const SEND_ID: &str = "0197a5b2-6c1e-7a50-9d5e-3f1d2c4b5a69";
    let mut lab = Lab::new().await;
    let (thread, mut agent) = lab.chat("Twice").await;
    let (mut phone, mut link) = lab.phone().await;
    agent.ends("turn").await;
    let idle = |changed: &Thread| changed.status == ThreadStatus::Idle;
    lab.window.event::<OnThreadChanged>(idle).await;
    assert_eq!(link.ask(message(&thread, SEND_ID)).await, Reply::Sent {});
    drop(link);
    let mut link = phone.link().await;
    assert_eq!(link.ask(message(&thread, SEND_ID)).await, Reply::Sent {});
    let given = agent.answer().await;
    assert!(
        matches!(&given, Input::Send { item_id, .. } if item_id.0 == SEND_ID),
        "{given:?}"
    );
    agent.takes(SEND_ID).await;
    agent.begins("second").await;
    agent.ends("second").await;
    lab.window.event::<OnThreadChanged>(idle).await;
    assert_eq!(link.ask(message(&thread, SEND_ID)).await, Reply::Sent {});
    const NEXT: &str = "0197a5b2-6c1e-7a50-9d5e-3f1d2c4b5a70";
    assert_eq!(link.ask(message(&thread, NEXT)).await, Reply::Sent {});
    let given = agent.answer().await;
    assert!(
        matches!(&given, Input::Send { item_id, .. } if item_id.0 == NEXT),
        "{given:?}"
    );
    agent.takes(NEXT).await;
    let page = link.open(&thread.id).await;
    let copies = page.rows.iter().filter(|row| row.id == SEND_ID).count();
    assert_eq!(copies, 1);

    // A chat read back from disk knows it too.
    let mut lab = lab.restart().await;
    phone.moved_to(&lab.code().await);
    let mut link = phone.link().await;
    assert_eq!(link.ask(message(&thread, SEND_ID)).await, Reply::Sent {});
    let page = link.open(&thread.id).await;
    let copies = page.rows.iter().filter(|row| row.id == SEND_ID).count();
    assert_eq!(copies, 1);

    let odd = link.fails(message(&thread, "not an id")).await;
    assert_eq!(odd, Failure::Other);
    lab.stop().await;
}

/// The fake claude, which cannot be started the first time.
struct FailsFirst {
    claude: ClaudeDriver,
    failed: AtomicBool,
}

impl AgentDriver for FailsFirst {
    fn kind(&self) -> AgentKind {
        AgentKind::Claude
    }

    fn start(&self, thread: ThreadStart, tape: &str) -> BoxFuture<'static, io::Result<Running>> {
        if self.failed.swap(true, Ordering::Relaxed) {
            self.claude.start(thread, tape)
        } else {
            Box::pin(async { Err(io::Error::other("it is out today")) })
        }
    }
}

#[tokio::test]
async fn a_failed_chat_is_retried_from_the_phone() {
    let desk = Desk::with(|claude| {
        let failed = AtomicBool::new(false);
        Arc::new(FailsFirst { claude, failed })
    })
    .await;
    desk.says("hello", Vec::new()).await;
    until("it has failed", || desk.about().can_retry).await;
    assert_eq!(desk.page().mark, Mark::Failed);
    assert!(!desk.about().can_stop);
    let retrying = desk.phone.retry(desk.id());
    within("retrying", retrying).await.unwrap();
    until("it is answered", || desk.is_told("ok")).await;
    until("it has not failed", || !desk.about().can_retry).await;
    let retrying = desk.phone.retry(desk.id());
    let again = within("retrying what has not failed", retrying).await;
    assert!(matches!(again, Err(PhoneError::Failed { .. })), "{again:?}");
    desk.lab.stop().await;
}

#[tokio::test]
async fn a_message_the_agent_missed_goes_once_to_the_next_one() {
    const SEND_ID: &str = "0197a5b2-6c1e-7a50-9d5e-3f1d2c4b5a71";
    let mut lab = Lab::new().await;
    let (thread, agent) = lab.chat("Missed").await;
    let (_phone, mut link) = lab.phone().await;
    agent.session("s-1").await;
    agent.ends("turn").await;
    let idle = |changed: &Thread| changed.status == ThreadStatus::Idle;
    lab.window.event::<OnThreadChanged>(idle).await;
    let ending = agent.stops_listening();
    for _ in 0..2 {
        let reply = link.ask(message(&thread, SEND_ID)).await;
        assert_eq!(reply, Reply::Sent {});
    }
    drop(ending);
    let mut next = lab.agent().await;
    let given = next.answer().await;
    assert!(
        matches!(&given, Input::Send { item_id, .. } if item_id.0 == SEND_ID),
        "{given:?}"
    );
    let again = link.ask(message(&thread, SEND_ID)).await;
    assert_eq!(again, Reply::Sent {});
    next.has_no_answer();
    lab.stop().await;
}

#[tokio::test]
async fn the_phone_hears_that_the_agent_ended_before_it_read_a_message_sent_now() {
    const SEND_ID: &str = "0197a5b2-6c1e-7a50-9d5e-3f1d2c4b5a72";
    let mut lab = Lab::new().await;
    let (thread, mut agent) = lab.chat("Left").await;
    let (_phone, mut link) = lab.phone().await;
    agent.session("s-1").await;
    let about = link.open(&thread.id).await.about.unwrap();
    assert_eq!((about.can_stop, about.starting), (true, false));
    link.ask(message(&thread, SEND_ID)).await;
    let now = Request::SendNow {
        thread_id: thread.id.0.clone(),
        item_id: SEND_ID.into(),
    };
    assert_eq!(link.ask(now).await, Reply::Done {});
    let given = agent.answer().await;
    assert!(
        matches!(&given, Input::Send { item_id, .. } if item_id.0 == SEND_ID),
        "{given:?}"
    );

    drop(agent);
    let next = lab.agent().await;
    let starting = |about: &About| about.can_stop && about.starting;
    let page = loop {
        if let feresa_phone_protocol::Event::ChatAbout { about, .. } = link.event().await
            && starting(&about)
        {
            break link.open(&thread.id).await;
        }
    };
    let queued = |row: &feresa_phone_protocol::Row| {
        row.id == SEND_ID && matches!(row.body, RowBody::You { queued: true, .. })
    };
    assert!(page.rows.iter().any(queued), "{:?}", page.rows);
    next.begins("next").await;
    loop {
        if let feresa_phone_protocol::Event::ChatAbout { about, .. } = link.event().await
            && !about.starting
        {
            assert!(about.can_stop);
            break;
        }
    }
    lab.stop().await;
}

fn steps(states: [TodoStatus; 2]) -> Item {
    let entries = ["Read", "Write"].iter().zip(states);
    let entries = entries.map(|(text, status)| TodoEntry {
        text: (*text).into(),
        status,
    });
    let entries = entries.collect();
    item("plan", ItemBody::Todo { entries })
}

#[tokio::test]
async fn home_tells_how_far_the_agent_is_until_it_is_through() {
    let mut lab = Lab::new().await;
    let (_, agent) = lab.chat("Steps").await;
    agent.begins("turn").await;
    agent
        .put(steps([TodoStatus::InProgress, TodoStatus::Pending]))
        .await;
    let (_phone, mut link) = lab.phone().await;
    let mut home = link.watch_home().await;
    let is = |plan: Option<(u32, u32)>| {
        move |home: &[HomeSession]| {
            let told = home.iter().map(|session| session.plan);
            told.map(|it| it.map(|it| (it.done, it.steps))).eq([plan])
        }
    };
    link.home_until(&mut home, is(Some((0, 2)))).await;
    assert_eq!(home[0].line.as_deref(), Some("Read"));
    agent
        .put(steps([TodoStatus::Done, TodoStatus::InProgress]))
        .await;
    link.home_until(&mut home, is(Some((1, 2)))).await;
    assert_eq!(home[0].line.as_deref(), Some("Write"));
    agent.put(steps([TodoStatus::Done, TodoStatus::Done])).await;
    link.home_until(&mut home, is(None)).await;
    assert_eq!(home[0].line.as_deref(), Some("Working"));
    lab.stop().await;
}

#[tokio::test]
async fn a_step_left_from_an_earlier_message_is_not_what_it_does_now() {
    let mut lab = Lab::new().await;
    let (thread, mut agent) = lab.chat("Steps").await;
    let (_phone, mut link) = lab.phone().await;
    let mut home = link.watch_home().await;
    agent.begins("first").await;
    agent
        .put(steps([TodoStatus::InProgress, TodoStatus::Pending]))
        .await;
    let says = |line: &'static str| {
        move |home: &[HomeSession]| home.iter().any(|it| it.line.as_deref() == Some(line))
    };
    link.home_until(&mut home, says("Read")).await;
    agent.ends("first").await;
    link.home_until(&mut home, |home| home[0].mark != Mark::Running)
        .await;

    lab.window.send(&thread.id, "fix the typo").await;
    let sent = loop {
        if let Input::Send { item_id, .. } = agent.answer().await {
            break item_id.0;
        }
    };
    agent.takes(&sent).await;
    agent.begins("second").await;
    let fresh = |home: &[HomeSession]| says("Working")(home) && home[0].plan.is_none();
    link.home_until(&mut home, fresh).await;
    agent
        .put(steps([TodoStatus::Done, TodoStatus::InProgress]))
        .await;
    link.home_until(&mut home, says("Write")).await;
    lab.stop().await;
}

#[tokio::test]
async fn the_sheet_tells_the_steps_and_the_sessions_other_chats() {
    let mut lab = Lab::new().await;
    let (thread, agent) = lab.chat("Steps").await;
    agent
        .put(steps([TodoStatus::Done, TodoStatus::InProgress]))
        .await;
    // Far more than the page holds.
    for n in 0..80 {
        let said = super::lab::text(&format!("said-{n}"), "line", false);
        agent.put(said).await;
    }
    agent.ends("turn").await;
    let idle = |changed: &Thread| changed.status == ThreadStatus::Idle;
    lab.window.event::<OnThreadChanged>(idle).await;
    let (_phone, mut link) = lab.phone().await;
    let page = link.open(&thread.id).await;
    assert!(page.first_item > 1);
    let about = page.about.unwrap();
    let states: Vec<PlanState> = about.plan.iter().map(|step| step.state).collect();
    assert_eq!(states, [PlanState::Done, PlanState::Working]);
    assert_eq!(about.chats.len(), 1);

    let second = ThreadCreateParams {
        session_id: thread.session_id.clone(),
        agent: AgentKind::Claude,
    };
    let second = lab.window.call::<ThreadCreate>(second).await.unwrap();
    let told = loop {
        if let feresa_phone_protocol::Event::ChatAbout { about, .. } = link.event().await {
            break about;
        }
    };
    let ids: Vec<&str> = told
        .chats
        .iter()
        .map(|chat| chat.thread_id.as_str())
        .collect();
    assert_eq!(ids, [thread.id.0.as_str(), second.id.0.as_str()]);
    lab.stop().await;
}
