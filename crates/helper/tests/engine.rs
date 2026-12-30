//! The engine against real children: `helper-test-child` in its various modes.

use std::collections::BTreeMap;
use std::fs::File;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Barrier, Mutex, PoisonError};
use std::time::{Duration, Instant};

use feresa_helper::engine::{Engine, EngineError, Limits, Outlet, start_alone};
use feresa_helper_protocol::{Mode, Record, RecordBody, Spawn};
use tokio::time::timeout;
use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, GetCurrentProcess, OpenProcess, PROCESS_DUP_HANDLE, PROCESS_SYNCHRONIZE,
    WaitForSingleObject,
};

const WAIT: Duration = Duration::from_secs(60);

type Seen = BTreeMap<u64, Vec<Record>>;

fn spec(mode: Mode, args: &[&str], input: &[u8]) -> Spawn {
    static KEYS: AtomicU64 = AtomicU64::new(0);
    let key = format!("key-{}", KEYS.fetch_add(1, Ordering::Relaxed));
    Spawn {
        tag: format!("tag of {key}"),
        key,
        mode,
        exe: env!("CARGO_BIN_EXE_helper-test-child").to_string(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        cwd: std::env::temp_dir().to_string_lossy().into_owned(),
        env: std::env::vars().collect(),
        input: input.to_vec(),
    }
}

fn spawn(engine: &Engine, args: &[&str]) -> u64 {
    engine.spawn(spec(Mode::Piped, args, b"")).unwrap().0
}

fn spawn_console(engine: &Engine, args: &[&str], input: &[u8]) -> u64 {
    let mode = Mode::Console { cols: 80, rows: 25 };
    engine.spawn(spec(mode, args, input)).unwrap().0
}

fn write(engine: &Engine, child: u64, bytes: &[u8]) -> Result<(), EngineError> {
    engine.write(child, 0, String::new(), true, bytes.to_vec())
}

async fn recv(outlet: &mut Outlet) -> (u64, Record) {
    timeout(WAIT, outlet.recv())
        .await
        .expect("a record within the wait")
        .expect("the outlet is open")
}

/// Takes records into `seen` until `done`, marking each consumed (and saved when `save`).
async fn pump(
    outlet: &mut Outlet,
    engine: &Engine,
    seen: &mut Seen,
    save: bool,
    mut done: impl FnMut(&Seen) -> bool,
) {
    while !done(seen) {
        let (child, record) = recv(outlet).await;
        engine.consumed(child, record.seq).unwrap();
        if save {
            engine.saved(child, record.seq).unwrap();
        }
        seen.entry(child).or_default().push(record);
    }
}

/// Takes records, consumed but not saved, until none came for `gap`.
async fn until_quiet(outlet: &mut Outlet, engine: &Engine, seen: &mut Seen, gap: Duration) {
    while let Ok(next) = timeout(gap, outlet.recv()).await {
        let (child, record) = next.expect("the outlet is open");
        engine.consumed(child, record.seq).unwrap();
        seen.entry(child).or_default().push(record);
    }
}

async fn until_exit(outlet: &mut Outlet, engine: &Engine, seen: &mut Seen, child: u64) {
    pump(outlet, engine, seen, false, |seen| exited(seen, child)).await;
}

fn exited(seen: &Seen, child: u64) -> bool {
    seen.get(&child)
        .and_then(|records| records.last())
        .is_some_and(|record| matches!(record.body, RecordBody::Exit { .. }))
}

fn of(seen: &Seen, child: u64) -> &[Record] {
    seen.get(&child).map(Vec::as_slice).unwrap_or_default()
}

/// The stdout bytes, checking every Out starts where the last one ended.
fn stdout_bytes(records: &[Record]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for record in records {
        if let RecordBody::Out { offset, bytes: out } = &record.body {
            assert_eq!(*offset, bytes.len() as u64, "Out offsets run on");
            bytes.extend_from_slice(out);
        }
    }
    bytes
}

fn stdout(records: &[Record]) -> String {
    String::from_utf8(stdout_bytes(records)).unwrap()
}

/// Console output with its escape sequences taken out.
fn screen(records: &[Record]) -> String {
    let text = String::from_utf8_lossy(&stdout_bytes(records)).into_owned();
    let mut plain = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            plain.push(c);
            continue;
        }
        match chars.next() {
            Some('[') => {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') => {
                for c in chars.by_ref() {
                    if c == '\x07' {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    plain
}

fn assert_seqs_run_on(records: &[Record], first: u64) {
    let seqs: Vec<u64> = records.iter().map(|record| record.seq).collect();
    let expected: Vec<u64> = (first..first + seqs.len() as u64).collect();
    assert_eq!(seqs, expected);
}

fn lines(text: &str) -> Vec<String> {
    text.lines().map(str::to_owned).collect()
}

fn numbered(prefix: &str, count: u64) -> Vec<String> {
    (1..=count).map(|i| format!("{prefix} {i}")).collect()
}

fn pids(text: &str) -> Vec<u32> {
    text.lines()
        .filter_map(|line| line.strip_prefix("pid "))
        .map(|pid| pid.parse().unwrap())
        .collect()
}

/// Holds a handle on a process, so a recycled process id cannot pass for it.
struct Watch {
    process: OwnedHandle,
    pid: u32,
}

impl Watch {
    fn open(pid: u32) -> Watch {
        Watch::find(pid).unwrap_or_else(|| panic!("process {pid} is not running"))
    }

    fn find(pid: u32) -> Option<Watch> {
        // SAFETY: plain call with no pointers; a null result is checked below.
        let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        if raw.is_null() {
            return None;
        }
        // SAFETY: `raw` is a handle just opened here and owned by nothing else.
        let process = unsafe { OwnedHandle::from_raw_handle(raw) };
        Some(Watch { process, pid })
    }

    fn alive(&self) -> bool {
        // SAFETY: the handle stays open for as long as `self` lives.
        unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }

    async fn ended(&self) -> bool {
        let deadline = Instant::now() + WAIT;
        while self.alive() && Instant::now() < deadline {
            feresa_testing::look_again().await;
        }
        !self.alive()
    }
}

fn info(engine: &Engine, child: u64) -> Option<feresa_helper_protocol::ChildInfo> {
    engine
        .children()
        .into_iter()
        .find(|info| info.child == child)
}

async fn wait_for(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !condition() {
        assert!(Instant::now() < deadline, "the condition did not come true");
        feresa_testing::look_again().await;
    }
}

#[tokio::test]
async fn records_carry_on_by_seq_across_outlets() {
    let engine = Engine::new(Limits::default());
    let mut first = engine.open_outlet();
    let child = spawn(&engine, &["echo"]);
    write(&engine, child, b"one\n").unwrap();
    let mut seen = Seen::new();
    pump(&mut first, &engine, &mut seen, false, |seen| {
        stdout(of(seen, child)) == "one\n"
    })
    .await;
    let before = of(&seen, child).to_vec();
    let last = before.last().unwrap().seq;

    let mut second = engine.open_outlet();
    assert!(first.recv().await.is_none(), "the old outlet is done");
    write(&engine, child, b"two\n").unwrap();
    second.replay(child, last + 1).unwrap();
    pump(&mut second, &engine, &mut seen, false, |seen| {
        stdout(of(seen, child)).ends_with("two\n")
    })
    .await;
    engine.close_stdin(child).unwrap();
    until_exit(&mut second, &engine, &mut seen, child).await;

    let all = of(&seen, child);
    assert_eq!(all[before.len()].seq, last + 1);
    assert_seqs_run_on(all, 1);
    assert_eq!(stdout(all), "one\ntwo\n");
    assert!(matches!(all[all.len() - 2].body, RecordBody::StdinClosed));
}

#[tokio::test]
async fn saved_frees_the_kept_records() {
    let engine = Engine::new(Limits::default());
    let mut outlet = engine.open_outlet();
    let child = spawn(&engine, &["echo"]);
    write(&engine, child, b"a\n").unwrap();
    let mut seen = Seen::new();
    pump(&mut outlet, &engine, &mut seen, false, |seen| {
        stdout(of(seen, child)) == "a\n"
    })
    .await;
    let saved = of(&seen, child).last().unwrap().seq;
    engine.saved(child, saved).unwrap();
    assert_eq!(info(&engine, child).unwrap().first_kept, saved + 1);
    assert_eq!(info(&engine, child).unwrap().last_seq, saved);

    write(&engine, child, b"b\n").unwrap();
    let mut outlet = engine.open_outlet();
    outlet.replay(child, 1).unwrap();
    let (_, record) = recv(&mut outlet).await;
    assert_eq!(record.seq, saved + 1, "what was saved is gone");

    engine.close_stdin(child).unwrap();
    let mut rest = Seen::new();
    rest.insert(child, vec![record]);
    until_exit(&mut outlet, &engine, &mut rest, child).await;
    let exit = of(&rest, child).last().unwrap().seq;
    assert!(!info(&engine, child).unwrap().alive);
    engine.saved(child, exit).unwrap();
    assert!(
        info(&engine, child).is_none(),
        "a saved exit forgets the child"
    );
    assert!(matches!(
        outlet.replay(child, 1),
        Err(EngineError::NoSuchChild)
    ));
}

#[tokio::test]
async fn the_unconsumed_window_pauses_sending_not_reading() {
    let limits = Limits {
        window: 64 << 10,
        max_out: 4 << 10,
        ..Limits::default()
    };
    let engine = Engine::new(limits);
    let mut outlet = engine.open_outlet();
    let child = spawn(&engine, &["flood", "20000"]);
    let mut sent = vec![recv(&mut outlet).await.1];
    while let Ok(next) = timeout(Duration::from_millis(500), outlet.recv()).await {
        sent.push(next.unwrap().1);
    }
    let bytes = stdout_bytes(&sent).len();
    assert!(bytes > 0, "something was sent");
    assert!(
        bytes <= limits.window,
        "{bytes} bytes sent with nothing consumed"
    );
    wait_for(|| !info(&engine, child).unwrap().alive).await;
    let last_sent = sent.last().unwrap().seq;
    assert!(info(&engine, child).unwrap().last_seq > last_sent + 1);

    let mut seen = Seen::new();
    seen.insert(child, sent);
    engine.consumed(child, last_sent).unwrap();
    until_exit(&mut outlet, &engine, &mut seen, child).await;
    assert_seqs_run_on(of(&seen, child), 1);
    assert_eq!(lines(&stdout(of(&seen, child))), numbered("line", 20000));
}

#[tokio::test]
async fn the_unsaved_limit_pauses_reading_and_resumes() {
    let limits = Limits {
        child_unsaved: 256 << 10,
        all_unsaved: 384 << 10,
        max_out: 4 << 10,
        ..Limits::default()
    };
    let engine = Engine::new(limits);
    let mut outlet = engine.open_outlet();
    let floods = [
        spawn(&engine, &["flood", "100000"]),
        spawn(&engine, &["flood", "100000"]),
    ];
    let mut seen = Seen::new();
    pump(&mut outlet, &engine, &mut seen, false, |seen| {
        floods.iter().all(|child| seen.contains_key(child))
    })
    .await;
    until_quiet(&mut outlet, &engine, &mut seen, Duration::from_millis(700)).await;
    let kept = |child: u64| stdout_bytes(of(&seen, child)).len();
    let slack = limits.max_out + 1024;
    assert!(
        kept(floods[0]) + kept(floods[1]) >= limits.all_unsaved * 9 / 10,
        "reading went on up to the limit"
    );
    for child in floods {
        assert!(info(&engine, child).unwrap().alive, "still writing");
        assert!(kept(child) > 0);
        assert!(kept(child) <= limits.child_unsaved + slack);
        assert_eq!(
            info(&engine, child).unwrap().last_seq,
            of(&seen, child).last().unwrap().seq,
            "nothing more was read"
        );
    }
    assert!(kept(floods[0]) + kept(floods[1]) <= limits.all_unsaved + 2 * slack);

    for child in floods {
        let last = of(&seen, child).last().unwrap().seq;
        engine.saved(child, last).unwrap();
    }
    pump(&mut outlet, &engine, &mut seen, true, |seen| {
        floods.iter().all(|&child| exited(seen, child))
    })
    .await;
    for child in floods {
        assert_seqs_run_on(of(&seen, child), 1);
        assert_eq!(lines(&stdout(of(&seen, child))), numbered("line", 100000));
    }
}

#[tokio::test]
async fn a_child_killed_past_the_unsaved_limit_still_exits() {
    let limits = Limits {
        child_unsaved: 256 << 10,
        max_out: 4 << 10,
        ..Limits::default()
    };
    let engine = Engine::new(limits);
    let mut outlet = engine.open_outlet();
    let piped = spawn(&engine, &["flood", "100000000"]);
    let console = spawn_console(&engine, &["flood", "100000000"], b"[1;1R");
    let mut seen = Seen::new();
    pump(&mut outlet, &engine, &mut seen, false, |seen| {
        [piped, console]
            .iter()
            .all(|child| seen.contains_key(child))
    })
    .await;
    until_quiet(&mut outlet, &engine, &mut seen, Duration::from_millis(700)).await;
    for child in [piped, console] {
        assert!(info(&engine, child).unwrap().alive, "paused, not ended");
        engine.kill(child).unwrap();
    }
    // Nothing is saved: once the tree has ended, the rest of its output does not wait for room.
    pump(&mut outlet, &engine, &mut seen, false, |seen| {
        exited(seen, piped) && exited(seen, console)
    })
    .await;
    assert_seqs_run_on(of(&seen, piped), 1);
    assert_seqs_run_on(of(&seen, console), 1);
}

#[tokio::test]
async fn echoes_keep_their_order_and_after() {
    let engine = Engine::new(Limits::default());
    let child = spawn(&engine, &["echo"]);
    let writes: [(u64, &str, bool, &[u8]); 5] = [
        (0, "a", true, b"x1\n"),
        (3, "b", false, b"x2"),
        (3, "b", true, b"\n"),
        (6, "note", true, b""),
        (6, "c", true, b"x3\n"),
    ];
    for (after, tag, last, bytes) in writes {
        engine
            .write(child, after, tag.to_string(), last, bytes.to_vec())
            .unwrap();
    }
    engine.close_stdin(child).unwrap();
    wait_for(|| !info(&engine, child).unwrap().alive).await;

    let mut outlet = engine.open_outlet();
    outlet.replay(child, 1).unwrap();
    let mut seen = Seen::new();
    until_exit(&mut outlet, &engine, &mut seen, child).await;
    let records = of(&seen, child);
    assert_seqs_run_on(records, 1);
    let echoes: Vec<(u64, &str, bool, &[u8])> = records
        .iter()
        .filter_map(|record| match &record.body {
            RecordBody::In {
                after,
                tag,
                last,
                bytes,
            } => Some((*after, tag.as_str(), *last, bytes.as_slice())),
            _ => None,
        })
        .collect();
    assert_eq!(echoes, writes);
    assert!(
        matches!(&records[0].body, RecordBody::In { bytes, .. } if bytes == b"x1\n"),
        "the echo comes as the write is taken, before the child could answer it"
    );
    let closed = records
        .iter()
        .position(|record| record.body == RecordBody::StdinClosed)
        .unwrap();
    let last_echo = records
        .iter()
        .rposition(|record| matches!(record.body, RecordBody::In { .. }))
        .unwrap();
    assert!(last_echo < closed, "StdinClosed after every queued write");
    assert!(closed < records.len() - 1, "and before the Exit");
    assert_eq!(stdout(records), "x1\nx2\nx3\n");
}

#[tokio::test]
async fn a_full_stdin_queue_is_refused() {
    let limits = Limits {
        stdin_queue: 256 << 10,
        ..Limits::default()
    };
    let engine = Engine::new(limits);
    let mut outlet = engine.open_outlet();
    let child = spawn(&engine, &["sleep"]);
    write(&engine, child, &vec![b'a'; 200 << 10]).unwrap();
    assert!(matches!(
        write(&engine, child, &vec![b'b'; 100 << 10]),
        Err(EngineError::StdinQueueFull)
    ));
    write(&engine, child, b"").unwrap();
    engine.close_stdin(child).unwrap();
    assert!(matches!(
        write(&engine, child, b"c"),
        Err(EngineError::StdinClosed)
    ));
    assert!(matches!(
        write(&engine, child + 100, b"c"),
        Err(EngineError::NoSuchChild)
    ));
    engine.kill(child).unwrap();

    let mut seen = Seen::new();
    until_exit(&mut outlet, &engine, &mut seen, child).await;
    let sizes: Vec<Option<usize>> = of(&seen, child)
        .iter()
        .map(|record| match &record.body {
            RecordBody::In { bytes, .. } => Some(bytes.len()),
            _ => None,
        })
        .collect();
    assert_eq!(sizes, [Some(200 << 10), Some(0), None, None]);
    assert_eq!(of(&seen, child)[2].body, RecordBody::StdinClosed);
}

#[tokio::test]
async fn kill_ends_a_tree_with_grandchildren() {
    let engine = Engine::new(Limits::default());
    let mut outlet = engine.open_outlet();
    let child = spawn(&engine, &["tree", "3", "sleep"]);
    let mut seen = Seen::new();
    pump(&mut outlet, &engine, &mut seen, false, |seen| {
        pids(&stdout(of(seen, child))).len() == 3
    })
    .await;
    let mut tree = pids(&stdout(of(&seen, child)));
    tree.push(info(&engine, child).unwrap().pid);
    let tree: Vec<Watch> = tree.into_iter().map(Watch::open).collect();
    assert!(tree.iter().all(Watch::alive));

    engine.kill(child).unwrap();
    until_exit(&mut outlet, &engine, &mut seen, child).await;
    for process in tree {
        assert!(process.ended().await, "process {} still runs", process.pid);
    }
    assert!(matches!(
        write(
            &engine, child, b"late
"
        ),
        Err(EngineError::StdinClosed)
    ));
}

#[tokio::test]
async fn the_exit_comes_after_the_last_output_with_the_stderr_tail() {
    let limits = Limits {
        stderr_tail: 4 << 10,
        ..Limits::default()
    };
    let engine = Engine::new(limits);
    let mut outlet = engine.open_outlet();
    let started = Instant::now();
    // The grandchild keeps stdout open after the child exits.
    let child = spawn(
        &engine,
        &["tree", "1", "flood", "3000", "stderr", "5000", "exit", "7"],
    );
    let mut seen = Seen::new();
    pump(&mut outlet, &engine, &mut seen, false, |seen| {
        pids(&stdout(of(seen, child))).len() == 1
    })
    .await;
    // The engine may have ended it by now.
    let grandchild = Watch::find(pids(&stdout(of(&seen, child)))[0]);
    until_exit(&mut outlet, &engine, &mut seen, child).await;
    assert!(started.elapsed() < Duration::from_secs(45));

    let records = of(&seen, child);
    assert_seqs_run_on(records, 1);
    let text = stdout(records);
    assert_eq!(lines(&text)[1..], numbered("line", 3000));
    let stderr: String = numbered("err", 5000)
        .iter()
        .map(|l| format!("{l}\n"))
        .collect();
    let RecordBody::Exit { code, stderr_tail } = &records.last().unwrap().body else {
        unreachable!()
    };
    assert_eq!(*code, Some(7));
    assert_eq!(stderr_tail, &stderr[stderr.len() - limits.stderr_tail..]);
    if let Some(grandchild) = grandchild {
        assert!(grandchild.ended().await, "the rest of the tree ends");
    }
}

/// A copy of the stderr of a child that said where it is with `errors-at`.
fn errors_of(pid: u32, said: &str) -> File {
    let at: usize = said
        .lines()
        .find_map(|line| line.strip_prefix("errors at "))
        .unwrap()
        .parse()
        .unwrap();
    let mut copy = std::ptr::null_mut();
    // SAFETY: plain calls; each handle is checked before it is owned, and `copy` is valid for the
    // call that fills it.
    unsafe {
        let raw = OpenProcess(PROCESS_DUP_HANDLE, 0, pid);
        assert!(!raw.is_null(), "process {pid} is not running");
        let process = OwnedHandle::from_raw_handle(raw);
        let copied = DuplicateHandle(
            process.as_raw_handle(),
            at as _,
            GetCurrentProcess(),
            &mut copy,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        );
        assert_ne!(copied, 0, "{}", std::io::Error::last_os_error());
        File::from(OwnedHandle::from_raw_handle(copy))
    }
}

#[tokio::test]
async fn all_errors_are_in_the_exit_though_a_process_outside_the_tree_holds_the_pipe() {
    let engine = Engine::new(Limits {
        settle: Duration::ZERO,
        ..Limits::default()
    });
    let mut outlet = engine.open_outlet();
    let args = ["errors-at", "echo", "stderr", "5000", "exit", "7"];
    let children: Vec<u64> = (0..10).map(|_| spawn(&engine, &args)).collect();
    let mut seen = Seen::new();
    pump(&mut outlet, &engine, &mut seen, false, |seen| {
        children
            .iter()
            .all(|&child| stdout(of(seen, child)).ends_with('\n'))
    })
    .await;
    // This process is the one outside the tree.
    let _held: Vec<File> = children
        .iter()
        .map(|&child| {
            let pid = info(&engine, child).unwrap().pid;
            errors_of(pid, &stdout(of(&seen, child)))
        })
        .collect();
    for &child in &children {
        engine.close_stdin(child).unwrap();
    }
    let all: String = numbered("err", 5000)
        .iter()
        .map(|line| format!("{line}\n"))
        .collect();
    for &child in &children {
        until_exit(&mut outlet, &engine, &mut seen, child).await;
        let RecordBody::Exit { code, stderr_tail } = &of(&seen, child).last().unwrap().body else {
            unreachable!()
        };
        assert_eq!(*code, Some(7));
        let (got, want) = (stderr_tail.len(), all.len());
        assert!(*stderr_tail == all, "{got} of {want} bytes");
    }
}

#[tokio::test]
async fn ten_children_at_once_leak_no_handles() {
    // The tree is ended only after `settle`, so an Exit within the wait means the pipe reached
    // end of file by itself.
    let engine = Engine::new(Limits {
        settle: Duration::from_secs(120),
        ..Limits::default()
    });
    let mut outlet = engine.open_outlet();
    let start = Arc::new(Barrier::new(10));
    let children: Vec<(u64, u32)> = std::thread::scope(|scope| {
        let spawns: Vec<_> = (0..10)
            .map(|_| {
                let start = start.clone();
                let engine = &engine;
                scope.spawn(move || {
                    start.wait();
                    engine.spawn(spec(Mode::Piped, &["echo"], b"")).unwrap()
                })
            })
            .collect();
        spawns.into_iter().map(|s| s.join().unwrap()).collect()
    });

    let (first, first_pid) = children[0];
    let first_process = Watch::open(first_pid);
    engine.close_stdin(first).unwrap();
    let mut seen = Seen::new();
    until_exit(&mut outlet, &engine, &mut seen, first).await;
    assert!(first_process.ended().await);

    for &(child, pid) in &children[1..] {
        assert!(Watch::open(pid).alive());
        assert!(info(&engine, child).unwrap().alive);
        write(
            &engine, child, b"ping
",
        )
        .unwrap();
    }
    pump(&mut outlet, &engine, &mut seen, true, |seen| {
        children[1..].iter().all(|&(child, _)| {
            stdout(of(seen, child))
                == "ping
"
        })
    })
    .await;
    // Whichever started first, no later sibling holds its pipe either.
    for &(child, _) in &children[1..] {
        engine.close_stdin(child).unwrap();
        until_exit(&mut outlet, &engine, &mut seen, child).await;
    }
}

/// Programs started the usual way, killed when dropped.
#[derive(Default)]
struct Others(Mutex<Vec<std::process::Child>>);

impl Others {
    fn count(&self) -> usize {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).len()
    }
}

impl Drop for Others {
    fn drop(&mut self) {
        let others = self.0.get_mut().unwrap_or_else(PoisonError::into_inner);
        for other in others {
            let _ = other.kill();
            let _ = other.wait();
        }
    }
}

/// Sets its flag when dropped, a panic's unwinding included.
struct SetOnDrop<'a>(&'a AtomicBool);

impl Drop for SetOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Starts 30 children with `start` while another thread keeps starting programs through
/// `start_alone`, which run until `others` is dropped.
fn start_while_others_start(
    engine: &Engine,
    others: &Others,
    start: impl Fn(&Engine) -> u64,
) -> Vec<u64> {
    let done = AtomicBool::new(false);
    let children = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) && others.count() < 200 {
                let mut sleeper =
                    std::process::Command::new(env!("CARGO_BIN_EXE_helper-test-child"));
                sleeper
                    .arg("sleep")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .creation_flags(CREATE_NO_WINDOW);
                let sleeper = start_alone(|| sleeper.spawn()).unwrap();
                others
                    .0
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(sleeper);
            }
        });
        let _done = SetOnDrop(&done);
        let mut children: Vec<u64> = (0..15).map(|_| start(engine)).collect();
        // Starts right after each other can keep the other thread from its first turn.
        let deadline = Instant::now() + WAIT;
        while others.count() < 2 && Instant::now() < deadline {
            feresa_testing::look_again_blocking();
        }
        children.extend((0..15).map(|_| start(engine)));
        children
    });
    assert!(others.count() > 1, "programs were started meanwhile");
    children
}

#[tokio::test]
async fn a_program_started_alone_meanwhile_holds_no_childs_pipe() {
    // As above: an Exit within the wait means the pipe reached end of file by itself.
    let engine = Engine::new(Limits {
        settle: Duration::from_secs(120),
        ..Limits::default()
    });
    let mut outlet = engine.open_outlet();
    let others = Others::default();
    let children = start_while_others_start(&engine, &others, |engine| spawn(engine, &["echo"]));
    let mut seen = Seen::new();
    for &child in &children {
        engine.close_stdin(child).unwrap();
        until_exit(&mut outlet, &engine, &mut seen, child).await;
    }
}

#[tokio::test]
async fn a_program_started_alone_meanwhile_holds_no_consoles_output() {
    // The Exit waits for the console's output to end, which it does not while another program
    // holds the console's end of it.
    let engine = Engine::new(Limits::default());
    let mut outlet = engine.open_outlet();
    let others = Others::default();
    let children = start_while_others_start(&engine, &others, |engine| {
        spawn_console(engine, &["exit", "0"], b"\x1b[1;1R")
    });
    let mut seen = Seen::new();
    for &child in &children {
        until_exit(&mut outlet, &engine, &mut seen, child).await;
    }
}

#[tokio::test]
async fn a_console_child_echoes_resizes_and_gets_its_initial_input() {
    let engine = Engine::new(Limits::default());
    let mut outlet = engine.open_outlet();
    // The console asks where the cursor is and waits; the answer comes as the initial input.
    let child = spawn_console(&engine, &["console"], b"\x1b[1;1Rfirst\r");
    let mut seen = Seen::new();
    let shows = |text: &'static str| move |seen: &Seen| screen(of(seen, child)).contains(text);
    pump(&mut outlet, &engine, &mut seen, true, shows("echo=first")).await;

    write(&engine, child, b"hello\r").unwrap();
    pump(&mut outlet, &engine, &mut seen, true, shows("echo=hello")).await;
    write(&engine, child, b"size\r").unwrap();
    pump(&mut outlet, &engine, &mut seen, true, shows("size=80x25")).await;
    assert_eq!(info(&engine, child).unwrap().console, Some([80, 25]));

    engine.resize(child, 100, 40).unwrap();
    write(&engine, child, b"size\r").unwrap();
    pump(&mut outlet, &engine, &mut seen, true, shows("size=100x40")).await;
    assert_eq!(info(&engine, child).unwrap().console, Some([100, 40]));

    engine.kill(child).unwrap();
    until_exit(&mut outlet, &engine, &mut seen, child).await;
}

#[tokio::test]
async fn a_console_closing_while_flooding_does_not_hang() {
    let engine = Engine::new(Limits::default());
    let mut outlet = engine.open_outlet();
    let child = spawn_console(&engine, &["flood", "100000000"], b"\x1b[1;1R");
    let mut seen = Seen::new();
    pump(&mut outlet, &engine, &mut seen, true, |seen| {
        stdout_bytes(of(seen, child)).len() > 200 << 10
    })
    .await;
    let asked = Instant::now();
    engine.kill(child).unwrap();
    assert!(
        asked.elapsed() < Duration::from_secs(10),
        "kill does not wait"
    );
    pump(&mut outlet, &engine, &mut seen, true, |seen| {
        exited(seen, child)
    })
    .await;
    assert!(asked.elapsed() < Duration::from_secs(45));
}

#[tokio::test]
async fn shutdown_ends_every_tree() {
    let engine = Engine::new(Limits::default());
    let mut outlet = engine.open_outlet();
    let sleeper = spawn(&engine, &["sleep"]);
    let tree = spawn(&engine, &["tree", "2", "sleep"]);
    let console = spawn_console(&engine, &["console"], b"\x1b[1;1R");
    let mut seen = Seen::new();
    pump(&mut outlet, &engine, &mut seen, true, |seen| {
        pids(&stdout(of(seen, tree))).len() == 2 && screen(of(seen, console)).contains("ready")
    })
    .await;
    let mut pids_ = pids(&stdout(of(&seen, tree)));
    for child in [sleeper, tree, console] {
        pids_.push(info(&engine, child).unwrap().pid);
    }
    let processes: Vec<Watch> = pids_.into_iter().map(Watch::open).collect();

    let asked = Instant::now();
    engine.shutdown(Duration::from_secs(5)).await;
    assert!(asked.elapsed() < Duration::from_secs(45));
    for child in [sleeper, tree, console] {
        assert!(info(&engine, child).is_none_or(|info| !info.alive));
    }
    for process in processes {
        assert!(process.ended().await, "process {} still runs", process.pid);
    }
    assert!(engine.spawn(spec(Mode::Piped, &["sleep"], b"")).is_err());
}
