//! One real turn with the installed `claude`, which must be signed in on a subscription. Ignored
//! by default because it uses some of the plan's usage. Run with `--ignored --nocapture`.

use std::collections::HashSet;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::{Duration, Instant};

use feresa_agents::driver::Output;
use feresa_agents::host::{LocalHost, RecordBody, tape_path};
use feresa_agents::{
    AgentDriver, ClaudeDriver, HookAnswer, HookAsk, HookPoint, Input, ThreadStart, find_claude,
};
use feresa_helper_protocol::read_tape;
use feresa_protocol::{
    AccountKind, Decision, ItemBody, ItemId, ThreadEvent, ThreadState, TurnOutcome,
};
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
            Output::Taken(_) => {}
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
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        !tree.iter().any(Watch::alive),
        "a process of claude's tree is still running"
    );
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
    for ask in &asks {
        let two = ask.input["command"]
            .as_str()
            .is_some_and(|command| command.contains("echo two"));
        assert_eq!(ask.agent_id.is_some(), two, "{ask:?}");
    }
}
