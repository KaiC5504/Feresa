//! Each terminal is a shell on a console in the host. Its output comes back as numbered records,
//! kept as scrollback and sent, coalesced, to the connections attached to it. The log on disk
//! carries the seq of the last record it holds, so a core that takes over a running shell asks
//! the host for the records after it.

mod cells;
mod following;
mod hook;
mod reading;
mod sequence;

use std::collections::HashMap;
use std::ffi::OsString;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::{env, fs, io, mem};

use feresa_agents::host::{
    Child, ChildControl, ChildInfo, ChildKey, Mode, RecordBody, SpawnSpec, WriteError,
};
use feresa_protocol::{
    OnTerminalChanged, OnTerminalOutput, OnTerminalRemoved, RpcError, Session, SessionId, Terminal,
    TerminalAttach, TerminalId, TerminalOutput, TerminalRemoved, TerminalStatus,
};
use futures_util::future::join_all;
use tokio::sync::{Notify, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::events::{Conn, ConnId, event_frame};
use crate::live::{Owner, terminal_tag};
use crate::load::Tree;
use crate::moves::exchange::gone;
use crate::moves::wire::hex;
use crate::paths::{loses_an_end, plain};
use crate::programs::Quick;
use crate::router::{bad_request, blocking, internal, not_found, unavailable};
use crate::store::{now_ms, sessions, terminals as store};
use crate::{Core, lock};

pub(crate) use following::Following;
use sequence::Sequence;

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
pub(crate) const START_SIZE: (u16, u16) = (80, 24);
const SHELL_END: Duration = Duration::from_secs(5);
/// How long a shell that is starting is waited for before it counts as busy.
const SHELL_START: Duration = Duration::from_secs(10);
/// How long after it was typed a command may not have started yet.
const TYPED_STARTS: Duration = Duration::from_secs(3);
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
    /// Told when a terminal comes, goes, or gets or loses its shell.
    changes: Arc<watch::Sender<()>>,
    /// Over once what a phone typed last has reached its shell.
    typed: Mutex<Option<oneshot::Receiver<()>>>,
}

impl Terminals {
    /// Scrollback is written to `dir`, one `<id>.log` per terminal.
    pub(crate) fn new(dir: PathBuf) -> Terminals {
        Terminals {
            dir,
            registry: Arc::default(),
            changes: Arc::new(watch::Sender::new(())),
            typed: Mutex::default(),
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
            let child = lock(&core.live)
                .as_ref()
                .and_then(|live| live.terminals.get(&terminal.id).cloned());
            let term = Term::new(terminal, &self.dir, true, START_SIZE, &self.changes);
            lock(&self.registry).insert(term.stored.id.clone(), term.clone());
            if let Some(info) = child {
                term.take_back(core, info).await;
                if !here {
                    let core = core.clone();
                    let deadline = Instant::now() + SHELL_END;
                    tokio::spawn(async move { term.end(&core, deadline, true).await });
                }
            }
        }
        Ok(())
    }

    pub fn list(&self, session_id: &SessionId) -> Vec<Terminal> {
        let terms = self.in_session(session_id);
        let mut terminals: Vec<_> = terms.iter().map(|term| term.record()).collect();
        terminals.sort_by(|a, b| (a.created_ms, &a.id.0).cmp(&(b.created_ms, &b.id.0)));
        terminals
    }

    /// On `host` when there is one, else a shell here, which runs the file `run` first. It is of
    /// this size until a window shows it.
    pub async fn create(
        &self,
        core: &Arc<Core>,
        session: &Session,
        host: Option<String>,
        run: Option<PathBuf>,
        size: (u16, u16),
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
        let term = Term::new(terminal, &self.dir, false, size, &self.changes);
        lock(&self.registry).insert(term.stored.id.clone(), term.clone());
        self.changes.send_replace(());
        if let Err(err) = term.start(core, run.as_deref()).await {
            // Whatever goes wrong in here is logged where it happens.
            let _ = self.close(core, &term.stored.id).await;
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
        core.session_here(&term.stored.session_id).await?;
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
        let term = self.get(id).and_then(|term| {
            let session = &term.stored.session_id;
            let typed = core.session_work.unless_going(session, || term.write(data));
            typed.map(|()| term)
        });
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
            .extract_if(|_, term| &term.stored.session_id == id)
            .map(|(_, term)| term)
            .collect();
        // Each one is out of the registry already, so all are removed even after a failure.
        let mut removed = Ok(());
        for term in terms {
            removed = removed.and(remove(core, term).await);
        }
        removed
    }

    pub(crate) fn session_of(&self, id: &TerminalId) -> Result<SessionId, RpcError> {
        Ok(self.get(id)?.stored.session_id.clone())
    }

    /// The session's terminals whose shell is running a program.
    pub fn busy(&self, id: &SessionId) -> Vec<Terminal> {
        let shells: Vec<(Arc<Term>, u32)> = self
            .in_session(id)
            .into_iter()
            .filter_map(|term| {
                let pid = lock(&term.run).shell.as_ref()?.pid;
                Some((term, pid))
            })
            .collect();
        if shells.is_empty() {
            return Vec::new();
        }
        let tree = Tree::read();
        if let Err(err) = &tree {
            tracing::error!("cannot tell which shells are busy, so all count as it: {err}");
        }
        shells
            .into_iter()
            .filter(|(_, pid)| tree.as_ref().map_or(true, |tree| tree.has_children(*pid)))
            .map(|(term, _)| term.record())
            .collect()
    }

    /// As `busy`, but first waits for a shell that is starting, and until what was typed last has
    /// had time to start a program. Only for a session in which nothing more can be typed.
    pub(crate) async fn busy_at_rest(
        &self,
        core: &Arc<Core>,
        id: &SessionId,
    ) -> Result<Vec<Terminal>, RpcError> {
        for term in self.in_session(id) {
            let started = tokio::time::timeout(SHELL_START, term.starting.lock()).await;
            if started.is_err() {
                return Ok(vec![term.record()]);
            }
            let typed = now_ms() - term.typed_ms.load(Ordering::Relaxed);
            let typed = Duration::from_millis(u64::try_from(typed).unwrap_or(0));
            tokio::time::sleep(TYPED_STARTS.saturating_sub(typed)).await;
        }
        let (core, id) = (core.clone(), id.clone());
        blocking(move || core.terminals.busy(&id)).await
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
        let ended = join_all(terms.iter().map(|term| term.end(core, deadline, true))).await;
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
            .filter(|term| &term.stored.session_id == id)
            .cloned()
            .collect()
    }

    /// Forgets the terminals of a session that is not here, whose stored copies are about to be
    /// written anew. Their shells have ended.
    pub(crate) fn let_go(&self, id: &SessionId) {
        for (_, term) in lock(&self.registry).extract_if(|_, term| &term.stored.session_id == id) {
            term.stop();
        }
        self.changes.send_replace(());
    }

    /// Takes in the stored terminals of a session after `let_go`.
    pub(crate) async fn take_in(&self, core: &Core, id: &SessionId) -> anyhow::Result<()> {
        let (session, registry, dir) = (id.clone(), self.registry.clone(), self.dir.clone());
        let changes = self.changes.clone();
        core.commit(move |db, out| {
            for terminal in store::of_session(db, &session)? {
                let term = Term::new(terminal, &dir, true, START_SIZE, &changes);
                out.broadcast::<OnTerminalChanged>(&term.record());
                lock(&registry).insert(term.stored.id.clone(), term);
            }
            changes.send_replace(());
            Ok(())
        })
        .await
    }

    /// Kills every shell and writes each terminal's scrollback.
    pub async fn shutdown(&self) {
        let terms: Vec<Arc<Term>> = lock(&self.registry).drain().map(|(_, t)| t).collect();
        for term in &terms {
            term.stop();
            term.kill();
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
    term.stop();
    term.changes.send_replace(());
    // Ending the job only starts the shell's end, and a shell still ending keeps the session's
    // folder in use, which deleting the session removes next.
    term.end(core, Instant::now() + SHELL_END, false).await;
    let id = term.stored.id.clone();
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
    term.changes.send_replace(());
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
    /// As it is stored. How its shell is doing is in `run`.
    stored: Terminal,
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
    /// When it was typed in last; 0 when this core has not seen it.
    typed_ms: AtomicI64,
    /// Told when there is more output.
    moved: watch::Sender<()>,
    changes: Arc<watch::Sender<()>>,
}

#[derive(Default)]
struct Run {
    /// Until it has exited.
    shell: Option<Shell>,
    exit_code: Option<i32>,
    /// Counts shells started, so a shell that ended cannot touch the one after it.
    generation: u64,
    size: (u16, u16),
    /// Input sent while no shell runs, for the next one.
    waiting: String,
    /// Stored by an earlier core and not started since.
    restored: bool,
    /// Closed, or the core is stopping: nothing more is started or announced.
    gone: bool,
}

struct Shell {
    control: ChildControl,
    pid: u32,
    /// Keeps Windows from slowing down what it starts.
    _quick: Option<Arc<Quick>>,
}

impl Run {
    /// The shell, for typing and the like.
    fn shell(&self) -> Option<&ChildControl> {
        let shell = self.shell.as_ref().filter(|_| !self.gone);
        shell.map(|shell| &shell.control)
    }
}

#[derive(Default)]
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
    /// Whether the output stands within an escape sequence, and the mark of a new size that waits
    /// for the end of it.
    sequence: Sequence,
    size: Option<String>,
}

impl Out {
    /// Adds output of the shell.
    fn add(&mut self, text: &str) {
        self.sequence.take(text);
        self.pending.push_str(text);
        self.add_size();
    }

    fn add_size(&mut self) {
        if self.sequence.is_over()
            && let Some(mark) = self.size.take()
        {
            self.pending.push_str(&mark);
        }
    }
}

/// A log as read back: where it was saved, when it says, and its text.
#[derive(Debug, PartialEq, Eq)]
struct Log {
    saved: Option<(String, u64, Vec<u8>)>,
    text: String,
}

impl Term {
    fn new(
        terminal: Terminal,
        dir: &Path,
        restored: bool,
        size: (u16, u16),
        changes: &Arc<watch::Sender<()>>,
    ) -> Arc<Term> {
        let scrollback = Scrollback::of(hook::nonce(&terminal.id));
        Arc::new(Term {
            log: dir.join(format!("{}.log", terminal.id.0)),
            stored: terminal,
            run: Mutex::new(Run {
                size,
                restored,
                ..Run::default()
            }),
            out: Mutex::new(Out {
                loaded: !restored,
                scrollback,
                ..Out::default()
            }),
            starting: tokio::sync::Mutex::new(()),
            wake: Notify::new(),
            pump: Mutex::new(None),
            reader: Mutex::new(None),
            live: watch::Sender::new(0),
            log_removed: Mutex::new(false),
            typed_ms: AtomicI64::new(0),
            moved: watch::Sender::new(()),
            changes: changes.clone(),
        })
    }

    fn record(&self) -> Terminal {
        let run = lock(&self.run);
        Terminal {
            status: match run.shell {
                Some(_) => TerminalStatus::Running,
                None => TerminalStatus::Exited,
            },
            exit_code: run.exit_code,
            ..self.stored.clone()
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
        run.shell.is_none() && !run.gone
    }

    fn write(&self, data: &str) {
        following::used_now(&self.typed_ms);
        let mut run = lock(&self.run);
        let written = match run.shell() {
            Some(shell) => shell.write(0, "", data.as_bytes()),
            None => Err(WriteError::Gone),
        };
        match written {
            Ok(()) => {}
            Err(WriteError::Gone) => run.waiting.push_str(data),
            Err(err) => tracing::warn!(terminal = %self.stored.id.0, "typing was lost: {err}"),
        }
    }

    fn resize(&self, cols: u16, rows: u16) {
        let is_new = {
            let mut run = lock(&self.run);
            let before = mem::replace(&mut run.size, (cols, rows));
            if let Some(shell) = run.shell() {
                shell.resize(cols, rows);
            }
            run.shell().is_some() && before != run.size
        };
        // A shell that starts later says its size then.
        if is_new {
            self.say_size((cols, rows));
        }
    }

    fn say_size(&self, size: (u16, u16)) {
        let mark = hook::size(&hook::nonce(&self.stored.id), size);
        self.push_output(|out| {
            out.size = Some(mark);
            out.add_size();
        });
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
                    tracing::warn!(terminal = %self.stored.id.0, "cannot read the scrollback: {err}");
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
                tracing::warn!(terminal = %self.stored.id.0, %err, "cannot take back the shell");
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
            out.sequence.take(&log.text);
            out.loaded = true;
            out.key = Some(key);
            out.seq = from - 1;
            out.decoder = Utf8Decoder { partial };
        }
        self.run_shell(core, child);
        core.no_longer_left(&info.key);
        self.resize(size.0, size.1);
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
            if run.shell.is_some() {
                return Ok(());
            }
            run.size
        };
        // Asked while `starting` is held, which ending the session's shells takes next.
        let workdir = match core.session_here(&self.stored.session_id).await {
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
        let folder = workdir.clone();
        if !blocking(move || folder.is_dir()).await? {
            return Err(not_found("The session's folder is gone."));
        }

        let (exe, args) = match &self.stored.host {
            Some(host) => core.ssh.sign_in(host).await?,
            None => {
                let nonce = hook::nonce(&self.stored.id);
                // Only tests and trials type into the shells of a dev core.
                let keeps_history = !core.config.dev;
                let hook = hook::script(&self.stored.shell, &nonce, file, keeps_history);
                let run = file.map(|file| run_line(file, &workdir));
                let lines: Vec<String> = hook.into_iter().chain(run).collect();
                let mut args = vec![OsString::from("-NoLogo")];
                if !lines.is_empty() {
                    args.extend(["-NoExit", "-Command"].map(OsString::from));
                    args.push(lines.join("\n").into());
                }
                (PathBuf::from(&self.stored.shell), args)
            }
        };

        let key = ChildKey(uuid::Uuid::now_v7().to_string());
        // What the shell before left unfinished stays so.
        lock(&self.out).sequence = Sequence::default();
        let answer = self.cursor_answer(rows);
        self.say_size((cols, rows));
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
            tag: terminal_tag(&self.stored.id),
            tape: false,
        };
        let child = core.host.spawn(spec).await.map_err(|err| {
            tracing::error!(terminal = %self.stored.id.0, %err, "cannot start the shell");
            internal(anyhow::anyhow!("starting {}: {err}", self.stored.shell))
        })?;
        if !self.run_shell(core, child) {
            return Err(not_found("That terminal does not exist."));
        }
        announce(core, self.clone()).await;
        Ok(())
    }

    /// Hands the terminal its shell; false when the terminal is gone, which ends the shell. Such a
    /// one is still read until it ends, so the host forgets it.
    fn run_shell(self: &Arc<Self>, core: &Arc<Core>, child: Child) -> bool {
        lock(&self.out).control = Some(child.control.clone());
        let quick = Quick::of(child.pid);
        let (generation, gone) = {
            let mut run = lock(&self.run);
            run.generation += 1;
            if run.gone {
                child.control.kill();
            } else {
                run.shell = Some(Shell {
                    control: child.control.clone(),
                    pid: child.pid,
                    _quick: quick,
                });
                run.exit_code = None;
                run.restored = false;
                let waiting = mem::take(&mut run.waiting);
                if !waiting.is_empty()
                    && let Err(err) = child.control.write(0, "", waiting.as_bytes())
                {
                    tracing::warn!(terminal = %self.stored.id.0, "typing was lost: {err}");
                }
            }
            (run.generation, run.gone)
        };
        self.live.send_modify(|live| *live += 1);
        {
            let mut pump = lock(&self.pump);
            if pump.is_none() && !lock(&self.run).gone {
                *pump = Some(tokio::spawn(pump_output(self.clone())));
            }
        }
        let reader = read_records(self.clone(), core.clone(), generation, child);
        *lock(&self.reader) = Some(tokio::spawn(reader));
        !gone
    }

    /// A fresh console starts at the top; one under earlier output starts on the bottom row, so
    /// what it draws scrolls that output up rather than over it.
    fn cursor_answer(&self, rows: u16) -> String {
        if lock(&self.out).scrollback.text.is_empty() {
            "\x1b[1;1R".to_owned()
        } else {
            self.push_output(|out| out.pending.push_str("\r\n"));
            format!("\x1b[{rows};1R")
        }
    }

    /// Ends the shell and everything it started, and with `starting` one just starting too; false
    /// when it did not end in time.
    async fn end(&self, core: &Core, deadline: Instant, starting: bool) -> bool {
        let ended = async {
            let _starting = match starting {
                true => Some(self.starting.lock().await),
                false => None,
            };
            self.kill();
            // Fails only when the sender is gone, and `self` holds it.
            let _ = self.live.subscribe().wait_for(|live| *live == 0).await;
            core.end_left(&Owner::Terminal(self.stored.id.clone()))
                .await
        };
        let ended = tokio::time::timeout_at(deadline, ended)
            .await
            .unwrap_or(false);
        if !ended {
            tracing::warn!(terminal = %self.stored.id.0, "the shell did not end in time");
        }
        ended
    }

    fn kill(&self) {
        if let Some(shell) = &lock(&self.run).shell {
            shell.control.kill();
        }
    }

    /// Marks the terminal gone, with its shell for the caller to end or leave.
    fn stop(&self) {
        lock(&self.run).gone = true;
        if let Some(pump) = lock(&self.pump).take() {
            pump.abort();
        }
    }

    /// Takes in one record of output: its text, and its seq for the next save.
    fn take_output(&self, seq: u64, offset: u64, bytes: &[u8]) {
        self.push_output(|out| {
            let bytes = match offset {
                0 => bytes.strip_prefix(CURSOR_QUESTION).unwrap_or(bytes),
                _ => bytes,
            };
            let text = out.decoder.decode(bytes);
            out.add(&text);
            out.seq = seq;
            out.dirty = true;
        });
    }

    fn take_seq(&self, seq: u64) {
        let mut out = lock(&self.out);
        out.seq = seq;
        out.dirty = true;
    }

    fn push_output(&self, push: impl FnOnce(&mut Out)) {
        let full = {
            let mut out = lock(&self.out);
            push(&mut out);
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
            terminal_id: self.stored.id.clone(),
            data: mem::take(&mut out.pending),
        };
        if !out.attached.is_empty()
            && let Some(frame) = event_frame::<OnTerminalOutput>(&output)
        {
            out.attached.retain(|_, conn| conn.offer(frame.clone()));
        }
        out.scrollback.push(&output.data);
        out.dirty = true;
        self.moved.send_replace(());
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
                tracing::warn!(terminal = %self.stored.id.0, "cannot write the scrollback: {err}");
                lock(&self.out).dirty = true;
            }
        }
    }

    /// Blocks.
    fn remove_log(&self) {
        let mut removed = lock(&self.log_removed);
        *removed = true;
        if let Err(err) = gone(fs::remove_file(&self.log)) {
            tracing::warn!(terminal = %self.stored.id.0, "cannot delete the scrollback: {err}")
        }
    }
}

fn encode_log(key: Option<&ChildKey>, seq: u64, partial: &[u8], text: &str) -> Vec<u8> {
    let key = key.map_or("-", |key| key.0.as_str());
    let mut log = format!("{LOG_HEADER}{key} {seq} {}\n", hex(partial)).into_bytes();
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
async fn read_records(term: Arc<Term>, core: Arc<Core>, generation: u64, mut child: Child) {
    while let Some(record) = child.records.recv().await {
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
            out.add(&rest);
            if term.stored.host.is_none() {
                let nonce = hook::nonce(&term.stored.id);
                let ended = hook::ended(&nonce, code.unwrap_or(-1), now_ms());
                out.pending.push_str(&ended);
            }
            out.seq = record.seq;
            out.dirty = true;
            term.flush_out(&mut out);
        }
        term.live.send_modify(|live| *live = live.saturating_sub(1));
        let (current, gone) = {
            let mut run = lock(&term.run);
            let current = run.generation == generation && !run.gone;
            if current {
                run.exit_code = Some(code.unwrap_or(-1));
                run.shell = None;
            }
            (current, run.gone)
        };
        if gone {
            // No log write follows, and nothing of a closed terminal is kept.
            child.control.saved(record.seq);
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
        let mut joined = mem::take(&mut self.partial);
        let bytes = if joined.is_empty() {
            bytes
        } else {
            joined.extend_from_slice(bytes);
            &joined
        };
        let unfinished = |bytes| str::from_utf8(bytes).is_err_and(|err| err.error_len().is_none());
        let mut text = String::with_capacity(bytes.len());
        let mut chunks = bytes.utf8_chunks().peekable();
        while let Some(chunk) = chunks.next() {
            text.push_str(chunk.valid());
            if chunks.peek().is_none() && unfinished(chunk.invalid()) {
                self.partial = chunk.invalid().to_vec();
            } else if !chunk.invalid().is_empty() {
                text.push(char::REPLACEMENT_CHARACTER);
            }
        }
        text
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
/// held, so trimming is not paid for on every push. The marks that still count stay in front
/// of it when what they are in goes.
#[derive(Default)]
struct Scrollback {
    text: String,
    chars: usize,
    /// How many bytes were ever pushed, and how many in front of the text are marks kept back.
    end: u64,
    led: usize,
    /// The word in the terminal's own marks.
    nonce: String,
}

impl Scrollback {
    fn of(nonce: String) -> Scrollback {
        Scrollback {
            nonce,
            ..Scrollback::default()
        }
    }

    fn push(&mut self, data: &str) {
        self.text.push_str(data);
        self.chars += data.chars().count();
        self.end += data.len() as u64;
        if self.chars > 2 * SCROLLBACK_CHARS {
            let start = self.kept_from();
            let mark = hook::still_count(&self.text[..start], &self.nonce);
            self.chars -= self.text[..start].chars().count();
            self.chars += mark.chars().count();
            self.led = mark.len();
            self.text.replace_range(..start, &mark);
        }
    }

    fn text(&self) -> String {
        let (gone, kept) = self.text.split_at(self.kept_from());
        hook::still_count(gone, &self.nonce) + kept
    }

    /// What was pushed after the first `at` bytes, while it is all still held.
    fn after(&self, at: u64) -> Option<&str> {
        let new = usize::try_from(self.end.checked_sub(at)?).ok()?;
        let held = self.text.len() - self.led;
        (new <= held).then(|| &self.text[self.text.len() - new..])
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
    fn a_new_size_cuts_no_sequence_in_two() {
        let dir = feresa_testing::tempdir().unwrap();
        let terminal = Terminal {
            id: TerminalId("t".into()),
            session_id: SessionId("s".into()),
            title: TITLE.into(),
            shell: "pwsh.exe".into(),
            host: None,
            status: TerminalStatus::Running,
            exit_code: None,
            created_ms: 0,
        };
        let term = Term::new(terminal, dir.path(), false, START_SIZE, &Arc::default());
        let nonce = hook::nonce(&term.stored.id);
        let (older, mark) = (hook::size(&nonce, (70, 8)), hook::size(&nonce, (50, 9)));
        let whole = [
            "\x1b[38;5;1mred",
            "\x1b]0;title\x07 a",
            "\x1b]0;title\x1b\\ a",
            "\x1b(Bb",
            "é中",
        ];
        for whole in whole {
            for cut in 1..whole.len() {
                let (first, rest) = whole.as_bytes().split_at(cut);
                lock(&term.out).pending.clear();
                term.take_output(1, 9, first);
                term.say_size((70, 8));
                term.say_size((50, 9));
                term.take_output(2, 9, rest);
                let sent = mem::take(&mut lock(&term.out).pending);
                assert!(sent.contains(&mark), "{whole:?} cut at {cut}: {sent:?}");
                let (before, after) = sent.split_once(&mark).unwrap();
                let before = before.replace(&older, "");
                assert_eq!([&before, after].concat(), whole);
                let mut sequence = Sequence::default();
                sequence.take(&before);
                assert!(sequence.is_over(), "{whole:?} cut at {cut}: {sent:?}");
            }
        }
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
