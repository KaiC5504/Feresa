//! The helper's pipe server, against a test core built from protocol frames: in-process with
//! `Trust::ThisProcess`, and as the real `feresa-helper.exe` copied to a scratch folder.

use std::fs;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::task::Poll;
use std::time::{Duration, Instant};

use feresa_helper::server::{RestartRule, ServerConfig, Trust, serve};
use feresa_helper_protocol::{
    FromHelper, Hello, HelperFile, MAGIC, Mode, PROTOCOL, Record, RecordBody, Spawn, ToHelper,
    Welcome, codes, pipe_name, read_frame_async, write_frame_async,
};
use tempfile::TempDir;
use tokio::io::AsyncWriteExt;
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, ServerOptions};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_PIPE_BUSY, WAIT_TIMEOUT};
use windows_sys::Win32::System::Pipes::PeekNamedPipe;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateProcessW, INFINITE, OpenProcess, PROCESS_INFORMATION,
    PROCESS_SYNCHRONIZE, STARTUPINFOW, TerminateProcess, WaitForSingleObject,
};

const WAIT: Duration = Duration::from_secs(60);
const CHILD: &str = env!("CARGO_BIN_EXE_helper-test-child");
const HELPER: &str = env!("CARGO_BIN_EXE_feresa-helper");

fn scratch() -> TempDir {
    tempfile::Builder::new()
        .prefix("feresa-helper-server-")
        .tempdir()
        .unwrap()
}

fn config(data_dir: &Path) -> ServerConfig {
    ServerConfig {
        restart: RestartRule {
            max: 0,
            ..RestartRule::default()
        },
        no_core_exit: Duration::from_secs(600),
        ..ServerConfig::new(
            data_dir.to_path_buf(),
            data_dir.join("no core here").join("feresa-core.exe"),
            Trust::ThisProcess,
        )
    }
}

/// An in-process helper; dropping it ends the server and every child with it.
struct Running {
    data_dir: PathBuf,
    task: Option<JoinHandle<anyhow::Result<()>>>,
}

impl Running {
    async fn start(cfg: ServerConfig) -> Running {
        let data_dir = cfg.data_dir.clone();
        let task = tokio::spawn(serve(cfg));
        wait_for(|| HelperFile::read(&data_dir).is_ok()).await;
        Running {
            data_dir,
            task: Some(task),
        }
    }

    async fn ended(&mut self) -> anyhow::Result<()> {
        let task = self.task.take().unwrap();
        timeout(WAIT, task).await.expect("serve returns").unwrap()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

async fn wait_for(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "waited too long");
        feresa_testing::look_again().await;
    }
}

async fn open(data_dir: &Path) -> (NamedPipeClient, HelperFile) {
    let file = HelperFile::read(data_dir).unwrap();
    let deadline = Instant::now() + WAIT;
    loop {
        match ClientOptions::new().open(&file.pipe) {
            Ok(pipe) => return (pipe, file),
            Err(err)
                if err.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
                    && Instant::now() < deadline =>
            {
                feresa_testing::look_again().await
            }
            Err(err) => panic!("cannot open the pipe: {err}"),
        }
    }
}

/// A connection that sent Hello with `token` (the right one when `None`), and the first answer.
async fn greet(data_dir: &Path, token: Option<&str>) -> (Core, FromHelper) {
    let (pipe, file) = open(data_dir).await;
    greet_on(pipe, file, data_dir, token).await
}

async fn greet_on(
    pipe: NamedPipeClient,
    file: HelperFile,
    data_dir: &Path,
    token: Option<&str>,
) -> (Core, FromHelper) {
    let mut core = Core { pipe };
    core.send(ToHelper::Hello(Hello {
        magic: MAGIC.to_string(),
        versions: PROTOCOL,
        token: token.map_or(file.token, str::to_string),
        data_dir: data_dir.to_string_lossy().into_owned(),
    }))
    .await;
    let answer = core.recv().await;
    (core, answer)
}

async fn connect(data_dir: &Path) -> (Core, Welcome) {
    match greet(data_dir, None).await {
        (core, FromHelper::Welcome(welcome)) => (core, welcome),
        (_, other) => panic!("no Welcome: {other:?}"),
    }
}

fn refused(answer: FromHelper) {
    match answer {
        FromHelper::Error { child, code, .. } => {
            assert_eq!(child, None);
            assert_eq!(code, codes::REFUSED);
        }
        other => panic!("not refused: {other:?}"),
    }
}

struct Core {
    pipe: NamedPipeClient,
}

impl Core {
    async fn send(&mut self, message: ToHelper) {
        write_frame_async(&mut self.pipe, &message.to_frame())
            .await
            .unwrap();
        self.pipe.flush().await.unwrap();
    }

    async fn recv(&mut self) -> FromHelper {
        self.try_recv().await.expect("a frame from the helper")
    }

    /// `None` once the helper has closed the pipe.
    async fn try_recv(&mut self) -> Option<FromHelper> {
        let frame = timeout(WAIT, read_frame_async(&mut self.pipe))
            .await
            .expect("a frame within the wait")
            .ok()?;
        Some(FromHelper::from_frame(frame).unwrap())
    }

    async fn spawn(&mut self, args: &[&str]) -> (u64, u32) {
        let key = format!("key {}", args.join(" "));
        self.send(ToHelper::Spawn(Spawn {
            key: key.clone(),
            mode: Mode::Piped,
            exe: CHILD.to_string(),
            args: args.iter().map(|arg| arg.to_string()).collect(),
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
            env: std::env::vars().collect(),
            input: Vec::new(),
            tag: format!("tag of {key}"),
        }))
        .await;
        loop {
            match self.recv().await {
                FromHelper::Spawned {
                    key: got,
                    child,
                    pid,
                } if got == key => return (child, pid),
                FromHelper::Record { .. } => {}
                other => panic!("not spawned: {other:?}"),
            }
        }
    }

    async fn write(&mut self, child: u64, bytes: &[u8]) {
        self.send(ToHelper::Write {
            child,
            after: 0,
            tag: String::new(),
            last: true,
            bytes: bytes.to_vec(),
        })
        .await;
    }

    /// The child's records, consumed, until `done` says they are enough.
    async fn records(&mut self, of: u64, done: impl Fn(&[Record]) -> bool) -> Vec<Record> {
        let mut records = Vec::new();
        while !done(&records) {
            match self.recv().await {
                FromHelper::Record { child, record } => {
                    self.send(ToHelper::Consumed {
                        child,
                        seq: record.seq,
                    })
                    .await;
                    if child == of {
                        records.push(record);
                    }
                }
                other => panic!("not a record: {other:?}"),
            }
        }
        records
    }
}

fn stdout(records: &[Record]) -> String {
    let mut text = String::new();
    for record in records {
        if let RecordBody::Out { offset, bytes } = &record.body {
            assert_eq!(*offset, text.len() as u64, "Out offsets run on");
            text.push_str(std::str::from_utf8(bytes).unwrap());
        }
    }
    text
}

fn printed_pids(text: &str) -> Vec<u32> {
    text.lines()
        .filter_map(|line| line.strip_prefix("pid "))
        .map(|pid| pid.trim().parse().unwrap())
        .collect()
}

/// Holds a handle on a process, so a recycled process id cannot pass for it.
struct Watch(OwnedHandle);

impl Watch {
    fn open(pid: u32) -> Watch {
        // SAFETY: plain call with no pointers; a null result is checked below.
        let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        assert!(!raw.is_null(), "process {pid} is not running");
        // SAFETY: `raw` is a handle just opened here and owned by nothing else.
        Watch(unsafe { OwnedHandle::from_raw_handle(raw) })
    }

    fn alive(&self) -> bool {
        // SAFETY: the handle stays open for as long as `self` lives.
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }
}

async fn all_end(processes: &[Watch]) {
    wait_for(|| processes.iter().all(|process| !process.alive())).await;
}

/// The real helper, copied into `bin` so the core it would start is whatever lies beside it
/// there. Killed by its pid when dropped.
///
/// Started without inheriting handles. A program started the usual way, with inheritance on,
/// takes every inheritable handle in this process, and an in-process helper of another test
/// makes a child's pipe ends inheritable for the moment it starts that child; a helper that
/// took them would hold that child's output open, and its Exit back, for as long as it lives.
struct Process {
    handle: OwnedHandle,
    pid: u32,
}

impl Process {
    async fn start(bin: &Path, data_dir: &Path, extra: &[&str]) -> Process {
        fs::create_dir_all(bin).unwrap();
        let exe = bin.join("feresa-helper.exe");
        fs::copy(HELPER, &exe).unwrap();
        let mut line = format!(
            "\"{}\" --data-dir \"{}\"",
            exe.display(),
            data_dir.display()
        );
        for arg in extra {
            line.push_str(&format!(" \"{arg}\""));
        }
        let mut line: Vec<u16> = line.encode_utf16().chain([0]).collect();
        let info = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut started = PROCESS_INFORMATION::default();
        // SAFETY: the command line is mutable and NUL-terminated, `info` is initialized, and the
        // null pointers ask for this process's environment and folder.
        let ok = unsafe {
            CreateProcessW(
                std::ptr::null(),
                line.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                CREATE_NO_WINDOW,
                std::ptr::null(),
                std::ptr::null(),
                &info,
                &mut started,
            )
        };
        assert_ne!(
            ok,
            0,
            "cannot start the helper: {}",
            std::io::Error::last_os_error()
        );
        // SAFETY: CreateProcessW succeeded, so both handles are open and ours alone.
        let handle = unsafe {
            CloseHandle(started.hThread);
            OwnedHandle::from_raw_handle(started.hProcess)
        };
        let process = Process {
            handle,
            pid: started.dwProcessId,
        };
        wait_for(|| HelperFile::read(data_dir).is_ok_and(|file| file.pid == process.pid)).await;
        process
    }

    fn running(&self) -> bool {
        // SAFETY: the handle is open for as long as `self` lives.
        unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }

    fn kill(&mut self) {
        // SAFETY: as above; terminating a process that has exited fails harmlessly.
        unsafe {
            TerminateProcess(self.handle.as_raw_handle(), 1);
            WaitForSingleObject(self.handle.as_raw_handle(), INFINITE);
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if self.running() {
            self.kill();
        }
    }
}
#[tokio::test(flavor = "multi_thread")]
async fn a_second_helper_on_the_same_name_refuses_to_start() {
    let dir = scratch();
    let _first = Running::start(config(dir.path())).await;
    let token = HelperFile::read(dir.path()).unwrap().token;
    let err = timeout(WAIT, serve(config(dir.path())))
        .await
        .unwrap()
        .unwrap_err();
    assert!(format!("{err:#}").contains("helper.lock"), "{err:#}");
    assert_eq!(HelperFile::read(dir.path()).unwrap().token, token);
    connect(dir.path()).await;

    let other = scratch();
    let _stranger = ServerOptions::new()
        .first_pipe_instance(true)
        .create(pipe_name(other.path()))
        .unwrap();
    let err = timeout(WAIT, serve(config(other.path())))
        .await
        .unwrap()
        .unwrap_err();
    assert!(format!("{err:#}").contains("pipe"), "{err:#}");
    assert!(HelperFile::read(other.path()).is_err());
    let log = fs::read_to_string(other.path().join("logs").join("helper.log")).unwrap();
    assert!(log.contains("not starting"), "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_process_cannot_add_an_instance_of_the_helpers_pipe() {
    let dir = scratch();
    let _helper = Running::start(config(dir.path())).await;
    let name = pipe_name(dir.path());
    let squat = || {
        let out = Command::new(CHILD)
            .args(["squat", &name])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    assert_eq!(squat(), format!("refused {ERROR_PIPE_BUSY}"));
    let (_core, _) = connect(dir.path()).await;
    assert_eq!(squat(), format!("refused {ERROR_PIPE_BUSY}"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stranger_program_is_refused() {
    let dir = scratch();
    let mut cfg = config(dir.path());
    cfg.trust = Trust::Exe(PathBuf::from(CHILD));
    let _helper = Running::start(cfg).await;
    refused(greet(dir.path(), None).await.1);

    let beside = scratch();
    let mut cfg = config(beside.path());
    cfg.trust = Trust::CoreBeside;
    cfg.core_exe = std::env::current_exe()
        .unwrap()
        .with_file_name("feresa-core.exe");
    let _helper = Running::start(cfg).await;
    refused(greet(beside.path(), None).await.1);
    let log = fs::read_to_string(beside.path().join("logs").join("helper.log")).unwrap();
    assert!(log.contains("refused a connection"), "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_token_is_refused() {
    let dir = scratch();
    let _helper = Running::start(config(dir.path())).await;
    refused(greet(dir.path(), Some("not the token")).await.1);
    // The instances a refusal used are free again.
    for _ in 0..3 {
        refused(greet(dir.path(), Some("")).await.1);
    }
    let (_core, welcome) = connect(dir.path()).await;
    assert_eq!(welcome.pid, std::process::id());
    assert_eq!(welcome.version, PROTOCOL[1]);
    assert_eq!(
        welcome.helper_build,
        HelperFile::read(dir.path()).unwrap().build
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn two_data_folders_get_two_helpers() {
    let base = scratch();
    let plain = base.path().join("Feresa");
    let spaced = base.path().join("Fé résa データ Dev");
    let mut first = Running::start(config(&plain)).await;
    let mut second = Running::start(config(&spaced)).await;
    let (one, two) = (
        HelperFile::read(&plain).unwrap(),
        HelperFile::read(&spaced).unwrap(),
    );
    assert_ne!(one.pipe, two.pipe);
    assert_eq!(one.pipe, pipe_name(&plain));
    assert_eq!(two.pipe, pipe_name(&spaced));

    let (mut core, _) = connect(&plain).await;
    let (child, pid) = core.spawn(&["sleep"]).await;
    let sleeper = Watch::open(pid);
    let (mut other, welcome) = connect(&spaced).await;
    assert!(welcome.children.is_empty());
    drop(core);
    let (mut core, welcome) = connect(&plain).await;
    assert_eq!(welcome.children.len(), 1);
    assert_eq!(welcome.children[0].child, child);

    core.send(ToHelper::Shutdown).await;
    other.send(ToHelper::Shutdown).await;
    first.ended().await.unwrap();
    second.ended().await.unwrap();
    assert!(!sleeper.alive());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_core_replaces_the_old_connection() {
    let dir = scratch();
    let _helper = Running::start(config(dir.path())).await;
    let (mut old, _) = connect(dir.path()).await;
    let (child, pid) = old.spawn(&["sleep"]).await;
    let sleeper = Watch::open(pid);

    let (mut new, welcome) = connect(dir.path()).await;
    let info = &welcome.children[0];
    assert_eq!((info.child, info.pid, info.alive), (child, pid, true));
    assert_eq!(info.tag, "tag of key sleep");
    loop {
        match old.recv().await {
            FromHelper::Replaced => break,
            FromHelper::Record { .. } => {}
            other => panic!("not Replaced: {other:?}"),
        }
    }
    drop(old);

    // The new core is in charge, and the old one's instance takes the next core.
    new.spawn(&["echo"]).await;
    let (_third, welcome) = connect(dir.path()).await;
    assert_eq!(welcome.children.len(), 2);
    assert!(sleeper.alive());
}

/// On one thread nothing the helper spawned runs until this test waits, so the client is on the
/// pipe before the helper listens there.
#[tokio::test(flavor = "current_thread")]
async fn a_core_that_connects_before_the_helper_listens_is_served() {
    let dir = scratch();
    let mut serving = Box::pin(serve(config(dir.path())));
    let started = std::future::poll_fn(|cx| Poll::Ready(serving.as_mut().poll(cx).is_pending()));
    assert!(started.await);
    let (pipe, file) = open(dir.path()).await;
    let _helper = Running {
        data_dir: dir.path().to_path_buf(),
        task: Some(tokio::spawn(serving)),
    };
    let (_core, answer) = greet_on(pipe, file, dir.path(), None).await;
    assert!(matches!(answer, FromHelper::Welcome(_)), "{answer:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn dropping_the_core_ends_no_child() {
    let dir = scratch();
    let _helper = Running::start(config(dir.path())).await;
    let (mut core, _) = connect(dir.path()).await;
    let (child, pid) = core.spawn(&["sleep"]).await;
    let sleeper = Watch::open(pid);
    drop(core);
    feresa_testing::pause(
        Duration::from_millis(500),
        "the program may not end in this time",
    )
    .await;
    assert!(sleeper.alive());
    let (_core, welcome) = connect(dir.path()).await;
    assert_eq!(welcome.children.len(), 1);
    assert_eq!(welcome.children[0].child, child);
    assert!(welcome.children[0].alive);
}

#[tokio::test(flavor = "multi_thread")]
async fn detach_then_reattach_carries_on_by_seq() {
    let dir = scratch();
    let _helper = Running::start(config(dir.path())).await;
    let (mut core, _) = connect(dir.path()).await;
    let (child, _) = core.spawn(&["echo"]).await;
    core.write(child, b"one\n").await;
    let before = core
        .records(child, |records| stdout(records) == "one\n")
        .await;
    let last = before.last().unwrap().seq;
    assert_eq!(
        before.iter().map(|r| r.seq).collect::<Vec<_>>(),
        (1..=last).collect::<Vec<_>>()
    );
    core.send(ToHelper::Saved { child, seq: last }).await;
    core.send(ToHelper::Detach).await;
    assert!(
        core.try_recv().await.is_none(),
        "the helper closes after Detach"
    );
    drop(core);

    let (mut core, welcome) = connect(dir.path()).await;
    let info = &welcome.children[0];
    assert_eq!((info.first_kept, info.last_seq), (last + 1, last));
    core.send(ToHelper::Replay {
        child,
        from_seq: last + 1,
    })
    .await;
    core.write(child, b"two\n").await;
    let after = core
        .records(child, |records| {
            records.iter().any(
                |r| matches!(&r.body, RecordBody::Out { bytes, .. } if bytes.ends_with(b"two\n")),
            )
        })
        .await;
    assert_eq!(after[0].seq, last + 1);
    assert!(matches!(&after[0].body, RecordBody::In { bytes, .. } if bytes == b"two\n"));
    for pair in after.windows(2) {
        assert_eq!(pair[1].seq, pair[0].seq + 1);
    }
    let offset = after.iter().find_map(|r| match &r.body {
        RecordBody::Out { offset, .. } => Some(*offset),
        _ => None,
    });
    assert_eq!(offset, Some(4), "stdout carries on where it was");
}

/// How many bytes the helper sent that the core has not read.
fn unread(core: &Core) -> u32 {
    let mut bytes = 0;
    // SAFETY: the pipe is open for as long as `core` lives; only the count is asked for.
    let ok = unsafe {
        PeekNamedPipe(
            core.pipe.as_raw_handle(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            &mut bytes,
            std::ptr::null_mut(),
        )
    };
    assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
    bytes
}

#[tokio::test(flavor = "multi_thread")]
async fn a_detach_counts_when_the_core_closes_while_records_are_sent_to_it() {
    let dir = scratch();
    let _helper = Running::start(config(dir.path())).await;
    let (mut core, _) = connect(dir.path()).await;
    core.spawn(&["flood", "200000"]).await;
    // The pipe is full, so the helper waits in the middle of a record and reads nothing.
    wait_for(|| unread(&core) >= 64 << 10).await;
    core.send(ToHelper::Detach).await;
    drop(core);

    let log = || fs::read_to_string(dir.path().join("logs").join("helper.log")).unwrap();
    wait_for(|| log().contains("the core ")).await;
    assert!(log().contains("the core detached"), "{}", log());
}

#[tokio::test(flavor = "multi_thread")]
async fn shutdown_ends_every_child_and_removes_helper_json() {
    let dir = scratch();
    let mut helper = Running::start(config(dir.path())).await;
    let (mut core, _) = connect(dir.path()).await;
    let (tree, root) = core.spawn(&["tree", "2", "sleep"]).await;
    let (_, sleeper) = core.spawn(&["sleep"]).await;
    let records = core
        .records(tree, |records| printed_pids(&stdout(records)).len() == 2)
        .await;
    let mut pids = printed_pids(&stdout(&records));
    pids.extend([root, sleeper]);
    let processes: Vec<Watch> = pids.into_iter().map(Watch::open).collect();
    assert!(processes.iter().all(Watch::alive));

    core.send(ToHelper::Shutdown).await;
    while core.try_recv().await.is_some() {}
    assert!(
        processes.iter().all(|process| !process.alive()),
        "ended before the pipe closed"
    );
    helper.ended().await.unwrap();
    assert!(!helper.data_dir.join("helper.json").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn killing_the_helper_ends_every_child() {
    let dir = scratch();
    let data = dir.path().join("data");
    let me = std::env::current_exe().unwrap();
    let mut helper = Process::start(
        &dir.path().join("bin"),
        &data,
        &["--trust", me.to_str().unwrap()],
    )
    .await;
    let (mut core, welcome) = connect(&data).await;
    assert_eq!(welcome.pid, helper.pid);
    let (tree, root) = core.spawn(&["tree", "2", "sleep"]).await;
    let records = core
        .records(tree, |records| printed_pids(&stdout(records)).len() == 2)
        .await;
    let mut pids = printed_pids(&stdout(&records));
    pids.push(root);
    let processes: Vec<Watch> = pids.into_iter().map(Watch::open).collect();
    assert!(processes.iter().all(Watch::alive));

    helper.kill();
    all_end(&processes).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_vanished_core_is_started_again_at_most_three_times() {
    let dir = scratch();
    let bin = dir.path().join("bin");
    let data = dir.path().join("data");
    let mut helper = Process::start(&bin, &data, &[]).await;
    let core = bin.join("feresa-core.exe");
    fs::copy(CHILD, &core).unwrap();
    let starts =
        || fs::read_to_string(data.join("core-starts.txt")).map_or(0, |text| text.lines().count());

    // The first start is the test's; the helper makes the other three.
    Command::new(&core)
        .arg("--data-dir")
        .arg(&data)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .unwrap()
        .wait()
        .unwrap();
    wait_for(|| starts() == 4).await;
    feresa_testing::pause(
        Duration::from_secs(3),
        "no other helper may start in this time",
    )
    .await;
    assert_eq!(starts(), 4);
    helper.kill();
    let log = fs::read_to_string(data.join("logs").join("helper.log")).unwrap();
    assert_eq!(log.matches("started the core").count(), 3, "{log}");
    assert!(log.contains("started too often"), "{log}");
}

#[tokio::test(flavor = "multi_thread")]
async fn no_core_for_the_limit_ends_everything() {
    let dir = scratch();
    let mut cfg = config(dir.path());
    cfg.no_core_exit = Duration::from_secs(2);
    let mut helper = Running::start(cfg).await;
    let (mut core, _) = connect(dir.path()).await;
    let (_, pid) = core.spawn(&["sleep"]).await;
    let sleeper = Watch::open(pid);
    // Connected for longer than the limit: only time with no core counts.
    feresa_testing::pause(Duration::from_secs(3), "longer than the limit with no core").await;
    assert!(sleeper.alive());
    core.send(ToHelper::Detach).await;
    let left = Instant::now();
    drop(core);
    helper.ended().await.unwrap();
    assert!(left.elapsed() >= Duration::from_millis(1500));
    assert!(!sleeper.alive());
    assert!(!dir.path().join("helper.json").exists());
}
