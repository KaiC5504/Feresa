use std::ffi::OsString;
use std::fs;
use std::future::Future;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use feresa_agents::claude::oneshot::{self, OneShot, System};
use feresa_agents::{AgentProcess, Install, Output, Spawn, find_claude, scrubbed_env};
use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

const CHILD: &str = env!("CARGO_BIN_EXE_feresa-test-child");

fn spec(args: &[&str]) -> Spawn {
    Spawn {
        exe: PathBuf::from(CHILD),
        args: args.iter().map(OsString::from).collect(),
        cwd: std::env::temp_dir(),
        env: scrubbed_env(std::env::vars_os()),
    }
}

async fn within<F: Future>(test: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(90), test)
        .await
        .expect("the test took longer than 90 s")
}

async fn line(process: &mut AgentProcess) -> String {
    match process.next_line().await {
        Output::Line(line) => line,
        Output::Closed => panic!("stdout closed before a line came"),
    }
}

async fn all_lines(process: &mut AgentProcess) -> Vec<String> {
    let mut lines = Vec::new();
    while let Output::Line(line) = process.next_line().await {
        lines.push(line);
    }
    lines
}

/// Holds a handle on a process, so a recycled process id cannot pass for it.
struct Watch(OwnedHandle);

impl Watch {
    fn open(pid: u32) -> Watch {
        // SAFETY: plain call with no pointers; a null result is checked below.
        let raw = unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            )
        };
        assert!(!raw.is_null(), "process {pid} is not running");
        // SAFETY: `raw` is a handle just opened here and owned by nothing else.
        Watch(unsafe { OwnedHandle::from_raw_handle(raw) })
    }

    fn alive(&self) -> bool {
        // SAFETY: the handle stays open for as long as `self` lives.
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }
}

async fn eventually(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + limit;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        feresa_testing::look_again().await;
    }
}

/// The processes of a `tree 3` job: the root, its three copies, and the conhost.exe that
/// Windows starts inside the job for the hidden console `CREATE_NO_WINDOW` gives the root.
const TREE_OF_THREE: u32 = 5;

/// Starts `tree 3` and opens a watch on the root and on each of its three children.
async fn spawn_tree() -> (AgentProcess, Vec<Watch>) {
    let mut process = AgentProcess::spawn(spec(&["tree", "3"])).unwrap();
    let mut watches = vec![Watch::open(process.pid())];
    for _ in 0..3 {
        let pid = line(&mut process).await.trim().parse().unwrap();
        watches.push(Watch::open(pid));
    }
    (process, watches)
}

#[tokio::test]
async fn echoes_lines_both_ways() {
    within(async {
        let sent = ["first", "second line é", r#"{"third":3}"#];
        let mut process = AgentProcess::spawn(spec(&["echo"])).unwrap();
        for line in sent {
            process.write_line(line).await.unwrap();
        }
        for expected in sent {
            assert_eq!(
                process.next_line().await,
                Output::Line(expected.to_string())
            );
        }
        process.close_stdin();
        assert_eq!(process.next_line().await, Output::Closed);
        assert_eq!(process.wait().await.code, Some(0));
    })
    .await;
}

#[tokio::test]
async fn delivers_a_five_megabyte_line_whole() {
    within(async {
        let mut process = AgentProcess::spawn(spec(&["long", "5000000"])).unwrap();
        let long = line(&mut process).await;
        assert_eq!(long.len(), 5_000_000);
        assert!(long.bytes().all(|b| b == b'x'));
        assert_eq!(process.next_line().await, Output::Closed);
    })
    .await;
}

#[tokio::test]
async fn gives_the_child_exactly_the_given_environment() {
    within(async {
        assert!(
            std::env::var_os("PATH").is_some(),
            "the test needs PATH set in its own environment"
        );
        let mut given = spec(&["env"]);
        given.env = vec![("FERESA_GIVEN".into(), "given value".into())];
        let mut process = AgentProcess::spawn(given).unwrap();
        let lines = all_lines(&mut process).await;
        assert!(
            lines.contains(&"FERESA_GIVEN=given value".to_string()),
            "{lines:?}"
        );
        assert!(
            !lines
                .iter()
                .any(|l| l.to_ascii_uppercase().starts_with("PATH=")),
            "{lines:?}"
        );
    })
    .await;
}

#[tokio::test]
async fn starts_in_the_given_folder() {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("cwd-{}", std::process::id()));
    let dir = root.join("work dir é");
    fs::create_dir_all(&dir).unwrap();
    within(async {
        let mut given = spec(&["cwd"]);
        given.cwd = dir.clone();
        let mut process = AgentProcess::spawn(given).unwrap();
        let printed = line(&mut process).await;
        assert_eq!(process.wait().await.code, Some(0));
        assert!(printed.ends_with("work dir é"), "{printed}");
        assert_eq!(
            fs::canonicalize(&printed).unwrap(),
            fs::canonicalize(&dir).unwrap()
        );
    })
    .await;
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn kill_tree_ends_grandchildren() {
    within(async {
        let (mut process, watches) = spawn_tree().await;
        assert_eq!(process.tree_size(), TREE_OF_THREE);
        process.kill_tree();
        let gone = eventually(Duration::from_secs(30), || {
            watches.iter().all(|w| !w.alive()) && process.tree_size() == 0
        })
        .await;
        assert!(gone, "tree still has {} processes", process.tree_size());
    })
    .await;
}

#[tokio::test]
async fn dropping_the_handle_kills_the_tree() {
    within(async {
        let (process, watches) = spawn_tree().await;
        assert_eq!(process.tree_size(), TREE_OF_THREE);
        drop(process);
        let gone = eventually(Duration::from_secs(30), || {
            watches.iter().all(|w| !w.alive())
        })
        .await;
        assert!(gone, "a process of the tree is still running");
    })
    .await;
}

async fn all_of_an_orphan(process: &mut AgentProcess) {
    for line in ["left a copy holding stdout", "and a line it did not end"] {
        assert_eq!(process.next_line_or_exit().await, Output::Line(line.into()));
    }
    let started = Instant::now();
    assert_eq!(process.next_line_or_exit().await, Output::Closed);
    let exit = process.wait().await;
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "took {:?}",
        started.elapsed()
    );
    assert_eq!(exit.code, Some(0));
    assert_eq!(exit.stderr_tail, "and stderr\n");
    assert!(
        process.tree_size() > 0,
        "the copy no longer holds the pipes"
    );
}

#[tokio::test]
async fn output_ends_with_the_program_though_a_grandchild_holds_it() {
    within(async {
        let mut process = AgentProcess::spawn(spec(&["orphan"])).unwrap();
        all_of_an_orphan(&mut process).await;
    })
    .await;
}

/// Spawns `orphan` with every thread that could read its pipes held until long after it exited.
fn read_late<F: Future>(test: impl FnOnce(AgentProcess) -> F) {
    const READERS: usize = 2;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(READERS)
        .build()
        .unwrap();
    runtime.block_on(within(async {
        let held = Arc::new(Mutex::new(()));
        let hold = held.lock().unwrap();
        for _ in 0..READERS {
            let held = held.clone();
            tokio::task::spawn_blocking(move || drop(held.lock()));
        }
        let process = AgentProcess::spawn(spec(&["orphan"])).unwrap();
        let root = Watch::open(process.pid());
        let late = async {
            feresa_testing::until("the program exits", || !root.alive()).await;
            feresa_testing::pause(
                Duration::from_secs(1),
                "a limit on the reading would run out; a slow machine only reads later",
            )
            .await;
            drop(hold);
        };
        tokio::join!(test(process), late);
    }));
}

#[test]
fn what_a_program_wrote_before_it_exited_arrives_however_late_it_is_read() {
    read_late(|mut process| async move { all_of_an_orphan(&mut process).await });
}

#[test]
fn what_a_program_said_against_it_arrives_however_late_it_is_read() {
    read_late(|mut process| async move {
        assert_eq!(process.wait().await.stderr_tail, "and stderr\n");
    });
}

#[tokio::test]
async fn wait_ends_though_a_grandchild_never_stops_writing_errors() {
    within(async {
        let mut process = AgentProcess::spawn(spec(&["orphan-noise"])).unwrap();
        assert_eq!(process.wait().await.code, Some(0));
        assert!(process.tree_size() > 0, "the copy no longer writes");
    })
    .await;
}

#[tokio::test]
async fn stop_lets_a_polite_child_leave() {
    within(async {
        let process = AgentProcess::spawn(spec(&["echo"])).unwrap();
        let started = Instant::now();
        let exit = process.stop(Duration::from_secs(60)).await;
        assert_eq!(exit.code, Some(0));
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "took {:?}",
            started.elapsed()
        );
    })
    .await;
}

#[tokio::test]
async fn stop_kills_after_the_grace_period() {
    within(async {
        let process = AgentProcess::spawn(spec(&["ignore-eof"])).unwrap();
        let root = Watch::open(process.pid());
        let started = Instant::now();
        process.stop(Duration::from_millis(300)).await;
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(300), "took {took:?}");
        assert!(took < Duration::from_secs(30), "took {took:?}");
        assert!(!root.alive());
    })
    .await;
}

#[tokio::test]
async fn exit_carries_the_code_and_the_end_of_stderr() {
    within(async {
        let mut process = AgentProcess::spawn(spec(&["stderr", "200000"])).unwrap();
        let exit = process.wait().await;
        assert_eq!(exit.code, Some(3));
        assert_eq!(exit.stderr_tail.len(), 65_536);
    })
    .await;
}

#[tokio::test]
async fn find_claude_honours_the_override() {
    within(async {
        let install = find_claude(Some(Path::new(CHILD))).await.unwrap();
        assert_eq!(install.exe, PathBuf::from(CHILD));
        assert_eq!(install.version, "9.9.9");
    })
    .await;
}

fn one_shot(timeout: Duration) -> (Install, OneShot) {
    let install = Install {
        exe: PathBuf::from(CHILD),
        version: "9.9.9".into(),
    };
    let opts = OneShot {
        model: Some("haiku".into()),
        effort: None,
        system: System::Replace("Name the chat.".into()),
        tools: Vec::new(),
        cwd: std::env::temp_dir(),
        folders: Vec::new(),
        childless: false,
        timeout,
    };
    (install, opts)
}

#[tokio::test]
async fn a_one_shot_question_goes_on_stdin_with_no_tools_settings_or_history() {
    within(async {
        let (install, opts) = one_shot(Duration::from_secs(60));
        let answer = oneshot::ask(&install, "Fix the login bug", &opts)
            .await
            .unwrap();
        let expected = [
            "arg --model",
            "arg haiku",
            "arg --output-format",
            "arg stream-json",
            "arg --verbose",
            "arg --no-session-persistence",
            "arg --tools",
            "arg ",
            "arg --setting-sources",
            "arg ",
            "arg --strict-mcp-config",
            "arg --disable-slash-commands",
            "arg --system-prompt",
            "arg Name the chat.",
            "env CLAUDE_CODE_DISABLE_TERMINAL_TITLE=1",
            "env CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false",
            "stdin Fix the login bug",
        ];
        assert_eq!(answer.lines().collect::<Vec<_>>(), expected);
    })
    .await;
}

#[tokio::test]
async fn a_one_shot_question_that_fails_answers_with_its_stderr() {
    within(async {
        let (install, opts) = one_shot(Duration::from_secs(60));
        let err = oneshot::ask(&install, "fail", &opts).await.unwrap_err();
        assert!(err.to_string().contains("not logged in"), "{err}");
    })
    .await;
}

#[tokio::test]
async fn a_one_shot_question_on_an_api_key_is_ended_before_it_is_asked() {
    within(async {
        let (install, opts) = one_shot(Duration::from_secs(60));
        let started = Instant::now();
        let err = oneshot::ask(&install, "bill an api key", &opts)
            .await
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(
            err.to_string(),
            "Claude Code would use an API key (ANTHROPIC_API_KEY), not the subscription"
        );
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "took {:?}",
            started.elapsed()
        );
    })
    .await;
}

#[tokio::test]
async fn the_fake_claude_names_a_chat_only_on_the_subscription() {
    within(async {
        let (mut install, opts) = one_shot(Duration::from_secs(60));
        install.exe = PathBuf::from(env!("CARGO_BIN_EXE_feresa-fake-claude"));
        let answer = oneshot::ask(&install, "Count to three", &opts)
            .await
            .unwrap();
        assert_eq!(answer, "Counting test");
        let err = oneshot::ask(&install, "Please bill an api key", &opts)
            .await
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
    })
    .await;
}

#[tokio::test]
async fn a_one_shot_question_past_its_timeout_ends_its_program() {
    within(async {
        let (install, opts) = one_shot(Duration::from_millis(300));
        let started = Instant::now();
        let err = oneshot::ask(&install, "never answer", &opts)
            .await
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "took {:?}",
            started.elapsed()
        );
    })
    .await;
}

#[tokio::test]
async fn a_stopped_one_shot_question_ends_its_program() {
    within(async {
        let (install, opts) = one_shot(Duration::from_secs(60));
        let started = Instant::now();
        let stop = feresa_testing::pause(
            Duration::from_millis(300),
            "the question is stopped at some time while it is out",
        );
        let err = oneshot::ask_json(&install, "never answer", &opts, "{}", stop)
            .await
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::Interrupted);
        assert!(
            started.elapsed() < Duration::from_secs(30),
            "took {:?}",
            started.elapsed()
        );
    })
    .await;
}

#[tokio::test]
async fn a_one_shot_answer_that_never_said_its_account_is_refused() {
    within(async {
        let (install, opts) = one_shot(Duration::from_secs(60));
        let err = oneshot::ask_json(
            &install,
            "answer with no init",
            &opts,
            "{}",
            std::future::pending(),
        )
        .await
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(
            err.to_string(),
            "Claude Code did not say which account it runs on"
        );
    })
    .await;
}

#[tokio::test]
async fn a_one_shot_run_ends_at_the_call_of_a_tool_it_was_not_given() {
    within(async {
        let (install, mut opts) = one_shot(Duration::from_secs(600));
        let never = std::future::pending;
        let err = oneshot::ask_json(&install, "use a tool", &opts, "{}", never())
            .await
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        assert!(err.to_string().contains("the tool Bash"), "{err}");

        opts.tools = vec!["Bash".into()];
        opts.timeout = Duration::from_secs(1);
        let err = oneshot::ask_json(&install, "use a tool", &opts, "{}", never())
            .await
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut, "it was given");
    })
    .await;
}

#[tokio::test]
async fn windows_lets_a_childless_run_start_no_program() {
    within(async {
        let (install, mut opts) = one_shot(Duration::from_secs(60));
        for childless in [false, true] {
            opts.childless = childless;
            let answer = oneshot::ask(&install, "start a program", &opts).await;
            assert_eq!(answer.unwrap(), format!("started: {}", !childless));
        }
    })
    .await;
}
