//! The pipe a core reaches the helper through: who may connect, one core at a time, and what
//! happens when a core leaves. Each pipe instance is in one task at a time: listening and
//! checking a caller, or serving a core; it comes back to `serve` when that ends.

mod auth;
mod core_watch;
mod files;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use feresa_helper_protocol::{
    Frame, FromHelper, HelperFile, MAGIC, MAX_FRAME, MessageError, PROTOCOL, ToHelper, Welcome,
    codes, negotiate, pipe_name, read_frame, read_frame_async, write_frame_async,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::NamedPipeServer;
use tokio::task::JoinSet;
use tokio::time::{sleep_until, timeout};

pub use self::core_watch::RestartRule;
use self::core_watch::{CoreWatch, start_core};
use self::files::Log;
use crate::engine::{Engine, EngineError, Limits, Outlet};

const HELLO_WAIT: Duration = Duration::from_secs(5);
/// How long a last frame gets to be read before the instance is disconnected, which would
/// throw it away.
const LINGER: Duration = Duration::from_secs(1);
const SHUTDOWN_PER_TREE: Duration = Duration::from_secs(5);
const READ_CHUNK: usize = 64 << 10;

pub struct ServerConfig {
    pub data_dir: PathBuf,
    /// The core beside the helper: who may connect under `Trust::CoreBeside`, and what is
    /// started again when a core vanishes.
    pub core_exe: PathBuf,
    pub dev: bool,
    pub trust: Trust,
    pub limits: Limits,
    pub restart: RestartRule,
    /// With no core connected this long, every child is ended and `serve` returns.
    pub no_core_exit: Duration,
}

/// Which program may connect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trust {
    /// `core_exe`, or its renamed `.old.exe`.
    CoreBeside,
    /// This program only; debug builds of the helper take it from `--trust`.
    Exe(PathBuf),
    /// This very process, for tests and a helper served in-process.
    ThisProcess,
}

struct Shared {
    engine: Arc<Engine>,
    token: String,
    build: String,
    data_dir: PathBuf,
    core_exe: PathBuf,
    trust: Trust,
    log: Log,
}

enum Outcome {
    Accepted(NamedPipeServer, u32),
    /// Refused, or gone before it said Hello.
    Free(NamedPipeServer),
    Ended(u64, End, NamedPipeServer),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Detached,
    Shutdown,
    Vanished,
    Replaced,
}

/// Runs the data folder's helper until a core says Shutdown or none has connected for
/// `no_core_exit`. Refuses to start while another process holds `helper.lock` or the pipe name.
pub async fn serve(cfg: ServerConfig) -> anyhow::Result<()> {
    fs::create_dir_all(&cfg.data_dir)
        .with_context(|| format!("making {}", cfg.data_dir.display()))?;
    let log = Log::open(&cfg.data_dir);
    let name = pipe_name(&cfg.data_dir);
    let refused = |err: anyhow::Error| {
        log.line(format_args!("not starting: {err:#}"));
        err
    };
    let _lock = files::lock(&cfg.data_dir).map_err(refused)?;
    let security = auth::PipeSecurity::new()
        .context("making the pipe's security")
        .map_err(refused)?;
    let instances = security
        .instances(&name)
        .with_context(|| format!("another program holds the pipe {name}"))
        .map_err(refused)?;
    let token = auth::new_token().map_err(refused)?;
    let build = files::own_build().map_err(refused)?;
    HelperFile {
        pid: std::process::id(),
        pipe: name.clone(),
        token: token.clone(),
        build: build.clone(),
        protocol: PROTOCOL,
    }
    .write(&cfg.data_dir)
    .context("writing helper.json")
    .map_err(refused)?;
    log.line(format_args!("started on {name}, build {build}"));

    let shared = Arc::new(Shared {
        engine: Engine::new(cfg.limits),
        token,
        build,
        data_dir: cfg.data_dir.clone(),
        core_exe: cfg.core_exe.clone(),
        trust: cfg.trust.clone(),
        log,
    });
    let mut tasks = JoinSet::new();
    for pipe in instances {
        tasks.spawn(listen(shared.clone(), pipe));
    }
    let mut watch = CoreWatch::new(cfg.restart, cfg.no_core_exit);
    let mut current = None;
    let mut connections = 0;
    loop {
        let restart_at = watch.restart_at();
        let give_up_at = watch.give_up_at();
        tokio::select! {
            done = tasks.join_next() => {
                let outcome = match done.expect("every instance is always in a task") {
                    Ok(outcome) => outcome,
                    Err(err) => {
                        shared.log.line(format_args!("a connection failed: {err}"));
                        let pipe = security.instance(&name, false).map_err(|err| {
                            shared.log.line(format_args!("no pipe instance in its place: {err}"));
                            err
                        })?;
                        tasks.spawn(listen(shared.clone(), pipe));
                        continue;
                    }
                };
                match outcome {
                    Outcome::Accepted(pipe, version) => {
                        connections += 1;
                        current = Some(connections);
                        watch.connected();
                        tasks.spawn(session(shared.clone(), connections, pipe, version));
                    }
                    Outcome::Free(pipe) => {
                        let _ = pipe.disconnect();
                        tasks.spawn(listen(shared.clone(), pipe));
                    }
                    Outcome::Ended(_, End::Shutdown, _) => {
                        shared.log.line("shut down by the core");
                        return Ok(());
                    }
                    Outcome::Ended(id, end, pipe) => {
                        if current == Some(id) {
                            current = None;
                            if end == End::Detached {
                                shared.log.line("the core detached");
                                watch.detached();
                            } else if watch.vanished() {
                                shared.log.line("the core went without a word; starting it again");
                            } else {
                                shared.log.line("the core went without a word; started too often to try again");
                            }
                        }
                        let _ = pipe.disconnect();
                        tasks.spawn(listen(shared.clone(), pipe));
                    }
                }
            }
            _ = sleep_until(restart_at.unwrap_or_else(far)), if restart_at.is_some() => {
                watch.restarting();
                match start_core(&cfg.core_exe, &cfg.data_dir, cfg.dev) {
                    Ok(pid) => shared.log.line(format_args!("started the core, pid {pid}")),
                    Err(err) => shared.log.line(format_args!(
                        "cannot start {}: {err}",
                        cfg.core_exe.display()
                    )),
                }
            }
            _ = sleep_until(give_up_at.unwrap_or_else(far)), if give_up_at.is_some() => {
                shared.log.line("no core for too long: ending every child");
                shared.engine.shutdown(SHUTDOWN_PER_TREE).await;
                let _ = HelperFile::remove(&cfg.data_dir);
                return Ok(());
            }
        }
    }
}

fn far() -> tokio::time::Instant {
    tokio::time::Instant::now() + Duration::from_secs(365 * 24 * 3600)
}

/// Waits for a client on a free instance and checks it: the program, then its Hello. A used
/// instance is disconnected before it comes here; a new one must not be, as a client can be on it
/// from the moment it is made.
async fn listen(shared: Arc<Shared>, mut pipe: NamedPipeServer) -> Outcome {
    if pipe.connect().await.is_err() {
        // A client that came and went before the connect; keep the loop from spinning.
        tokio::time::sleep(Duration::from_millis(50)).await;
        return Outcome::Free(pipe);
    }
    match greet(&shared, &mut pipe).await {
        Ok(version) => Outcome::Accepted(pipe, version),
        Err((code, why)) => {
            shared.log.line(format_args!("refused a connection: {why}"));
            let message = if code == codes::VERSION {
                why
            } else {
                "refused".to_string()
            };
            let error = FromHelper::Error {
                child: None,
                code: code.to_string(),
                message,
            };
            if send(&mut pipe, &error).await.is_ok() {
                linger(&mut pipe).await;
            }
            Outcome::Free(pipe)
        }
    }
}

/// The agreed protocol version, or the Error code and why.
async fn greet(shared: &Shared, pipe: &mut NamedPipeServer) -> Result<u32, (&'static str, String)> {
    let refused = |why: String| (codes::REFUSED, why);
    if let Some(why) = auth::refuse_caller(&shared.trust, &shared.core_exe, pipe) {
        return Err(refused(why));
    }
    let frame = timeout(HELLO_WAIT, read_frame_async(pipe))
        .await
        .map_err(|_| refused("no Hello in time".to_string()))?
        .map_err(|err| refused(format!("no Hello: {err}")))?;
    let Ok(ToHelper::Hello(hello)) = ToHelper::from_frame(frame) else {
        return Err(refused("the first frame was not a Hello".to_string()));
    };
    if hello.magic != MAGIC || hello.token != shared.token {
        return Err(refused("a wrong magic or token".to_string()));
    }
    negotiate(hello.versions, PROTOCOL).ok_or_else(|| {
        (
            codes::VERSION,
            format!(
                "the core speaks {:?}, the helper {PROTOCOL:?}",
                hello.versions
            ),
        )
    })
}

async fn send(pipe: &mut NamedPipeServer, message: &FromHelper) -> std::io::Result<()> {
    write_frame_async(pipe, &message.to_frame()).await?;
    pipe.flush().await
}

/// Reads until the client closes, at most `LINGER`.
async fn linger(pipe: &mut NamedPipeServer) {
    let mut sink = vec![0; READ_CHUNK];
    let _ = timeout(LINGER, async {
        while matches!(pipe.read(&mut sink).await, Ok(n) if n > 0) {}
    })
    .await;
}

/// Serves one core until it detaches, says Shutdown, vanishes or is replaced.
async fn session(shared: Arc<Shared>, id: u64, pipe: NamedPipeServer, version: u32) -> Outcome {
    let mut session = Session {
        outlet: shared.engine.open_outlet(),
        shared,
        pipe,
        read: Vec::new(),
    };
    let end = session.run(version).await;
    Outcome::Ended(id, end, session.pipe)
}

struct Session {
    shared: Arc<Shared>,
    pipe: NamedPipeServer,
    outlet: Outlet,
    /// Bytes read and not yet a whole frame.
    read: Vec<u8>,
}

impl Session {
    async fn run(&mut self, version: u32) -> End {
        let welcome = FromHelper::Welcome(Welcome {
            version,
            helper_build: self.shared.build.clone(),
            pid: std::process::id(),
            children: self.shared.engine.children(),
        });
        if send(&mut self.pipe, &welcome).await.is_err() {
            return End::Vanished;
        }
        loop {
            loop {
                match take_frame(&mut self.read) {
                    Ok(Some(frame)) => {
                        if let Some(end) = self.handle(frame).await {
                            return end;
                        }
                    }
                    Ok(None) => break,
                    Err(()) => return End::Vanished,
                }
            }
            self.read.reserve(READ_CHUNK);
            tokio::select! {
                read = self.pipe.read_buf(&mut self.read) => {
                    if !matches!(read, Ok(n) if n > 0) {
                        return End::Vanished;
                    }
                }
                record = self.outlet.recv() => {
                    let Some((child, record)) = record else {
                        if send(&mut self.pipe, &FromHelper::Replaced).await.is_ok() {
                            linger(&mut self.pipe).await;
                        }
                        return End::Replaced;
                    };
                    if send(&mut self.pipe, &FromHelper::Record { child, record }).await.is_err() {
                        return End::Vanished;
                    }
                }
            }
        }
    }

    /// Carries out one frame; `Some` when the session ends with it.
    async fn handle(&mut self, frame: Frame) -> Option<End> {
        let engine = &self.shared.engine;
        let child = frame.child;
        let failed = |err: EngineError| FromHelper::Error {
            child: Some(child),
            code: err.code().to_string(),
            message: err.to_string(),
        };
        let reply = match ToHelper::from_frame(frame) {
            Err(err) => Some(FromHelper::Error {
                child: (child != 0).then_some(child),
                code: match err {
                    MessageError::TooLarge(_) => codes::TOO_LARGE,
                    _ => codes::BAD_MESSAGE,
                }
                .to_string(),
                message: err.to_string(),
            }),
            Ok(ToHelper::Hello(_)) => Some(FromHelper::Error {
                child: None,
                code: codes::BAD_MESSAGE.to_string(),
                message: "a second Hello".to_string(),
            }),
            Ok(ToHelper::Spawn(spawn)) => {
                let key = spawn.key.clone();
                let engine = engine.clone();
                // Awaited before any record goes out, so Spawned comes before the child's first.
                Some(
                    match tokio::task::spawn_blocking(move || engine.spawn(spawn)).await {
                        Ok(Ok((child, pid))) => FromHelper::Spawned { key, child, pid },
                        Ok(Err(err)) => FromHelper::SpawnFailed {
                            key,
                            message: err.message,
                            not_found: err.not_found,
                        },
                        Err(err) => FromHelper::SpawnFailed {
                            key,
                            message: format!("the start failed: {err}"),
                            not_found: false,
                        },
                    },
                )
            }
            Ok(ToHelper::Write {
                child,
                after,
                tag,
                last,
                bytes,
            }) => engine
                .write(child, after, tag, last, bytes)
                .err()
                .map(failed),
            Ok(ToHelper::CloseStdin { child }) => engine.close_stdin(child).err().map(failed),
            Ok(ToHelper::Resize { child, cols, rows }) => {
                engine.resize(child, cols, rows).err().map(failed)
            }
            Ok(ToHelper::Kill { child }) => engine.kill(child).err().map(failed),
            Ok(ToHelper::Replay { child, from_seq }) => {
                self.outlet.replay(child, from_seq).err().map(failed)
            }
            // A child already forgotten needs no flow control and has nothing left to save.
            Ok(ToHelper::Consumed { child, seq }) => {
                let _ = engine.consumed(child, seq);
                None
            }
            Ok(ToHelper::Saved { child, seq }) => {
                let _ = engine.saved(child, seq);
                None
            }
            Ok(ToHelper::Detach) => return Some(End::Detached),
            Ok(ToHelper::Shutdown) => {
                // The pipe stays open until every child has ended, so the core can wait on it.
                engine.shutdown(SHUTDOWN_PER_TREE).await;
                let _ = HelperFile::remove(&self.shared.data_dir);
                return Some(End::Shutdown);
            }
        };
        match reply {
            Some(reply) if send(&mut self.pipe, &reply).await.is_err() => Some(End::Vanished),
            _ => None,
        }
    }
}

/// The first whole frame in `read`, taken out of it. `Err` for a length past the limit, after
/// which the stream cannot be followed.
fn take_frame(read: &mut Vec<u8>) -> Result<Option<Frame>, ()> {
    let Some(len) = read.get(..4) else {
        return Ok(None);
    };
    let len = u32::from_le_bytes(len.try_into().unwrap()) as usize;
    if len > MAX_FRAME {
        return Err(());
    }
    if read.len() < 4 + len {
        return Ok(None);
    }
    let frame = read_frame(&mut &read[..4 + len]).map_err(|_| ())?;
    read.drain(..4 + len);
    Ok(Some(frame))
}
