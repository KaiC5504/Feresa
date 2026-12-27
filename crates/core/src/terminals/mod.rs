//! Each terminal is a shell on a console in the host. Its output comes back as numbered records,
//! kept as scrollback and sent, coalesced, to the connections attached to it. The log on disk
//! carries the seq of the last record it holds, so a core that takes over a running shell asks
//! the host for the records after it.

mod children;

use std::collections::HashMap;
use std::ffi::OsString;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use std::{env, fs, io, mem};

use feresa_agents::host::{
    ChildControl, ChildInfo, ChildKey, Mode, Record, RecordBody, SpawnSpec, WriteError,
};
use feresa_protocol::{
    OnTerminalChanged, OnTerminalOutput, OnTerminalRemoved, RpcError, Session, SessionId, Terminal,
    TerminalAttach, TerminalId, TerminalOutput, TerminalRemoved, TerminalStatus,
};
use futures_util::future::join_all;
use tokio::sync::{Notify, mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::Core;
use crate::events::{Conn, ConnId, event_frame};
use crate::live::{Owner, terminal_tag};
use crate::paths::{loses_an_end, plain};
use crate::programs::Quick;
use crate::router::{bad_request, blocking, internal, not_found, unavailable};
use crate::store::{sessions, terminals as store};

const TITLE: &str = "Terminal";
/// Windows refuses to start a program in a folder with a longer path.
const LONGEST_START: usize = 258;
/// At most one `terminal.output` per terminal this often, so a 144-240 Hz screen gets fresh
/// output every frame...
const COALESCE: Duration = Duration::from_millis(4);
/// ...unless this much output is waiting.
const FLUSH_BYTES: usize = 64 * 1024;
const SCROLLBACK_CHARS: usize = 1_000_000;
const SAVE_EVERY: Duration = Duration::from_secs(2);
const START_SIZE: (u16, u16) = (80, 24);
const SHELL_END: Duration = Duration::from_secs(5);
/// The console is opened asking to inherit the cursor, so its first output asks where the
/// cursor is, and the shell waits until it hears back. The core answers as the shell's initial
/// input, since no client may be attached, and keeps the question from the clients, whose
/// answer would arrive late and reach the shell as typing.
const CURSOR_QUESTION: &[u8] = b"\x1b[6n";
/// The first line of a log that knows which shell it came from: the shell's key, the seq of its
/// last record in the log, and the bytes of a character not finished at that record, in hex.
/// A log without it is plain text.
const LOG_HEADER: &str = "\x01feresa-log 2 ";

/// Every terminal of every session, the stored ones included.
pub struct Terminals {
    dir: PathBuf,
    registry: Arc<Mutex<HashMap<TerminalId, Arc<Term>>>>,
}

impl Terminals {
    /// Scrollback is written to `dir`, one `<id>.log` per terminal.
    pub(crate) fn new(dir: PathBuf) -> Terminals {
        Terminals {
            dir,
            registry: Arc::default(),
        }
    }

    /// Takes in the stored terminals and detaches dropped connections everywhere. A terminal
    /// whose shell the host still runs carries on with it; the others have no shell until one
    /// is attached or typed into. A shell left running in a session that is not here is ended.
    pub(crate) async fn start(&self, core: &Arc<Core>) -> anyhow::Result<()> {
        let registry = self.registry.clone();
        core.events.on_disconnect(move |conn| {
            for term in lock(&registry).values() {
                term.detach(conn);
            }
        });
        let stored = core
            .store
            .call(|db| {
                store::all(db)?
                    .into_iter()
                    .map(|terminal| Ok((sessions::runs_here(db, &terminal.session_id)?, terminal)))
                    .collect::<anyhow::Result<Vec<_>>>()
            })
            .await?;
        for (here, terminal) in stored {
            let child = core
                .live
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .and_then(|live| live.terminals.get(&terminal.id).cloned());
            let term = Term::new(terminal, &self.dir, true);
            lock(&self.registry).insert(term.id.clone(), term.clone());
            if let Some(info) = child {
                term.take_back(core, info).await;
                if !here {
                    let core = core.clone();
                    tokio::spawn(async move { term.end(&core, Instant::now() + SHELL_END).await });
                }
            }
        }
        Ok(())
    }

    pub fn list(&self, session_id: &SessionId) -> Vec<Terminal> {
        let mut terminals: Vec<Terminal> = lock(&self.registry)
            .values()
            .filter(|term| &term.session_id == session_id)
            .map(|term| term.record())
            .collect();
        terminals.sort_by(|a, b| (a.created_ms, &a.id.0).cmp(&(b.created_ms, &b.id.0)));
        terminals
    }

    /// On `host` when there is one, else a shell here, which runs the file `run` first.
    pub async fn create(
        &self,
        core: &Arc<Core>,
        session: &Session,
        host: Option<String>,
        run: Option<PathBuf>,
    ) -> Result<Terminal, RpcError> {
        let program = match &host {
            Some(_) => core.config.ssh.exe.to_string_lossy().into_owned(),
            None => blocking(shell_program).await?,
        };
        let name = match (&host, run.as_deref().and_then(Path::file_name)) {
            (Some(host), _) => host.clone(),
            (None, Some(file)) => file.to_string_lossy().into_owned(),
            (None, None) => TITLE.to_owned(),
        };
        let session_id = session.id.clone();
        let terminal = core
            .store
            .call(move |db| store::create(db, &session_id, &program, host.as_deref(), &name))
            .await
            .map_err(internal)?
            .ok_or_else(|| not_found("That session does not exist."))?;
        let term = Term::new(terminal, &self.dir, false);
        lock(&self.registry).insert(term.id.clone(), term.clone());
        if let Err(err) = term.start(core, run.as_deref()).await {
            // Whatever goes wrong in here is logged where it happens.
            let _ = self.close(core, &term.id).await;
            return Err(err);
        }
        Ok(term.record())
    }

    /// Subscribes `conn` to the terminal's output. A stored terminal gets a fresh shell under
    /// its scrollback on its first attach.
    pub async fn attach(
        &self,
        core: &Arc<Core>,
        id: &TerminalId,
        conn: Conn,
    ) -> Result<TerminalAttach, RpcError> {
        let term = self.get(id)?;
        core.session_here(&term.session_id).await?;
        term.load_scrollback().await?;
        if term.restored() {
            term.start(core, None).await?;
        }
        let scrollback = term.subscribe(conn);
        Ok(TerminalAttach {
            terminal: term.record(),
            scrollback,
        })
    }

    pub fn detach(&self, id: &TerminalId, conn: ConnId) {
        if let Some(term) = lock(&self.registry).get(id) {
            term.detach(conn);
        }
    }

    /// Queues `data` before returning, so input keeps the order it was sent in. An exited
    /// terminal gets a fresh shell, which the input goes to.
    pub fn input(
        &self,
        core: &Arc<Core>,
        id: &TerminalId,
        data: &str,
    ) -> impl Future<Output = Result<(), RpcError>> + Send + use<> {
        let term = self.get(id);
        if let Ok(term) = &term {
            term.write(data);
        }
        let core = core.clone();
        async move {
            let term = term?;
            if term.exited() {
                term.start(&core, None).await?;
            }
            Ok(())
        }
    }

    pub fn resize(&self, id: &TerminalId, cols: u16, rows: u16) -> Result<(), RpcError> {
        if cols == 0 || rows == 0 {
            return Err(bad_request(
                "A terminal needs at least one column and one row.",
            ));
        }
        self.get(id)?.resize(cols, rows);
        Ok(())
    }

    /// Kills the shell and everything it started, and removes the terminal with its scrollback.
    pub async fn close(&self, core: &Arc<Core>, id: &TerminalId) -> Result<(), RpcError> {
        let term = lock(&self.registry)
            .remove(id)
            .ok_or_else(|| not_found("That terminal does not exist."))?;
        remove(core, term).await
    }

    pub async fn close_session(&self, core: &Arc<Core>, id: &SessionId) -> Result<(), RpcError> {
        let terms: Vec<Arc<Term>> = lock(&self.registry)
            .extract_if(|_, term| &term.session_id == id)
            .map(|(_, term)| term)
            .collect();
        // Each one is out of the registry already, so all are removed even after a failure.
        let mut first_error = None;
        for term in terms {
            if let Err(err) = remove(core, term).await {
                first_error.get_or_insert(err);
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    pub(crate) fn session_of(&self, id: &TerminalId) -> Result<SessionId, RpcError> {
        Ok(self.get(id)?.session_id.clone())
    }

    /// The session's terminals whose shell is running a program.
    pub fn busy(&self, id: &SessionId) -> Vec<Terminal> {
        let shells: Vec<(Arc<Term>, u32)> = self
            .in_session(id)
            .into_iter()
            .filter_map(|term| {
                let pid = lock(&term.run).pid?;
                Some((term, pid))
            })
            .collect();
        if shells.is_empty() {
            return Vec::new();
        }
        let parents = children::parents();
        if let Err(err) = &parents {
            tracing::error!("cannot tell which shells are busy, so all count as it: {err}");
        }
        shells
            .into_iter()
            .filter(|(_, pid)| {
                parents
                    .as_ref()
                    .map_or(true, |parents| parents.contains(pid))
            })
            .map(|(term, _)| term.record())
            .collect()
    }

    /// Ends the session's shells with everything they started and writes their scrollback; the
    /// terminals stay. Only for a session that is locked, where no fresh shell can start after.
    pub async fn end_session(
        &self,
        core: &Arc<Core>,
        id: &SessionId,
        deadline: Instant,
    ) -> Result<(), RpcError> {
        if core.session(id).await?.place.is_here() {
            return Err(internal(anyhow::anyhow!(
                "the shells of a session that runs here were to be ended"
            )));
        }
        let terms = self.in_session(id);
        let ended = join_all(terms.iter().map(|term| term.end(core, deadline))).await;
        save_all(terms).await;
        if ended.into_iter().all(|ended| ended) {
            Ok(())
        } else {
            Err(unavailable(
                "A terminal in this session did not close in time.",
            ))
        }
    }

    fn in_session(&self, id: &SessionId) -> Vec<Arc<Term>> {
        lock(&self.registry)
            .values()
            .filter(|term| &term.session_id == id)
            .cloned()
            .collect()
    }

    /// Forgets the terminals of a session that is not here, whose stored copies are about to be
    /// written anew. Their shells have ended.
    pub(crate) fn let_go(&self, id: &SessionId) {
        lock(&self.registry).retain(|_, term| {
            let stays = &term.session_id != id;
            if !stays {
                term.stop();
            }
            stays
        });
    }

    /// Takes in the stored terminals of a session after `let_go`.
    pub(crate) async fn take_in(&self, core: &Core, id: &SessionId) -> anyhow::Result<()> {
        let (session, registry, dir) = (id.clone(), self.registry.clone(), self.dir.clone());
        core.commit(move |db, out| {
            for terminal in store::of_session(db, &session)? {
                let term = Term::new(terminal, &dir, true);
                out.broadcast::<OnTerminalChanged>(&term.record());
                lock(&registry).insert(term.id.clone(), term);
            }
            Ok(())
        })
        .await
    }

    /// Kills every shell and writes each terminal's scrollback.
    pub async fn shutdown(&self) {
        let terms: Vec<Arc<Term>> = lock(&self.registry).drain().map(|(_, t)| t).collect();
        for term in &terms {
            if let Some(shell) = term.stop() {
                shell.kill();
            }
        }
        save_all(terms).await;
    }

    /// Writes each terminal's scrollback and tells the host it is saved, leaving every shell
    /// running for the next core to take back. Nothing is taken in after this.
    pub async fn handover(&self) {
        let terms: Vec<Arc<Term>> = lock(&self.registry).drain().map(|(_, t)| t).collect();
        for term in &terms {
            term.stop();
            let reader = lock(&term.reader).take();
            if let Some(reader) = reader {
                reader.abort();
                let _ = reader.await;
            }
        }
        save_all(terms).await;
    }

    fn get(&self, id: &TerminalId) -> Result<Arc<Term>, RpcError> {
        lock(&self.registry)
            .get(id)
            .cloned()
            .ok_or_else(|| not_found("That terminal does not exist."))
    }
}

async fn save_all(terms: Vec<Arc<Term>>) {
    let saved = tokio::task::spawn_blocking(move || {
        for term in &terms {
            term.save();
        }
    })
    .await;
    if let Err(err) = saved {
        tracing::error!("writing the terminals' scrollback failed: {err}");
    }
}

/// `pwsh.exe` from PATH, else Windows PowerShell.
pub(crate) fn shell_program() -> String {
    ["pwsh.exe", "powershell.exe"]
        .into_iter()
        .find_map(on_path)
        .and_then(|path| path.into_os_string().into_string().ok())
        .unwrap_or_else(|| "powershell.exe".to_owned())
}

/// The folder is said again because the owner's profile, which runs before this, may leave it, and
/// the shell may have started above it.
fn run_line(file: &Path, folder: &Path) -> String {
    let quoted = |text: &str| {
        let mut out = String::from("'");
        for c in text.chars() {
            // PowerShell takes the curly ones for a plain quote.
            if matches!(c, '\'' | '\u{2018}'..='\u{201b}') {
                out.push(c);
            }
            out.push(c);
        }
        out + "'"
    };
    let to_folder = format!(
        "Set-Location -LiteralPath {}",
        quoted(&folder.to_string_lossy())
    );
    let batch = file
        .extension()
        .is_some_and(|kind| kind.eq_ignore_ascii_case("cmd") || kind.eq_ignore_ascii_case("bat"));
    if !batch || !folder.to_string_lossy().starts_with(r"\\") {
        return format!("{to_folder}; & {}", quoted(&file.to_string_lossy()));
    }
    // `cmd` works in no folder on a server, but in the one of Windows instead. `pushd` gives the
    // folder a drive letter; the second `cmd` lets a script that ends its own still get to `popd`.
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let line = format!(
        r#"pushd "{}" && (cmd /c ^"".\{name}"^" & popd)"#,
        folder.display()
    );
    format!(
        "Set-Location -LiteralPath $env:SystemRoot; try {{ & cmd.exe /c {} }} finally {{ {to_folder} }}",
        quoted(&line)
    )
}

/// The folder, or the nearest one above it that Windows lets a program start in.
fn start_folder(folder: &Path) -> &Path {
    let fits = |path: &&Path| path.to_string_lossy().encode_utf16().count() <= LONGEST_START;
    folder.ancestors().find(fits).unwrap_or(folder)
}

/// A folder on a server without the `\\?\UNC` its project is kept with, unless it is another one
/// without it or Windows starts nothing there.
fn as_people_write_it(folder: PathBuf) -> PathBuf {
    let on_server = folder.to_string_lossy().starts_with(r"\\?\UNC\");
    if !on_server || loses_an_end(&folder) {
        return folder;
    }
    let short = plain(folder.clone());
    if start_folder(&short) == short {
        short
    } else {
        folder
    }
}

fn on_path(name: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

async fn remove(core: &Core, term: Arc<Term>) -> Result<(), RpcError> {
    if let Some(shell) = term.stop() {
        shell.kill();
    }
    // Ending the job only starts the shell's end, and a shell still ending keeps the session's
    // folder in use, which deleting the session removes next.
    let ended = async {
        // Fails only when the sender is gone, and `term` holds it.
        let _ = term.live.subscribe().wait_for(|live| *live == 0).await;
        core.end_left(&Owner::Terminal(term.id.clone())).await
    };
    if !tokio::time::timeout(SHELL_END, ended)
        .await
        .unwrap_or(false)
    {
        tracing::warn!(terminal = %term.id.0, "the shell did not end in time");
    }
    let id = term.id.clone();
    core.commit(move |db, out| {
        store::delete(db, &id)?;
        out.broadcast::<OnTerminalRemoved>(&TerminalRemoved { terminal_id: id });
        Ok(())
    })
    .await
    .map_err(internal)?;
    blocking(move || term.remove_log()).await
}

/// Broadcasts the terminal as it is when the database is next free, so a change can never
/// arrive after its `terminal.removed`.
async fn announce(core: &Core, term: Arc<Term>) {
    let announced = core
        .commit(move |_, out| {
            if let Some(terminal) = term.record_unless_gone() {
                out.broadcast::<OnTerminalChanged>(&terminal);
            }
            Ok(())
        })
        .await;
    if let Err(err) = announced {
        tracing::error!("announcing a terminal failed: {err:#}");
    }
}

struct Term {
    id: TerminalId,
    session_id: SessionId,
    title: String,
    shell: String,
    host: Option<String>,
    created_ms: i64,
    log: PathBuf,
    run: Mutex<Run>,
    out: Mutex<Out>,
    /// Held while a shell starts, so two callers cannot start two.
    starting: tokio::sync::Mutex<()>,
    /// Tells the pump output is waiting.
    wake: Notify,
    pump: Mutex<Option<JoinHandle<()>>>,
    /// Takes in the current shell's records.
    reader: Mutex<Option<JoinHandle<()>>>,
    /// Shells started whose process has not exited yet.
    live: watch::Sender<usize>,
    /// Set once the log is deleted, and held while it is written, so a late write cannot bring
    /// it back.
    log_removed: Mutex<bool>,
}

struct Run {
    status: TerminalStatus,
    exit_code: Option<i32>,
    /// Counts shells started, so a shell that ended cannot touch the one after it.
    generation: u64,
    shell: Option<ChildControl>,
    /// The running shell's.
    pid: Option<u32>,
    /// Keeps Windows from slowing down what it starts.
    quick: Option<Arc<Quick>>,
    size: (u16, u16),
    /// Input sent while no shell runs, for the next one.
    waiting: String,
    /// Stored by an earlier core and not started since.
    restored: bool,
    /// Closed, or the core is stopping: nothing more is started or announced.
    gone: bool,
}

struct Out {
    /// Read but not yet sent.
    pending: String,
    scrollback: Scrollback,
    /// The stored scrollback has been read in.
    loaded: bool,
    /// The scrollback or its seq changed since it was last written.
    dirty: bool,
    attached: HashMap<ConnId, Conn>,
    /// The shell whose records the scrollback holds, the last of them taken in, and the start of
    /// a character that record cut off.
    key: Option<ChildKey>,
    control: Option<ChildControl>,
    seq: u64,
    decoder: Utf8Decoder,
}

/// A log as read back: where it was saved, when it says, and its text.
#[derive(Debug, PartialEq, Eq)]
struct Log {
    saved: Option<(String, u64, Vec<u8>)>,
    text: String,
}

impl Term {
    fn new(terminal: Terminal, dir: &Path, restored: bool) -> Arc<Term> {
        Arc::new(Term {
            log: dir.join(format!("{}.log", terminal.id.0)),
            id: terminal.id,
            session_id: terminal.session_id,
            title: terminal.title,
            shell: terminal.shell,
            host: terminal.host,
            created_ms: terminal.created_ms,
            run: Mutex::new(Run {
                status: TerminalStatus::Exited,
                exit_code: None,
                generation: 0,
                shell: None,
                pid: None,
                quick: None,
                size: START_SIZE,
                waiting: String::new(),
                restored,
                gone: false,
            }),
            out: Mutex::new(Out {
                pending: String::new(),
                scrollback: Scrollback::default(),
                loaded: !restored,
                dirty: false,
                attached: HashMap::new(),
                key: None,
                control: None,
                seq: 0,
                decoder: Utf8Decoder::default(),
            }),
            starting: tokio::sync::Mutex::new(()),
            wake: Notify::new(),
            pump: Mutex::new(None),
            reader: Mutex::new(None),
            live: watch::Sender::new(0),
            log_removed: Mutex::new(false),
        })
    }

    fn record(&self) -> Terminal {
        let run = lock(&self.run);
        Terminal {
            id: self.id.clone(),
            session_id: self.session_id.clone(),
            title: self.title.clone(),
            shell: self.shell.clone(),
            host: self.host.clone(),
            status: run.status,
            exit_code: run.exit_code,
            created_ms: self.created_ms,
        }
    }

    fn record_unless_gone(&self) -> Option<Terminal> {
        let gone = lock(&self.run).gone;
        (!gone).then(|| self.record())
    }

    fn restored(&self) -> bool {
        lock(&self.run).restored
    }

    fn exited(&self) -> bool {
        let run = lock(&self.run);
        run.status == TerminalStatus::Exited && !run.gone
    }

    fn write(&self, data: &str) {
        let mut run = lock(&self.run);
        let written = match &run.shell {
            Some(shell) => shell.write(0, "", data.as_bytes()),
            None => Err(WriteError::Gone),
        };
        match written {
            Ok(()) => {}
            Err(WriteError::Gone) => run.waiting.push_str(data),
            Err(err) => tracing::warn!(terminal = %self.id.0, "typing was lost: {err}"),
        }
    }

    fn resize(&self, cols: u16, rows: u16) {
        let mut run = lock(&self.run);
        run.size = (cols, rows);
        if let Some(shell) = &run.shell {
            shell.resize(cols, rows);
        }
    }

    /// The scrollback so far; `conn` gets every `terminal.output` after it.
    fn subscribe(&self, conn: Conn) -> String {
        let mut out = lock(&self.out);
        let scrollback = out.scrollback.text();
        out.attached.insert(conn.id(), conn);
        scrollback
    }

    fn detach(&self, conn: ConnId) {
        lock(&self.out).attached.remove(&conn);
    }

    /// Blocks.
    fn read_log(&self) -> Log {
        match fs::read(&self.log) {
            Ok(bytes) => parse_log(&bytes),
            Err(err) => {
                if err.kind() != io::ErrorKind::NotFound {
                    tracing::warn!(terminal = %self.id.0, "cannot read the scrollback: {err}");
                }
                Log {
                    saved: None,
                    text: String::new(),
                }
            }
        }
    }

    async fn load_scrollback(self: &Arc<Self>) -> Result<(), RpcError> {
        if lock(&self.out).loaded {
            return Ok(());
        }
        let term = self.clone();
        blocking(move || {
            let log = term.read_log();
            let mut out = lock(&term.out);
            if !out.loaded {
                out.scrollback.push(&log.text);
                out.loaded = true;
            }
        })
        .await
    }

    /// Carries on with a shell an earlier core started, from the record after the last one its
    /// log holds, then has the console repaint the screen, which a full-screen program rebuilt
    /// from scrollback needs. A shell that cannot be taken back stays known as left running.
    async fn take_back(self: &Arc<Self>, core: &Arc<Core>, info: ChildInfo) {
        let term = self.clone();
        let Ok(log) = blocking(move || term.read_log()).await else {
            core.not_taken_back();
            return;
        };
        let key = ChildKey(info.key.clone());
        let (from, partial) = match log.saved {
            Some((saved_key, seq, partial)) if saved_key == info.key => (seq + 1, partial),
            _ => (info.first_kept.max(1), Vec::new()),
        };
        let child = match core.host.attach(&key, from).await {
            Ok(child) => child,
            Err(err) => {
                tracing::warn!(terminal = %self.id.0, %err, "cannot take back the shell");
                if err.kind() == io::ErrorKind::NotFound {
                    core.no_longer_left(&info.key);
                }
                if info.alive {
                    core.not_taken_back();
                }
                return;
            }
        };
        let size = info.console.map_or(START_SIZE, |[cols, rows]| (cols, rows));
        {
            let mut out = lock(&self.out);
            out.scrollback.push(&log.text);
            out.loaded = true;
            out.key = Some(key);
            out.control = Some(child.control.clone());
            out.seq = from - 1;
            out.decoder = Utf8Decoder { partial };
        }
        let quick = Quick::of(child.pid);
        {
            let mut run = lock(&self.run);
            run.generation += 1;
            run.status = TerminalStatus::Running;
            run.restored = false;
            run.size = size;
            run.shell = Some(child.control.clone());
            run.pid = Some(child.pid);
            run.quick = quick;
        }
        self.live.send_modify(|live| *live += 1);
        core.no_longer_left(&info.key);
        self.run_shell(core, child.control.clone(), child.records);
        child.control.resize(size.0, size.1);
    }

    /// Starts a shell unless one is running. With `file` it runs that first, from its folder.
    async fn start(
        self: &Arc<Self>,
        core: &Arc<Core>,
        file: Option<&Path>,
    ) -> Result<(), RpcError> {
        let _starting = self.starting.lock().await;
        let (cols, rows) = {
            let run = lock(&self.run);
            if run.gone {
                return Err(not_found("That terminal does not exist."));
            }
            if run.status == TerminalStatus::Running {
                return Ok(());
            }
            run.size
        };
        // Asked while `starting` is held, which ending the session's shells takes next.
        let workdir = match core.session_here(&self.session_id).await {
            Ok(session) => match file.and_then(Path::parent) {
                Some(own) => own.to_owned(),
                None => PathBuf::from(session.workdir),
            },
            Err(err) => {
                // What was typed is refused with it, not kept for a later shell.
                lock(&self.run).waiting.clear();
                return Err(err);
            }
        };
        self.load_scrollback().await?;
        // The shell before, if any, is saved through its exit, so the host forgets it.
        let term = self.clone();
        blocking(move || term.save()).await?;
        let exists = {
            let workdir = workdir.clone();
            blocking(move || workdir.is_dir()).await?
        };
        if !exists {
            return Err(not_found("The session's folder is gone."));
        }

        let (exe, args) = match &self.host {
            Some(host) => core.ssh.sign_in(host).await?,
            None => {
                let mut args = vec![OsString::from("-NoLogo")];
                if let Some(file) = file {
                    args.extend(["-NoExit", "-Command"].map(OsString::from));
                    args.push(run_line(file, &workdir).into());
                }
                (PathBuf::from(&self.shell), args)
            }
        };

        let key = ChildKey(uuid::Uuid::now_v7().to_string());
        let answer = self.cursor_answer(rows);
        {
            let mut out = lock(&self.out);
            out.key = Some(key.clone());
            out.control = None;
            out.seq = 0;
            out.decoder = Utf8Decoder::default();
        }
        let spec = SpawnSpec {
            key,
            mode: Mode::Console { cols, rows },
            exe,
            args,
            cwd: match file {
                Some(_) => start_folder(&workdir).to_owned(),
                None => as_people_write_it(workdir),
            },
            // The shell gets exactly what the core has.
            env: env::vars_os().collect(),
            initial_input: answer.into_bytes(),
            tag: terminal_tag(&self.id),
            tape: false,
        };
        let child = core.host.spawn(spec).await.map_err(|err| {
            tracing::error!(terminal = %self.id.0, %err, "cannot start the shell");
            internal(anyhow::anyhow!("starting {}: {err}", self.shell))
        })?;
        lock(&self.out).control = Some(child.control.clone());
        let quick = Quick::of(child.pid);
        let refused = {
            let mut run = lock(&self.run);
            run.generation += 1;
            if run.gone {
                true
            } else {
                run.shell = Some(child.control.clone());
                run.pid = Some(child.pid);
                run.quick = quick;
                run.status = TerminalStatus::Running;
                run.exit_code = None;
                run.restored = false;
                let waiting = mem::take(&mut run.waiting);
                if !waiting.is_empty()
                    && let Err(err) = child.control.write(0, "", waiting.as_bytes())
                {
                    tracing::warn!(terminal = %self.id.0, "typing was lost: {err}");
                }
                false
            }
        };
        self.live.send_modify(|live| *live += 1);
        // A refused shell is still read until it ends, so the host forgets it.
        self.run_shell(core, child.control.clone(), child.records);
        if refused {
            child.control.kill();
            return Err(not_found("That terminal does not exist."));
        }
        announce(core, self.clone()).await;
        Ok(())
    }

    fn run_shell(
        self: &Arc<Self>,
        core: &Arc<Core>,
        control: ChildControl,
        records: mpsc::Receiver<Record>,
    ) {
        let generation = lock(&self.run).generation;
        {
            let mut pump = lock(&self.pump);
            if pump.is_none() && !lock(&self.run).gone {
                *pump = Some(tokio::spawn(pump_output(self.clone())));
            }
        }
        let reader = tokio::spawn(read_records(
            self.clone(),
            core.clone(),
            generation,
            control,
            records,
        ));
        *lock(&self.reader) = Some(reader);
    }

    /// A fresh console starts at the top; one under earlier output starts on the bottom row, so
    /// what it draws scrolls that output up rather than over it.
    fn cursor_answer(&self, rows: u16) -> String {
        if lock(&self.out).scrollback.text.is_empty() {
            "\x1b[1;1R".to_owned()
        } else {
            self.push_output("\r\n");
            format!("\x1b[{rows};1R")
        }
    }

    /// Ends the shell and everything it started, one just starting included; false when it did
    /// not end in time.
    async fn end(&self, core: &Core, deadline: Instant) -> bool {
        let ended = async {
            let _starting = self.starting.lock().await;
            let shell = lock(&self.run).shell.clone();
            if let Some(shell) = shell {
                shell.kill();
            }
            // Fails only when the sender is gone, and `self` holds it.
            let _ = self.live.subscribe().wait_for(|live| *live == 0).await;
            core.end_left(&Owner::Terminal(self.id.clone())).await
        };
        let ended = tokio::time::timeout_at(deadline, ended)
            .await
            .unwrap_or(false);
        if !ended {
            tracing::warn!(terminal = %self.id.0, "the shell did not end in time");
        }
        ended
    }

    /// Marks the terminal gone and hands back its shell, for the caller to end or leave.
    fn stop(&self) -> Option<ChildControl> {
        let shell = {
            let mut run = lock(&self.run);
            run.gone = true;
            run.shell.take()
        };
        if let Some(pump) = lock(&self.pump).take() {
            pump.abort();
        }
        shell
    }

    /// Takes in one record of output: its text, and its seq for the next save.
    fn take_output(&self, seq: u64, offset: u64, bytes: &[u8]) {
        let full = {
            let mut out = lock(&self.out);
            let bytes = match offset {
                0 => bytes.strip_prefix(CURSOR_QUESTION).unwrap_or(bytes),
                _ => bytes,
            };
            let text = out.decoder.decode(bytes);
            out.pending.push_str(&text);
            out.seq = seq;
            out.dirty = true;
            out.pending.len() >= FLUSH_BYTES
        };
        if full {
            self.flush();
        }
        self.wake.notify_one();
    }

    fn take_seq(&self, seq: u64) {
        let mut out = lock(&self.out);
        out.seq = seq;
        out.dirty = true;
    }

    fn push_output(&self, text: &str) {
        let full = {
            let mut out = lock(&self.out);
            out.pending.push_str(text);
            out.pending.len() >= FLUSH_BYTES
        };
        if full {
            self.flush();
        }
        self.wake.notify_one();
    }

    /// Sends what is waiting to the attached connections and adds it to the scrollback. A
    /// connection whose frame queue fills is closed as a whole (see `Conn::push`); its client
    /// attaches again once it has connected again.
    fn flush(&self) {
        self.flush_out(&mut lock(&self.out));
    }

    fn flush_out(&self, out: &mut Out) {
        if out.pending.is_empty() {
            return;
        }
        let output = TerminalOutput {
            terminal_id: self.id.clone(),
            data: mem::take(&mut out.pending),
        };
        if !out.attached.is_empty()
            && let Some(frame) = event_frame::<OnTerminalOutput>(&output)
        {
            out.attached.retain(|_, conn| conn.offer(frame.clone()));
        }
        out.scrollback.push(&output.data);
        out.dirty = true;
    }

    /// Writes the scrollback with its seq if either changed, then tells the host it is saved.
    /// Blocks.
    fn save(&self) {
        let removed = lock(&self.log_removed);
        if *removed {
            return;
        }
        let (log, saved) = {
            let mut out = lock(&self.out);
            if !out.dirty {
                return;
            }
            self.flush_out(&mut out);
            out.dirty = false;
            let log = encode_log(
                out.key.as_ref(),
                out.seq,
                &out.decoder.partial,
                &out.scrollback.text(),
            );
            (log, out.control.clone().map(|control| (control, out.seq)))
        };
        match write_log(&self.log, &log) {
            Ok(()) => {
                if let Some((control, seq)) = saved {
                    control.saved(seq);
                }
            }
            Err(err) => {
                tracing::warn!(terminal = %self.id.0, "cannot write the scrollback: {err}");
                lock(&self.out).dirty = true;
            }
        }
    }

    /// Blocks.
    fn remove_log(&self) {
        let mut removed = lock(&self.log_removed);
        *removed = true;
        match fs::remove_file(&self.log) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => {
                tracing::warn!(terminal = %self.id.0, "cannot delete the scrollback: {err}")
            }
        }
    }
}

fn encode_log(key: Option<&ChildKey>, seq: u64, partial: &[u8], text: &str) -> Vec<u8> {
    let key = key.map_or("-", |key| key.0.as_str());
    let hex: String = partial.iter().map(|byte| format!("{byte:02x}")).collect();
    let mut log = format!("{LOG_HEADER}{key} {seq} {hex}\n").into_bytes();
    log.extend_from_slice(text.as_bytes());
    log
}

fn parse_log(bytes: &[u8]) -> Log {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let Some(rest) = bytes.strip_prefix(LOG_HEADER.as_bytes()) else {
        return Log {
            saved: None,
            text: text(bytes),
        };
    };
    let (line, body) = match rest.iter().position(|&b| b == b'\n') {
        Some(end) => (&rest[..end], &rest[end + 1..]),
        None => (rest, &[][..]),
    };
    let line = String::from_utf8_lossy(line);
    let mut fields = line.split(' ');
    let key = fields.next().unwrap_or_default().to_owned();
    let seq = fields.next().and_then(|seq| seq.parse().ok());
    let partial = fields.next().unwrap_or_default();
    let partial = (0..partial.len() / 2)
        .map(|at| u8::from_str_radix(&partial[2 * at..2 * at + 2], 16))
        .collect::<Result<Vec<u8>, _>>();
    let saved = match (seq, partial) {
        (Some(seq), Ok(partial)) if key != "-" => Some((key, seq, partial)),
        _ => None,
    };
    Log {
        saved,
        text: text(body),
    }
}

fn write_log(path: &Path, log: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let partial = path.with_extension("log.partial");
    fs::write(&partial, log)?;
    fs::rename(&partial, path)
}

/// Sends waiting output at most once per `COALESCE`, and writes the scrollback at most once
/// per `SAVE_EVERY` while it changes.
async fn pump_output(term: Arc<Term>) {
    let mut saved = Instant::now();
    loop {
        let dirty = lock(&term.out).dirty;
        tokio::select! {
            () = term.wake.notified() => {}
            () = tokio::time::sleep_until(saved + SAVE_EVERY), if dirty => {}
        }
        term.flush();
        if lock(&term.out).dirty && saved.elapsed() >= SAVE_EVERY {
            let saving = term.clone();
            if let Err(err) = tokio::task::spawn_blocking(move || saving.save()).await {
                tracing::error!("writing a terminal's scrollback failed: {err}");
            }
            saved = Instant::now();
        }
        tokio::time::sleep(COALESCE).await;
    }
}

/// Runs for as long as one shell does: takes in its records, and once it exits, says so. The
/// records just end when the core leaves the host.
async fn read_records(
    term: Arc<Term>,
    core: Arc<Core>,
    generation: u64,
    control: ChildControl,
    mut records: mpsc::Receiver<Record>,
) {
    while let Some(record) = records.recv().await {
        let code = match record.body {
            RecordBody::Out { offset, bytes } => {
                term.take_output(record.seq, offset, &bytes);
                continue;
            }
            RecordBody::In { .. } | RecordBody::StdinClosed => {
                term.take_seq(record.seq);
                continue;
            }
            RecordBody::Exit { code, .. } => code,
        };
        {
            let mut out = lock(&term.out);
            let rest = mem::take(&mut out.decoder).finish();
            out.pending.push_str(&rest);
            out.seq = record.seq;
            out.dirty = true;
        }
        term.flush();
        term.live.send_modify(|live| *live = live.saturating_sub(1));
        let (current, gone) = {
            let mut run = lock(&term.run);
            let current = run.generation == generation && !run.gone;
            if current {
                run.status = TerminalStatus::Exited;
                run.exit_code = Some(code.unwrap_or(-1));
                run.shell = None;
                run.pid = None;
                run.quick = None;
            }
            (current, run.gone)
        };
        if gone {
            // No log write follows, and nothing of a closed terminal is kept.
            control.saved(record.seq);
        }
        if current {
            announce(&core, term).await;
        }
        return;
    }
}

/// Turns output bytes into text, holding back a character cut off at the end of a read until
/// the rest of it arrives.
#[derive(Default)]
struct Utf8Decoder {
    partial: Vec<u8>,
}

impl Utf8Decoder {
    fn decode(&mut self, bytes: &[u8]) -> String {
        let joined;
        let mut rest = if self.partial.is_empty() {
            bytes
        } else {
            self.partial.extend_from_slice(bytes);
            joined = mem::take(&mut self.partial);
            &joined[..]
        };
        let mut text = String::with_capacity(rest.len());
        loop {
            match std::str::from_utf8(rest) {
                Ok(valid) => {
                    text.push_str(valid);
                    return text;
                }
                Err(err) => {
                    let (valid, after) = rest.split_at(err.valid_up_to());
                    text.push_str(&String::from_utf8_lossy(valid));
                    match err.error_len() {
                        Some(invalid) => {
                            text.push(char::REPLACEMENT_CHARACTER);
                            rest = &after[invalid..];
                        }
                        None => {
                            self.partial = after.to_vec();
                            return text;
                        }
                    }
                }
            }
        }
    }

    /// What a character still unfinished when the output ends becomes.
    fn finish(self) -> String {
        if self.partial.is_empty() {
            String::new()
        } else {
            char::REPLACEMENT_CHARACTER.to_string()
        }
    }
}

/// The last `SCROLLBACK_CHARS` characters of output, from a line start. Up to twice that is
/// held, so trimming is not paid for on every push.
#[derive(Default)]
struct Scrollback {
    text: String,
    chars: usize,
}

impl Scrollback {
    fn push(&mut self, data: &str) {
        self.text.push_str(data);
        self.chars += data.chars().count();
        if self.chars > 2 * SCROLLBACK_CHARS {
            let start = self.kept_from();
            self.chars -= self.text[..start].chars().count();
            self.text.drain(..start);
        }
    }

    fn text(&self) -> String {
        self.text[self.kept_from()..].to_owned()
    }

    /// Where the kept text starts: the first line start that leaves at most
    /// `SCROLLBACK_CHARS`, or a plain character boundary within one very long line.
    fn kept_from(&self) -> usize {
        if self.chars <= SCROLLBACK_CHARS {
            return 0;
        }
        let cut = self
            .text
            .char_indices()
            .nth(self.chars - SCROLLBACK_CHARS)
            .map_or(self.text.len(), |(at, _)| at);
        if self.text[..cut].ends_with('\n') {
            return cut;
        }
        self.text[cut..].find('\n').map_or(cut, |at| cut + at + 1)
    }
}

/// The guarded state stays consistent even if a holder panicked, so a poisoned lock is still
/// usable.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shell_starts_without_the_prefix_where_that_is_the_same_folder() {
        let too_long = format!(r"\\?\UNC\nas\work\{}", "long".repeat(70));
        for (from, to) in [
            (r"\\?\UNC\nas\work\it", r"\\nas\work\it"),
            (r"\\?\UNC\nas\work\it.", r"\\?\UNC\nas\work\it."),
            (r"\\?\C:\work\aux", r"\\?\C:\work\aux"),
            (r"C:\work", r"C:\work"),
            (&too_long, &too_long),
        ] {
            assert_eq!(as_people_write_it(from.into()), Path::new(to));
        }
    }

    #[test]
    fn a_split_utf8_character_arrives_whole() {
        let text = "a中😀é";
        let bytes = text.as_bytes();
        for cut in 0..=bytes.len() {
            let mut decoder = Utf8Decoder::default();
            let mut got = decoder.decode(&bytes[..cut]);
            got.push_str(&decoder.decode(&bytes[cut..]));
            assert_eq!(got, text, "cut at byte {cut}");
            assert_eq!(decoder.finish(), "");
        }
        let mut decoder = Utf8Decoder::default();
        let mut got = String::new();
        for byte in bytes {
            got.push_str(&decoder.decode(std::slice::from_ref(byte)));
        }
        assert_eq!(got, text);
    }

    #[test]
    fn a_character_split_at_the_save_arrives_whole() {
        let key = ChildKey("shell".into());
        let mut decoder = Utf8Decoder::default();
        let text = decoder.decode("ab中".as_bytes().split_at(4).0);
        let log = encode_log(Some(&key), 7, &decoder.partial, &text);
        let read = parse_log(&log);
        assert_eq!(read.text, "ab");
        let (saved_key, seq, partial) = read.saved.unwrap();
        assert_eq!((saved_key.as_str(), seq), ("shell", 7));
        let mut primed = Utf8Decoder { partial };
        assert_eq!(primed.decode(&"中!".as_bytes()[2..]), "中!");
    }

    #[test]
    fn a_format_1_log_is_plain_text() {
        let read = parse_log(b"before\n");
        assert_eq!(read.saved, None);
        assert_eq!(read.text, "before\n");
        let read = parse_log(&encode_log(None, 0, &[], "text"));
        assert_eq!((read.saved, read.text.as_str()), (None, "text"));
    }

    #[test]
    fn bad_bytes_become_replacement_characters() {
        let mut decoder = Utf8Decoder::default();
        assert_eq!(decoder.decode(b"a\xffb\xe4"), "a\u{FFFD}b");
        assert_eq!(decoder.finish(), "\u{FFFD}");
    }

    #[test]
    fn scrollback_keeps_the_last_million_characters_from_a_line_start() {
        let mut scrollback = Scrollback::default();
        let line = format!("{}\r\n", "é".repeat(98));
        for _ in 0..25_000 {
            scrollback.push(&line);
        }
        let kept = scrollback.text();
        assert!(kept.chars().count() <= SCROLLBACK_CHARS);
        assert!(kept.chars().count() > SCROLLBACK_CHARS - 100);
        assert!(kept.starts_with('é') && kept.ends_with("\r\n"));
        assert!(scrollback.chars <= 2 * SCROLLBACK_CHARS);

        let mut one_line = Scrollback::default();
        one_line.push(&"x".repeat(SCROLLBACK_CHARS + 10));
        assert_eq!(one_line.text().len(), SCROLLBACK_CHARS);
    }
}
