//! Taking a chat back to before one of its messages, and forking one from a reply.

#[path = "common/lab.rs"]
mod lab;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use feresa_agents::Input;
use feresa_core::CoreConfig;
use feresa_core::claude_home::{ClaudeHome, HomeStatus};
use feresa_core::store::outside;
use feresa_protocol::*;
use futures_util::future::BoxFuture;
use lab::{Agent, Client, Lab, git};
use serde_json::{Value, json};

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

fn with_home(config: &mut CoreConfig) {
    config.claude_home = Arc::new(Home(config.data_dir.join("claude")));
}

/// A chat whose Claude writes its conversation down as Claude Code does.
struct Chat {
    client: Client,
    session: Session,
    thread: ThreadId,
    agent: Option<Agent>,
    conversations: PathBuf,
    turn: u32,
}

impl Chat {
    async fn new(lab: &Lab, worktree: bool) -> Chat {
        std::fs::write(lab.repo().join("a.txt"), "one\n").unwrap();
        lab.git(&["add", "."]);
        lab.git(&["commit", "-q", "-m", "a file"]);
        let mut client = lab.client().await;
        let project = client.project(&lab.repo()).await;
        let session = client.session(&project, worktree).await;
        Chat::in_session(lab, client, session).await
    }

    async fn in_session(lab: &Lab, mut client: Client, session: Session) -> Chat {
        let thread = client
            .call::<ThreadCreate>(ThreadCreateParams {
                session_id: session.id.clone(),
                agent: AgentKind::Claude,
            })
            .await
            .unwrap();
        Chat {
            client,
            session,
            thread: thread.id,
            agent: None,
            conversations: lab.dir.path().join("claude"),
            turn: 0,
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        Path::new(&self.session.workdir).join(name)
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.file(name), text).unwrap();
    }

    fn read(&self, name: &str) -> Option<String> {
        read(&self.file(name))
    }

    fn note_down(&self, role: &str, uuid: &str, text: &str) {
        let folder = self.conversations.join("C--app");
        std::fs::create_dir_all(&folder).unwrap();
        let line = json!({
            "type": role, "uuid": uuid, "sessionId": CONVERSATION,
            "message": {"role": role, "content": text},
        });
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(folder.join(format!("{CONVERSATION}.jsonl")));
        writeln!(file.unwrap(), "{line}").unwrap();
    }

    /// Sends a message; Claude is about to do its first edit for it.
    async fn say(&mut self, lab: &mut Lab, text: &str) -> ItemId {
        let sent = self
            .client
            .call::<ThreadSend>(ThreadSendParams {
                thread_id: self.thread.clone(),
                text: text.into(),
                images: Vec::new(),
                mentions: Vec::new(),
                attachments: Vec::new(),
            })
            .await
            .unwrap();
        let mut agent = match self.agent.take() {
            Some(agent) => agent,
            None => lab.started().await,
        };
        let uuid = loop {
            if let Input::Send { uuid, .. } = agent.input.recv().await.expect("the message") {
                break uuid;
            }
        };
        self.note_down("user", &uuid, "in other words");
        agent.has_conversation(CONVERSATION).await;
        agent.takes(sent.item_id.clone()).await;
        self.turn += 1;
        let turn_id = TurnId(format!("t{}", self.turn));
        agent.emit(ThreadEvent::TurnStarted { turn_id }).await;
        let status = ThreadStatus::Running;
        agent.emit(ThreadEvent::Status { status }).await;
        agent.edits(None).await;
        self.agent = Some(agent);
        sent.item_id
    }

    /// Claude ends its turn with a reply.
    async fn done(&mut self) -> ItemId {
        let turn_id = TurnId(format!("t{}", self.turn));
        let id = ItemId(format!("reply-{}-{}", self.thread.0, self.turn));
        self.note_down("assistant", &id.0, "Done.");
        let agent = self.agent.as_mut().unwrap();
        let item = Item {
            id: id.clone(),
            turn_id: Some(turn_id.clone()),
            parent_id: None,
            at_ms: 0,
            body: ItemBody::AssistantText {
                text: "Done.".into(),
                streaming: false,
            },
        };
        agent.emit(ThreadEvent::Upsert { item }).await;
        agent
            .emit(ThreadEvent::TurnEnded {
                turn_id,
                outcome: TurnOutcome::Completed,
                usage: None,
            })
            .await;
        let status = ThreadStatus::Idle;
        agent.emit(ThreadEvent::Status { status }).await;
        // Answered once the files are copied.
        agent.shell("true", || {}).await;
        id
    }

    /// Claude ends as soon as it is told to.
    fn lets_go(&mut self) {
        if let Some(agent) = self.agent.take() {
            tokio::spawn(async move {
                let mut whole = agent;
                while whole.input.recv().await.is_some() {}
            });
        }
    }

    async fn check(&mut self, item: &ItemId) -> Result<RewindCheck, RpcError> {
        let params = ThreadPointParams {
            thread_id: self.thread.clone(),
            item_id: item.clone(),
        };
        self.client.call::<RewindCheckGet>(params).await
    }

    async fn changes(&mut self, item: &ItemId) -> Vec<(String, bool, bool)> {
        let RewindFiles::Ready { changes } = self.check(item).await.unwrap().files else {
            panic!("the files stay")
        };
        let changes = changes.into_iter();
        changes
            .map(|file| (file.path, file.removed, file.own))
            .collect()
    }

    async fn stays(&mut self, item: &ItemId) -> String {
        match self.check(item).await.unwrap().files {
            RewindFiles::Stay { reason } => reason,
            RewindFiles::Ready { changes } => panic!("they can go back: {changes:?}"),
        }
    }

    async fn rewind(&mut self, item: &ItemId, files: bool, losing: &[&str]) -> Result<(), String> {
        self.lets_go();
        let params = RewindParams {
            thread_id: self.thread.clone(),
            item_id: item.clone(),
            files,
            losing: losing.iter().map(|path| path.to_string()).collect(),
        };
        let done = self.client.call::<ThreadRewind>(params).await;
        done.map(|_| ()).map_err(|err| err.message)
    }

    async fn undo(&mut self) -> Result<(), String> {
        let params = RewindUndoParams {
            thread_id: self.thread.clone(),
        };
        let done = self.client.call::<ThreadRewindUndo>(params).await;
        done.map(|_| ()).map_err(|err| err.message)
    }

    async fn fork(&mut self, item: &ItemId, new_session: bool) -> Thread {
        let params = ForkParams {
            thread_id: self.thread.clone(),
            item_id: item.clone(),
            new_session,
        };
        self.client.call::<ThreadFork>(params).await.unwrap()
    }

    async fn shown(&mut self, thread: &ThreadId) -> ThreadSnapshot {
        let params = json!({"thread_id": thread});
        let params = serde_json::from_value(params).unwrap();
        self.client.call::<ThreadOpen>(params).await.unwrap()
    }

    /// The ids in the chat, the owner's messages and Claude's replies.
    async fn items(&mut self) -> Vec<ItemId> {
        let thread = self.thread.clone();
        said(&self.shown(&thread).await)
    }

    /// The ids of the lines in a conversation.
    fn lines(&self, conversation: &str) -> Vec<Value> {
        let folders = std::fs::read_dir(&self.conversations).unwrap();
        let mut files = folders.map(|folder| {
            let folder = folder.unwrap().path();
            folder.join(format!("{conversation}.jsonl"))
        });
        let file = files.find(|file| file.is_file()).expect("a conversation");
        let text = std::fs::read_to_string(file).unwrap();
        let lines = text.lines();
        lines
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

/// Git writes a file's lines ended as the machine's settings say.
fn read(file: &Path) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    Some(text.replace("\r\n", "\n"))
}

fn said(shown: &ThreadSnapshot) -> Vec<ItemId> {
    let items = shown.items.iter().filter(|item| {
        matches!(
            item.body,
            ItemBody::UserMessage { .. } | ItemBody::AssistantText { .. }
        )
    });
    items.map(|item| item.id.clone()).collect()
}

fn change(path: &str, removed: bool, own: bool) -> (String, bool, bool) {
    (path.into(), removed, own)
}

#[tokio::test]
async fn a_chat_and_its_files_go_back_to_a_message_and_can_return() {
    let mut lab = Lab::with(with_home).await;
    let mut chat = Chat::new(&lab, true).await;
    let first = chat.say(&mut lab, "Start").await;
    chat.write("a.txt", "two\n");
    let reply = chat.done().await;
    let second = chat.say(&mut lab, "Go on").await;
    chat.write("a.txt", "three\n");
    chat.write("new.txt", "new\n");
    let last = chat.done().await;

    let changes = chat.changes(&second).await;
    assert_eq!(
        changes,
        [
            change("a.txt", false, false),
            change("new.txt", true, false)
        ]
    );
    assert_eq!(chat.check(&second).await.unwrap().messages, 1);
    assert_eq!(chat.check(&first).await.unwrap().messages, 2);

    chat.rewind(&second, true, &[]).await.unwrap();
    assert_eq!(chat.read("a.txt").as_deref(), Some("two\n"));
    assert_eq!(chat.read("new.txt"), None);
    assert_eq!(chat.items().await, [first.clone(), reply.clone()]);
    let thread = chat.thread.clone();
    let rewound = chat.shown(&thread).await.meta.rewound;
    assert_eq!(
        rewound,
        Some(Rewound {
            messages: 1,
            files: 2
        })
    );

    chat.undo().await.unwrap();
    assert_eq!(chat.read("a.txt").as_deref(), Some("three\n"));
    assert_eq!(chat.read("new.txt").as_deref(), Some("new\n"));
    assert_eq!(chat.items().await, [first, reply, second.clone(), last]);
    assert_eq!(chat.shown(&thread).await.meta.rewound, None);
    assert!(chat.undo().await.is_err());

    // The next message settles it, and Claude knows only what came before.
    chat.rewind(&second, true, &[]).await.unwrap();
    chat.say(&mut lab, "Another way").await;
    let agent = chat.agent.as_ref().unwrap();
    let resumed = agent.spec.resume.clone().expect("a conversation");
    assert_ne!(resumed, CONVERSATION);
    assert_eq!(chat.lines(&resumed).len(), 2);
    chat.done().await;
    assert_eq!(chat.shown(&thread).await.meta.rewound, None);
    assert!(chat.undo().await.is_err());
    lab.stop().await;
}

#[tokio::test]
async fn going_back_twice_is_undone_as_one() {
    let mut lab = Lab::with(with_home).await;
    let mut chat = Chat::new(&lab, true).await;
    chat.say(&mut lab, "Start").await;
    chat.write("a.txt", "two\n");
    chat.done().await;
    let second = chat.say(&mut lab, "Go on").await;
    chat.write("a.txt", "three\n");
    chat.write("b.txt", "b\n");
    chat.done().await;
    let third = chat.say(&mut lab, "And on").await;
    chat.write("a.txt", "four\n");
    chat.write("c.txt", "c\n");
    chat.done().await;
    let all = chat.items().await;

    chat.rewind(&third, true, &[]).await.unwrap();
    assert_eq!(chat.read("a.txt").as_deref(), Some("three\n"));
    chat.rewind(&second, true, &[]).await.unwrap();
    assert_eq!(chat.read("a.txt").as_deref(), Some("two\n"));
    assert_eq!(chat.read("b.txt"), None);
    let thread = chat.thread.clone();
    let rewound = chat.shown(&thread).await.meta.rewound;
    let whole = Rewound {
        messages: 2,
        files: 3,
    };
    assert_eq!(rewound, Some(whole));

    // Also by the next core.
    let mut lab = lab.restart().await;
    chat.client = lab.client().await;
    chat.undo().await.unwrap();
    assert_eq!(chat.items().await, all);
    assert_eq!(chat.read("a.txt").as_deref(), Some("four\n"));
    assert_eq!(chat.read("b.txt").as_deref(), Some("b\n"));
    assert_eq!(chat.read("c.txt").as_deref(), Some("c\n"));
    chat.say(&mut lab, "Goes on").await;
    let resumed = chat.agent.as_ref().unwrap().spec.resume.clone();
    assert_eq!(resumed.as_deref(), Some(CONVERSATION));
    lab.stop().await;
}

#[tokio::test]
async fn before_the_first_message_claude_starts_on_a_new_conversation() {
    let mut lab = Lab::with(with_home).await;
    let mut chat = Chat::new(&lab, true).await;
    let first = chat.say(&mut lab, "Start").await;
    chat.write("a.txt", "two\n");
    chat.done().await;
    chat.rewind(&first, false, &[]).await.unwrap();
    assert_eq!(chat.items().await, []);
    assert_eq!(chat.read("a.txt").as_deref(), Some("two\n"));
    chat.say(&mut lab, "Another start").await;
    assert_eq!(chat.agent.as_ref().unwrap().spec.resume, None);
    lab.stop().await;
}

#[tokio::test]
async fn the_owners_own_changes_go_only_when_they_were_told() {
    let mut lab = Lab::with(with_home).await;
    let mut chat = Chat::new(&lab, true).await;
    let first = chat.say(&mut lab, "Start").await;
    chat.write("a.txt", "two\n");
    chat.done().await;
    chat.write("mine.txt", "mine\n");
    let changes = chat.changes(&first).await;
    assert_eq!(
        changes,
        [
            change("a.txt", false, false),
            change("mine.txt", true, true)
        ]
    );
    let refused = chat.rewind(&first, true, &[]).await.unwrap_err();
    assert!(refused.starts_with("mine.txt has changed"), "{refused}");
    assert_eq!(chat.read("mine.txt").as_deref(), Some("mine\n"));
    assert_eq!(chat.read("a.txt").as_deref(), Some("two\n"));
    assert_eq!(chat.items().await.len(), 2);

    chat.rewind(&first, true, &["mine.txt"]).await.unwrap();
    assert_eq!(chat.read("mine.txt"), None);

    // What changed after the chat went back is not overwritten by the way back.
    chat.write("a.txt", "since\n");
    chat.undo().await.unwrap();
    assert_eq!(chat.read("mine.txt").as_deref(), Some("mine\n"));
    assert_eq!(chat.read("a.txt").as_deref(), Some("since\n"));
    let thread = chat.thread.clone();
    let notices = chat.shown(&thread).await.items;
    assert!(notices.iter().any(|item| matches!(
        &item.body,
        ItemBody::Notice { text, .. } if text.ends_with("left as they are: a.txt.")
    )));
    lab.stop().await;
}

#[tokio::test]
async fn a_message_that_waits_for_retry_stays_in_the_chat() {
    let mut lab = Lab::with(with_home).await;
    let mut chat = Chat::new(&lab, true).await;
    let first = chat.say(&mut lab, "Start").await;
    let thread = chat.thread.clone();
    let waiting = chat.client.send(&thread).await;
    // It ends, and so does each one started again for the turn.
    drop(chat.agent.take());
    for _ in 0..3 {
        drop(lab.started().await);
    }
    loop {
        let shown = chat.shown(&thread).await;
        if shown.thread.status == ThreadStatus::Failed {
            break;
        }
        feresa_testing::look_again().await;
    }
    assert_eq!(chat.check(&first).await.unwrap().messages, 1);
    chat.rewind(&first, false, &[]).await.unwrap();
    assert_eq!(chat.items().await, [waiting]);
    chat.undo().await.unwrap();
    assert_eq!(chat.items().await[0], first);
    lab.stop().await;
}

#[tokio::test]
async fn files_others_may_have_changed_stay() {
    let mut lab = Lab::with(with_home).await;
    let mut chat = Chat::new(&lab, true).await;
    let first = chat.say(&mut lab, "Start").await;
    chat.write("a.txt", "two\n");
    chat.done().await;
    let client = lab.client().await;
    let mut other = Chat::in_session(&lab, client, chat.session.clone()).await;
    other.say(&mut lab, "Look").await;
    assert!(chat.stays(&first).await.contains("is at work"));
    other.done().await;
    assert_eq!(chat.changes(&first).await.len(), 1);
    other.say(&mut lab, "Change").await;
    other.write("a.txt", "theirs\n");
    other.done().await;
    assert!(chat.stays(&first).await.contains("has changed files"));
    let refused = chat.rewind(&first, true, &[]).await.unwrap_err();
    assert!(refused.contains("has changed files"), "{refused}");
    assert_eq!(chat.read("a.txt").as_deref(), Some("theirs\n"));
    chat.rewind(&first, false, &[]).await.unwrap();
    assert_eq!(chat.read("a.txt").as_deref(), Some("theirs\n"));
    lab.stop().await;
}

#[tokio::test]
async fn in_the_projects_own_folder_only_the_chat_goes_back() {
    let mut lab = Lab::with(with_home).await;
    let mut chat = Chat::new(&lab, false).await;
    let first = chat.say(&mut lab, "Start").await;
    chat.write("a.txt", "two\n");
    chat.done().await;
    assert!(chat.stays(&first).await.contains("own folder"));
    lab.stop().await;
}

#[tokio::test]
async fn a_chat_at_work_does_not_go_back() {
    let mut lab = Lab::with(with_home).await;
    let mut chat = Chat::new(&lab, true).await;
    let first = chat.say(&mut lab, "Start").await;
    let refused = chat.check(&first).await.unwrap_err();
    assert!(refused.message.contains("still working"), "{refused:?}");
    let agent = chat.agent.take();
    let refused = chat.rewind(&first, true, &[]).await.unwrap_err();
    assert!(refused.contains("still working"), "{refused}");
    drop(agent);
    lab.stop().await;
}

#[tokio::test]
async fn a_chat_goes_back_right_after_a_command_in_the_background_has_ended() {
    let mut lab = Lab::with(with_home).await;
    let mut chat = Chat::new(&lab, true).await;
    let id = chat.say(&mut lab, "first").await;
    let outcome = TaskOutcome::Done;
    for ended in [None, Some(TaskEnd { outcome, at_ms: 2 })] {
        let task = BackgroundTask {
            id: "c1".into(),
            kind: TaskKind::Command,
            name: "Build it".into(),
            detail: None,
            by_subagent: false,
            for_good: false,
            item_id: None,
            started_ms: 1,
            ended,
        };
        let meta = ThreadMeta {
            background_tasks: vec![task],
            ..ThreadMeta::default()
        };
        let agent = chat.agent.as_ref().unwrap();
        agent.emit(ThreadEvent::Meta { meta }).await;
    }
    chat.done().await;
    chat.check(&id).await.unwrap();
    drop(chat);
    lab.stop().await;
}

#[tokio::test]
async fn a_fork_goes_on_from_the_reply_beside_the_chat_or_in_its_own_worktree() {
    let mut lab = Lab::with(with_home).await;
    let mut chat = Chat::new(&lab, true).await;
    let first = chat.say(&mut lab, "Start").await;
    chat.write("a.txt", "two\n");
    chat.write("new.txt", "new\n");
    let reply = chat.done().await;
    chat.say(&mut lab, "Go on").await;
    chat.write("a.txt", "three\n");
    std::fs::remove_file(chat.file("new.txt")).unwrap();
    git(
        Path::new(&chat.session.workdir),
        &["commit", "-qam", "more"],
    );

    // The chat is at work on a later message, which the fork leaves out.
    let params = ThreadPointParams {
        thread_id: chat.thread.clone(),
        item_id: reply.clone(),
    };
    let check = chat.client.call::<ForkCheckGet>(params).await.unwrap();
    let all = ForkCheck {
        worktree: true,
        files: true,
    };
    assert_eq!(check, all);
    let tab = chat.fork(&reply, false).await;
    assert_eq!(tab.session_id, chat.session.id);
    assert_eq!(
        said(&chat.shown(&tab.id).await),
        [first.clone(), reply.clone()]
    );

    let db = rusqlite::Connection::open(lab.dir.path().join("feresa.db")).unwrap();
    let strangers = ["issue #5 in o/app, by Mika".to_owned()];
    outside::has_read(&db, &chat.session.id, &strangers).unwrap();
    let apart = chat.fork(&reply, true).await;
    assert_ne!(apart.session_id, chat.session.id);
    let known = outside::was_read(&db, &apart.session_id).unwrap();
    assert_eq!(known, strangers);
    drop(db);
    assert_eq!(said(&chat.shown(&apart.id).await), [first, reply]);
    let params = SessionListParams { project_id: None };
    let sessions = chat.client.call::<SessionList>(params).await.unwrap();
    let session = sessions.into_iter().find(|it| it.id == apart.session_id);
    let folder = PathBuf::from(session.unwrap().workdir);
    let read = |name| read(&folder.join(name)).unwrap();
    assert_eq!(
        (read("a.txt"), read("new.txt")),
        ("two\n".into(), "new\n".into())
    );
    assert_eq!(git(&folder, &["log", "--format=%s"]), "a file\nfirst\n");
    assert_eq!(chat.read("a.txt").as_deref(), Some("three\n"));

    chat.client.send(&apart.id).await;
    let agent = lab.started().await;
    let resumed = agent.spec.resume.clone().expect("a conversation");
    assert_ne!(resumed, CONVERSATION);
    assert_eq!(chat.lines(&resumed).len(), 2);
    lab.stop().await;
}

#[tokio::test]
async fn the_copies_go_with_the_session() {
    let mut lab = Lab::with(with_home).await;
    let mut chat = Chat::new(&lab, true).await;
    chat.say(&mut lab, "Start").await;
    chat.done().await;
    let copies = lab.dir.path().join("points").join(&chat.session.id.0);
    assert!(copies.is_dir());
    chat.lets_go();
    let params = json!({"session_id": chat.session.id, "force": true});
    let params = serde_json::from_value(params).unwrap();
    chat.client.call::<SessionDelete>(params).await.unwrap();
    feresa_testing::until("the copies are gone", || !copies.exists()).await;
    lab.stop().await;
}
