//! Sessions that arrive.

use std::path::{Path, PathBuf};

use feresa_agents::claude::folder_name;
use feresa_core::Stop;
use feresa_core::store::{made, sessions};
use feresa_protocol::*;

use crate::lab::*;
use crate::pair::Device;

/// What the card and Claude's note say of a project without an `origin`.
const NO_ORIGIN: &str =
    "The default branch on Laptop was not checked: the project there is not on GitHub.";

/// The files of a folder, but not what git keeps.
fn is_empty(folder: &Path) -> bool {
    match std::fs::read_dir(folder) {
        Ok(mut inside) => inside.next().is_none(),
        Err(_) => true,
    }
}

fn assert_nothing_staged(lab: &Lab) {
    for device in [&lab.pc, &lab.laptop] {
        for folder in ["incoming", "outgoing"] {
            assert!(is_empty(&device.data_dir().join(folder)), "{folder}");
        }
    }
}

#[tokio::test]
async fn a_worktree_session_moves_and_answers_there() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let before = lab.session_at(&lab.pc).await.unwrap();
    let old = Path::new(&before.workdir);
    write(old, "login.txt", "half done\n");
    write(old, "new.txt", "new\n");
    write(old, ".env", "KEY=1\n");
    let branch = git(old, &["branch", "--show-current"]);

    let mut way = lab.there();
    let check = way.check(None).await;
    assert_eq!(check.problem, None);
    assert!(check.running.is_empty(), "{check:?}");
    assert_eq!(check.missing_project, None);
    let params = way.params();
    let done = way.go(params).await;
    assert!(done.left_out.is_empty(), "{done:?}");
    assert_eq!(done.notes, [NO_ORIGIN]);

    assert_eq!(lab.runs_on().await, ["Laptop"]);
    let left = lab.session_at(&lab.pc).await.unwrap();
    let place = SessionPlace::Moved {
        device_id: lab.laptop_id.clone(),
        device: "Laptop".into(),
    };
    assert_eq!(left.place, place);
    let there = lab.session_at(&lab.laptop).await.unwrap();
    assert_eq!(there.title, "Fix the login");
    let new = Path::new(&there.workdir);
    assert!(new.starts_with(lab.root.join("laptop")), "{new:?}");
    assert_eq!(git(new, &["branch", "--show-current"]), branch);
    assert_eq!(read(new, "login.txt"), "half done\n");
    assert_eq!(read(new, "new.txt"), "new\n");
    assert_eq!(read(new, ".env"), "KEY=1\n");
    assert_nothing_staged(&lab);

    let (_, items) = stored(&lab.laptop, &chat).await;
    assert_eq!(messages(&items), ["hello"]);
    assert_eq!(notices(&items), ["Moved here from PC."]);
    assert!(lab.thread_at(&lab.laptop, &chat).await.unread);
    ask(&mut lab.laptop, &chat, "more").await;
    let (_, items) = stored(&lab.laptop, &chat).await;
    assert_eq!(messages(&items), ["hello", "more"]);

    let phases: Vec<_> = lab
        .pc
        .client
        .heard
        .iter()
        .filter(|(name, _)| name == OnMoveChanged::NAME || name == OnSessionChanged::NAME)
        .map(|(name, data)| match name == OnMoveChanged::NAME {
            true => data["phase"]["type"].as_str().unwrap().to_owned(),
            false => format!(
                "session {}",
                data["place"]["type"].as_str().unwrap_or("here")
            ),
        })
        .collect();
    let at = |what: &str| phases.iter().rposition(|it| it == what);
    assert!(at("session moved") < at("handing_over"), "{phases:?}");
    assert!(at("handing_over") < at("done"), "{phases:?}");
    assert!(at("session moved").is_some(), "{phases:?}");
}

#[tokio::test]
async fn a_folder_session_moves() {
    let mut lab = Lab::new(FOLDER).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let project = lab.root.join("pc/app");
    write(&project, "login.txt", "half done\n");
    let there = lab.root.join("laptop/app");
    write(&there, "login.txt", "the owner's own\n");

    let mut way = lab.there();
    let params = way.params();
    way.go(params).await;

    assert_eq!(lab.runs_on().await, ["Laptop"]);
    assert_eq!(read(&project, "login.txt"), "half done\n");
    assert_eq!(read(&there, "login.txt"), "the owner's own\n");
    let session = lab.session_at(&lab.laptop).await.unwrap();
    let new = Path::new(&session.workdir);
    assert_eq!(read(new, "login.txt"), "half done\n");
    let worktree = session.worktree.unwrap();
    assert_eq!(worktree.branch, "main-from-pc");
    let (_, items) = stored(&lab.laptop, &chat).await;
    assert_eq!(
        notices(&items),
        ["Moved here from PC. Its branch is now main-from-pc (it was main)."]
    );
    ask(&mut lab.laptop, &chat, "more").await;
    assert_nothing_staged(&lab);
}

#[tokio::test]
async fn a_missing_project_asks_for_its_folder_then_arrives() {
    let mut lab = Lab::new(Begin {
        on_both: false,
        ..WORKTREE
    })
    .await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let folder = lab.root.join("laptop").join("work").join("app");
    let folder_text = folder.to_str().unwrap().to_owned();

    let mut way = lab.there();
    let missing = way.check(None).await.missing_project.unwrap();
    assert!(Path::new(&missing.folder).is_absolute(), "{missing:?}");
    let mut params = way.params();
    let refused = way.start(params.clone()).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::BadRequest);
    assert!(refused.message.contains(&missing.folder), "{refused:?}");

    params.project_folder = Some(folder_text.clone());
    way.go(params).await;
    assert_eq!(lab.runs_on().await, ["Laptop"]);
    let listed = lab.laptop.client.call::<ProjectList>(ProjectListParams {});
    let projects = listed.await.unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(
        (&*projects[0].path, &*projects[0].name),
        (&*folder_text, "app")
    );
    let session = lab.session_at(&lab.laptop).await.unwrap();
    assert_eq!(session.project_id, projects[0].id);
    assert_eq!(read(&folder, "login.txt").trim(), "first");
    ask(&mut lab.laptop, &chat, "more").await;
    assert_nothing_staged(&lab);
}

fn none_queued(items: &[Item]) -> bool {
    let queued = |item: &Item| matches!(item.body, ItemBody::UserMessage { queued: true, .. });
    !items.iter().any(queued)
}

/// How often each of these was said to Claude Code, whatever went ahead of it.
fn times(told: &[String], message: &str) -> usize {
    told.iter().filter(|text| text.ends_with(message)).count()
}

#[tokio::test]
async fn a_cut_off_turn_carries_on_there_and_queued_messages_follow() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    send(&mut lab.pc, &chat, "count to 500 slowly").await;
    stored_until(&lab.pc, &chat, "it never counted", |_, items| {
        let counts = |item: &Item| matches!(item.body, ItemBody::AssistantText { .. });
        items.iter().any(counts)
    })
    .await;
    send(&mut lab.pc, &chat, "one?").await;
    send(&mut lab.pc, &chat, "two?").await;

    let mut way = lab.there();
    let mut params = way.params();
    params.running = Some(MoveRunning::Stop);
    way.go(params).await;
    let items = stored_until(&lab.laptop, &chat, "not all was said", |status, items| {
        status == ThreadStatus::Idle && none_queued(items)
    })
    .await;
    assert_eq!(messages(&items), ["count to 500 slowly", "one?", "two?"]);
    assert_eq!(
        notices(&items),
        [
            "Moved here from PC.",
            "This chat moved here in the middle of an answer. Starting Claude Code again to carry on."
        ]
    );
    let told = lab.told(&lab.laptop, &chat).await;
    assert_eq!((times(&told, "one?"), times(&told, "two?")), (1, 1));
    let place = |message: &str| told.iter().position(|text| text.ends_with(message));
    assert!(place("one?") < place("two?"), "{told:?}");
}

#[tokio::test]
async fn a_message_not_started_on_is_answered_there_by_itself() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let new = lab.new_chat().await;
    lab.pc_agents
        .after_ms
        .store(2000, std::sync::atomic::Ordering::SeqCst);
    let sent = send(&mut lab.pc, &new, "are you there?").await;

    let mut way = lab.there();
    let mut params = way.params();
    params.running = Some(MoveRunning::Stop);
    way.go(params).await;
    until_answered(&lab.laptop, &new, &sent).await;
    let (_, items) = stored(&lab.laptop, &new).await;
    assert_eq!(messages(&items), ["are you there?"]);
    assert!(none_queued(&items));
    let told = lab.told(&lab.laptop, &new).await;
    assert_eq!(times(&told, "are you there?"), 1, "{told:?}");
}

#[tokio::test]
async fn claude_goes_on_there_with_what_it_was_given() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let other = lab.new_chat().await;
    ask(&mut lab.pc, &other, "hello").await;
    let old = lab.session_at(&lab.pc).await.unwrap().workdir;
    write(Path::new(&old), "cert.pem", "secret\n");

    let mut way = lab.there();
    let mut params = way.params();
    params.thread_id = Some(chat.clone());
    params.continue_with = Some("Next\n1. Run the tests.".into());
    let done = way.go(params).await;
    assert_eq!(done.thread_id.as_ref(), Some(&chat));
    assert_eq!(done.left_out, ["cert.pem (a key or certificate)"]);

    let new = lab.session_at(&lab.laptop).await.unwrap().workdir;
    let text = format!(
        "Moved from PC to Laptop\n\
         - Folder: {new} (was {old})\n\
         - Default branch: {NO_ORIGIN}\n\
         - Left out: cert.pem (a key or certificate)\n\n\
         Next\n1. Run the tests."
    );
    let items = stored_until(&lab.laptop, &chat, "it was not sent", |status, items| {
        status == ThreadStatus::Idle && messages(items).len() == 2 && none_queued(items)
    })
    .await;
    assert_eq!(messages(&items), ["hello", &text]);
    assert_eq!(lab.told(&lab.laptop, &chat).await, ["hello", &text]);
    let last_rules = |agents: &Starting| agents.rules.lock().unwrap().last().cloned();
    let rules = last_rules(&lab.laptop_agents).flatten();
    assert!(rules.is_some(), "the chat got no rules there");
    assert_eq!(last_rules(&lab.pc_agents).flatten(), rules);

    let (_, items) = stored(&lab.laptop, &other).await;
    assert_eq!(messages(&items), ["hello"]);
    assert!(lab.thread_at(&lab.laptop, &chat).await.unread);
}

#[tokio::test]
async fn the_note_goes_with_the_next_message_when_there_is_nothing_to_go_on_with() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let mut way = lab.there();
    let params = way.params();
    way.go(params).await;

    ask(&mut lab.laptop, &chat, "/cost").await;
    ask(&mut lab.laptop, &chat, "more").await;
    ask(&mut lab.laptop, &chat, "again").await;
    let (_, items) = stored(&lab.laptop, &chat).await;
    assert_eq!(messages(&items), ["hello", "/cost", "more", "again"]);
    let told = lab.told(&lab.laptop, &chat).await;
    assert_eq!(
        (&*told[0], &*told[1], &*told[3]),
        ("hello", "/cost", "again")
    );
    assert!(told[2].starts_with("Moved from PC to Laptop\n- Folder: "));
    let end = format!("{NO_ORIGIN}\n\nmore");
    assert!(told[2].ends_with(&end), "{told:?}");
}

#[tokio::test]
async fn the_message_names_the_folders_that_were_not_sent() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let old = lab.session_at(&lab.pc).await.unwrap().workdir;
    write(Path::new(&old), "node_modules/a/index.js", "1\n");
    write(Path::new(&old), "target/debug/app.txt", "1\n");
    let mut way = lab.there();
    let params = way.params();
    way.go(params).await;

    ask(&mut lab.laptop, &chat, "more").await;
    let told = lab.told(&lab.laptop, &chat).await;
    let named = "\n- Not sent, make again when needed: node_modules, target\n";
    assert!(told[1].contains(named), "{told:?}");
}

#[tokio::test]
async fn there_and_back_again() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let before = lab.session_at(&lab.pc).await.unwrap();
    let old = Path::new(&before.workdir);
    write(old, "login.txt", "half done\n");
    write(old, ".env", "KEY=1\n");
    let mut way = lab.there();
    let params = way.params();
    way.go(params).await;

    let there = lab.session_at(&lab.laptop).await.unwrap();
    let new = Path::new(&there.workdir);
    write(new, "login.txt", "done\n");
    git(new, &["commit", "-q", "-a", "-m", "done there"]);
    write(new, "notes.txt", "later\n");
    write(new, ".env", "KEY=2\n");
    ask(&mut lab.laptop, &chat, "more").await;
    let mut way = lab.back();
    let params = way.params();
    way.go(params).await;

    assert_eq!(lab.runs_on().await, ["PC"]);
    let after = lab.session_at(&lab.pc).await.unwrap();
    assert_eq!(
        (&after.workdir, &after.worktree),
        (&before.workdir, &before.worktree)
    );
    assert_eq!(after.project_id, lab.project);
    assert_eq!(git(old, &["log", "-1", "--format=%s"]), "done there");
    assert_eq!(read(old, "login.txt"), "done\n");
    assert_eq!(read(old, "notes.txt"), "later\n");
    assert_eq!(read(old, ".env"), "KEY=2\n");
    ask(&mut lab.pc, &chat, "last").await;
    let (_, items) = stored(&lab.pc, &chat).await;
    assert_eq!(messages(&items), ["hello", "more", "last"]);
    assert_eq!(
        notices(&items),
        ["Moved here from PC.", "Moved here from Laptop."]
    );
    assert_nothing_staged(&lab);

    // And once more: each device knows the other's copy as the older one.
    let mut way = lab.there();
    let params = way.params();
    way.go(params).await;
    assert_eq!(lab.runs_on().await, ["Laptop"]);
    let again = lab.session_at(&lab.laptop).await.unwrap();
    assert_eq!(again.workdir, there.workdir);
}

#[tokio::test]
async fn videos_go_along_and_are_named_by_where_they_are() {
    const MESSAGE: &str = "0193a7f0-aaaa-7bbb-8ccc-0123456789ab";
    const ANOTHER: &str = "0193a7f0-bbbb-7bbb-8ccc-0123456789ab";
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    // The second is in the folder of the chat that this one was forked from.
    let of = |device: &Device, thread: &str| {
        let folder = device.data_dir().join("videos").join(thread);
        folder.join(MESSAGE).join("a b.mov")
    };
    let at_pc = [of(&lab.pc, &chat.0), of(&lab.pc, ANOTHER)];
    for (path, video) in at_pc.iter().zip(["one", "two"]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, video).unwrap();
    }
    std::fs::rename(&at_pc[1], at_pc[1].with_file_name("c.mov")).unwrap();
    let at_pc = [at_pc[0].clone(), at_pc[1].with_file_name("c.mov")];
    let said = |paths: &[PathBuf]| {
        let references: Vec<_> = paths
            .iter()
            .map(|path| match path.display().to_string() {
                path if path.contains(' ') => format!("@\"{path}\""),
                path => format!("@{path}"),
            })
            .collect();
        format!("Look\n\n{}", references.join(" "))
    };
    let attachments = at_pc.iter().map(|path| FileAttachment {
        path: path.display().to_string(),
        folder: false,
    });
    let sent = ThreadSendParams {
        attachments: attachments.collect(),
        ..message(&chat, &said(&at_pc))
    };
    let sent = lab.pc.client.call::<ThreadSend>(sent).await.unwrap();
    until_answered(&lab.pc, &chat, &sent.item_id).await;
    let conversation = lab.thread_at(&lab.pc, &chat).await.agent_session_id;
    let conversation = conversation.unwrap();
    // The lines of the owner's message, in the copy for the folder that the session works in.
    let heard = async |lab: &Lab, device: &Device| {
        let folder = lab.session_at(device).await.unwrap().workdir;
        let folder = conversations().join(folder_name(Path::new(&folder)));
        let text = read(&folder, &format!("{conversation}.jsonl"));
        let lines = text.lines().filter(|line| line.contains("a b.mov"));
        let lines: Vec<serde_json::Value> = lines
            .map(|line| serde_json::from_str(line).unwrap())
            .filter(|line: &serde_json::Value| line["type"] == "user")
            .collect();
        assert!(!lines.is_empty(), "{text}");
        serde_json::to_string(&lines).unwrap()
    };
    let in_json = |path: &PathBuf| {
        serde_json::to_string(path)
            .unwrap()
            .trim_matches('"')
            .to_owned()
    };
    for path in &at_pc {
        assert!(heard(&lab, &lab.pc).await.contains(&in_json(path)));
    }
    // As the summary of a compacted conversation has it, and as Claude itself said it.
    let folder = lab.session_at(&lab.pc).await.unwrap().workdir;
    let folder = conversations().join(folder_name(Path::new(&folder)));
    let file = format!("{conversation}.jsonl");
    let mut text = read(&folder, &file);
    for (role, uuid) in [("user", MESSAGE), ("assistant", ANOTHER)] {
        let content = format!("{role} saw {}.", at_pc[0].display());
        let message = serde_json::json!({ "role": role, "content": content });
        let line = serde_json::json!({
            "type": role, "uuid": uuid, "sessionId": conversation, "message": message,
        });
        text.push_str(&format!("{line}\n"));
    }
    write(&folder, &file, &text);

    let mut way = lab.there();
    let params = way.params();
    way.go(params).await;
    let at_laptop = [
        of(&lab.laptop, &chat.0),
        of(&lab.laptop, &chat.0).with_file_name("c.mov"),
    ];
    for (path, video) in at_laptop.iter().zip(["one", "two"]) {
        assert_eq!(std::fs::read_to_string(path).unwrap(), video);
    }
    let (_, items) = stored(&lab.laptop, &chat).await;
    assert_eq!(messages(&items), [said(&at_laptop)]);
    let ItemBody::UserMessage { attachments, .. } = &items[0].body else {
        panic!("{items:?}");
    };
    let named = attachments.iter().map(|file| PathBuf::from(&file.path));
    assert!(named.eq(at_laptop.iter().cloned()), "{attachments:?}");
    let there = heard(&lab, &lab.laptop).await;
    for (new, old) in at_laptop.iter().zip(&at_pc) {
        assert!(there.contains(&in_json(new)), "{there}");
        assert!(!there.contains(&in_json(old)), "{there}");
    }
    assert!(there.contains("user saw"), "{there}");
    let folder = lab.session_at(&lab.laptop).await.unwrap().workdir;
    let folder = conversations().join(folder_name(Path::new(&folder)));
    let said_itself = format!("assistant saw {}", in_json(&at_pc[0]));
    assert!(read(&folder, &file).contains(&said_itself));

    let mut way = lab.back();
    let params = way.params();
    way.go(params).await;
    let back = [at_pc[0].clone(), at_pc[0].with_file_name("c.mov")];
    let (_, items) = stored(&lab.pc, &chat).await;
    assert_eq!(messages(&items), [said(&back)]);
    for (path, video) in back.iter().zip(["one", "two"]) {
        assert_eq!(std::fs::read_to_string(path).unwrap(), video);
    }
    ask(&mut lab.pc, &chat, "more").await;
    assert_nothing_staged(&lab);
}

/// The issue stays on its own device, and only there is the new title known.
#[tokio::test]
async fn an_issue_renamed_while_its_session_was_away_is_still_its_own() {
    let mut lab = Lab::new(WORKTREE).await;
    let old = "[BUG] Crash on save";
    let made = GithubCreateIssueParams {
        project_id: lab.project.clone(),
        title: old.into(),
        body: String::new(),
        labels: Vec::new(),
        assignees: Vec::new(),
    };
    let from = lab.pc.client.call::<GithubCreateIssue>(made).await.unwrap();
    let begun = lab.pc.client.call::<SessionCreate>(SessionCreateParams {
        project_id: lab.project.clone(),
        title: None,
        worktree: true,
        from: Some(from),
        more_issues: Vec::new(),
    });
    lab.session = begun.await.unwrap().id;
    lab.thread = lab.new_chat().await;
    let mut way = lab.there();
    let params = way.params();
    way.go(params).await;

    let new = "[BUG] Crash on every save";
    let rename = GithubChangeParams {
        project_id: lab.project.clone(),
        kind: GithubKind::Issue,
        number: 1,
        change: GithubChange::Title {
            was: old.into(),
            title: new.into(),
        },
    };
    let renamed = lab.pc.client.call::<LocalIssueChange>(rename).await;
    renamed.unwrap();
    let there = lab.session_at(&lab.laptop).await.unwrap();
    assert_eq!(there.issue.unwrap().title, old);

    let mut way = lab.back();
    let params = way.params();
    way.go(params).await;
    let after = lab.session_at(&lab.pc).await.unwrap();
    assert_eq!(after.issue.unwrap().title, new);
    let issue = lab.pc.client.call::<LocalIssueGet>(GithubItemParams {
        project_id: lab.project.clone(),
        number: 1,
        cached: None,
    });
    let issue = issue.await.unwrap();
    assert_eq!(issue.summary.session_id, Some(lab.session.clone()));
}

#[tokio::test]
async fn a_chat_left_open_shows_what_happened_on_the_other_device() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let seen = open(&mut lab.pc, &chat).await;

    let mut way = lab.there();
    let params = way.params();
    way.go(params).await;
    ask(&mut lab.laptop, &chat, "more").await;
    lab.pc.client.heard.clear();
    let mut way = lab.back();
    let params = way.params();
    way.go(params).await;

    // The window opens a chat again when it sees a gap.
    let told = until_told(&mut lab.pc, &chat).await;
    assert!(told > seen.seq + 1, "{told} follows {}", seen.seq);
    let now = open(&mut lab.pc, &chat).await;
    assert_eq!(messages(&now.items), ["hello", "more"]);

    ask(&mut lab.pc, &chat, "last").await;
    let (_, items) = stored(&lab.pc, &chat).await;
    assert_eq!(messages(&items), ["hello", "more", "last"]);
}

/// The number of the first event the device's window is sent of the chat.
async fn until_told(device: &mut Device, chat: &ThreadId) -> u64 {
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        device.client.devices().await;
        let mut heard = device.client.heard.iter();
        let event = heard.find(|(name, data)| {
            name == OnThreadEvent::NAME && data["thread_id"] == chat.0.as_str()
        });
        if let Some((_, data)) = event {
            return data["seq"].as_u64().unwrap();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the window was not told"
        );
        feresa_testing::look_again().await;
    }
}

#[tokio::test]
async fn a_chat_opened_after_a_restart_shows_what_happened_on_the_other_device() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let mut way = lab.there();
    let params = way.params();
    way.go(params).await;
    lab.pc.stop(Stop::Quit).await;
    lab.pc.start_again().await;
    lab.pc.client.until_online(true).await;

    let picked = lab
        .laptop
        .client
        .call::<ThreadSetModel>(ThreadSetModelParams {
            thread_id: chat.clone(),
            model: "sonnet".into(),
            effort: Some("high".into()),
        });
    picked.await.unwrap();
    let picked = lab
        .laptop
        .client
        .call::<ThreadSetMode>(ThreadSetModeParams {
            thread_id: chat.clone(),
            mode: "plan".into(),
        });
    picked.await.unwrap();
    ask(&mut lab.laptop, &chat, "more").await;
    let settings = |chat: ThreadSnapshot| (chat.meta.model, chat.meta.effort, chat.meta.mode);
    let left = settings(open(&mut lab.laptop, &chat).await);

    let seen = open(&mut lab.pc, &chat).await;
    assert_eq!(messages(&seen.items), ["hello"]);
    let before = seen.seq;
    assert_ne!(settings(seen), left);
    lab.pc.client.heard.clear();
    let mut way = lab.back();
    let params = way.params();
    way.go(params).await;

    let told = until_told(&mut lab.pc, &chat).await;
    assert!(told > before + 1, "{told} follows {before}");
    let now = open(&mut lab.pc, &chat).await;
    assert_eq!(messages(&now.items), ["hello", "more"]);
    assert_eq!(settings(now), left);

    ask(&mut lab.pc, &chat, "last").await;
    let (_, items) = stored(&lab.pc, &chat).await;
    assert_eq!(messages(&items), ["hello", "more", "last"]);
}

async fn delete_check(lab: &mut Lab) -> WorktreeCheck {
    let checked = lab
        .pc
        .client
        .call::<SessionDeleteCheck>(SessionDeleteCheckParams {
            session_id: lab.session.clone(),
        });
    checked.await.unwrap().worktree.unwrap()
}

async fn delete(lab: &mut Lab) -> Result<SessionDeleted, RpcError> {
    let deleted = lab.pc.client.call::<SessionDelete>(SessionDeleteParams {
        session_id: lab.session.clone(),
        delete_branch: true,
        force: false,
        agreed: None,
    });
    deleted.await
}

async fn moved_with_changes() -> Lab {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let folder = lab.session_at(&lab.pc).await.unwrap().workdir;
    write(Path::new(&folder), "login.txt", "done\n");
    git(Path::new(&folder), &["commit", "-q", "-a", "-m", "done"]);
    write(Path::new(&folder), "new.txt", "new\n");
    let mut way = lab.there();
    let params = way.params();
    way.go(params).await;
    lab
}

#[tokio::test]
async fn deleting_a_moved_session_unchanged_since_asks_nothing() {
    let mut lab = moved_with_changes().await;
    let folder = lab.session_at(&lab.pc).await.unwrap().workdir;
    let check = delete_check(&mut lab).await;
    assert_eq!(
        (check.uncommitted, check.unpushed, check.merged),
        (0, 0, true)
    );
    delete(&mut lab).await.unwrap();
    assert!(!Path::new(&folder).exists());
    let project = lab.root.join("pc/app");
    assert_eq!(git(&project, &["for-each-ref", "refs/feresa/move"]), "");
    assert_eq!(
        git(&project, &["branch", "--format=%(refname:short)"]),
        "main"
    );
    assert_eq!(lab.runs_on().await, ["Laptop"]);
}

#[tokio::test]
async fn deleting_a_moved_session_changed_since_still_refuses() {
    let mut lab = moved_with_changes().await;
    let folder = lab.session_at(&lab.pc).await.unwrap().workdir;
    write(Path::new(&folder), "new.txt", "changed here since\n");
    let check = delete_check(&mut lab).await;
    assert_eq!(
        (check.uncommitted, check.unpushed, check.merged),
        (1, 0, true),
        "the laptop has the commit, and not the file"
    );
    let refused = delete(&mut lab).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::Conflict);
    assert_eq!(read(Path::new(&folder), "new.txt"), "changed here since\n");
}

#[tokio::test]
async fn commits_on_a_branch_the_session_had_left_did_not_move_and_are_named() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let folder = lab.session_at(&lab.pc).await.unwrap().workdir;
    write(Path::new(&folder), "login.txt", "done\n");
    git(Path::new(&folder), &["commit", "-q", "-a", "-m", "done"]);
    git(Path::new(&folder), &["switch", "-q", "-c", "other", "main"]);
    let mut way = lab.there();
    let params = way.params();
    way.go(params).await;

    let check = delete_check(&mut lab).await;
    assert_ne!(check.branch, "other");
    assert_eq!(
        (check.uncommitted, check.unpushed, check.merged),
        (0, 1, false)
    );
    let refused = delete(&mut lab).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::Conflict);
}

#[tokio::test]
async fn a_branch_that_went_on_here_since_the_move_goes_only_once_agreed() {
    let mut lab = moved_with_changes().await;
    let folder = lab.session_at(&lab.pc).await.unwrap().workdir;
    git(Path::new(&folder), &["add", "new.txt"]);
    git(Path::new(&folder), &["commit", "-q", "-m", "here only"]);
    let session_id = lab.session.clone();
    let checked = lab
        .pc
        .client
        .call::<SessionDeleteCheck>(SessionDeleteCheckParams {
            session_id: session_id.clone(),
        });
    let DeleteCheck { worktree, id, .. } = checked.await.unwrap();
    let check = worktree.unwrap();
    assert_eq!(
        (check.uncommitted, check.unpushed, check.merged),
        (0, 1, false),
        "of the two commits, the laptop has the first"
    );
    let refused = delete(&mut lab).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::Conflict);
    let project = lab.root.join("pc/app");
    let branches = ["branch", "--format=%(refname:short)"];
    assert!(git(&project, &branches).contains(&check.branch));

    let agreed = lab.pc.client.call::<SessionDelete>(SessionDeleteParams {
        session_id,
        delete_branch: true,
        force: false,
        agreed: id,
    });
    assert_eq!(agreed.await.unwrap(), SessionDeleted::default());
    assert_eq!(git(&project, &branches), "main");
}

/// Adds a worktree beside the session's own and has the PC know that the session made it.
async fn made_beside(lab: &Lab) -> PathBuf {
    let project = lab.root.join("pc/app");
    let folder = lab.root.join("pc/extra");
    let at = folder.to_str().unwrap();
    git(&project, &["worktree", "add", "-q", "-b", "extra", at]);
    let mark = project.join(".git/worktrees/extra/feresa-session");
    std::fs::write(mark, &lab.session.0).unwrap();
    let (id, made) = (lab.session.clone(), folder.clone());
    let store = &lab.pc.core().store;
    let known = store.call(move |db| made::add_worktree(db, &id, &made));
    assert!(known.await.unwrap());
    folder
}

async fn made_at(lab: &Lab, device: &Device) -> Vec<made::Row> {
    let id = lab.session.clone();
    let store = &device.core().store;
    store.call(move |db| made::of(db, &id)).await.unwrap()
}

async fn found_safe(lab: &Lab, device: &Device) {
    let id = lab.session.clone();
    let store = &device.core().store;
    let found = store.call(move |db| sessions::set_safe_to_remove(db, &id, true));
    assert!(found.await.unwrap().unwrap().safe_to_remove);
}

#[tokio::test]
async fn what_a_session_made_stays_known_where_it_is_and_being_safe_does_not() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let extra = made_beside(&lab).await;
    let made = made_at(&lab, &lab.pc).await;
    assert!(made.iter().any(|row| row.path == extra), "{made:?}");
    assert!(made.iter().any(|row| row.kind == MadeKind::Temp));

    found_safe(&lab, &lab.pc).await;
    let mut way = lab.there();
    let params = way.params();
    way.go(params).await;
    assert_eq!(made_at(&lab, &lab.pc).await, made);
    let there = made_at(&lab, &lab.laptop).await;
    assert!(there.iter().all(|row| row.path != extra), "{there:?}");
    for device in [&lab.pc, &lab.laptop] {
        assert!(!lab.session_at(device).await.unwrap().safe_to_remove);
    }

    found_safe(&lab, &lab.laptop).await;
    let mut way = lab.back();
    let params = way.params();
    way.go(params).await;
    assert_eq!(made_at(&lab, &lab.pc).await, made);
    for device in [&lab.pc, &lab.laptop] {
        assert!(!lab.session_at(device).await.unwrap().safe_to_remove);
    }
}

#[tokio::test]
async fn deleting_a_moved_session_still_tells_of_a_worktree_it_made_beside_its_own() {
    let mut lab = Lab::new(WORKTREE).await;
    let chat = lab.thread.clone();
    ask(&mut lab.pc, &chat, "hello").await;
    let extra = made_beside(&lab).await;
    write(&extra, "found.txt", "only here\n");
    let mut way = lab.there();
    let params = way.params();
    way.go(params).await;

    let params = SessionDeleteCheckParams {
        session_id: lab.session.clone(),
    };
    let check = lab.pc.client.call::<SessionDeleteCheck>(params).await;
    let made = check.unwrap().made;
    let told = made.iter().find(|one| Path::new(&one.path) == extra);
    assert_eq!(told.unwrap().uncommitted, 1, "{made:?}");
    let refused = delete(&mut lab).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::Conflict);
    assert_eq!(read(&extra, "found.txt"), "only here\n");
}

/// An ignored folder is no part of a move, so what an agent's own worktree in there holds is
/// nowhere else.
#[tokio::test]
async fn deleting_a_moved_session_still_tells_of_a_worktree_inside_it() {
    let mut lab = moved_with_changes().await;
    let folder = lab.session_at(&lab.pc).await.unwrap().workdir;
    let folder = Path::new(&folder);
    let exclude = lab.root.join("pc/app/.git/info/exclude");
    std::fs::write(exclude, "/inner/\n").unwrap();
    git(folder, &["worktree", "add", "-q", "-b", "inner", "inner"]);
    write(&folder.join("inner"), "found.txt", "only here\n");
    let check = delete_check(&mut lab).await;
    assert_eq!(
        (check.uncommitted, check.unpushed, check.merged),
        (1, 0, true)
    );
    let refused = delete(&mut lab).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::Conflict);
    assert_eq!(read(&folder.join("inner"), "found.txt"), "only here\n");
}
