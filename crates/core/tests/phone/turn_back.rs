//! Going back to a message, going on from a reply in another chat, and what is new, from the
//! app's own library.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use feresa_agents::Input;
use feresa_core::claude_home::{ClaudeHome, HomeStatus};
use feresa_phone::{
    DrawnChat, Line, NewFile, NewVideos, Phone, PhoneError, Reader, TurnState, drawn_chat,
};
use feresa_phone_protocol::{
    About, ChatPage, RewindCheck, RewindFile, Rewound, RowBody, SentVideos,
};
use feresa_protocol::*;
use feresa_testing::until;
use futures_util::future::BoxFuture;
use serde_json::json;

use super::acts::library;
use super::lab::{Agent, Lab, within};

const CONVERSATION: &str = "0b6f2f3e-3f1c-4c36-9a53-111111111111";

struct Home(PathBuf);

impl ClaudeHome for Home {
    fn status(&self) -> BoxFuture<'static, anyhow::Result<HomeStatus>> {
        let projects_dir = self.0.clone();
        Box::pin(async move {
            Ok(HomeStatus {
                signed_in: true,
                projects_dir,
                version: "2".into(),
            })
        })
    }
}

fn git(folder: &Path, args: &[&str]) {
    let who = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
    let mut git = Command::new("git");
    git.current_dir(folder).args(who).args(args);
    let done = feresa_agents::spawn_alone_std(&mut git).unwrap().wait();
    assert!(done.unwrap().success(), "git {args:?}");
}

/// A chat in a worktree, open on the phone, whose Claude writes its conversation down as Claude
/// Code does.
struct Desk {
    lab: Lab,
    phone: Arc<Phone>,
    session: Session,
    id: String,
    agent: Option<Agent>,
    turn: u32,
    _dir: feresa_testing::TempDir,
}

impl Desk {
    async fn new() -> Desk {
        let mut lab = Lab::with(|config| {
            config.claude_home = Arc::new(Home(config.data_dir.join("claude")));
        })
        .await;
        let repo = lab.folders.path().join("harbor");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "a file"]);
        let path = repo.to_str().unwrap().into();
        let project = lab.window.call::<ProjectAdd>(ProjectAddParams { path });
        let project = project.await.unwrap();
        let session = lab.window.call::<SessionCreate>(SessionCreateParams {
            project_id: project.id,
            title: Some("Queue".into()),
            worktree: true,
            from: None,
            more_issues: Vec::new(),
        });
        let session = session.await.unwrap();
        let thread = lab.window.call::<ThreadCreate>(ThreadCreateParams {
            session_id: session.id.clone(),
            agent: AgentKind::Claude,
        });
        let id = thread.await.unwrap().id.0;
        let (phone, dir) = library(&mut lab).await;
        within("the chat", phone.open_chat(id.clone()))
            .await
            .unwrap();
        Desk {
            lab,
            phone,
            session,
            id,
            agent: None,
            turn: 0,
            _dir: dir,
        }
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(Path::new(&self.session.workdir).join(name), text).unwrap();
    }

    /// Git ends lines as the machine's settings say.
    fn read(&self, name: &str) -> Option<String> {
        let text = std::fs::read_to_string(Path::new(&self.session.workdir).join(name)).ok()?;
        Some(text.replace("\r\n", "\n"))
    }

    fn note_down(&self, role: &str, uuid: &str) {
        let folder = self.lab.dir.path().join("claude").join("C--app");
        std::fs::create_dir_all(&folder).unwrap();
        let line = json!({
            "type": role, "uuid": uuid, "sessionId": CONVERSATION,
            "message": { "role": role, "content": "in other words" },
        });
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(folder.join(format!("{CONVERSATION}.jsonl")));
        writeln!(file.unwrap(), "{line}").unwrap();
    }

    /// Sends a message from the phone; Claude is about to do its first edit for it.
    async fn say(&mut self, text: &str) -> String {
        self.say_with(text, None).await.0
    }

    /// Answers the text as Claude got it, too.
    async fn say_with(&mut self, text: &str, videos: Option<NewVideos>) -> (String, String) {
        let sent = self
            .phone
            .send(self.id.clone(), text.into(), Vec::new(), videos, 60_000);
        within("the message", sent).await.unwrap();
        let mut agent = match self.agent.take() {
            Some(agent) => agent,
            None => self.lab.agent().await,
        };
        let (item, uuid, given) = loop {
            if let Input::Send {
                item_id,
                uuid,
                text,
                ..
            } = agent.answer().await
            {
                break (item_id.0, uuid, text);
            }
        };
        self.note_down("user", &uuid);
        agent.session(CONVERSATION).await;
        agent.takes(&item).await;
        self.turn += 1;
        agent.begins(&format!("t{}", self.turn)).await;
        agent.edits(&self.session.workdir).await;
        self.agent = Some(agent);
        (item, given)
    }

    /// Claude ends its turn with a reply, which the phone shows.
    async fn done(&mut self) -> String {
        let id = self.ends().await;
        let shown = || self.about().can_rewind && self.rows().contains(&id);
        until("the phone shows the end of the turn", shown).await;
        id
    }

    async fn ends(&mut self) -> String {
        let turn = format!("t{}", self.turn);
        let id = format!("reply-{}", self.turn);
        self.note_down("assistant", &id);
        let agent = self.agent.as_mut().unwrap();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        agent
            .put(Item {
                id: ItemId(id.clone()),
                turn_id: Some(TurnId(turn.clone())),
                parent_id: None,
                at_ms: now.as_millis() as i64,
                body: ItemBody::AssistantText {
                    text: format!("Done {turn}."),
                    streaming: false,
                },
            })
            .await;
        agent.ends(&turn).await;
        agent.edits(&self.session.workdir).await;
        id
    }

    /// Claude ends as soon as it is told to, which a rewind waits for.
    fn lets_go(&mut self) {
        if let Some(agent) = self.agent.take() {
            tokio::spawn(agent.leaves_when_let_go());
        }
    }

    fn page(&self) -> ChatPage {
        self.phone.saved_chat(self.id.clone()).unwrap()
    }

    fn about(&self) -> About {
        self.page().about.unwrap_or_default()
    }

    fn rows(&self) -> Vec<String> {
        self.page().rows.into_iter().map(|row| row.id).collect()
    }

    async fn check(&self, item: &str) -> Result<RewindCheck, PhoneError> {
        let check = self.phone.rewind_check(self.id.clone(), item.into());
        within("the check", check).await
    }

    async fn rewind(&mut self, item: &str, files: bool, losing: &[&str]) -> Result<(), PhoneError> {
        self.lets_go();
        let losing = losing.iter().map(|path| (*path).to_owned()).collect();
        let done = self
            .phone
            .rewind(self.id.clone(), item.into(), files, losing);
        within("the rewind", done).await
    }
}

fn drawn(page: ChatPage) -> DrawnChat {
    drawn_chat(page, Reader::default())
}

/// The replies marked as new.
fn new(page: ChatPage) -> Vec<String> {
    let lines = drawn(page).lines.into_iter();
    lines
        .filter_map(|line| match line {
            Line::Row {
                row,
                mark: Some(mark),
                ..
            } if mark.is_new => Some(row.id),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_chat_and_its_files_go_back_from_the_phone_and_return() {
    let mut desk = Desk::new().await;
    let first = desk.say("Start").await;
    assert!(!desk.about().can_rewind, "Claude is at work");
    let refused = desk.check(&first).await.unwrap_err();
    assert!(
        matches!(&refused, PhoneError::Failed { message } if message.contains("still working")),
        "{refused:?}"
    );
    desk.write("a.txt", "two\n");
    let answer = desk.done().await;
    // Longer than a row shows.
    let long = "Go on. ".repeat(10_000);
    let second = desk.say(&long).await;
    desk.write("a.txt", "three\n");
    desk.write("new.txt", "new\n");
    let last = desk.done().await;
    desk.write("mine.txt", "mine\n");
    let all = desk.rows();
    assert_eq!(all, [&first, &answer, &second, &last].map(Clone::clone));

    let file = |path: &str, removed, own| RewindFile {
        path: path.into(),
        removed,
        own,
    };
    let check = desk.check(&second).await.unwrap();
    let changed = RewindCheck {
        messages: 1,
        text: long,
        videos: None,
        files: vec![
            file("a.txt", false, false),
            file("mine.txt", true, true),
            file("new.txt", true, false),
        ],
        stay: None,
    };
    assert_eq!(check, changed);

    // A file of the owner's they were not told of stops it, with nothing changed.
    let refused = desk.rewind(&second, true, &[]).await.unwrap_err();
    assert!(
        matches!(&refused, PhoneError::Failed { message } if message.starts_with("mine.txt has changed")),
        "{refused:?}"
    );
    assert_eq!(desk.read("mine.txt").as_deref(), Some("mine\n"));
    assert_eq!(desk.read("a.txt").as_deref(), Some("three\n"));
    assert_eq!((desk.rows(), desk.about().rewound), (all.clone(), None));

    desk.rewind(&second, true, &["mine.txt"]).await.unwrap();
    until("the page went back", || desk.about().rewound.is_some()).await;
    let rewound = Rewound {
        messages: 1,
        files: 3,
    };
    assert_eq!(desk.about().rewound, Some(rewound));
    assert_eq!(desk.rows(), all[..2]);
    assert_eq!(desk.read("a.txt").as_deref(), Some("two\n"));
    assert_eq!((desk.read("new.txt"), desk.read("mine.txt")), (None, None));

    let undo = desk.phone.rewind_undo(desk.id.clone());
    within("the undo", undo).await.unwrap();
    until("the page is whole again", || {
        desk.about().rewound.is_none() && desk.rows() == all
    })
    .await;
    assert_eq!(desk.read("a.txt").as_deref(), Some("three\n"));
    assert_eq!(desk.read("new.txt").as_deref(), Some("new\n"));
    assert_eq!(desk.read("mine.txt").as_deref(), Some("mine\n"));
    let again = desk.phone.rewind_undo(desk.id.clone());
    assert!(within("a second undo", again).await.is_err());

    // The conversation alone; the next message settles it.
    desk.rewind(&second, false, &[]).await.unwrap();
    until("the page went back", || desk.about().rewound.is_some()).await;
    assert_eq!(desk.read("a.txt").as_deref(), Some("three\n"));
    desk.say("Another way").await;
    until("it is settled", || desk.about().rewound.is_none()).await;
    let undo = desk.phone.rewind_undo(desk.id.clone());
    assert!(within("an undo too late", undo).await.is_err());
    desk.lets_go();
    desk.lab.stop().await;
}

async fn delete(desk: &mut Desk, session_id: SessionId) {
    let gone = SessionDeleteParams {
        session_id,
        delete_branch: true,
        force: true,
        agreed: None,
    };
    let gone = desk.lab.window.call::<SessionDelete>(gone);
    gone.await.unwrap();
}

#[tokio::test]
async fn a_rewound_video_goes_again_and_stays_for_as_long_as_a_chat_shows_it() {
    let mut desk = Desk::new().await;
    desk.say("Start").await;
    desk.done().await;
    let picked = desk._dir.path().join("picked");
    std::fs::write(&picked, "video").unwrap();
    let new = NewVideos {
        send_id: "0193a7f0-aaaa-7bbb-8ccc-0123456789ab".into(),
        again: Vec::new(),
        files: vec![NewFile {
            path: picked.to_str().unwrap().into(),
            name: "a clip.mov".into(),
            modified_ms: None,
        }],
    };
    let (first, given) = desk.say_with("Look", Some(new)).await;
    let path = given.strip_prefix("Look\n\n@\"").expect(&given);
    let path = PathBuf::from(path.strip_suffix('"').unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), b"video");
    desk.done().await;

    let sent = desk.check(&first).await.unwrap().videos.unwrap();
    let names = vec![format!("{}/{first}/a clip.mov", desk.id)];
    let text = "Look".into();
    assert_eq!(sent, SentVideos { text, names });
    desk.rewind(&first, false, &[]).await.unwrap();
    until("the page went back", || desk.about().rewound.is_some()).await;
    let again = NewVideos {
        send_id: "0193a7f0-bbbb-7bbb-8ccc-0123456789ab".into(),
        again: sent.names.clone(),
        files: Vec::new(),
    };
    let (second, same) = desk.say_with("Look", Some(again)).await;
    assert_eq!(same, given);
    assert!(desk.phone.transfers().is_empty(), "it was sent twice");
    let reply = desk.done().await;
    // Of the message that goes again the video can go back once more.
    let sent_again = desk.check(&second).await.unwrap().videos;
    assert_eq!(sent_again, Some(sent));

    let fork = desk.phone.fork(desk.id.clone(), reply, true);
    let fork = within("the fork", fork).await.unwrap();
    let fork = within("its chat", desk.phone.open_chat(fork))
        .await
        .unwrap();
    desk.lets_go();
    let session = desk.session.id.clone();
    delete(&mut desk, session).await;
    assert_eq!(std::fs::read(&path).unwrap(), b"video", "the fork shows it");
    delete(&mut desk, SessionId(fork.session_id)).await;
    assert!(!path.exists());
    let left = std::fs::read_dir(desk.lab.dir.path().join("videos")).unwrap();
    assert_eq!(left.count(), 0);
    desk.lab.stop().await;
}

#[tokio::test]
async fn a_reply_is_forked_into_a_chat_or_a_session_that_opens() {
    let mut desk = Desk::new().await;
    desk.say("Start").await;
    desk.write("a.txt", "two\n");
    let reply = desk.done().await;
    desk.say("Go on").await;
    desk.write("a.txt", "three\n");
    desk.done().await;
    assert!(desk.about().can_fork && desk.about().can_fork_session);
    let files = desk.phone.fork_check(desk.id.clone(), reply.clone());
    assert!(within("the check", files).await.unwrap());

    for new_session in [false, true] {
        let fork = desk.phone.fork(desk.id.clone(), reply.clone(), new_session);
        let fork = within("the fork", fork).await.unwrap();
        assert_ne!(fork, desk.id);
        let page = desk.phone.open_chat(fork);
        let page = within("the new chat", page).await.unwrap();
        let said = page.rows.iter().filter_map(|row| match &row.body {
            RowBody::You { text, .. } | RowBody::Reply { text, .. } => Some(text.as_str()),
            _ => None,
        });
        assert_eq!(said.collect::<Vec<_>>(), ["Start", "Done t1."]);
        let same = page.session_id == desk.session.id.0;
        assert_eq!(same, !new_session);
    }
    desk.lets_go();
    desk.lab.stop().await;
}

#[tokio::test]
async fn a_finished_turn_tells_its_time_and_what_came_while_away_is_new() {
    let mut desk = Desk::new().await;
    let first = desk.say("Start").await;
    let live = || drawn(desk.page()).live;
    until("the turn is under way", || live().is_some()).await;
    let seen = desk.done().await;
    let page = desk.page();
    let Line::Turn { id, turn } = drawn(page.clone()).lines.swap_remove(1) else {
        panic!("the message has a line under it");
    };
    assert_eq!(id, format!("turn:{first}"));
    assert_eq!((turn.state, turn.since_ms), (TurnState::Completed, None));
    assert_eq!(new(page), [""; 0], "the owner saw it come in");

    desk.say("Go on").await;
    desk.phone.close_chat(desk.id.clone());
    // The PC answers in turn, so by then it knows the chat was closed.
    let next = desk.phone.fork_check(desk.id.clone(), seen.clone());
    within("the PC's next answer", next).await.unwrap();
    let answer = desk.ends().await;
    let thread = ThreadId(desk.id.clone());
    let ended = |now: &Thread| now.id == thread && now.unread;
    desk.lab.window.event::<OnThreadChanged>(ended).await;

    let page = desk.phone.open_chat(desk.id.clone());
    let page = within("the chat again", page).await.unwrap();
    assert_eq!(new(page.clone()), [answer.as_str()]);
    // Read as far as the PC knows by now, and still new to who reads it here.
    let said_ms = page.rows.last().unwrap().at_ms;
    let is_read = |mark: &ReadMark| mark.to_ms >= said_ms;
    let read = |now: &Thread| now.id == thread && now.read.as_ref().is_some_and(is_read);
    desk.lab.window.event::<OnThreadChanged>(read).await;
    let page = desk.phone.open_chat(desk.id.clone());
    let page = within("the page once more", page).await.unwrap();
    assert_eq!(new(page), [answer.as_str()]);

    desk.phone.close_chat(desk.id.clone());
    let page = desk.phone.open_chat(desk.id.clone());
    let page = within("the chat a third time", page).await.unwrap();
    assert_eq!(new(page.clone()), [""; 0]);
    assert!(page.rows.iter().any(|row| row.id == seen));
    desk.lets_go();
    desk.lab.stop().await;
}
