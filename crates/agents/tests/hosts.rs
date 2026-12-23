//! One suite for both hosts: `LocalHost`, and `HelperHost` connected to a helper served in this
//! process. A second core is the same `LocalHost` again, or a new connection to the helper.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use feresa_agents::host::{
    Child, ChildKey, HelperOptions, LocalHost, Mode, ProcessHost, Record, RecordBody, SpawnSpec,
    WriteError, connect_or_start, tape_path,
};
use feresa_helper::engine::Limits;
use feresa_helper::server::{RestartRule, ServerConfig, Trust, serve};
use feresa_helper_protocol::{HelperFile, read_tape};
use tempfile::TempDir;
use tokio::task::JoinHandle;
use tokio::time::timeout;

const CHILD: &str = env!("CARGO_BIN_EXE_feresa-test-child");
const WAIT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy)]
enum Kind {
    Local,
    Helper,
}

struct Fixture {
    dir: TempDir,
    local: Option<Arc<LocalHost>>,
    server: Option<JoinHandle<()>>,
}

impl Fixture {
    async fn new(kind: Kind) -> Fixture {
        let dir = tempfile::Builder::new()
            .prefix("feresa-hosts-")
            .tempdir()
            .unwrap();
        match kind {
            Kind::Local => Fixture {
                local: Some(LocalHost::new(Some(dir.path().join("tapes")))),
                server: None,
                dir,
            },
            Kind::Helper => {
                let data_dir = dir.path().join("data");
                let cfg = ServerConfig {
                    data_dir: data_dir.clone(),
                    core_exe: dir.path().join("no core here").join("feresa-core.exe"),
                    dev: true,
                    trust: Trust::ThisProcess,
                    limits: Limits::default(),
                    restart: RestartRule {
                        max: 0,
                        ..RestartRule::default()
                    },
                    no_core_exit: Duration::from_secs(600),
                };
                let server = tokio::spawn(async move {
                    serve(cfg).await.unwrap();
                });
                wait_for(|| HelperFile::read(&data_dir).is_ok()).await;
                Fixture {
                    local: None,
                    server: Some(server),
                    dir,
                }
            }
        }
    }

    fn tapes(&self) -> PathBuf {
        self.dir.path().join("tapes")
    }

    /// The host as the next core reaches it.
    async fn host(&self) -> Arc<dyn ProcessHost> {
        if let Some(local) = &self.local {
            return local.clone();
        }
        connect_or_start(HelperOptions {
            data_dir: self.dir.path().join("data"),
            helper_exe: self.dir.path().join("no helper").join("feresa-helper.exe"),
            dev: true,
            tapes: self.tapes(),
            trust_this_process: true,
        })
        .await
        .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(server) = &self.server {
            server.abort();
        }
    }
}

async fn wait_for(mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < deadline, "waited too long");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn spec(args: &[&str], mode: Mode) -> SpawnSpec {
    SpawnSpec {
        key: ChildKey(uuid::Uuid::now_v7().to_string()),
        mode,
        exe: CHILD.into(),
        args: args.iter().map(Into::into).collect(),
        // Not the scratch folder, which a running child would keep from being deleted.
        cwd: std::env::temp_dir(),
        env: std::env::vars_os().collect(),
        initial_input: Vec::new(),
        tag: "test".into(),
        tape: true,
    }
}

/// Takes records into `seen` until `done` holds for them.
async fn take_until(child: &mut Child, seen: &mut Vec<Record>, done: impl Fn(&[Record]) -> bool) {
    timeout(WAIT, async {
        while !done(seen) {
            let record = child.records.recv().await.expect("the records ended");
            seen.push(record);
        }
    })
    .await
    .expect("waited too long for records");
}

fn stdout(records: &[Record]) -> String {
    let mut bytes = Vec::new();
    for record in records {
        if let RecordBody::Out { bytes: out, .. } = &record.body {
            bytes.extend_from_slice(out);
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Console output with its escape sequences taken out.
fn screen(records: &[Record]) -> String {
    let text = stdout(records);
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

fn exited(records: &[Record]) -> bool {
    records
        .last()
        .is_some_and(|record| matches!(record.body, RecordBody::Exit { .. }))
}

fn assert_seqs_from(records: &[Record], first: u64) {
    let seqs: Vec<u64> = records.iter().map(|record| record.seq).collect();
    let expected: Vec<u64> = (first..first + records.len() as u64).collect();
    assert_eq!(
        seqs, expected,
        "seqs run on with nothing missing or doubled"
    );
}

async fn spawn_write_echo_and_exit(kind: Kind) {
    let fixture = Fixture::new(kind).await;
    let host = fixture.host().await;
    let mut child = host.spawn(spec(&["echo"], Mode::Piped)).await.unwrap();
    child.control.write(0, "first", b"hello\n").unwrap();
    let mut seen = Vec::new();
    take_until(&mut child, &mut seen, |seen| stdout(seen) == "hello\n").await;
    child.control.close_stdin();
    take_until(&mut child, &mut seen, exited).await;

    assert_seqs_from(&seen, 1);
    assert_eq!(
        seen[0].body,
        RecordBody::In {
            after: 0,
            tag: "first".into(),
            last: true,
            bytes: b"hello\n".to_vec(),
        }
    );
    assert!(matches!(seen[seen.len() - 2].body, RecordBody::StdinClosed));
    let exit = seen.last().unwrap();
    assert!(matches!(exit.body, RecordBody::Exit { code: Some(0), .. }));
    assert!(timeout(WAIT, child.records.recv()).await.unwrap().is_none());

    let tape = tape_path(&fixture.tapes(), &child.key);
    assert_eq!(read_tape(&tape).unwrap().records, seen);
    child.control.saved(exit.seq);
    assert!(!tape.exists(), "a saved exit deletes the tape");
}

async fn attach_after_detach_continues_by_seq(kind: Kind) {
    let fixture = Fixture::new(kind).await;
    let first = fixture.host().await;
    let mut child = first.spawn(spec(&["echo"], Mode::Piped)).await.unwrap();
    let key = child.key.clone();
    child.control.write(0, "", b"one\n").unwrap();
    let mut seen = Vec::new();
    take_until(&mut child, &mut seen, |seen| stdout(seen) == "one\n").await;
    let had = seen.last().unwrap().seq;
    first.detach().await;
    assert!(
        timeout(WAIT, child.records.recv()).await.unwrap().is_none(),
        "a detached child's records just end"
    );
    assert_eq!(child.control.write(0, "", b"lost\n"), Err(WriteError::Gone));
    drop(first);

    let second = fixture.host().await;
    let info = second
        .children()
        .into_iter()
        .find(|info| info.key == key.0)
        .expect("the child is still there");
    assert!(info.alive);
    assert_eq!(info.last_seq, had);
    let mut child = second.attach(&key, had + 1).await.unwrap();
    child.control.write(4, "", b"two\n").unwrap();
    let mut more = Vec::new();
    take_until(&mut child, &mut more, |more| stdout(more) == "two\n").await;
    assert_seqs_from(&more, had + 1);
    let first_out = more
        .iter()
        .find_map(|record| match record.body {
            RecordBody::Out { offset, .. } => Some(offset),
            _ => None,
        })
        .unwrap();
    assert_eq!(first_out, 4, "stdout offsets carry on");

    child.control.kill();
    take_until(&mut child, &mut more, exited).await;
    let tape = read_tape(&tape_path(&fixture.tapes(), &key)).unwrap();
    assert_seqs_from(&tape.records, 1);
    assert_eq!(tape.records.len() as u64, more.last().unwrap().seq);
}

async fn a_console_child_resizes(kind: Kind) {
    let fixture = Fixture::new(kind).await;
    let host = fixture.host().await;
    let mut spawn = spec(&["console"], Mode::Console { cols: 80, rows: 25 });
    // The console asks where the cursor is and waits for this answer.
    spawn.initial_input = b"\x1b[1;1R".to_vec();
    spawn.tape = false;
    let mut child = host.spawn(spawn).await.unwrap();
    let mut seen = Vec::new();
    take_until(&mut child, &mut seen, |seen| screen(seen).contains("ready")).await;

    child.control.write(0, "", b"size\r").unwrap();
    take_until(&mut child, &mut seen, |seen| {
        screen(seen).contains("size=80x25")
    })
    .await;
    child.control.resize(100, 40);
    child.control.write(0, "", b"size\r").unwrap();
    take_until(&mut child, &mut seen, |seen| {
        screen(seen).contains("size=100x40")
    })
    .await;

    child.control.kill();
    take_until(&mut child, &mut seen, exited).await;
    assert_seqs_from(&seen, 1);
}

macro_rules! on_both_hosts {
    ($($test:ident),* $(,)?) => {
        mod local {
            $(
                #[tokio::test]
                async fn $test() {
                    super::$test(super::Kind::Local).await;
                }
            )*
        }
        mod helper {
            $(
                #[tokio::test]
                async fn $test() {
                    super::$test(super::Kind::Helper).await;
                }
            )*
        }
    };
}

on_both_hosts!(
    spawn_write_echo_and_exit,
    attach_after_detach_continues_by_seq,
    a_console_child_resizes,
);

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn a_local_host_outlives_the_core_that_used_it() {
    let tapes = tempfile::tempdir().unwrap();
    let host = LocalHost::new(Some(tapes.path().to_path_buf()));
    // The first core's runtime ends with the block, its tasks dropped without a word.
    let (key, had) = runtime().block_on(async {
        let mut child = host.spawn(spec(&["echo"], Mode::Piped)).await.unwrap();
        child.control.write(0, "", b"one\n").unwrap();
        let mut seen = Vec::new();
        take_until(&mut child, &mut seen, |seen| stdout(seen) == "one\n").await;
        (child.key.clone(), seen.last().unwrap().seq)
    });

    runtime().block_on(async {
        let info = host
            .children()
            .into_iter()
            .find(|info| info.key == key.0)
            .expect("the child outlived the core");
        assert!(info.alive);
        let mut child = host.attach(&key, had + 1).await.unwrap();
        child.control.write(4, "", b"two\n").unwrap();
        let mut more = Vec::new();
        take_until(&mut child, &mut more, |more| stdout(more) == "two\n").await;
        assert_seqs_from(&more, had + 1);
        child.control.kill();
        take_until(&mut child, &mut more, exited).await;
    });
}
