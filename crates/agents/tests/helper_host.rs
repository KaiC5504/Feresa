//! `HelperHost` against a helper scripted here from protocol frames, and against the stand-in
//! helper program where the helper must be another process.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use feresa_agents::host::{
    Child, ChildInfo, ChildKey, HelperHost, HelperOptions, Mode, ProcessHost, Record, RecordBody,
    SpawnSpec, TakenOver, WriteError, connect_or_start, take_over, tape_path,
};
use feresa_helper_protocol::{
    FromHelper, HELPER_FILE, HelperFile, MAX_WRITE_CHUNK, PROTOCOL, TapeWriter, ToHelper, Welcome,
    codes, pipe_name, read_frame_async, read_tape, write_frame_async,
};
use tokio::io::AsyncWriteExt;
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};

const STAND_IN: &str = env!("CARGO_BIN_EXE_feresa-stand-in-helper");
const TOKEN: &str = "scripted-token";
const KEY: &str = "0193f000-0000-7000-8000-000000000001";
const TAG: &str = r#"{"kind":"chat","thread_id":"t1"}"#;
const WAIT: Duration = Duration::from_secs(60);
const HELPER_STOPPED: &str = "Feresa's helper stopped.";

/// One connection of a helper played by the test: what the host sends comes out of `from_host`,
/// and `send` puts frames on the pipe.
struct Scripted {
    from_host: mpsc::UnboundedReceiver<ToHelper>,
    to_host: Option<mpsc::UnboundedSender<FromHelper>>,
    task: JoinHandle<()>,
}

impl Scripted {
    /// Takes the pipe's first instance and names this process in `helper.json`.
    fn start(dir: &Path, children: Vec<ChildInfo>) -> Scripted {
        let name = pipe_name(dir);
        let server = ServerOptions::new()
            .first_pipe_instance(true)
            .create(&name)
            .unwrap();
        HelperFile {
            pid: std::process::id(),
            pipe: name,
            token: TOKEN.into(),
            build: "scripted".into(),
            protocol: PROTOCOL,
        }
        .write(dir)
        .unwrap();
        Scripted::serve(server, children)
    }

    fn serve(server: NamedPipeServer, children: Vec<ChildInfo>) -> Scripted {
        let (frames, from_host) = mpsc::unbounded_channel();
        let (to_host, mut messages) = mpsc::unbounded_channel::<FromHelper>();
        let task = tokio::spawn(async move {
            server.connect().await.unwrap();
            let (mut read, mut write) = tokio::io::split(server);
            let hello = read_frame_async(&mut read).await.unwrap();
            let ToHelper::Hello(hello) = ToHelper::from_frame(hello).unwrap() else {
                panic!("the host did not start with Hello");
            };
            assert_eq!(hello.token, TOKEN);
            assert_eq!(hello.versions, PROTOCOL);
            let welcome = FromHelper::Welcome(Welcome {
                version: PROTOCOL[1],
                helper_build: "scripted".into(),
                pid: std::process::id(),
                children,
            });
            write_frame_async(&mut write, &welcome.to_frame())
                .await
                .unwrap();
            write.flush().await.unwrap();
            let reader = tokio::spawn(async move {
                while let Ok(frame) = read_frame_async(&mut read).await {
                    if frames.send(ToHelper::from_frame(frame).unwrap()).is_err() {
                        break;
                    }
                }
            });
            while let Some(message) = messages.recv().await {
                let written = write_frame_async(&mut write, &message.to_frame()).await;
                if written.and(write.flush().await).is_err() {
                    break;
                }
            }
            reader.abort();
            let _ = reader.await;
        });
        Scripted {
            from_host,
            to_host: Some(to_host),
            task,
        }
    }

    fn send(&self, message: FromHelper) {
        self.to_host.as_ref().unwrap().send(message).unwrap();
    }

    fn record(&self, child: u64, record: Record) {
        self.send(FromHelper::Record { child, record });
    }

    /// The next frame from the host, Consumed included; `None` once the host closed the pipe.
    async fn next_any(&mut self) -> Option<ToHelper> {
        tokio::time::timeout(WAIT, self.from_host.recv())
            .await
            .expect("the host sent nothing in time")
    }

    async fn next(&mut self) -> Option<ToHelper> {
        loop {
            match self.next_any().await {
                Some(ToHelper::Consumed { .. }) => {}
                other => return other,
            }
        }
    }

    /// Closes this end of the pipe, as a helper that dies does.
    async fn drop_pipe(mut self) {
        self.to_host = None;
        self.task.await.unwrap();
    }
}

fn options(dir: &Path) -> HelperOptions {
    HelperOptions {
        data_dir: dir.to_path_buf(),
        // Missing on purpose: a scripted test must never start a helper of its own.
        helper_exe: dir.join("feresa-helper.exe"),
        dev: true,
        tapes: dir.join("tapes"),
        trust_this_process: true,
    }
}

fn spec(key: &str, tape: bool) -> SpawnSpec {
    SpawnSpec {
        key: ChildKey(key.into()),
        mode: Mode::Piped,
        exe: PathBuf::from(r"C:\agents\claude.exe"),
        args: vec!["--print".into()],
        cwd: PathBuf::from(r"C:\work"),
        env: vec![("PATH".into(), r"C:\Windows".into())],
        initial_input: Vec::new(),
        tag: TAG.into(),
        tape,
    }
}

async fn spawn(host: &HelperHost, helper: &mut Scripted, key: &str, child: u64) -> Child {
    let (spawned, ()) = tokio::join!(host.spawn(spec(key, true)), async {
        let Some(ToHelper::Spawn(spawn)) = helper.next().await else {
            panic!("the host did not send Spawn");
        };
        assert_eq!(spawn.key, key);
        helper.send(FromHelper::Spawned {
            key: spawn.key,
            child,
            pid: 4000 + child as u32,
        });
    });
    spawned.unwrap()
}

fn out(seq: u64, text: &str) -> Record {
    Record {
        seq,
        at_ms: 1_000 + seq as i64,
        body: RecordBody::Out {
            offset: seq * 100,
            bytes: text.as_bytes().to_vec(),
        },
    }
}

fn exit(seq: u64, code: Option<i32>) -> Record {
    Record {
        seq,
        at_ms: 1_000 + seq as i64,
        body: RecordBody::Exit {
            code,
            stderr_tail: String::new(),
        },
    }
}

async fn take(child: &mut Child) -> Option<Record> {
    tokio::time::timeout(WAIT, child.records.recv())
        .await
        .expect("no record in time")
}

#[tokio::test]
async fn a_record_reaches_the_tape_before_the_child() {
    let dir = tempfile::tempdir().unwrap();
    let mut helper = Scripted::start(dir.path(), Vec::new());
    let host = connect_or_start(options(dir.path())).await.unwrap();
    let mut child = spawn(&host, &mut helper, KEY, 1).await;
    let tape = tape_path(&dir.path().join("tapes"), &ChildKey(KEY.into()));
    assert_eq!(tape, dir.path().join("tapes").join(format!("{KEY}.tape")));

    for seq in 1..=3 {
        let record = out(seq, &format!("line {seq}\n"));
        helper.record(1, record.clone());
        assert_eq!(take(&mut child).await, Some(record));
        let on_tape = read_tape(&tape).unwrap();
        assert_eq!((on_tape.key.as_str(), on_tape.tag.as_str()), (KEY, TAG));
        assert_eq!(on_tape.records.len() as u64, seq);
        assert_eq!(on_tape.records.last().unwrap().seq, seq);
    }
}

#[tokio::test]
async fn consumed_is_sent_as_records_are_taken() {
    let dir = tempfile::tempdir().unwrap();
    let mut helper = Scripted::start(dir.path(), Vec::new());
    let host = connect_or_start(options(dir.path())).await.unwrap();
    let mut child = spawn(&host, &mut helper, KEY, 1).await;
    for seq in 1..=10 {
        helper.record(1, out(seq, "x"));
    }
    feresa_testing::pause(
        Duration::from_millis(300),
        "nothing may be told in this time",
    )
    .await;
    assert!(
        helper.from_host.try_recv().is_err(),
        "nothing was taken, so nothing is Consumed"
    );

    for _ in 0..4 {
        take(&mut child).await.unwrap();
    }
    assert_eq!(consumed_up_to(&mut helper, 4).await, 4);
    feresa_testing::pause(
        Duration::from_millis(200),
        "nothing may be told in this time",
    )
    .await;
    assert!(helper.from_host.try_recv().is_err());

    for _ in 0..6 {
        take(&mut child).await.unwrap();
    }
    assert_eq!(consumed_up_to(&mut helper, 10).await, 10);
}

/// Reads Consumed frames until one reaches `seq`; fails on any past it.
async fn consumed_up_to(helper: &mut Scripted, seq: u64) -> u64 {
    loop {
        match helper.next_any().await {
            Some(ToHelper::Consumed { child: 1, seq: got }) if got <= seq => {
                if got == seq {
                    return got;
                }
            }
            other => panic!("expected Consumed up to {seq}, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn a_large_write_goes_in_chunks_with_last_on_the_final_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut helper = Scripted::start(dir.path(), Vec::new());
    let host = connect_or_start(options(dir.path())).await.unwrap();
    let child = spawn(&host, &mut helper, KEY, 1).await;
    let bytes: Vec<u8> = (0..MAX_WRITE_CHUNK * 2 + 1_000)
        .map(|i| (i % 251) as u8)
        .collect();
    child.control.write(77, r#"{"n":1}"#, &bytes).unwrap();

    let mut joined = Vec::new();
    let mut shape = Vec::new();
    for _ in 0..3 {
        let Some(ToHelper::Write {
            child,
            after,
            tag,
            last,
            bytes,
        }) = helper.next().await
        else {
            panic!("expected a Write");
        };
        assert_eq!((child, after, tag.as_str()), (1, 77, r#"{"n":1}"#));
        shape.push((bytes.len(), last));
        joined.extend_from_slice(&bytes);
    }
    assert_eq!(
        shape,
        [
            (MAX_WRITE_CHUNK, false),
            (MAX_WRITE_CHUNK, false),
            (1_000, true)
        ]
    );
    assert_eq!(joined, bytes);
}

#[tokio::test]
async fn spawn_failed_not_found_is_an_io_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let mut helper = Scripted::start(dir.path(), Vec::new());
    let host = connect_or_start(options(dir.path())).await.unwrap();
    let (spawned, ()) = tokio::join!(host.spawn(spec(KEY, true)), async {
        let Some(ToHelper::Spawn(spawn)) = helper.next().await else {
            panic!("the host did not send Spawn");
        };
        helper.send(FromHelper::SpawnFailed {
            key: spawn.key,
            message: "The system cannot find the file specified.".into(),
            not_found: true,
        });
    });
    let Err(err) = spawned else {
        panic!("the spawn should have failed");
    };
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
    assert!(!tape_path(&dir.path().join("tapes"), &ChildKey(KEY.into())).exists());
}

#[tokio::test]
async fn detach_goes_after_every_queued_write() {
    let dir = tempfile::tempdir().unwrap();
    let mut helper = Scripted::start(dir.path(), Vec::new());
    let host = connect_or_start(options(dir.path())).await.unwrap();
    let child = spawn(&host, &mut helper, KEY, 1).await;
    let big = vec![b'b'; MAX_WRITE_CHUNK + 10];
    child.control.write(1, "first", b"one\n").unwrap();
    child.control.write(2, "second", &big).unwrap();
    child.control.write(3, "third", b"three\n").unwrap();

    let ((), seen) = tokio::join!(host.detach(), async {
        let mut seen = Vec::new();
        while let Some(frame) = helper.next().await {
            seen.push(match frame {
                ToHelper::Write { tag, last, .. } => format!("{tag} {last}"),
                ToHelper::Detach => "detach".into(),
                other => panic!("unexpected {other:?}"),
            });
        }
        seen
    });
    assert_eq!(
        seen,
        [
            "first true",
            "second false",
            "second true",
            "third true",
            "detach"
        ]
    );
    assert_eq!(child.control.write(4, "late", b"x"), Err(WriteError::Gone));
}

#[tokio::test]
async fn a_lost_pipe_ends_every_child_with_an_exit() {
    let dir = tempfile::tempdir().unwrap();
    let mut helper = Scripted::start(dir.path(), Vec::new());
    let host = connect_or_start(options(dir.path())).await.unwrap();
    let mut first = spawn(&host, &mut helper, KEY, 1).await;
    let mut second = spawn(
        &host,
        &mut helper,
        "0193f000-0000-7000-8000-000000000002",
        2,
    )
    .await;
    helper.record(1, out(1, "before\n"));
    assert_eq!(take(&mut first).await, Some(out(1, "before\n")));
    helper.drop_pipe().await;

    for (child, seq) in [(&mut first, 2), (&mut second, 1)] {
        let Some(Record {
            seq: got,
            body: RecordBody::Exit { code, stderr_tail },
            ..
        }) = take(child).await
        else {
            panic!("expected an Exit");
        };
        assert_eq!(
            (got, code, stderr_tail.as_str()),
            (seq, None, HELPER_STOPPED)
        );
        assert_eq!(take(child).await, None);
        assert_eq!(child.control.write(9, "late", b"x"), Err(WriteError::Gone));
    }
}

#[tokio::test]
async fn the_next_spawn_after_a_lost_pipe_connects_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut helper = Scripted::start(dir.path(), Vec::new());
    let host = connect_or_start(options(dir.path())).await.unwrap();
    let mut first = spawn(&host, &mut helper, KEY, 1).await;
    helper.drop_pipe().await;
    assert!(matches!(
        take(&mut first).await.map(|record| record.body),
        Some(RecordBody::Exit { code: None, .. })
    ));

    let mut again = Scripted::start(dir.path(), Vec::new());
    let mut second = spawn(&host, &mut again, "0193f000-0000-7000-8000-000000000002", 1).await;
    again.record(1, out(1, "hello\n"));
    assert_eq!(take(&mut second).await, Some(out(1, "hello\n")));
}

#[tokio::test]
async fn saved_past_the_exit_deletes_the_tape() {
    let dir = tempfile::tempdir().unwrap();
    let mut helper = Scripted::start(dir.path(), Vec::new());
    let host = connect_or_start(options(dir.path())).await.unwrap();
    let mut child = spawn(&host, &mut helper, KEY, 1).await;
    let tape = tape_path(&dir.path().join("tapes"), &ChildKey(KEY.into()));
    helper.record(1, out(1, "last words\n"));
    helper.record(1, exit(2, Some(0)));
    assert_eq!(take(&mut child).await, Some(out(1, "last words\n")));
    assert_eq!(take(&mut child).await, Some(exit(2, Some(0))));
    assert_eq!(take(&mut child).await, None);

    child.control.saved(1);
    assert_eq!(
        helper.next().await,
        Some(ToHelper::Saved { child: 1, seq: 1 })
    );
    assert!(tape.exists());
    child.control.saved(2);
    assert_eq!(
        helper.next().await,
        Some(ToHelper::Saved { child: 1, seq: 2 })
    );
    assert!(!tape.exists());
}

#[tokio::test]
async fn a_full_stdin_queue_fails_the_next_write() {
    let dir = tempfile::tempdir().unwrap();
    let mut helper = Scripted::start(dir.path(), Vec::new());
    let host = connect_or_start(options(dir.path())).await.unwrap();
    let child = spawn(&host, &mut helper, KEY, 1).await;
    child.control.write(0, "n", b"hi\n").unwrap();
    assert!(matches!(helper.next().await, Some(ToHelper::Write { .. })));
    helper.send(FromHelper::Error {
        child: Some(1),
        code: codes::STDIN_QUEUE_FULL.into(),
        message: "the stdin queue is full".into(),
    });
    let deadline = Instant::now() + WAIT;
    while child.control.write(0, "n", b"more\n") != Err(WriteError::QueueFull) {
        assert!(Instant::now() < deadline, "the write never failed");
        feresa_testing::look_again().await;
    }
}

#[tokio::test]
async fn attach_replays_from_the_seq_asked_and_carries_on_the_tape() {
    let dir = tempfile::tempdir().unwrap();
    let tapes = dir.path().join("tapes");
    std::fs::create_dir_all(&tapes).unwrap();
    let key = ChildKey(KEY.into());
    let mut writer = TapeWriter::create(&tape_path(&tapes, &key), KEY, TAG).unwrap();
    writer.append(&out(1, "one\n")).unwrap();
    writer.append(&out(2, "two\n")).unwrap();
    drop(writer);
    let info = ChildInfo {
        key: KEY.into(),
        child: 7,
        pid: 4007,
        tag: TAG.into(),
        alive: true,
        first_kept: 2,
        last_seq: 4,
        console: None,
    };
    let mut helper = Scripted::start(dir.path(), vec![info.clone()]);
    let host = connect_or_start(options(dir.path())).await.unwrap();
    assert_eq!(host.children(), vec![info]);

    let mut child = host.attach(&key, 3).await.unwrap();
    assert_eq!(child.pid, 4007);
    assert_eq!(
        helper.next().await,
        Some(ToHelper::Replay {
            child: 7,
            from_seq: 3
        })
    );
    // A record the tape already holds is not delivered or written twice.
    helper.record(7, out(2, "two\n"));
    helper.record(7, out(3, "three\n"));
    helper.record(7, out(4, "four\n"));
    assert_eq!(take(&mut child).await, Some(out(3, "three\n")));
    assert_eq!(take(&mut child).await, Some(out(4, "four\n")));
    let seqs: Vec<u64> = read_tape(&tape_path(&tapes, &key))
        .unwrap()
        .records
        .iter()
        .map(|record| record.seq)
        .collect();
    assert_eq!(seqs, [1, 2, 3, 4]);
}

#[tokio::test]
async fn attach_reaches_the_helper_again_after_a_lost_pipe() {
    let dir = tempfile::tempdir().unwrap();
    let info = |key: &str, child: u64| ChildInfo {
        key: key.into(),
        child,
        pid: 4000 + child as u32,
        tag: TAG.into(),
        alive: true,
        first_kept: 1,
        last_seq: 6,
        console: None,
    };
    let left = "0193f000-0000-7000-8000-000000000002";
    let children = vec![info(KEY, 1), info(left, 2)];
    let mut helper = Scripted::start(dir.path(), children.clone());
    let host = connect_or_start(options(dir.path())).await.unwrap();
    let mut taken = host.attach(&ChildKey(KEY.into()), 7).await.unwrap();
    assert!(matches!(helper.next().await, Some(ToHelper::Replay { .. })));
    helper.drop_pipe().await;
    assert!(matches!(
        take(&mut taken).await.map(|record| record.body),
        Some(RecordBody::Exit { code: None, .. })
    ));

    let mut again = Scripted::start(dir.path(), children);
    let mut child = host.attach(&ChildKey(left.into()), 7).await.unwrap();
    assert_eq!(again.next().await, Some(ToHelper::Kill { child: 1 }));
    assert_eq!(
        again.next().await,
        Some(ToHelper::Replay {
            child: 2,
            from_seq: 7
        })
    );
    again.record(2, out(7, "hello\n"));
    assert_eq!(take(&mut child).await, Some(out(7, "hello\n")));

    // Being ended is not gone: it may still run.
    let ending = host.attach(&ChildKey(KEY.into()), 7).await;
    assert_eq!(
        ending.err().map(|err| err.kind()),
        Some(io::ErrorKind::AlreadyExists)
    );
}

/// `NotFound` would say that the child is gone.
#[tokio::test]
async fn attach_with_no_helper_to_reach_or_start_does_not_say_the_child_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    let mut helper = Scripted::start(dir.path(), Vec::new());
    let host = connect_or_start(options(dir.path())).await.unwrap();
    let mut child = spawn(&host, &mut helper, KEY, 1).await;
    helper.drop_pipe().await;
    take(&mut child).await;
    let err = host.attach(&ChildKey(KEY.into()), 1).await.err().unwrap();
    assert_ne!(err.kind(), io::ErrorKind::NotFound, "{err}");
}

/// A program the test started itself; ended and reaped on drop, so a failing test leaves none
/// running.
struct Started(std::process::Child);

impl Started {
    fn new(command: &mut Command) -> Started {
        Started(feresa_agents::spawn_alone_std(command).unwrap())
    }

    fn id(&self) -> u32 {
        self.0.id()
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A process the test caused to start, held by handle so its pid cannot be reused meanwhile.
struct Process(OwnedHandle);

impl Process {
    fn open(pid: u32) -> Process {
        // SAFETY: plain call; the result is checked for null before it is owned.
        let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, pid) };
        assert!(!raw.is_null(), "process {pid} is not running");
        // SAFETY: a fresh handle that nothing else owns.
        Process(unsafe { OwnedHandle::from_raw_handle(raw) })
    }

    fn exited_within(&self, wait: Duration) -> bool {
        // SAFETY: the handle is open for as long as `self` lives.
        let waited =
            unsafe { WaitForSingleObject(self.0.as_raw_handle(), wait.as_millis() as u32) };
        waited == WAIT_OBJECT_0
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if !self.exited_within(Duration::ZERO) {
            // SAFETY: the handle is open and carries PROCESS_TERMINATE.
            unsafe { TerminateProcess(self.0.as_raw_handle(), 1) };
        }
    }
}

async fn helper_file_of(dir: &Path, pid: u32) -> HelperFile {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Ok(file) = HelperFile::read(dir)
            && file.pid == pid
        {
            return file;
        }
        assert!(Instant::now() < deadline, "no helper.json for {pid}");
        feresa_testing::look_again().await;
    }
}

#[tokio::test]
async fn an_idle_helper_of_another_build_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let old = Started::new(
        Command::new(STAND_IN)
            .arg("--data-dir")
            .arg(dir.path())
            .args(["--build", "0000000000000000"]),
    );
    let old_process = Process::open(old.id());
    helper_file_of(dir.path(), old.id()).await;

    let host = connect_or_start(HelperOptions {
        helper_exe: PathBuf::from(STAND_IN),
        trust_this_process: false,
        ..options(dir.path())
    })
    .await
    .unwrap();
    let new_pid = host.helper_pid();
    let new_process = Process::open(new_pid);
    assert_ne!(new_pid, old.id());
    assert!(
        old_process.exited_within(WAIT),
        "the old helper was not shut down"
    );
    assert_eq!(HelperFile::read(dir.path()).unwrap().pid, new_pid);
    assert!(host.children().is_empty());

    host.shutdown().await;
    assert!(new_process.exited_within(WAIT));
}

#[tokio::test]
async fn a_stranger_holding_the_pipe_hears_nothing_and_a_helper_is_started() {
    let dir = tempfile::tempdir().unwrap();
    let squatter = Started::new(
        Command::new(STAND_IN)
            .arg("--data-dir")
            .arg(dir.path())
            .arg("--squat"),
    );
    let deadline = Instant::now() + WAIT;
    while !dir.path().join("squat.ready").exists() {
        assert!(Instant::now() < deadline, "the stranger never listened");
        feresa_testing::look_again().await;
    }
    // A helper.json left by a helper that is gone, naming a process that is not the stranger.
    HelperFile {
        pid: std::process::id(),
        pipe: pipe_name(dir.path()),
        token: TOKEN.into(),
        build: "scripted".into(),
        protocol: PROTOCOL,
    }
    .write(dir.path())
    .unwrap();

    let host = connect_or_start(HelperOptions {
        helper_exe: PathBuf::from(STAND_IN),
        trust_this_process: false,
        ..options(dir.path())
    })
    .await
    .unwrap();
    let started = Process::open(host.helper_pid());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("squat.txt")).unwrap(),
        "0",
        "the host sent the stranger something"
    );
    assert_ne!(host.helper_pid(), squatter.id());
    assert_eq!(HelperFile::read(dir.path()).unwrap().pid, host.helper_pid());

    host.shutdown().await;
    assert!(started.exited_within(WAIT));
}

#[tokio::test]
async fn children_lost_with_the_pipe_are_ended_when_the_helper_is_reached_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut helper = Scripted::start(dir.path(), Vec::new());
    let host = connect_or_start(options(dir.path())).await.unwrap();
    let mut first = spawn(&host, &mut helper, KEY, 1).await;
    let starting = "0193f000-0000-7000-8000-000000000003";
    let (unanswered, ()) = tokio::join!(host.spawn(spec(starting, true)), async move {
        assert!(matches!(helper.next().await, Some(ToHelper::Spawn(_))));
        helper.drop_pipe().await;
    });
    assert_eq!(
        unanswered.err().map(|err| err.kind()),
        Some(io::ErrorKind::BrokenPipe)
    );
    assert!(matches!(
        take(&mut first).await.map(|record| record.body),
        Some(RecordBody::Exit { code: None, .. })
    ));

    // The helper lived on: the core already ended both children, so they must not run on.
    let info = |key: &str, child: u64| ChildInfo {
        key: key.into(),
        child,
        pid: 4000 + child as u32,
        tag: TAG.into(),
        alive: true,
        first_kept: 1,
        last_seq: 0,
        console: None,
    };
    let other = "0193f000-0000-7000-8000-000000000009";
    let mut again = Scripted::start(
        dir.path(),
        vec![info(KEY, 1), info(starting, 2), info(other, 5)],
    );
    let next = "0193f000-0000-7000-8000-000000000004";
    let (spawned, ()) = tokio::join!(host.spawn(spec(next, true)), async {
        assert_eq!(again.next().await, Some(ToHelper::Kill { child: 1 }));
        assert_eq!(again.next().await, Some(ToHelper::Kill { child: 2 }));
        let Some(ToHelper::Spawn(spawn)) = again.next().await else {
            panic!("the host did not send Spawn");
        };
        again.send(FromHelper::Spawned {
            key: spawn.key,
            child: 6,
            pid: 4006,
        });
    });
    spawned.unwrap().control.close_stdin();
    assert_eq!(again.next().await, Some(ToHelper::CloseStdin { child: 6 }));
}

#[tokio::test]
async fn a_spawn_given_up_before_its_answer_is_killed_and_leaves_no_tape() {
    let dir = tempfile::tempdir().unwrap();
    let mut helper = Scripted::start(dir.path(), Vec::new());
    let host = connect_or_start(options(dir.path())).await.unwrap();
    let tape = tape_path(&dir.path().join("tapes"), &ChildKey(KEY.into()));
    {
        let spawning = host.spawn(spec(KEY, true));
        tokio::pin!(spawning);
        tokio::select! {
            _ = &mut spawning => panic!("the spawn finished with no answer"),
            frame = helper.next() => assert!(matches!(frame, Some(ToHelper::Spawn(_)))),
        }
        assert!(tape.exists());
    }
    helper.send(FromHelper::Spawned {
        key: KEY.into(),
        child: 1,
        pid: 4001,
    });
    assert_eq!(helper.next().await, Some(ToHelper::Kill { child: 1 }));
    assert!(!tape.exists());
}

#[tokio::test]
async fn children_lost_with_the_pipe_are_waited_for_until_they_have_really_exited() {
    let dir = tempfile::tempdir().unwrap();
    let mut helper = Scripted::start(dir.path(), Vec::new());
    let host = connect_or_start(options(dir.path())).await.unwrap();
    host.lost_children_ended().await.unwrap();
    let mut first = spawn(&host, &mut helper, KEY, 1).await;
    helper.drop_pipe().await;
    assert!(matches!(
        take(&mut first).await.map(|record| record.body),
        Some(RecordBody::Exit { code: None, .. })
    ));

    let info = ChildInfo {
        key: KEY.into(),
        child: 1,
        pid: 4001,
        tag: TAG.into(),
        alive: true,
        first_kept: 1,
        last_seq: 6,
        console: None,
    };
    let exit = |seq| Record {
        seq,
        at_ms: 1,
        body: RecordBody::Exit {
            code: Some(1),
            stderr_tail: String::new(),
        },
    };
    // Lost once more before the exit came, which then still has to be waited for.
    let mut again = Scripted::start(dir.path(), vec![info.clone()]);
    let ending = tokio::spawn({
        let host = host.clone();
        async move { host.lost_children_ended().await }
    });
    assert_eq!(again.next().await, Some(ToHelper::Kill { child: 1 }));
    let replay = ToHelper::Replay {
        child: 1,
        from_seq: 7,
    };
    assert_eq!(again.next().await, Some(replay.clone()));
    let mut third = {
        again.drop_pipe().await;
        Scripted::start(dir.path(), vec![info])
    };
    assert_eq!(third.next().await, Some(ToHelper::Kill { child: 1 }));
    assert_eq!(third.next().await, Some(replay));
    feresa_testing::pause(
        Duration::from_millis(100),
        "the child may not end in this time",
    )
    .await;
    assert!(!ending.is_finished(), "the child runs on");
    third.record(1, exit(7));
    ending.await.unwrap().unwrap();
}

/// A running helper with one child, whose core has left it for the next one.
struct LeftBehind {
    install: tempfile::TempDir,
    data: tempfile::TempDir,
    helper: Started,
    child: Process,
}

impl LeftBehind {
    async fn new() -> LeftBehind {
        let install = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let exe = install.path().join("feresa-helper.exe");
        std::fs::copy(STAND_IN, &exe).unwrap();
        let helper = Started::new(
            Command::new(&exe)
                .arg("--data-dir")
                .arg(data.path())
                .arg("--serve")
                .arg(std::env::current_exe().unwrap()),
        );
        helper_file_of(data.path(), helper.id()).await;
        let opts = LeftBehind::options(&install, &data);
        let host = connect_or_start(opts).await.unwrap();
        let child = host
            .spawn(SpawnSpec {
                exe: PathBuf::from(STAND_IN),
                args: ["--wait", "--data-dir", "."].map(Into::into).into(),
                cwd: data.path().to_path_buf(),
                env: std::env::vars_os().collect(),
                ..spec(KEY, false)
            })
            .await
            .unwrap();
        let child = Process::open(child.pid);
        host.detach().await;
        LeftBehind {
            install,
            data,
            helper,
            child,
        }
    }

    fn options(install: &tempfile::TempDir, data: &tempfile::TempDir) -> HelperOptions {
        HelperOptions {
            helper_exe: install.path().join("feresa-helper.exe"),
            trust_this_process: false,
            ..options(data.path())
        }
    }

    async fn rename(&self, from: &str, to: &str) {
        let dir = self.install.path();
        // Windows refuses while something else, such as a virus scanner, looks at the new program.
        feresa_testing::until("the helper's program can be renamed", || {
            std::fs::rename(dir.join(from), dir.join(to)).is_ok()
        })
        .await;
    }

    /// Another build of the helper: the same program with a byte more.
    fn install_new_helper(&self) {
        let mut program = std::fs::read(STAND_IN).unwrap();
        program.push(0);
        std::fs::write(self.install.path().join("feresa-helper.exe"), program).unwrap();
    }

    async fn next_core(&self) -> io::Result<TakenOver> {
        take_over(LeftBehind::options(&self.install, &self.data)).await
    }
}

#[tokio::test]
async fn a_helper_two_updates_old_keeps_its_children_for_the_next_core() {
    let left = LeftBehind::new().await;
    left.rename("feresa-helper.exe", "feresa-helper.old.exe")
        .await;
    left.rename(
        "feresa-helper.old.exe",
        "feresa-helper.old.exe.4242-1.failed",
    )
    .await;
    left.install_new_helper();

    let taken = left.next_core().await.unwrap();
    assert!(!taken.ended_one);
    let host = taken.host.unwrap();
    assert_eq!(host.helper_pid(), left.helper.id());
    let children = host.children();
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].key, KEY);
    assert!(children[0].alive);
    assert!(!left.child.exited_within(Duration::ZERO));
    host.shutdown().await;
    assert!(left.child.exited_within(WAIT));
}

#[tokio::test]
async fn a_live_helper_out_of_reach_is_ended_with_its_children() {
    let left = LeftBehind::new().await;
    left.rename("feresa-helper.exe", "feresa-helper-unknown.exe")
        .await;
    left.install_new_helper();
    is_ended_for_a_new_one(left).await;
}

#[tokio::test]
async fn a_live_helper_whose_file_is_gone_is_ended_with_its_children() {
    let left = LeftBehind::new().await;
    HelperFile::remove(left.data.path()).unwrap();
    is_ended_for_a_new_one(left).await;
}

#[tokio::test]
async fn a_live_helper_whose_file_is_damaged_is_ended_with_its_children() {
    let left = LeftBehind::new().await;
    std::fs::write(left.data.path().join(HELPER_FILE), "{ \"pid\": 12").unwrap();
    is_ended_for_a_new_one(left).await;
}

async fn is_ended_for_a_new_one(left: LeftBehind) {
    let taken = left.next_core().await.unwrap();
    assert!(taken.ended_one);
    let host = taken.host.unwrap();
    let new_helper = Process::open(host.helper_pid());
    assert_ne!(host.helper_pid(), left.helper.id());
    assert!(host.children().is_empty());
    assert!(
        left.child.exited_within(WAIT),
        "the old helper's agent runs on beside the new core"
    );
    host.shutdown().await;
    assert!(new_helper.exited_within(WAIT));
}

/// The helper that was running, and the one the next core has after the first left `mute`
/// connections without an answer.
async fn take_over_a_mute_helper(mute: &str) -> (u32, u32) {
    let dir = tempfile::tempdir().unwrap();
    let old = Started::new(
        Command::new(STAND_IN)
            .arg("--data-dir")
            .arg(dir.path())
            .args(["--mute", mute]),
    );
    helper_file_of(dir.path(), old.id()).await;
    let host = take_over(HelperOptions {
        helper_exe: PathBuf::from(STAND_IN),
        trust_this_process: false,
        ..options(dir.path())
    })
    .await
    .unwrap()
    .host
    .unwrap();
    let pids = (old.id(), host.helper_pid());
    let running = Process::open(pids.1);
    host.shutdown().await;
    assert!(running.exited_within(WAIT));
    pids
}

#[tokio::test]
async fn a_helper_that_answers_late_is_kept() {
    let (old, now) = take_over_a_mute_helper("1").await;
    assert_eq!(now, old);
}

#[tokio::test]
async fn a_helper_that_writes_its_file_late_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let old = Started::new(
        Command::new(STAND_IN)
            .arg("--data-dir")
            .arg(dir.path())
            .args(["--mute", "0", "--late", "7000"]),
    );
    // So that the host finds it running rather than starting one of its own first.
    let lock = dir.path().join(feresa_helper_protocol::HELPER_LOCK);
    let deadline = Instant::now() + WAIT;
    while !lock.exists() {
        assert!(Instant::now() < deadline, "the stand-in did not start");
        feresa_testing::look_again().await;
    }
    let taken = take_over(HelperOptions {
        helper_exe: PathBuf::from(STAND_IN),
        trust_this_process: false,
        ..options(dir.path())
    })
    .await
    .unwrap();
    assert!(!taken.ended_one);
    let host = taken.host.unwrap();
    assert_eq!(host.helper_pid(), old.id());
    host.shutdown().await;
}

#[tokio::test]
async fn a_helper_that_never_answers_is_replaced() {
    let (old, now) = take_over_a_mute_helper("9").await;
    assert_ne!(now, old);
}
