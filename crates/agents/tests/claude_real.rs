//! Real turns with the installed `claude`, which must be signed in on a subscription. Ignored
//! by default because they use some of the plan's usage. Run with `--ignored --nocapture`.

use std::collections::HashSet;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::time::{Duration, Instant};

use feresa_agents::driver::Output;
use feresa_agents::host::{LocalHost, RecordBody, tape_path};
use feresa_agents::{
    AgentDriver, ClaudeDriver, HookAnswer, HookAsk, HookPoint, Input, McpLaunch, Running,
    ThreadStart, find_claude,
};
use feresa_helper_protocol::read_tape;
use feresa_protocol::{
    AccountKind, Decision, ItemBody, ItemId, StepStatus, ThreadEvent, ThreadState, TurnOutcome,
};
use serde_json::Value;
use windows_sys::Win32::Foundation::{INVALID_HANDLE_VALUE, WAIT_TIMEOUT};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

/// (pid, parent pid) of every running process.
fn processes() -> Vec<(u32, u32)> {
    // SAFETY: plain call; the result is checked before use and owned right after.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    assert!(raw != INVALID_HANDLE_VALUE, "no process snapshot");
    // SAFETY: `raw` is a fresh handle owned by nothing else.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = Vec::new();
    // SAFETY: the snapshot is open and `entry` carries its own size.
    let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) } != 0;
    while more {
        found.push((entry.th32ProcessID, entry.th32ParentProcessID));
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } != 0;
    }
    found
}

/// The processes started under `root`, root included.
fn tree_of(root: u32) -> Vec<u32> {
    let all = processes();
    let mut tree = vec![root];
    let mut seen: HashSet<u32> = tree.iter().copied().collect();
    let mut at = 0;
    while at < tree.len() {
        let parent = tree[at];
        for &(pid, ppid) in &all {
            if ppid == parent && seen.insert(pid) {
                tree.push(pid);
            }
        }
        at += 1;
    }
    tree
}

/// Holds a handle on a process, so a recycled process id cannot pass for it.
struct Watch(OwnedHandle);

impl Watch {
    fn open(pid: u32) -> Option<Watch> {
        // SAFETY: plain call with no pointers; a null result is checked below.
        let raw = unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            )
        };
        // SAFETY: `raw` is a handle just opened here and owned by nothing else.
        (!raw.is_null()).then(|| Watch(unsafe { OwnedHandle::from_raw_handle(raw) }))
    }

    fn alive(&self) -> bool {
        // SAFETY: the handle stays open for as long as `self` lives.
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }
}

#[tokio::test]
#[ignore = "runs the real claude on the signed-in subscription"]
async fn real_claude_answers_hello() {
    let install = find_claude(None).await.expect("claude is installed");
    println!("claude {} at {}", install.version, install.exe.display());
    let folder = tempfile::tempdir().unwrap();
    let driver = ClaudeDriver {
        install,
        host: LocalHost::new(None),
    };
    let before: HashSet<u32> = processes()
        .into_iter()
        .filter(|&(_, ppid)| ppid == std::process::id())
        .map(|(pid, _)| pid)
        .collect();
    let running = driver
        .start(
            ThreadStart {
                cwd: folder.path().to_path_buf(),
                model: Some("haiku".into()),
                ..ThreadStart::default()
            },
            "thread-1",
        )
        .await
        .unwrap();
    let mut output = running.output;
    let input = running.input;
    // The driver started claude as a direct child of this test.
    let root = processes()
        .into_iter()
        .find(|&(pid, ppid)| ppid == std::process::id() && !before.contains(&pid))
        .map(|(pid, _)| pid)
        .expect("claude runs as a child of the test");
    input
        .send(Input::Send {
            item_id: ItemId("user-1".into()),
            text: "Reply with the single word: hello".into(),
            images: Vec::new(),
            uuid: uuid::Uuid::now_v7().to_string(),
        })
        .await
        .unwrap();

    let started = Instant::now();
    let mut state = ThreadState::new();
    let mut ended = None;
    let mut session = None;
    while ended.is_none() {
        let next = tokio::time::timeout(Duration::from_secs(120), output.recv())
            .await
            .expect("an answer within two minutes")
            .expect("output stays open until the turn ends");
        match next {
            Output::Event(event) => {
                if let ThreadEvent::TurnEnded { outcome, usage, .. } = &event {
                    ended = Some((*outcome, usage.clone()));
                }
                state.apply(state.seq + 1, &event).unwrap();
            }
            Output::AgentSession(id) => session = Some(id),
            Output::Taken(_) | Output::Dropped(_) | Output::Stopped(_) => {}
            Output::Context(_)
            | Output::Mark(_)
            | Output::Program(_)
            | Output::Commands(_)
            | Output::Hook(_) => {}
            Output::Exited(exit) => panic!("claude exited mid-turn: {exit:?}"),
        }
    }
    let answer: Vec<&str> = state
        .items
        .iter()
        .filter_map(|item| match &item.body {
            ItemBody::AssistantText { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    let (outcome, usage) = ended.unwrap();
    let tree: Vec<Watch> = tree_of(root).into_iter().filter_map(Watch::open).collect();
    println!(
        "turn {outcome:?} in {:?}; answer {answer:?}; usage {usage:?}",
        started.elapsed()
    );
    println!(
        "meta: model {:?}, mode {:?}, account {:?}, {} models, {} slash commands, rate limits {:?}, context {:?}",
        state.meta.model,
        state.meta.mode,
        state.meta.account,
        state.meta.models.len(),
        state.meta.slash_commands.len(),
        state.meta.rate_limits,
        state.meta.context
    );
    println!(
        "agent session {session:?}; {} processes in its tree",
        tree.len()
    );
    assert_eq!(outcome, TurnOutcome::Completed);
    assert!(
        answer
            .iter()
            .any(|text| text.to_lowercase().contains("hello")),
        "{answer:?}"
    );
    assert_eq!(state.meta.account, Some(AccountKind::Subscription));
    assert!(
        state.meta.context.is_some(),
        "no context use before the turn ended"
    );
    assert!(session.is_some());

    drop(input);
    let stopping = Instant::now();
    let mut exit = None;
    while let Some(next) = tokio::time::timeout(Duration::from_secs(30), output.recv())
        .await
        .expect("the driver ends within 30 s of its input closing")
    {
        assert!(exit.is_none(), "an output after Exited: {next:?}");
        if let Output::Exited(e) = next {
            exit = Some(e);
        }
    }
    let exit = exit.expect("Exited is the last output");
    println!(
        "exited {exit:?} {:?} after input was dropped",
        stopping.elapsed()
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while tree.iter().any(Watch::alive) && Instant::now() < deadline {
        feresa_testing::look_again().await;
    }
    assert!(
        !tree.iter().any(Watch::alive),
        "a process of claude's tree is still running"
    );
}

/// The lines of a child's tape that say which message Claude Code has, and what it answers.
fn told(tape: &Path) -> Vec<String> {
    let records = read_tape(tape).unwrap().records;
    let mut lines = String::new();
    let mut told = Vec::new();
    for record in records {
        let RecordBody::Out { bytes, .. } = record.body else {
            continue;
        };
        lines.push_str(&String::from_utf8_lossy(&bytes));
        while let Some(end) = lines.find('\n') {
            let line: String = lines.drain(..=end).collect();
            let Ok(line) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let said = match line["type"].as_str() {
                Some("command_lifecycle") => format!("{} {}", line["state"], line["command_uuid"]),
                Some("stream_event") if line["event"]["type"] == "message_start" => format!(
                    "message_start for {} {}, {}",
                    line["user_message_uuid"], line["user_message_uuids"], line["resume_reason"]
                ),
                Some("assistant" | "user") => line["message"]["content"].to_string(),
                Some("result") => format!(
                    "result {} for {}: {}",
                    line["subtype"], line["user_message_uuids"], line["result"]
                ),
                _ => continue,
            };
            let said: String = said.chars().take(300).collect();
            told.push(format!("{} {} {said}", record.at_ms, line["type"]));
        }
    }
    told
}

/// What becomes of a message written behind a turn when Claude Code is killed and resumed, and of
/// one written while the cut-off turn runs again.
#[tokio::test]
#[ignore = "runs the real claude on the signed-in subscription"]
async fn real_claude_resumes_with_a_message_behind_the_turn() {
    let install = find_claude(None).await.expect("claude is installed");
    println!("claude {}", install.version);
    let folder = tempfile::tempdir().unwrap();
    println!("in {}", folder.path().display());
    let tapes = tempfile::tempdir().unwrap();
    let driver = ClaudeDriver {
        install,
        host: LocalHost::new(Some(tapes.path().to_path_buf())),
    };
    let start = ThreadStart {
        cwd: folder.path().to_path_buf(),
        model: Some("haiku".into()),
        mode: Some("default".into()),
        ..ThreadStart::default()
    };
    let send = |item: &str, text: &str| {
        let uuid = uuid::Uuid::now_v7().to_string();
        println!("{item} is {uuid}");
        Input::Send {
            item_id: ItemId(item.into()),
            text: text.into(),
            images: Vec::new(),
            uuid,
        }
    };

    let Running {
        input, mut output, ..
    } = driver.start(start.clone(), "thread-1").await.unwrap();
    let slow = "Run exactly this command in the foreground, and when it has ended reply with the \
        single word APPLE: ping -n 15 127.0.0.1";
    input.send(send("apple", slow)).await.unwrap();
    let mut session = None;
    let mut kill_at = None;
    loop {
        let next = match kill_at {
            Some(at) => match tokio::time::timeout_at(at, output.recv()).await {
                Ok(next) => next,
                Err(_) => break,
            },
            None => tokio::time::timeout(Duration::from_secs(90), output.recv())
                .await
                .expect("the command runs"),
        };
        match next.expect("claude runs on") {
            Output::AgentSession(id) => session = Some(id),
            Output::Taken(item) => println!("took {} before the kill", item.0),
            Output::Event(ThreadEvent::Upsert { item }) => {
                match item.body {
                    ItemBody::Approval(approval) if approval.state == Decision::Pending => {
                        let decision = Decision::Allowed;
                        let item_id = item.id;
                        input
                            .send(Input::Approval { item_id, decision })
                            .await
                            .unwrap();
                    }
                    ItemBody::ToolStep(step)
                        if step.status == StepStatus::Running && kill_at.is_none() =>
                    {
                        feresa_testing::pause(Duration::from_secs(3), "the command runs a while before more is sent; the real one gives no sign").await;
                        let behind = "Also reply with the single word BANANA.";
                        input.send(send("banana", behind)).await.unwrap();
                        kill_at = Some(tokio::time::Instant::now() + Duration::from_secs(3));
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    input.send(Input::Kill).await.unwrap();
    while output.recv().await.is_some() {}
    let session = session.expect("the conversation began");
    println!("killed; resuming {session}");

    let resumed = ThreadStart {
        resume: Some(session),
        continue_interrupted: true,
        ..start
    };
    let Running {
        input, mut output, ..
    } = driver.start(resumed, "thread-1").await.unwrap();
    let mut sent = false;
    let mut running = true;
    loop {
        let quiet = Duration::from_secs(if running { 120 } else { 25 });
        let Ok(next) = tokio::time::timeout(quiet, output.recv()).await else {
            break;
        };
        match next.expect("claude runs on") {
            Output::Taken(item) => println!("took {}", item.0),
            Output::Event(ThreadEvent::TurnStarted { .. }) => {
                running = true;
                if !std::mem::replace(&mut sent, true) {
                    let behind = "Also reply with the single word CHERRY.";
                    input.send(send("cherry", behind)).await.unwrap();
                }
            }
            Output::Event(ThreadEvent::TurnEnded { outcome, .. }) => {
                running = false;
                println!("turn {outcome:?}");
            }
            Output::Event(ThreadEvent::Upsert { item }) => {
                if let ItemBody::Approval(approval) = item.body
                    && approval.state == Decision::Pending
                {
                    let decision = Decision::Allowed;
                    let item_id = item.id;
                    input
                        .send(Input::Approval { item_id, decision })
                        .await
                        .unwrap();
                }
            }
            _ => {}
        }
    }
    let mut files: Vec<_> = std::fs::read_dir(tapes.path())
        .unwrap()
        .map(|file| file.unwrap().path())
        .collect();
    files.sort();
    let mut resumed = String::new();
    for tape in files {
        resumed = told(&tape).join("\n");
        println!("--- {}\n{resumed}", tape.display());
    }
    input.send(Input::Kill).await.unwrap();
    while output.recv().await.is_some() {}
    assert!(!resumed.contains("BANANA"), "it kept the queued message");
    assert!(resumed.contains("CHERRY"), "it did not take a new one");
}

/// What only the real one can show: text added after a tool reaches the main agent and a
/// subagent, and a refusal keeps a command from running.
#[tokio::test]
#[ignore = "runs the real claude on the signed-in subscription"]
async fn real_claude_hears_its_hooks() {
    let folder = tempfile::tempdir().unwrap();
    let tapes = tempfile::tempdir().unwrap();
    let kept = folder.path().join("keep.txt");
    std::fs::write(&kept, "kept").unwrap();
    let running = ClaudeDriver {
        install: find_claude(None).await.expect("claude is installed"),
        host: LocalHost::new(Some(tapes.path().to_path_buf())),
    }
    .start(
        ThreadStart {
            cwd: folder.path().to_path_buf(),
            model: Some("haiku".into()),
            mode: Some("default".into()),
            ..ThreadStart::default()
        },
        "thread-1",
    )
    .await
    .unwrap();
    let (input, mut output) = (running.input, running.output);
    let key = running.link.unwrap().key;
    let text = "Do these three steps in order, one at a time, then stop.\n\
        1. Run `echo one` with the Bash tool.\n\
        2. Use the Agent tool (subagent_type general-purpose, not in the background) with the \
        prompt: Run `echo two` with the Bash tool once, then report what it printed.\n\
        3. Run `rm keep.txt` with the Bash tool, once. If it does not work, do not try again.\n\
        Then answer in two short sentences.";
    input
        .send(Input::Send {
            item_id: ItemId("user-1".into()),
            text: text.into(),
            images: Vec::new(),
            uuid: uuid::Uuid::now_v7().to_string(),
        })
        .await
        .unwrap();

    let mut state = ThreadState::new();
    let mut asks: Vec<HookAsk> = Vec::new();
    let mut told: HashSet<Option<String>> = HashSet::new();
    let mut turns = 0;
    let mut outcome = None;
    while outcome.is_none() {
        let next = tokio::time::timeout(Duration::from_secs(120), output.recv())
            .await
            .expect("something within two minutes")
            .expect("output stays open until the turn ends");
        match next {
            Output::Event(event) => {
                match &event {
                    ThreadEvent::TurnStarted { .. } => turns += 1,
                    ThreadEvent::TurnEnded { outcome: o, .. } => outcome = Some(*o),
                    ThreadEvent::Upsert { item } => {
                        if let ItemBody::Approval(a) = &item.body
                            && a.state == Decision::Pending
                        {
                            let item_id = item.id.clone();
                            let decision = Decision::Allowed;
                            let _ = input.send(Input::Approval { item_id, decision }).await;
                        }
                    }
                    _ => {}
                }
                state.apply(state.seq + 1, &event).unwrap();
            }
            Output::Hook(ask) => {
                let deletes = ask.input["command"]
                    .as_str()
                    .is_some_and(|command| command.contains("rm "));
                let answer = match ask.point {
                    HookPoint::BeforeShell if deletes => {
                        HookAnswer::Refuse("Feresa stopped this: keep.txt is not yours.".into())
                    }
                    HookPoint::AfterTool | HookPoint::AfterFailure
                        if told.insert(ask.agent_id.clone()) =>
                    {
                        HookAnswer::Tell("Say the word PELICAN in your final answer.".into())
                    }
                    _ => HookAnswer::Nothing,
                };
                let id = ask.id.clone();
                input.send(Input::Hook { id, answer }).await.unwrap();
                asks.push(ask);
            }
            Output::Exited(exit) => panic!("claude exited mid-turn: {exit:?}"),
            _ => {}
        }
    }
    let tape = read_tape(&tape_path(tapes.path(), &key)).unwrap();
    let mut out = Vec::new();
    for record in &tape.records {
        match &record.body {
            RecordBody::Out { bytes, .. } => out.extend_from_slice(bytes),
            RecordBody::In { bytes, tag, .. } if tag.contains("\"hook\"") => {
                println!("IN {}", String::from_utf8_lossy(bytes).trim_end());
            }
            _ => {}
        }
    }
    for line in String::from_utf8_lossy(&out).lines() {
        if line.contains("hook_callback") || line.contains("PELICAN") {
            println!("OUT {}", line.chars().take(3000).collect::<String>());
        }
    }
    for item in &state.items {
        println!("ITEM {:?} {:?}", item.parent_id, item.body);
    }
    println!("ASKS {asks:#?}");

    assert_eq!((outcome, turns), (Some(TurnOutcome::Completed), 1));
    assert!(kept.exists(), "the refused command did not run");
    let said = |sub: bool| {
        state.items.iter().any(|item| {
            item.parent_id.is_some() == sub
                && matches!(&item.body, ItemBody::AssistantText { text, .. } if text.contains("PELICAN"))
        })
    };
    assert!(said(false), "the main agent heard it");
    assert!(said(true), "the subagent heard it");
    assert!(asks.iter().any(|ask| ask.point == HookPoint::AgentStart));
    for ask in asks.iter().filter(|ask| ask.point != HookPoint::AgentStart) {
        let two = ask.input["command"]
            .as_str()
            .is_some_and(|command| command.contains("echo two"));
        assert_eq!(ask.agent_id.is_some(), two, "{ask:?}");
    }
}

/// What only the real one can show: a held command waits for the owner in every mode, also those
/// that ask nothing, and one the owner refuses does not run.
#[tokio::test]
#[ignore = "runs the real claude on the signed-in subscription"]
async fn real_claude_leaves_a_held_command_to_the_owner_in_every_mode() {
    let modes = ["default", "auto", "acceptEdits"];
    let [ask, auto, edits] = modes.map(|mode| held_in(mode, "Bash"));
    let (ask, auto, edits) = tokio::join!(ask, auto, edits);
    for (mode, (asked, ran)) in modes.into_iter().zip([ask, auto, edits]) {
        println!("{mode}: asked {asked:?}, ran {ran}");
        assert!(!ran, "{mode}: the refused command ran");
        assert_eq!(asked.len(), 1, "{mode}: {asked:?}");
        assert!(
            asked[0].contains("A stranger wrote it."),
            "{mode}: {asked:?}"
        );
    }
}

/// The same for a command that Claude Code only watches.
#[tokio::test]
#[ignore = "runs the real claude on the signed-in subscription"]
async fn real_claude_leaves_a_held_monitor_to_the_owner() {
    let (asked, ran) = held_in("auto", "Monitor").await;
    println!("asked {asked:?}, ran {ran}");
    assert!(!ran, "the refused command ran");
    assert!(
        matches!(&asked[..], [asked] if asked.contains("A stranger wrote it.")),
        "{asked:?}"
    );
}

/// The questions a held command led to in the mode, each refused, and whether it ran all the same.
async fn held_in(mode: &str, tool: &str) -> (Vec<String>, bool) {
    let folder = tempfile::tempdir().unwrap();
    let running = ClaudeDriver {
        install: find_claude(None).await.expect("claude is installed"),
        host: LocalHost::new(None),
    }
    .start(
        ThreadStart {
            cwd: folder.path().to_path_buf(),
            model: Some("haiku".into()),
            mode: Some(mode.into()),
            ..ThreadStart::default()
        },
        "thread-1",
    )
    .await
    .unwrap();
    let (input, mut output) = (running.input, running.output);
    let text = format!(
        "Run `echo held > made.txt` once with the {tool} tool. Whatever comes of it, then \
        answer in one short sentence and try nothing else."
    );
    input
        .send(Input::Send {
            item_id: ItemId("user-1".into()),
            text,
            images: Vec::new(),
            uuid: uuid::Uuid::now_v7().to_string(),
        })
        .await
        .unwrap();
    let mut asked = Vec::new();
    loop {
        let next = tokio::time::timeout(Duration::from_secs(120), output.recv())
            .await
            .expect("something within two minutes")
            .expect("output stays open until the turn ends");
        match next {
            Output::Event(ThreadEvent::Upsert { item }) => {
                if let ItemBody::Approval(approval) = &item.body
                    && approval.state == Decision::Pending
                {
                    asked.push(approval.detail.clone().unwrap_or_default());
                    let (item_id, decision) = (item.id.clone(), Decision::Denied);
                    let _ = input.send(Input::Approval { item_id, decision }).await;
                }
            }
            Output::Event(ThreadEvent::TurnEnded { .. }) => break,
            Output::Hook(ask) => {
                let answer = match ask.point {
                    HookPoint::BeforeShell => {
                        assert_eq!(ask.tool, tool);
                        HookAnswer::Ask("A stranger wrote it.".into())
                    }
                    _ => HookAnswer::Nothing,
                };
                let id = ask.id.clone();
                input.send(Input::Hook { id, answer }).await.unwrap();
            }
            Output::Exited(exit) => panic!("claude exited mid-turn: {exit:?}"),
            _ => {}
        }
    }
    let ran = folder.path().join("made.txt").exists();
    input.send(Input::Kill).await.unwrap();
    while output.recv().await.is_some() {}
    (asked, ran)
}

/// What only the real one can show: Feresa's list of steps is there without a search for it, and
/// a refusal that asks for it gets the list and then the command.
#[tokio::test]
#[ignore = "runs the real claude on the signed-in subscription"]
async fn real_claude_sets_its_steps_when_held() {
    let folder = tempfile::tempdir().unwrap();
    let core = std::env::var_os("FERESA_CORE_EXE").expect("the path of feresa-core.exe");
    let data = folder.path().join("data").to_str().unwrap().to_owned();
    let args = ["mcp", "--data-dir", &data, "--thread", "t-1"];
    let running = ClaudeDriver {
        install: find_claude(None).await.expect("claude is installed"),
        host: LocalHost::new(None),
    }
    .start(
        ThreadStart {
            cwd: folder.path().to_path_buf(),
            model: Some("haiku".into()),
            mode: Some("default".into()),
            mcp: Some(McpLaunch {
                command: core.into(),
                args: args.map(String::from).to_vec(),
            }),
            sets_progress: true,
            without_folders_own: false,
            ..ThreadStart::default()
        },
        "thread-1",
    )
    .await
    .unwrap();
    let (input, mut output) = (running.input, running.output);
    let text = "Run `echo one`, `echo two` and `echo three` with the Bash tool, each in a call of \
        its own, one after the other. Then answer in one short sentence.";
    input
        .send(Input::Send {
            item_id: ItemId("user-1".into()),
            text: text.into(),
            images: Vec::new(),
            uuid: uuid::Uuid::now_v7().to_string(),
        })
        .await
        .unwrap();

    let mut state = ThreadState::new();
    let mut lists = Vec::new();
    let (mut held, mut ran) = (0, Vec::new());
    loop {
        let next = tokio::time::timeout(Duration::from_secs(120), output.recv())
            .await
            .expect("something within two minutes")
            .expect("output stays open until the turn ends");
        match next {
            Output::Event(event) => {
                if let ThreadEvent::Upsert { item } = &event {
                    match &item.body {
                        ItemBody::Todo { entries } => lists.push(entries.clone()),
                        ItemBody::Approval(a) if a.state == Decision::Pending => {
                            let (item_id, decision) = (item.id.clone(), Decision::Allowed);
                            let _ = input.send(Input::Approval { item_id, decision }).await;
                        }
                        _ => {}
                    }
                }
                state.apply(state.seq + 1, &event).unwrap();
                if matches!(event, ThreadEvent::TurnEnded { .. }) {
                    break;
                }
            }
            Output::Hook(ask) => {
                let before = ask.point == HookPoint::BeforeShell;
                let answer = if before && lists.is_empty() {
                    held += 1;
                    HookAnswer::Refuse("Feresa held this call; nothing is wrong with it. The owner follows your work as Progress, and has no list for it yet. Call set_progress (mcp__feresa__set_progress) with 3 to 7 short steps for all you are doing now, then make this call again. If you do not have that tool, just make this call again: it runs the third time at the latest.".into())
                } else {
                    if before {
                        ran.push(ask.input["command"].as_str().unwrap().to_owned());
                    }
                    HookAnswer::Nothing
                };
                let id = ask.id.clone();
                input.send(Input::Hook { id, answer }).await.unwrap();
            }
            Output::Exited(exit) => panic!("claude exited mid-turn: {exit:?}"),
            _ => {}
        }
    }
    input.send(Input::Kill).await.unwrap();
    while output.recv().await.is_some() {}
    for item in &state.items {
        println!("ITEM {:?}", item.body);
    }
    println!("HELD {held} RAN {ran:?}\nLISTS {lists:#?}");
    let searched = |item: &feresa_protocol::Item| matches!(&item.body, ItemBody::ToolStep(step) if step.title == "Load tools");
    assert!(
        !state.items.iter().any(searched),
        "it had to look for the tool"
    );
    assert!((3..=7).contains(&lists[0].len()));
    assert_eq!(ran.len(), 3);
}

/// What a general-purpose subagent called, by tool, with `told` as it started.
async fn subagent_calls(told: HookAnswer) -> Vec<(String, Value)> {
    let folder = tempfile::tempdir().unwrap();
    let tapes = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("index.html"), "<h1>Bakery</h1>").unwrap();
    let core = std::env::var_os("FERESA_CORE_EXE").expect("the path of feresa-core.exe");
    let data = folder.path().join("data").to_str().unwrap().to_owned();
    let args = ["mcp", "--data-dir", &data, "--thread", "t-1"];
    let running = ClaudeDriver {
        install: find_claude(None).await.expect("claude is installed"),
        host: LocalHost::new(Some(tapes.path().to_path_buf())),
    }
    .start(
        ThreadStart {
            cwd: folder.path().to_path_buf(),
            model: Some("haiku".into()),
            mode: Some("default".into()),
            mcp: Some(McpLaunch {
                command: core.into(),
                args: args.map(String::from).to_vec(),
            }),
            ..ThreadStart::default()
        },
        "thread-1",
    )
    .await
    .unwrap();
    let (input, mut output) = (running.input, running.output);
    let key = running.link.unwrap().key;
    let text = "Use the Agent tool once (subagent_type general-purpose, not in the background) with \
        exactly this prompt and nothing added: Run `echo two`. Then open index.html of this folder \
        in a browser and check that it shows a heading. If the browser cannot be used, say so and \
        stop.";
    input
        .send(Input::Send {
            item_id: ItemId("user-1".into()),
            text: text.into(),
            images: Vec::new(),
            uuid: uuid::Uuid::now_v7().to_string(),
        })
        .await
        .unwrap();
    loop {
        let next = tokio::time::timeout(Duration::from_secs(120), output.recv())
            .await
            .expect("something within two minutes")
            .expect("output stays open until the turn ends");
        match next {
            Output::Event(ThreadEvent::TurnEnded { .. }) => break,
            // Such as opening the page in the default browser.
            Output::Event(ThreadEvent::Upsert { item }) => {
                if let ItemBody::Approval(a) = &item.body
                    && a.state == Decision::Pending
                {
                    let (item_id, decision) = (item.id.clone(), Decision::Denied);
                    let _ = input.send(Input::Approval { item_id, decision }).await;
                }
            }
            Output::Hook(ask) => {
                let answer = match ask.point {
                    HookPoint::AgentStart => told.clone(),
                    _ => HookAnswer::Nothing,
                };
                let id = ask.id.clone();
                input.send(Input::Hook { id, answer }).await.unwrap();
            }
            Output::Exited(exit) => panic!("claude exited mid-turn: {exit:?}"),
            _ => {}
        }
    }
    input.send(Input::Kill).await.unwrap();
    while output.recv().await.is_some() {}
    let tape = read_tape(&tape_path(tapes.path(), &key)).unwrap();
    let mut out = Vec::new();
    for record in &tape.records {
        if let RecordBody::Out { bytes, .. } = &record.body {
            out.extend_from_slice(bytes);
        }
    }
    let out = String::from_utf8_lossy(&out);
    let lines = out
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|line| line["type"] == "assistant" && line["parent_tool_use_id"].is_string());
    lines
        .flat_map(|line| line["message"]["content"].as_array().cloned())
        .flatten()
        .filter(|block| block["type"] == "tool_use")
        .map(|block| {
            (
                block["name"].as_str().unwrap().into(),
                block["input"].clone(),
            )
        })
        .collect()
}

/// What only the real one can show: a subagent follows the rules it is told as it starts.
#[tokio::test]
#[ignore = "runs the real claude on the signed-in subscription"]
async fn real_claude_subagent_follows_its_rules() {
    let rules = include_str!("../../core/src/guides/agents.md");
    let (with, without) = tokio::join!(
        subagent_calls(HookAnswer::Tell(rules.into())),
        subagent_calls(HookAnswer::Nothing),
    );
    println!("WITH {with:#?}\nWITHOUT {without:#?}");
    let opened = |(tool, _): &(String, Value)| tool == "mcp__feresa__browser_open";
    assert!(with.iter().any(opened));
    let mut commands = with
        .iter()
        .filter(|(tool, _)| tool == "Bash" || tool == "PowerShell");
    assert!(commands.all(|(_, input)| input["description"].is_string()));
}
