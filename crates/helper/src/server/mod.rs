//! The pipe a core reaches the helper through: who may connect, one core at a time, and what
//! happens when a core leaves. Each pipe instance is in one task at a time: listening and
//! checking a caller, or serving a core; it comes back to `serve` when that ends.

mod auth;
mod core_watch;
mod files;

use std::fs::{self, File};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::Context;
use feresa_helper_protocol::{
    Frame, FromHelper, HelperFile, MAGIC, MAX_FRAME, MessageError, PROTOCOL, SPARE_SECS, Slot,
    ToHelper, Welcome, codes, negotiate, read_frame, read_frame_async, write_frame_async,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::NamedPipeServer;
use tokio::sync::Notify;
use tokio::task::{AbortHandle, JoinSet};
use tokio::time::{sleep_until, timeout};

pub use self::core_watch::RestartRule;
use self::core_watch::{CoreWatch, start_core};
use self::files::Log;
use crate::engine::{
    Engine, EngineError, Limits, Outlet, StoodBy, Successor, take_from_predecessor,
};

const HELLO_WAIT: Duration = Duration::from_secs(5);
/// How long a last frame gets to be read before the instance is disconnected, which would
/// throw it away.
const LINGER: Duration = Duration::from_secs(1);
const SHUTDOWN_PER_TREE: Duration = Duration::from_secs(5);
/// How long the names may still be held by the helper that just let go of them.
const NAMES_WAIT: Duration = Duration::from_secs(5);
const NAMES_AGAIN: Duration = Duration::from_millis(5);
/// How long a core that asked for a hand-over has to connect to the new helper.
const CORE_BACK: Duration = Duration::from_secs(10);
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
    pub slot: Slot,
    /// The versions it speaks, `[min, max]`.
    pub protocol: [u32; 2],
    /// The program the children are handed to when a core asks for it.
    pub successor: PathBuf,
    /// How long this helper stands by after a hand-over, to go on should the new one die.
    pub spare: Duration,
}

impl ServerConfig {
    /// The data folder's main helper, with everything as it is outside of tests.
    pub fn new(data_dir: PathBuf, core_exe: PathBuf, trust: Trust) -> ServerConfig {
        ServerConfig {
            successor: core_exe.with_file_name("feresa-helper.exe"),
            data_dir,
            core_exe,
            dev: false,
            trust,
            limits: Limits::default(),
            restart: RestartRule::default(),
            no_core_exit: Duration::from_secs(30 * 60),
            slot: Slot::Main,
            protocol: PROTOCOL,
            spare: Duration::from_secs(SPARE_SECS),
        }
    }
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
    protocol: [u32; 2],
    log: Log,
    slot: Mutex<Slot>,
    /// A core asked this helper to take the main name.
    take_main_name: Notify,
}

impl Shared {
    fn slot(&self) -> Slot {
        *self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn remove_file(&self) {
        let _ = HelperFile::remove_in(&self.data_dir, self.slot());
    }
}

/// One instance of the pipe, and the slot whose name it has.
struct Instance {
    pipe: NamedPipeServer,
    slot: Slot,
}

enum Outcome {
    Accepted(Instance, u32),
    /// Refused, or gone before it said Hello.
    Free(Instance),
    Ended(u64, End, Instance),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Detached,
    Shutdown,
    Vanished,
    Replaced,
    HandOver,
}

/// Runs the data folder's helper until a core says Shutdown, none has connected for
/// `no_core_exit`, or another helper has taken over. Refuses to start while another process holds
/// the slot's lock or pipe name.
pub async fn serve(cfg: ServerConfig) -> anyhow::Result<()> {
    fs::create_dir_all(&cfg.data_dir)
        .with_context(|| format!("making {}", cfg.data_dir.display()))?;
    let log = Log::open(&cfg.data_dir);
    let started = async {
        let build = files::own_build()?;
        let names = Names::take(&cfg.data_dir, cfg.slot)?;
        let token = auth::new_token()?;
        Ok((build, names, token))
    };
    let (build, names, token) = started.await.map_err(|err: anyhow::Error| {
        log.line(format_args!("not starting: {err:#}"));
        err
    })?;
    let engine = Engine::new(cfg.limits);
    run(cfg, log, engine, token, build, names, false).await
}

/// `serve`, for a helper started by the one it takes over from.
pub async fn succeed(cfg: ServerConfig) -> anyhow::Result<()> {
    let log = Log::open(&cfg.data_dir);
    let build = files::own_build()?;
    let (limits, own) = (cfg.limits, build.clone());
    let taken = tokio::task::spawn_blocking(move || {
        let taken = take_from_predecessor(limits, &own)?;
        taken.names_free();
        std::io::Result::Ok(taken)
    });
    let taken = taken.await?.map_err(|err| {
        log.line(format_args!("cannot take over: {err}"));
        err
    })?;
    match Names::take_soon(&cfg.data_dir, cfg.slot).await {
        Ok(names) => run(cfg, log, taken.engine, taken.token, build, names, true).await,
        Err(err) => {
            // The helper before this one goes on with the children once this one has ended.
            taken.engine.give_away();
            log.line(format_args!("cannot take over: {err:#}"));
            Err(err)
        }
    }
}

/// What only one helper of a slot has: the lock and the pipe's name.
struct Names {
    slot: Slot,
    _lock: File,
    security: auth::PipeSecurity,
    instances: Vec<NamedPipeServer>,
}

impl Names {
    fn take(data_dir: &std::path::Path, slot: Slot) -> anyhow::Result<Names> {
        let lock = files::lock(data_dir, slot)?;
        let security = auth::PipeSecurity::new().context("making the pipe's security")?;
        let name = slot.pipe(data_dir);
        let instances = security
            .instances(&name)
            .with_context(|| format!("another program holds the pipe {name}"))?;
        Ok(Names {
            slot,
            _lock: lock,
            security,
            instances,
        })
    }

    async fn take_soon(data_dir: &std::path::Path, slot: Slot) -> anyhow::Result<Names> {
        let deadline = tokio::time::Instant::now() + NAMES_WAIT;
        loop {
            match Names::take(data_dir, slot) {
                Ok(names) => return Ok(names),
                Err(err) if tokio::time::Instant::now() >= deadline => return Err(err),
                Err(_) => tokio::time::sleep(NAMES_AGAIN).await,
            }
        }
    }
}

/// Serves cores under `names`, handing over when one asks and going on when that comes to nothing.
async fn run(
    cfg: ServerConfig,
    log: Log,
    engine: Arc<Engine>,
    token: String,
    build: String,
    mut names: Names,
    took_over: bool,
) -> anyhow::Result<()> {
    let shared = Arc::new(Shared {
        engine,
        token,
        build,
        data_dir: cfg.data_dir.clone(),
        core_exe: cfg.core_exe.clone(),
        trust: cfg.trust.clone(),
        protocol: cfg.protocol,
        log,
        slot: Mutex::new(names.slot),
        take_main_name: Notify::new(),
    });
    let mut core_is_due = took_over;
    let mut is_first = true;
    loop {
        if let Err(err) = shared.announce_soon(names.slot).await {
            if took_over && is_first {
                // The helper before this one goes on with the children once this one has ended.
                shared.engine.give_away();
            }
            shared
                .log
                .line(format_args!("cannot be found by a core: {err:#}"));
            return Err(err);
        }
        is_first = false;
        shared.log.line(format_args!(
            "{} on {}, build {}",
            if core_is_due { "took over" } else { "started" },
            names.slot.pipe(&cfg.data_dir),
            shared.build
        ));
        shared.engine.serving();
        let Some(successor) = serve_cores(&cfg, &shared, names, core_is_due).await? else {
            return Ok(());
        };
        shared.log.line(format_args!(
            "handed over to the helper {}; nobody read for {:.2} ms",
            successor.pid,
            successor.gap.as_secs_f64() * 1000.0
        ));
        let (engine, spare) = (shared.engine.clone(), cfg.spare);
        match tokio::task::spawn_blocking(move || engine.stand_by(successor, spare)).await? {
            StoodBy::Over => return Ok(()),
            StoodBy::TakenBack => {
                shared
                    .log
                    .line("the new helper is gone; going on with every child");
                names = Names::take_soon(&cfg.data_dir, shared.slot()).await?;
                core_is_due = true;
            }
        }
    }
}

impl Shared {
    fn announce(&self, slot: Slot) -> anyhow::Result<()> {
        HelperFile {
            pid: std::process::id(),
            pipe: slot.pipe(&self.data_dir),
            token: self.token.clone(),
            build: self.build.clone(),
            protocol: self.protocol,
        }
        .write_in(&self.data_dir, slot)
        .context("writing the helper's file")
    }

    /// `announce`, waiting out whatever holds the file for a moment.
    async fn announce_soon(&self, slot: Slot) -> anyhow::Result<()> {
        let deadline = tokio::time::Instant::now() + NAMES_WAIT;
        loop {
            match self.announce(slot) {
                Err(_) if tokio::time::Instant::now() < deadline => {
                    tokio::time::sleep(NAMES_AGAIN).await;
                }
                done => return done,
            }
        }
    }

    /// Takes the main name once the helper that had it is gone.
    async fn take_main(&self) -> anyhow::Result<Names> {
        let names = Names::take_soon(&self.data_dir, Slot::Main).await?;
        self.announce_soon(Slot::Main).await?;
        let _ = HelperFile::remove_in(&self.data_dir, Slot::Second);
        *self.slot.lock().unwrap_or_else(PoisonError::into_inner) = Slot::Main;
        Ok(names)
    }
}

fn successor_args(cfg: &ServerConfig, slot: Slot) -> Vec<String> {
    let mut args = vec![
        "--data-dir".to_string(),
        cfg.data_dir.to_string_lossy().into_owned(),
        "--successor".to_string(),
    ];
    if cfg.dev {
        args.push("--dev".to_string());
    }
    if slot == Slot::Second {
        args.push("--second".to_string());
    }
    if let Trust::Exe(exe) = &cfg.trust {
        args.extend(["--trust".to_string(), exe.to_string_lossy().into_owned()]);
    }
    args
}

/// Returns the helper that has every child now, with the names let go; None when this one is to
/// end.
async fn serve_cores(
    cfg: &ServerConfig,
    shared: &Arc<Shared>,
    mut names: Names,
    core_is_due: bool,
) -> anyhow::Result<Option<Successor>> {
    let mut tasks = JoinSet::new();
    let mut listening: Vec<AbortHandle> = Vec::new();
    for pipe in std::mem::take(&mut names.instances) {
        let slot = names.slot;
        listening.push(tasks.spawn(listen(shared.clone(), Instance { pipe, slot })));
    }
    let mut watch = CoreWatch::new(cfg.restart, cfg.no_core_exit);
    if core_is_due {
        watch.expected(CORE_BACK);
    }
    let mut current = None;
    let mut connections = 0;
    loop {
        let restart_at = watch.restart_at();
        let give_up_at = watch.give_up_at();
        tokio::select! {
            done = tasks.join_next() => {
                let outcome = match done.expect("every instance is always in a task") {
                    Ok(outcome) => outcome,
                    Err(err) if err.is_cancelled() => continue,
                    Err(err) => {
                        shared.log.line(format_args!("a connection failed: {err}"));
                        let slot = names.slot;
                        let name = slot.pipe(&cfg.data_dir);
                        let pipe = names.security.instance(&name, false).map_err(|err| {
                            shared.log.line(format_args!("no pipe instance in its place: {err}"));
                            err
                        })?;
                        listening.push(tasks.spawn(listen(shared.clone(), Instance { pipe, slot })));
                        continue;
                    }
                };
                let free = match outcome {
                    Outcome::Accepted(instance, version) => {
                        connections += 1;
                        current = Some(connections);
                        watch.connected();
                        tasks.spawn(session(shared.clone(), connections, instance, version));
                        continue;
                    }
                    Outcome::Free(instance) => instance,
                    Outcome::Ended(_, End::Shutdown, _) => {
                        shared.log.line("shut down by the core");
                        return Ok(None);
                    }
                    Outcome::Ended(id, End::HandOver, mut instance) => {
                        let exe = cfg.successor.clone();
                        let args = successor_args(cfg, names.slot);
                        let of = shared.clone();
                        let passed = tokio::task::spawn_blocking(move || {
                            of.engine.hand_over(&exe, &args, &of.token)
                        });
                        match passed.await? {
                            Ok(successor) => {
                                tasks.shutdown().await;
                                return Ok(Some(successor));
                            }
                            Err(why) => {
                                shared.log.line(format_args!("cannot hand over: {why}"));
                                let error = FromHelper::Error {
                                    child: None,
                                    code: codes::NOT_HANDED_OVER.to_string(),
                                    message: why,
                                };
                                if send(&mut instance.pipe, &error).await.is_ok() {
                                    linger(&mut instance.pipe).await;
                                }
                                if current == Some(id) {
                                    current = None;
                                    watch.detached();
                                    watch.expected(CORE_BACK);
                                }
                                instance
                            }
                        }
                    }
                    Outcome::Ended(id, end, instance) => {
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
                        instance
                    }
                };
                let _ = free.pipe.disconnect();
                // One with the name this helper had before is not needed any more.
                if free.slot == names.slot {
                    listening.push(tasks.spawn(listen(shared.clone(), free)));
                    listening.retain(|task| !task.is_finished());
                }
            }
            () = shared.take_main_name.notified(), if names.slot == Slot::Second => {
                match shared.take_main().await {
                    Ok(main) => {
                        names = main;
                        for task in listening.drain(..) {
                            task.abort();
                        }
                        for pipe in std::mem::take(&mut names.instances) {
                            let slot = names.slot;
                            listening.push(tasks.spawn(listen(shared.clone(), Instance { pipe, slot })));
                        }
                        shared.log.line("took the main name");
                    }
                    Err(err) => shared.log.line(format_args!("cannot take the main name: {err:#}")),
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
                shared.remove_file();
                return Ok(None);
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
async fn listen(shared: Arc<Shared>, mut instance: Instance) -> Outcome {
    let pipe = &mut instance.pipe;
    if pipe.connect().await.is_err() {
        // Keeps a connect that goes on failing from spinning the loop.
        tokio::time::sleep(Duration::from_millis(50)).await;
        return Outcome::Free(instance);
    }
    match greet(&shared, pipe).await {
        Ok(version) => Outcome::Accepted(instance, version),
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
            if send(pipe, &error).await.is_ok() {
                linger(pipe).await;
            }
            Outcome::Free(instance)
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
    negotiate(hello.versions, shared.protocol).ok_or_else(|| {
        (
            codes::VERSION,
            format!(
                "the core speaks {:?}, the helper {:?}",
                hello.versions, shared.protocol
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
async fn session(shared: Arc<Shared>, id: u64, instance: Instance, version: u32) -> Outcome {
    let mut session = Session {
        outlet: shared.engine.open_outlet(),
        shared,
        pipe: instance.pipe,
        read: Vec::new(),
    };
    let end = session.run(version).await;
    let slot = instance.slot;
    let pipe = session.pipe;
    Outcome::Ended(id, end, Instance { pipe, slot })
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
            Ok(ToHelper::HandOver) => return Some(End::HandOver),
            Ok(ToHelper::TakeMainName) => {
                self.shared.take_main_name.notify_one();
                None
            }
            Ok(ToHelper::Shutdown) => {
                // The pipe stays open until every child has ended, so the core can wait on it.
                engine.shutdown(SHUTDOWN_PER_TREE).await;
                self.shared.remove_file();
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
