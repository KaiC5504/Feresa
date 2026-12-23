//! With a folder for its conversations, the fake `claude` writes them as Claude Code does and
//! resumes only one that is there under the name of the folder it works in.

use std::path::Path;
use std::time::Duration;

use feresa_agents::claude::{folder_name, is_conversation_gone};
use feresa_agents::driver::Output;
use feresa_agents::host::LocalHost;
use feresa_agents::{AgentDriver, ClaudeDriver, Exit, Input, Running, ThreadStart, find_claude};
use feresa_protocol::{ItemId, ThreadEvent};
use tokio::sync::mpsc::Receiver;

const FAKE: &str = env!("CARGO_BIN_EXE_feresa-fake-claude");

async fn start(cwd: &Path, resume: Option<&str>) -> Running {
    ClaudeDriver {
        install: find_claude(Some(Path::new(FAKE))).await.unwrap(),
        host: LocalHost::new(None),
    }
    .start(
        ThreadStart {
            cwd: cwd.to_path_buf(),
            resume: resume.map(str::to_owned),
            ..ThreadStart::default()
        },
        "thread-1",
    )
    .await
    .unwrap()
}

/// Sends a message and waits for its answer, then lets the agent go.
async fn say(running: Running, text: &str) {
    let Running {
        input, mut output, ..
    } = running;
    input
        .send(Input::Send {
            item_id: ItemId("user-1".into()),
            uuid: "00000000-0000-7000-8000-000000000001".into(),
            text: text.into(),
            images: Vec::new(),
        })
        .await
        .unwrap();
    loop {
        match next(&mut output).await {
            Output::Event(ThreadEvent::TurnEnded { .. }) => break,
            Output::Exited(exit) => panic!("the fake exited early: {exit:?}"),
            _ => {}
        }
    }
    drop(input);
    exit(&mut output).await;
}

async fn next(output: &mut Receiver<Output>) -> Output {
    tokio::time::timeout(Duration::from_secs(60), output.recv())
        .await
        .expect("the fake answers within 10 s")
        .expect("output stays open until the exit")
}

async fn exit(output: &mut Receiver<Output>) -> Exit {
    loop {
        if let Output::Exited(exit) = next(output).await {
            return exit;
        }
    }
}

#[tokio::test]
async fn a_conversation_resumes_only_where_it_is() {
    let folder = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(folder.path()).unwrap();
    // The fake sees its folder without the prefix `canonicalize` adds.
    let root = Path::new(root.to_str().unwrap().trim_start_matches(r"\\?\"));
    let (projects, old, new) = (root.join("projects"), root.join("old"), root.join("new"));
    for folder in [&old, &new] {
        std::fs::create_dir(folder).unwrap();
    }
    // SAFETY: the only test in this binary, and nothing else runs yet to read the environment.
    unsafe {
        std::env::set_var("FAKE_CLAUDE_PROJECTS_DIR", &projects);
    }
    say(start(&old, None).await, "hello").await;
    let files: Vec<_> = std::fs::read_dir(projects.join(folder_name(&old)))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    let [transcript] = files.as_slice() else {
        panic!("one conversation: {files:?}");
    };
    let id = transcript.file_stem().unwrap().to_str().unwrap();
    let lines = || std::fs::read_to_string(transcript).unwrap().lines().count();
    assert_eq!(lines(), 2, "the message and its answer");

    say(start(&old, Some(id)).await, "more").await;
    assert_eq!(lines(), 4);

    let Running {
        input, mut output, ..
    } = start(&new, Some(id)).await;
    let refused = exit(&mut output).await;
    assert_eq!(refused.code, Some(1));
    assert!(is_conversation_gone(&refused.stderr_tail), "{refused:?}");
    drop(input);

    let moved = projects.join(folder_name(&new));
    std::fs::create_dir(&moved).unwrap();
    std::fs::rename(transcript, moved.join(transcript.file_name().unwrap())).unwrap();
    say(start(&new, Some(id)).await, "there").await;
}
