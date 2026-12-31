//! A new build of the helper under running children: they are handed to it, or stay with the old
//! one beside it, and whoever holds a child's records notices neither.

use std::fs;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use feresa_agents::host::{
    Child, ChildKey, HelperHost, HelperOptions, Mode, NextHelper, ProcessHost, RecordBody,
    SpawnSpec, take_over,
};
use feresa_helper_protocol::{HelperFile, Slot};
use feresa_testing::{TempDir, tempdir, until};
use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};

const STAND_IN: &str = env!("CARGO_BIN_EXE_feresa-stand-in-helper");
const WAIT: Duration = Duration::from_secs(60);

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

struct Place {
    install: TempDir,
    data: TempDir,
    builds: u8,
}

impl Place {
    fn new(protocol: u32) -> Place {
        let mut place = Place {
            install: tempdir().unwrap(),
            data: tempdir().unwrap(),
            builds: 0,
        };
        place.speaks(protocol);
        fs::copy(STAND_IN, place.helper()).unwrap();
        place.builds = 1;
        place
    }

    /// The newest protocol of every helper started from now on.
    fn speaks(&self, protocol: u32) {
        let core = std::env::current_exe().unwrap();
        let told = format!("{}\n{protocol}", core.display());
        fs::write(self.install.path().join("serve-for"), told).unwrap();
    }

    fn helper(&self) -> PathBuf {
        self.install.path().join("feresa-helper.exe")
    }

    /// Another build: the same program with a few bytes more.
    async fn install_new(&mut self) {
        let aside = format!("feresa-helper.old.exe.1-{}.failed", self.builds);
        let aside = self.install.path().join(aside);
        // Windows refuses while something else, such as a virus scanner, looks at the new program.
        until("the helper's program can be renamed", || {
            fs::rename(self.helper(), &aside).is_ok()
        })
        .await;
        let mut program = fs::read(STAND_IN).unwrap();
        program.extend(vec![0; self.builds.into()]);
        fs::write(self.helper(), program).unwrap();
        self.builds += 1;
    }

    fn options(&self) -> HelperOptions {
        HelperOptions {
            data_dir: self.data.path().to_path_buf(),
            helper_exe: self.helper(),
            dev: true,
            tapes: self.data.path().join("tapes"),
            trust_this_process: false,
        }
    }

    async fn core(&self) -> Arc<HelperHost> {
        let taken = take_over(self.options());
        let taken = taken.await.unwrap();
        assert!(!taken.ended_one);
        taken.host.unwrap()
    }
}

/// A test that fails leaves no helper running.
impl Drop for Place {
    fn drop(&mut self) {
        for slot in [Slot::Main, Slot::Second] {
            let Ok(file) = HelperFile::read_in(self.data.path(), slot) else {
                continue;
            };
            // SAFETY: the result is checked before it is owned, and the helper of this data folder
            // is one that this test started.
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

/// A child that says back each line, and what has come of it.
struct Echo {
    child: Child,
    seq: u64,
    /// What the helper recorded as written to it.
    written: String,
    text: String,
    exited: Option<Option<i32>>,
}

impl Echo {
    fn of(child: Child) -> Echo {
        Echo {
            child,
            seq: 0,
            written: String::new(),
            text: String::new(),
            exited: None,
        }
    }

    async fn start(host: &HelperHost, key: &str) -> Echo {
        let spec = SpawnSpec {
            key: ChildKey(key.into()),
            mode: Mode::Piped,
            exe: PathBuf::from(STAND_IN),
            args: vec!["--echo".into()],
            cwd: std::env::temp_dir(),
            env: std::env::vars_os().collect(),
            initial_input: Vec::new(),
            tag: key.into(),
            tape: true,
        };
        Echo::of(host.spawn(spec).await.unwrap())
    }

    /// The same child under the next core.
    async fn attach(&mut self, host: &HelperHost) {
        self.child = host.attach(&self.child.key, self.seq + 1).await.unwrap();
    }

    fn say(&self, line: &str) {
        let line = format!("{line}\n");
        self.child.control.write(0, "", line.as_bytes()).unwrap();
    }

    async fn next(&mut self) {
        let record = tokio::time::timeout(WAIT, self.child.records.recv());
        let record = record.await.expect("a record in time").expect("a record");
        assert_eq!(record.seq, self.seq + 1, "records run on");
        self.seq = record.seq;
        self.child.control.saved(record.seq);
        match record.body {
            RecordBody::Out { bytes, .. } => {
                self.text.push_str(&String::from_utf8(bytes).unwrap());
            }
            RecordBody::In { bytes, .. } => {
                self.written.push_str(&String::from_utf8(bytes).unwrap());
            }
            RecordBody::Exit { code, .. } => self.exited = Some(code),
            _ => {}
        }
    }

    async fn hear(&mut self, until: &str) {
        while !self.text.contains(until) {
            assert_eq!(self.exited, None, "no {until:?} in {:?}", self.text);
            self.next().await;
        }
    }

    async fn end(&mut self) {
        self.say("end");
        while self.exited.is_none() {
            self.next().await;
        }
        assert_eq!(self.exited, Some(Some(0)));
    }

    fn lines(&self) -> Vec<&str> {
        self.text.lines().collect()
    }
}

#[tokio::test]
async fn the_next_core_brings_in_a_new_helper_with_every_child() {
    let mut place = Place::new(2);
    let mut host = place.core().await;
    let mut echo = Echo::start(&host, "a").await;
    for turn in 1..=3 {
        let line = format!("turn {turn};");
        echo.say(&line);
        let before = host.helper_pid();
        host.detach().await;
        place.install_new().await;
        host = place.core().await;
        assert_ne!(host.helper_pid(), before, "the old helper goes on");
        echo.attach(&host).await;
        echo.hear(&line).await;
    }
    echo.end().await;
    assert_eq!(echo.lines(), ["turn 1;", "turn 2;", "turn 3;", "end"]);
    host.shutdown().await;
}

#[tokio::test]
async fn the_new_helper_is_started_while_the_core_before_still_works() {
    let mut place = Place::new(3);
    let host = place.core().await;
    let mut echo = Echo::start(&host, "a").await;
    let same = NextHelper::start(&place.options()).await.unwrap();
    assert!(same.is_none(), "the same build needs no other helper");

    place.install_new().await;
    let next = NextHelper::start(&place.options()).await.unwrap();
    assert!(next.is_some());
    echo.say("before;");
    echo.hear("before;").await;
    host.detach().await;
    let host = place.core().await;
    let log = fs::read_to_string(place.data.path().join("logs").join("helper.log")).unwrap();
    let ahead = format!("started the helper {} for", host.helper_pid());
    assert!(log.contains(&ahead), "{log}");
    drop(next);
    echo.attach(&host).await;
    echo.say("after;");
    echo.hear("after;").await;
    echo.end().await;
    assert_eq!(echo.lines(), ["before;", "after;", "end"]);
    host.shutdown().await;
}

#[tokio::test]
async fn a_helper_that_cannot_start_the_next_one_ahead_is_not_asked_to() {
    let mut place = Place::new(2);
    let host = place.core().await;
    place.install_new().await;
    let next = NextHelper::start(&place.options()).await.unwrap();
    assert!(next.is_none());
    host.shutdown().await;
}

#[tokio::test]
async fn nobody_notices_that_a_new_helper_died() {
    let mut place = Place::new(2);
    let host = place.core().await;
    let first = host.helper_pid();
    let mut echo = Echo::start(&host, "a").await;
    host.detach().await;
    place.install_new().await;
    let host = place.core().await;
    let new = host.helper_pid();
    assert_ne!(new, first);
    echo.attach(&host).await;
    let mut said = Vec::new();
    for i in 0..400 {
        // Written faster than read, so some are on their way when it dies.
        if i == 200 {
            echo.hear("line 20;").await;
            Process::open(new).end();
        }
        said.push(format!("line {i};"));
        echo.say(&said[i]);
    }
    echo.hear("line 399;").await;
    assert_eq!(host.helper_pid(), first);
    let mut later = Echo::start(&host, "b").await;
    later.say("still here;");
    later.hear("still here;").await;
    later.end().await;
    echo.end().await;
    said.push("end".into());
    assert_eq!(echo.written.lines().collect::<Vec<_>>(), said);
    // Only the write under way as it died can reach the child twice.
    let mut heard = echo.lines();
    let twice = heard.windows(2).position(|pair| pair[0] == pair[1]);
    if let Some(at) = twice {
        heard.remove(at);
    }
    assert_eq!(heard, said);
    host.shutdown().await;
}

#[tokio::test]
async fn a_helper_that_cannot_hand_over_keeps_its_children_beside_the_new_one() {
    let mut place = Place::new(1);
    let host = place.core().await;
    let old = host.helper_pid();
    let old_process = Process::open(old);
    let mut first = Echo::start(&host, "a").await;
    first.say("before;");
    first.hear("before;").await;
    host.detach().await;

    place.speaks(2);
    place.install_new().await;
    let host = place.core().await;
    let new = host.helper_pid();
    assert_ne!(new, old);
    assert!(old_process.alive());
    first.attach(&host).await;
    let mut second = Echo::start(&host, "b").await;
    let line = |of: &str, i: usize| format!("{of} {i};");
    for i in 0..50 {
        first.say(&line("first", i));
        second.say(&line("second", i));
    }
    first.hear("first 49;").await;
    second.hear("second 49;").await;
    assert_eq!(
        first.lines()[1..],
        (0..50).map(|i| line("first", i)).collect::<Vec<_>>()
    );
    assert_eq!(
        second.lines(),
        (0..50).map(|i| line("second", i)).collect::<Vec<_>>()
    );

    // The next core finds both again.
    host.detach().await;
    let host = place.core().await;
    assert_eq!(host.helper_pid(), new);
    let keys: Vec<_> = host.children().into_iter().map(|it| it.key).collect();
    assert_eq!(keys, ["a", "b"]);
    first.attach(&host).await;
    second.attach(&host).await;
    second.say("again;");
    second.hear("again;").await;

    first.end().await;
    until("the old helper ends with its last child", || {
        !old_process.alive()
    })
    .await;
    let named = || HelperFile::read(place.data.path()).is_ok_and(|file| file.pid == new);
    until("the new one takes the main name", named).await;
    assert!(!place.data.path().join("helper-2.json").exists());
    second.say("alone;");
    second.hear("alone;").await;

    // Nothing of an idle one is left to be passed on, and it goes over all the same.
    host.detach().await;
    let new_process = Process::open(new);
    place.install_new().await;
    let host = place.core().await;
    assert_ne!(host.helper_pid(), new, "this one can hand over");
    assert!(!place.data.path().join("helper-2.json").exists());
    second.attach(&host).await;
    second.say("after;");
    second.hear("after;").await;
    until("the one before stops standing by", || !new_process.alive()).await;
    second.end().await;
    host.shutdown().await;
}

#[tokio::test]
async fn the_newer_of_two_helpers_starts_the_next_one_ahead() {
    let mut place = Place::new(1);
    let host = place.core().await;
    let mut first = Echo::start(&host, "a").await;
    host.detach().await;
    place.speaks(3);
    place.install_new().await;
    let host = place.core().await;
    let newer = host.helper_pid();
    first.attach(&host).await;
    let mut second = Echo::start(&host, "b").await;

    place.install_new().await;
    let next = NextHelper::start(&place.options()).await.unwrap();
    assert!(next.is_some());
    host.detach().await;
    let host = place.core().await;
    drop(next);
    let pid = host.helper_pid();
    assert_ne!(pid, newer);
    let log = fs::read_to_string(place.data.path().join("logs").join("helper.log")).unwrap();
    assert!(
        log.contains(&format!("started the helper {pid} for")),
        "{log}"
    );
    first.attach(&host).await;
    second.attach(&host).await;
    second.say("over;");
    second.hear("over;").await;
    first.end().await;
    let named = || HelperFile::read(place.data.path()).is_ok_and(|file| file.pid == pid);
    until("the newest takes the main name", named).await;
    second.end().await;
    host.shutdown().await;
}

#[tokio::test]
async fn a_quit_ends_both_helpers() {
    let mut place = Place::new(1);
    let host = place.core().await;
    let first = Echo::start(&host, "a").await;
    let mut left = vec![host.helper_pid(), first.child.pid];
    host.detach().await;
    place.install_new().await;
    let host = place.core().await;
    let second = Echo::start(&host, "b").await;
    left.extend([host.helper_pid(), second.child.pid]);
    let left: Vec<Process> = left.into_iter().map(Process::open).collect();
    assert!(left.iter().all(Process::alive));
    host.shutdown().await;
    until("everything ends", || !left.iter().any(Process::alive)).await;
}
