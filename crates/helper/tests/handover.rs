//! One helper handing its running children to the next, as real processes under a core played
//! here. Every stream is numbered, so a lost, doubled or moved byte shows.

use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use feresa_helper_protocol::{
    FromHelper, Hello, HelperFile, MAGIC, Mode, PROTOCOL, Record, RecordBody, Slot, Spawn,
    ToHelper, Welcome, codes, read_frame_async, write_frame_async,
};
use feresa_testing::{TempDir, look_again, tempdir, until};
use tokio::io::AsyncWriteExt;
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use tokio::time::timeout;
use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};

const WAIT: Duration = Duration::from_secs(60);
const HELPER: &str = env!("CARGO_BIN_EXE_feresa-helper");
const CHILD: &str = env!("CARGO_BIN_EXE_helper-test-child");

struct Process(OwnedHandle);

impl Process {
    fn open(pid: u32) -> Process {
        // SAFETY: a plain call; the result is checked before it is owned.
        unsafe {
            let raw = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, pid);
            assert!(!raw.is_null(), "process {pid} is not running");
            Process(OwnedHandle::from_raw_handle(raw))
        }
    }

    fn alive(&self) -> bool {
        // SAFETY: the handle is open.
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }

    fn end(&self) {
        // SAFETY: the handle is open, of a program this test started.
        unsafe { TerminateProcess(self.0.as_raw_handle(), 1) };
    }
}

/// An install folder with a helper, and the data folder it serves.
struct Place {
    install: TempDir,
    data: TempDir,
    first: Child,
}

impl Place {
    async fn new(fault: &str) -> Place {
        let (install, data) = (tempdir().unwrap(), tempdir().unwrap());
        let exe = install.path().join("feresa-helper.exe");
        fs::copy(HELPER, &exe).unwrap();
        let first = feresa_helper::engine::start_alone(|| {
            Command::new(&exe)
                .arg("--data-dir")
                .arg(data.path())
                .arg("--trust")
                .arg(std::env::current_exe().unwrap())
                .env("FERESA_HELPER_FAULT", fault)
                .spawn()
                .unwrap()
        });
        until("the helper serves", || {
            HelperFile::read(data.path()).is_ok()
        })
        .await;
        Place {
            install,
            data,
            first,
        }
    }

    /// Puts another program where the next helper is started from.
    async fn install(&self, program: &str) {
        let exe = self.install.path().join("feresa-helper.exe");
        let old = exe.with_file_name("feresa-helper.old.exe");
        // Windows refuses while something else, such as a virus scanner, looks at the new program.
        until("the helper's program can be renamed", || {
            fs::rename(&exe, &old).is_ok()
        })
        .await;
        fs::copy(program, exe).unwrap();
    }

    fn log(&self) -> String {
        fs::read_to_string(self.data.path().join("logs").join("helper.log")).unwrap_or_default()
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = self.first.kill();
        if let Ok(file) = HelperFile::read(self.data.path())
            && file.pid != self.first.id()
        {
            // SAFETY: as in `Process::open`, where a helper already gone would fail the test.
            unsafe {
                let raw = OpenProcess(PROCESS_TERMINATE, 0, file.pid);
                if !raw.is_null() {
                    let helper = OwnedHandle::from_raw_handle(raw);
                    TerminateProcess(helper.as_raw_handle(), 1);
                }
            }
        }
    }
}

struct Stream {
    id: u64,
    pid: u32,
    console: bool,
    records: Vec<Record>,
}

/// The core, across every helper it is passed on to.
struct Core {
    data: PathBuf,
    pipe: NamedPipeClient,
    helper: u32,
    streams: Vec<Stream>,
}

/// As a core that waits for its turn: the connection, and the helper that was started for it.
async fn prepare(place: &Place) -> (NamedPipeClient, u32) {
    let data = place.data.path();
    let hello = ToHelper::Prepare(Hello {
        magic: MAGIC.to_string(),
        versions: PROTOCOL,
        token: HelperFile::read(data).unwrap().token,
        data_dir: data.to_string_lossy().into_owned(),
    });
    let mut pipe = ClientOptions::new().open(Slot::Main.pipe(data)).unwrap();
    write_frame_async(&mut pipe, &hello.to_frame())
        .await
        .unwrap();
    let answer = timeout(WAIT, read_frame_async(&mut pipe)).await.unwrap();
    let answer = FromHelper::from_frame(answer.unwrap()).unwrap();
    assert_eq!(answer, FromHelper::Prepared);
    let log = place.log();
    let (_, started) = log.rsplit_once("started the helper ").unwrap();
    (pipe, started.split(' ').next().unwrap().parse().unwrap())
}

async fn reach(data: &Path) -> (NamedPipeClient, Welcome) {
    let deadline = Instant::now() + WAIT;
    loop {
        assert!(Instant::now() < deadline, "no helper answers");
        look_again().await;
        let Ok(file) = HelperFile::read(data) else {
            continue;
        };
        let Ok(mut pipe) = ClientOptions::new().open(Slot::Main.pipe(data)) else {
            continue;
        };
        let hello = ToHelper::Hello(Hello {
            magic: MAGIC.to_string(),
            versions: PROTOCOL,
            token: file.token,
            data_dir: data.to_string_lossy().into_owned(),
        });
        if write_frame_async(&mut pipe, &hello.to_frame())
            .await
            .is_err()
        {
            continue;
        }
        match read_frame_async(&mut pipe)
            .await
            .map(FromHelper::from_frame)
        {
            Ok(Ok(FromHelper::Welcome(welcome))) => return (pipe, welcome),
            _ => continue,
        }
    }
}

impl Core {
    async fn new(place: &Place) -> Core {
        let data = place.data.path().to_path_buf();
        let (pipe, welcome) = reach(&data).await;
        Core {
            data,
            pipe,
            helper: welcome.pid,
            streams: Vec::new(),
        }
    }

    async fn send(&mut self, message: ToHelper) {
        write_frame_async(&mut self.pipe, &message.to_frame())
            .await
            .unwrap();
        self.pipe.flush().await.unwrap();
    }

    /// The next frame, with records put to their stream; None once the pipe is closed.
    async fn next(&mut self) -> Option<FromHelper> {
        let frame = timeout(WAIT, read_frame_async(&mut self.pipe))
            .await
            .expect("a frame in time")
            .ok()?;
        let message = FromHelper::from_frame(frame).unwrap();
        if let FromHelper::Record { child, record } = &message {
            let (child, seq) = (*child, record.seq);
            let stream = self.streams.iter_mut().find(|it| it.id == child);
            stream.unwrap().records.push(record.clone());
            for said in [
                ToHelper::Consumed { child, seq },
                ToHelper::Saved { child, seq },
            ] {
                let _ = write_frame_async(&mut self.pipe, &said.to_frame()).await;
            }
        }
        Some(message)
    }

    async fn spawn(&mut self, args: &[&str], console: bool) -> usize {
        let key = format!("child {}", self.streams.len());
        let spawn = Spawn {
            key,
            mode: match console {
                true => Mode::Console { cols: 80, rows: 25 },
                false => Mode::Piped,
            },
            exe: CHILD.to_string(),
            args: args.iter().map(|arg| arg.to_string()).collect(),
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
            env: std::env::vars().collect(),
            input: if console {
                b"\x1b[1;1R".to_vec()
            } else {
                Vec::new()
            },
            tag: "a tag".to_string(),
        };
        self.send(ToHelper::Spawn(spawn)).await;
        loop {
            match self.next().await.unwrap() {
                FromHelper::Spawned { child, pid, .. } => {
                    self.streams.push(Stream {
                        id: child,
                        pid,
                        console,
                        records: Vec::new(),
                    });
                    return self.streams.len() - 1;
                }
                FromHelper::Record { .. } => {}
                other => panic!("not spawned: {other:?}"),
            }
        }
    }

    async fn write(&mut self, stream: usize, bytes: &[u8]) {
        let child = self.streams[stream].id;
        self.send(ToHelper::Write {
            child,
            after: 0,
            tag: String::new(),
            last: true,
            bytes: bytes.to_vec(),
        })
        .await;
    }

    async fn records_until(&mut self, done: impl Fn(&[Stream]) -> bool) {
        while !done(&self.streams) {
            let next = self.next().await;
            assert!(
                matches!(next, Some(FromHelper::Record { .. })),
                "not a record: {next:?}"
            );
        }
    }

    /// `count` more records of every stream.
    async fn more(&mut self, count: usize) {
        let want: Vec<usize> = self
            .streams
            .iter()
            .map(|it| it.records.len() + count)
            .collect();
        self.records_until(|streams| {
            streams
                .iter()
                .zip(&want)
                .all(|(it, want)| it.records.len() >= *want || exit_of(it).is_some())
        })
        .await;
    }

    /// Connects to whichever helper there is now and goes on where each stream stopped.
    async fn again(&mut self) {
        let (pipe, welcome) = reach(&self.data).await;
        self.pipe = pipe;
        self.helper = welcome.pid;
        for i in 0..self.streams.len() {
            let stream = &self.streams[i];
            let from_seq = stream.records.last().map_or(0, |it| it.seq) + 1;
            if exit_of(stream).is_some() {
                continue;
            }
            let child = stream.id;
            assert!(welcome.children.iter().any(|it| it.child == child));
            self.send(ToHelper::Replay { child, from_seq }).await;
        }
    }

    /// What the helper said against it, if it did.
    async fn hand_over(&mut self) -> Option<String> {
        self.send(ToHelper::HandOver).await;
        let mut why = None;
        while let Some(message) = self.next().await {
            if let FromHelper::Error { code, message, .. } = message {
                assert_eq!(code, codes::NOT_HANDED_OVER);
                why = Some(message);
            }
        }
        self.again().await;
        why
    }

    /// Stops the numbered streams, waits for every exit and checks all that came.
    async fn check(mut self) -> Result<(), String> {
        for i in 0..self.streams.len() {
            self.write(i, b"stop\r\n").await;
        }
        self.records_until(|streams| streams.iter().all(|it| exit_of(it).is_some()))
            .await;
        self.streams.iter().try_for_each(numbers_run_on)
    }
}

fn exit_of(stream: &Stream) -> Option<Option<i32>> {
    match stream.records.last()?.body {
        RecordBody::Exit { code, .. } => Some(code),
        _ => None,
    }
}

fn output(stream: &Stream) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    for (i, record) in stream.records.iter().enumerate() {
        if record.seq != i as u64 + 1 {
            return Err(format!("record {} came as number {}", record.seq, i + 1));
        }
        if let RecordBody::Out { offset, bytes: out } = &record.body {
            if *offset != bytes.len() as u64 {
                return Err(format!("output at {offset} after {}", bytes.len()));
            }
            bytes.extend_from_slice(out);
        }
    }
    Ok(bytes)
}

/// `line 1` to `line n` in order, each once, then `last n`.
fn numbers_run_on(stream: &Stream) -> Result<(), String> {
    let text = String::from_utf8_lossy(&output(stream)?).into_owned();
    let mut expected = 1;
    for word in text.split("line ").skip(1) {
        let digits: String = word.chars().take_while(char::is_ascii_digit).collect();
        if digits != expected.to_string() {
            return Err(format!(
                "line {digits:?} where {expected} was due (console: {})",
                stream.console
            ));
        }
        expected += 1;
    }
    let last = format!("last {}", expected - 1);
    if text.contains(&last) {
        Ok(())
    } else {
        Err(format!("no {last:?} at the end"))
    }
}

/// The milliseconds in which nobody read, one for each hand-over in the log.
fn gaps(log: &str) -> Vec<f64> {
    log.lines()
        .filter_map(|line| line.split("nobody read for ").nth(1)?.split(' ').next())
        .map(|ms| ms.parse().unwrap())
        .collect()
}

#[tokio::test]
async fn many_hand_overs_in_a_row_lose_double_and_move_nothing() {
    let place = Place::new("").await;
    let mut core = Core::new(&place).await;
    core.spawn(&["stream", "20"], false).await;
    core.spawn(&["stream", "5"], true).await;
    for _ in 0..12 {
        let before = core.helper;
        core.more(3).await;
        assert_eq!(core.hand_over().await, None);
        assert_ne!(core.helper, before, "{}", place.log());
    }
    core.more(3).await;
    core.check().await.unwrap();
    let mut gaps = gaps(&place.log());
    assert_eq!(gaps.len(), 12);
    gaps.sort_by(f64::total_cmp);
    println!(
        "nobody read for {} ms (median), {} ms (worst)",
        gaps[6], gaps[11]
    );
}

#[tokio::test]
async fn a_helper_started_ahead_is_given_the_children() {
    let place = Place::new("").await;
    let mut core = Core::new(&place).await;
    core.spawn(&["stream", "20"], false).await;
    core.spawn(&["stream", "5"], true).await;
    for _ in 0..3 {
        let (_next, ahead) = prepare(&place).await;
        // On the same connection: the core that is there is not replaced by the one that waits.
        core.more(3).await;
        assert_eq!(core.hand_over().await, None);
        assert_eq!(core.helper, ahead, "{}", place.log());
    }
    core.more(3).await;
    core.check().await.unwrap();
}

#[tokio::test]
async fn a_helper_started_ahead_and_not_needed_ends() {
    let place = Place::new("").await;
    let mut core = Core::new(&place).await;
    let first = core.helper;
    core.spawn(&["stream", "20"], false).await;

    let (next, ahead) = prepare(&place).await;
    let ahead = Process::open(ahead);
    assert!(ahead.alive());
    drop(next);
    until("it ends with the core it was for", || !ahead.alive()).await;
    core.more(3).await;

    let (_next, dead) = prepare(&place).await;
    Process::open(dead).end();
    assert_eq!(core.hand_over().await, None);
    assert!(![first, dead].contains(&core.helper), "{}", place.log());
    core.more(3).await;
    core.check().await.unwrap();
}

#[tokio::test]
async fn output_lost_in_a_hand_over_is_noticed() {
    let place = Place::new("drop").await;
    let mut core = Core::new(&place).await;
    core.spawn(&["stream", "20"], false).await;
    core.more(3).await;
    assert_eq!(core.hand_over().await, None);
    core.more(3).await;
    let found = core.check().await.unwrap_err();
    assert!(found.contains("was due"), "{found}");
}

#[tokio::test]
async fn input_under_way_arrives_whole_and_once() {
    let place = Place::new("").await;
    let mut core = Core::new(&place).await;
    let slurp = core.spawn(&["slurp"], false).await;
    let bytes: Vec<u8> = (0..700_000u32).map(|i| (i % 251) as u8).collect();
    core.write(slurp, &bytes).await;
    for _ in 0..3 {
        assert_eq!(core.hand_over().await, None);
        core.write(slurp, b"and more").await;
    }
    let child = core.streams[slurp].id;
    core.send(ToHelper::CloseStdin { child }).await;
    core.records_until(|streams| exit_of(&streams[0]).is_some())
        .await;
    let sent = [&bytes[..], b"and more", b"and more", b"and more"].concat();
    let sum = sent.iter().fold(7u64, |sum, &byte| {
        sum.wrapping_mul(31).wrapping_add(byte.into())
    });
    let text = String::from_utf8(output(&core.streams[slurp]).unwrap()).unwrap();
    assert_eq!(text.trim(), format!("{} {sum}", sent.len()));
}

#[tokio::test]
async fn a_child_that_ends_meanwhile_keeps_its_last_words_and_exit_code() {
    let place = Place::new("").await;
    let mut core = Core::new(&place).await;
    let args = ["stream", "20", "stderr", "5000", "exit", "7"];
    let piped = core.spawn(&args, false).await;
    let console = core.spawn(&["stream", "5", "exit", "8"], true).await;
    core.more(3).await;
    core.write(piped, b"stop\r\n").await;
    core.write(console, b"stop\r\n").await;
    assert_eq!(core.hand_over().await, None);
    core.records_until(|streams| streams.iter().all(|it| exit_of(it).is_some()))
        .await;
    assert_eq!(exit_of(&core.streams[piped]), Some(Some(7)));
    assert_eq!(exit_of(&core.streams[console]), Some(Some(8)));
    let last = &core.streams[piped].records.last().unwrap().body;
    let RecordBody::Exit { stderr_tail, .. } = last else {
        unreachable!()
    };
    let errors: String = (1..=5000).map(|i| format!("err {i}\n")).collect();
    assert!(*stderr_tail == errors, "{} bytes", stderr_tail.len());
    core.streams
        .iter()
        .for_each(|it| numbers_run_on(it).unwrap());
}

#[tokio::test]
async fn a_new_helper_that_dies_before_it_reads_changes_nothing() {
    for (program, fault) in [(CHILD, ""), (HELPER, "die")] {
        let place = Place::new(fault).await;
        let mut core = Core::new(&place).await;
        let first = core.helper;
        core.spawn(&["stream", "20"], false).await;
        core.spawn(&["stream", "5"], true).await;
        core.more(3).await;
        place.install(program).await;
        let why = core.hand_over().await;
        assert!(why.is_some_and(|why| why.contains("ended")));
        assert_eq!(core.helper, first);
        core.more(3).await;
        core.check().await.unwrap();
    }
}

#[tokio::test]
async fn a_silent_child_whose_records_are_all_saved_goes_over_too() {
    let place = Place::new("").await;
    let mut core = Core::new(&place).await;
    let first = core.helper;
    let slurp = core.spawn(&["slurp"], false).await;
    core.write(slurp, b"one").await;
    core.more(1).await;
    assert_eq!(core.hand_over().await, None);
    assert_ne!(core.helper, first);
    core.write(slurp, b"two").await;
    let child = core.streams[slurp].id;
    core.send(ToHelper::CloseStdin { child }).await;
    core.records_until(|streams| exit_of(&streams[0]).is_some())
        .await;
    let seqs: Vec<u64> = core.streams[slurp]
        .records
        .iter()
        .map(|it| it.seq)
        .collect();
    assert_eq!(seqs, (1..=seqs.len() as u64).collect::<Vec<_>>());
    let text = String::from_utf8(output(&core.streams[slurp]).unwrap()).unwrap();
    assert!(text.starts_with("6 "), "{text}");
}

#[tokio::test]
async fn a_new_helper_that_cannot_say_where_it_is_leaves_the_children_to_the_old_one() {
    let place = Place::new("").await;
    let mut core = Core::new(&place).await;
    let first = core.helper;
    core.spawn(&["stream", "20"], false).await;
    core.more(3).await;
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(place.data.path().join("helper.json"))
        .unwrap();
    core.send(ToHelper::HandOver).await;
    while core.next().await.is_some() {}
    until("the new one gives up", || {
        place.log().contains("cannot be found by a core")
    })
    .await;
    drop(held);
    until("the old one is back", || {
        place.log().contains("going on with every child")
    })
    .await;
    core.again().await;
    assert_eq!(core.helper, first);
    core.more(3).await;
    core.check().await.unwrap();
}

#[tokio::test]
async fn the_old_helper_goes_on_when_the_new_one_dies() {
    let place = Place::new("").await;
    let mut core = Core::new(&place).await;
    let first = core.helper;
    core.spawn(&["stream", "20"], false).await;
    core.spawn(&["stream", "5"], true).await;
    for _ in 0..4 {
        core.more(3).await;
        assert_eq!(core.hand_over().await, None);
        assert_ne!(core.helper, first);
        // One started since is the old helper's too.
        core.spawn(&["stream", "20"], false).await;
        let before = Instant::now();
        while before.elapsed() < Duration::from_millis(400) {
            core.more(1).await;
        }
        let new = Process::open(core.helper);
        new.end();
        while core.next().await.is_some() {}
        core.again().await;
        assert_eq!(core.helper, first, "the old helper serves again");
    }
    core.more(3).await;
    core.check().await.unwrap();
}

#[tokio::test]
async fn children_end_with_the_last_helper_and_not_before() {
    let place = Place::new("").await;
    let mut core = Core::new(&place).await;
    let first = Process::open(core.helper);
    core.spawn(&["stream", "20"], false).await;
    core.spawn(&["stream", "5"], true).await;
    let children: Vec<Process> = core
        .streams
        .iter()
        .map(|it| Process::open(it.pid))
        .collect();
    core.hand_over().await;
    first.end();
    core.more(5).await;
    assert!(children.iter().all(Process::alive));
    Process::open(core.helper).end();
    until("the children end", || !children.iter().any(Process::alive)).await;
}

#[tokio::test]
async fn a_quit_right_after_a_hand_over_ends_both_helpers() {
    let place = Place::new("").await;
    let mut core = Core::new(&place).await;
    let first = Process::open(core.helper);
    core.spawn(&["stream", "20"], false).await;
    let child = Process::open(core.streams[0].pid);
    core.hand_over().await;
    let second = Process::open(core.helper);
    core.send(ToHelper::Shutdown).await;
    while core.next().await.is_some() {}
    until("everything ends", || {
        ![&first, &second, &child].into_iter().any(Process::alive)
    })
    .await;
    assert!(HelperFile::read(place.data.path()).is_err());
}
