use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context;
use feresa_agents::host::{HelperOptions, NextHelper, ProcessHost};
use feresa_agents::{AgentDriver, ClaudeDriver, Install, find_claude};
use feresa_core::claude_home::SystemClaudeHome;
use feresa_core::claude_update::Releases;
use feresa_core::devices::SystemScreen;
use feresa_core::issue_picker::ClaudeIssuePicker;
use feresa_core::issue_writer::ClaudeIssueWriter;
use feresa_core::load::SystemLoad;
use feresa_core::next::{Next, Turn};
use feresa_core::outside::ClaudeOutsideAdvisor;
use feresa_core::skills::{ClaudeSkillReviewer, SystemSkillLock};
use feresa_core::titles::ClaudeTitler;
use feresa_core::trips::SystemInstaller;
use feresa_core::{
    CoreConfig, DB_FILE, InstanceLock, PhoneNet, RunningCore, StartError, Stop, backup,
    base_router, load, lock_data_dir, mcp, open_host, paths, runs, start,
};
use feresa_link::net::{Bind, IrohLinks};
use feresa_protocol::{AgentKind, PROTOCOL_VERSION, ThreadId};

const USAGE: &str = "usage: feresa-core [--dev] [--data-dir <path>] [--next] [--backup] [--version]
       feresa-core mcp --data-dir <path> --thread <id> [--no-project]
       feresa-core on <device> [--data-dir <path>] -- <command>
       feresa-core screen-remove
       feresa-core skills-remove";

type Mode = fn() -> ExitCode;

struct Args {
    dev: bool,
    /// Waits beside the running core for its turn.
    next: bool,
    data_dir: Option<PathBuf>,
    backup: bool,
    version: bool,
}

/// Runs what the arguments ask for, or says what is wrong with them.
fn run_as_asked() -> Result<ExitCode, String> {
    let mut given = std::env::args_os().skip(1).peekable();
    // Feresa's MCP server for one chat, started by its Claude.
    if given.next_if(|arg| arg == "mcp").is_some() {
        let (mut data_dir, mut thread) = (None, None);
        let (mut no_project, mut fixes) = (false, false);
        while let Some(arg) = given.next() {
            match arg.to_str() {
                Some(mcp::NO_PROJECT) => no_project = true,
                Some(mcp::FIXES) => fixes = true,
                Some("--data-dir") => {
                    data_dir = Some(given.next().ok_or("--data-dir needs a path")?.into())
                }
                Some("--thread") => {
                    let id = given.next().ok_or("--thread needs an id")?;
                    thread = Some(id.into_string().map_err(|_| "--thread is not text")?);
                }
                _ => return Err(format!("unknown argument {}", arg.to_string_lossy())),
            }
        }
        let data_dir = data_dir.ok_or("mcp needs --data-dir")?;
        let thread = ThreadId(thread.ok_or("mcp needs --thread")?);
        // Its stdout is the MCP channel, so it logs nothing; a failure shows in Claude Code's
        // own log of the server's stderr.
        return Ok(match mcp::serve(data_dir, thread, no_project, fixes) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("feresa mcp: {err}");
                ExitCode::FAILURE
            }
        });
    }
    // One command for another of the owner's devices, started by a session's Claude.
    if given.next_if(|arg| arg == "on").is_some() {
        let text = |arg: std::ffi::OsString| arg.into_string().map_err(|_| "not text");
        let device = text(given.next().ok_or("on needs a device's name")?)?;
        let mut data_dir = None;
        if given.next_if(|arg| arg == "--data-dir").is_some() {
            data_dir = Some(given.next().ok_or("--data-dir needs a path")?.into());
        }
        if given.next().is_none_or(|arg| arg != "--") {
            return Err("the command goes behind --".into());
        }
        let words = given.map(text).collect::<Result<Vec<_>, _>>()?;
        if words.is_empty() {
            return Err("there is no command behind --".into());
        }
        std::process::exit(runs::cli::run(device, data_dir, &words));
    }
    // The service with this device's screen (`feresa_screen`).
    let screen: [(&str, Mode); 3] = [
        ("screen-service", feresa_screen::service),
        ("screen-agent", feresa_screen::agent),
        ("screen-remove", feresa_screen::remove),
    ];
    for (name, run) in screen {
        if given.next_if(|arg| arg == name).is_some() {
            return Ok(run());
        }
    }
    #[cfg(windows)]
    {
        use feresa_core::skills::service;
        // The service that approves skills.
        let skills: [(&str, Mode); 2] = [
            ("skills-service", service::service),
            ("skills-remove", service::remove),
        ];
        for (name, run) in skills {
            if given.next_if(|arg| arg == name).is_some() {
                return Ok(run());
            }
        }
        // Puts that one in for whoever has the key with this hash, as an administrator.
        if given.next_if(|arg| arg == "skills-install").is_some() {
            let hash = given.next().and_then(|hash| hash.into_string().ok());
            return Ok(service::install(
                &hash.ok_or("skills-install needs a hash")?,
            ));
        }
    }
    // Puts the screen's service in for the devices with these ids, as an administrator.
    if given.next_if(|arg| arg == "screen-install").is_some() {
        let ids = given.map(|id| id.into_string().map_err(|_| "an id is not text"));
        return Ok(feresa_screen::install(&ids.collect::<Result<Vec<_>, _>>()?));
    }
    let mut args = Args {
        dev: cfg!(debug_assertions),
        next: false,
        data_dir: None,
        backup: false,
        version: false,
    };
    while let Some(arg) = given.next() {
        match arg.to_str() {
            Some("--dev") => args.dev = true,
            Some("--next") => args.next = true,
            Some("--backup") => args.backup = true,
            Some("--version") => args.version = true,
            Some("--data-dir") => {
                args.data_dir = Some(given.next().ok_or("--data-dir needs a path")?.into())
            }
            _ => return Err(format!("unknown argument {}", arg.to_string_lossy())),
        }
    }
    Ok(run(args))
}

fn main() -> ExitCode {
    run_as_asked().unwrap_or_else(|err| {
        eprintln!("{err}\n{USAGE}");
        ExitCode::from(2)
    })
}

#[tokio::main]
async fn run(args: Args) -> ExitCode {
    if args.version {
        // tools/update.ps1 reads this line, and the window reads it to refuse an older build.
        let [helper_min, helper_max] = feresa_helper_protocol::PROTOCOL;
        println!(
            "feresa-core {} (protocol {PROTOCOL_VERSION}, schema {}, helper-protocol {helper_min}-{helper_max})",
            env!("CARGO_PKG_VERSION"),
            feresa_core::store::migrations::MIGRATIONS.len()
        );
        return ExitCode::SUCCESS;
    }
    load::run_at_full_speed();
    let data_dir = args
        .data_dir
        .clone()
        .unwrap_or_else(|| paths::default_data_dir(args.dev));
    // Tests and scripts point this into their own scratch folder.
    let backup_dir = std::env::var_os("FERESA_BACKUP_DIR")
        .filter(|dir| !dir.is_empty())
        .map_or_else(|| paths::default_backup_dir(&data_dir), PathBuf::from);
    if args.backup {
        return back_up_once(&data_dir, &backup_dir);
    }
    if let Err(err) = init_logging(&data_dir) {
        eprintln!("cannot start the log: {err:#}");
        return ExitCode::FAILURE;
    }

    let fault = fault();
    let mut begins = if args.next {
        if fault.as_deref() == Some("silent") {
            std::future::pending::<()>().await;
        }
        let next = match Next::get_ready(&data_dir, fault.as_deref() == Some("differs")).await {
            Ok(next) => next,
            Err(err) => return not_started(err.into()),
        };
        // Both beside the running core, so the switch does not wait for them.
        let (install, helper) = tokio::join!(find_install(), async {
            match next.differs() {
                true => None,
                false => start_next_helper(helper_options(&args, &data_dir)).await,
            }
        });
        if let Err(err) = next.announce() {
            return not_started(err.into());
        }
        match next.turn().await {
            Some(turn) => Begins {
                turn: Some(turn),
                install,
                helper,
                ..Begins::default()
            },
            None => return ExitCode::SUCCESS,
        }
    } else {
        match lock_data_dir(&data_dir) {
            Ok(lock) => Begins {
                lock: Some(lock),
                ..Begins::default()
            },
            Err(err) => return not_started(err),
        }
    };
    if args.next && fault.as_deref() == Some("crash") {
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(400));
            std::process::abort();
        });
    }
    loop {
        let install = begins.install.clone();
        let running = match begin(&args, &data_dir, &backup_dir, begins).await {
            Ok(running) => running,
            Err(err) => return not_started(err),
        };
        let how = tokio::select! {
            result = tokio::signal::ctrl_c() => {
                if let Err(err) = result {
                    tracing::error!("cannot wait for Ctrl+C, stopping now: {err}");
                }
                Stop::Interrupted
            }
            () = running.shutdown_requested() => {
                tracing::info!("a client asked the core to stop");
                Stop::Quit
            }
            () = running.handover_requested() => {
                tracing::info!("a client asked the core to hand over");
                Stop::Handover
            }
        };
        let Some(spare) = running.stop(how).await else {
            return ExitCode::SUCCESS;
        };
        let Some(lock) = spare.wait().await else {
            return ExitCode::SUCCESS;
        };
        begins = Begins {
            lock: Some(lock),
            install,
            went_back: true,
            ..Begins::default()
        };
    }
}

/// How a core comes to run here: as the first, as the next one of an update, or again.
#[derive(Default)]
struct Begins {
    lock: Option<InstanceLock>,
    turn: Option<Turn>,
    install: Option<Install>,
    helper: Option<NextHelper>,
    went_back: bool,
}

/// Debug builds play a next core that fails: `silent`, `differs` or `crash`.
fn fault() -> Option<String> {
    cfg!(debug_assertions)
        .then(|| std::env::var("FERESA_NEXT_FAULT").ok())
        .flatten()
}

async fn begin(
    args: &Args,
    data_dir: &Path,
    backup_dir: &Path,
    begins: Begins,
) -> Result<RunningCore, StartError> {
    let mut config = CoreConfig::new(data_dir.to_owned(), args.dev);
    config.backup_dir = Some(backup_dir.to_owned());
    config.lock = begins.lock;
    config.turn = begins.turn;
    config.went_back = begins.went_back;
    config.claude_home = Arc::new(SystemClaudeHome {
        exe: stand_in_claude(),
    });
    if let Some(lock) = SystemSkillLock::of_this_pc() {
        config.skill_lock = Arc::new(lock);
    }
    if cfg!(debug_assertions)
        && let Some(settings) = std::env::var_os("FERESA_SSH_CONFIG")
    {
        config.ssh.settings = settings.into();
    }
    config.phone_net = phone_net();
    config.load_source = Some(Arc::new(SystemLoad::default()));
    config.screen = Some(Arc::new(SystemScreen));
    // Debug builds run the fake or a Claude Code picked for a check, and leave the install alone.
    if !cfg!(debug_assertions) {
        let log = data_dir.join("logs").join("claude-update.log");
        config.claude_releases = Some(Arc::new(Releases::new(log)));
        config.installer = Some(Arc::new(SystemInstaller {
            logs: data_dir.join("logs"),
        }));
    }
    config.link_bind = link_bind();
    config.links = Some(Arc::new(IrohLinks {
        bind: config.link_bind,
    }));
    config.install_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.to_owned()));
    let opened = open_host(helper_options(args, data_dir)).await?;
    drop(begins.helper);
    let host = opened.host;
    config.host = Some(host.clone());
    config.ended_a_helper = opened.ended_a_helper;
    // Without it the core still runs: Claude chats answer `agent_missing` and look again.
    let finder_host = host.clone();
    config
        .drivers
        .find_with(move |kind| Box::pin(find_driver(kind, finder_host.clone())));
    let install = match begins.install {
        Some(install) => Some(install),
        None => find_install().await,
    };
    if let Some(install) = install {
        config.drivers.register(Arc::new(ClaudeDriver {
            install: install.clone(),
            host,
        }));
        config.issue_writer = Arc::new(ClaudeIssueWriter {
            install: install.clone(),
        });
        config.issue_picker = Arc::new(ClaudeIssuePicker {
            install: install.clone(),
        });
        config.skill_reviewer = Arc::new(ClaudeSkillReviewer {
            install: install.clone(),
        });
        match make_scratch(data_dir) {
            Ok(cwd) => {
                config.outside_advisor = Arc::new(ClaudeOutsideAdvisor {
                    install: install.clone(),
                    cwd: cwd.clone(),
                });
                config.titler = Arc::new(ClaudeTitler { install, cwd });
            }
            Err(err) => tracing::warn!("chats keep their cut titles: {err:#}"),
        }
    }

    start(config, base_router()).await
}

/// `FERESA_PHONE_NET=local` keeps a debug build's phone link on this PC, and `off` closes it.
fn phone_net() -> PhoneNet {
    let asked = std::env::var("FERESA_PHONE_NET").unwrap_or_default();
    match asked.as_str() {
        "local" if cfg!(debug_assertions) => PhoneNet::Local,
        "off" if cfg!(debug_assertions) => PhoneNet::Off,
        _ => PhoneNet::Internet,
    }
}

fn not_started(err: StartError) -> ExitCode {
    if let StartError::AlreadyRunning = err {
        tracing::warn!("not starting: {err}");
        eprintln!("{err}");
        return ExitCode::from(3);
    }
    tracing::error!("cannot start: {err}");
    eprintln!("cannot start: {err}");
    ExitCode::FAILURE
}

fn helper_options(args: &Args, data_dir: &Path) -> HelperOptions {
    HelperOptions {
        data_dir: data_dir.to_owned(),
        helper_exe: helper_exe(),
        dev: args.dev,
        tapes: CoreConfig::new(data_dir.to_owned(), args.dev).tapes_dir(),
        trust_this_process: false,
    }
}

/// Without it the hand-over starts the new helper itself, which only takes longer.
async fn start_next_helper(opts: HelperOptions) -> Option<NextHelper> {
    match NextHelper::start(&opts).await {
        Ok(started) => started,
        Err(err) => {
            tracing::warn!("the next helper was not started ahead of the switch: {err}");
            None
        }
    }
}

/// `feresa-helper.exe` beside this program.
fn helper_exe() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("feresa-core.exe"));
    exe.with_file_name("feresa-helper.exe")
}

async fn find_driver(kind: AgentKind, host: Arc<dyn ProcessHost>) -> Option<Arc<dyn AgentDriver>> {
    if kind != AgentKind::Claude {
        return None;
    }
    let install = find_install().await?;
    Some(Arc::new(ClaudeDriver { install, host }))
}

async fn find_install() -> Option<Install> {
    match find_claude(stand_in_claude().as_deref()).await {
        Ok(install) => {
            tracing::info!(exe = %install.exe.display(), version = %install.version, "found Claude Code");
            Some(install)
        }
        Err(err) => {
            tracing::warn!("Claude Code is not available: {err}");
            if cfg!(debug_assertions) {
                tracing::warn!(
                    "debug builds use the fake: `cargo build -p feresa-agents --bin feresa-fake-claude`, or set FERESA_CLAUDE_EXE=real"
                );
            }
            None
        }
    }
}

/// Debug builds run `feresa-fake-claude` from beside the core, so dev runs and checks spend no
/// tokens and leave no Claude Code sessions behind. `FERESA_CLAUDE_EXE` names another program, or
/// is `real` for Claude Code itself. Release builds never look.
fn stand_in_claude() -> Option<PathBuf> {
    if !cfg!(debug_assertions) {
        return None;
    }
    match std::env::var_os("FERESA_CLAUDE_EXE") {
        Some(exe) if exe == "real" => None,
        Some(exe) if !exe.is_empty() => Some(PathBuf::from(exe)),
        _ => std::env::current_exe()
            .ok()
            .and_then(|core| core.parent().map(|dir| dir.join("feresa-fake-claude.exe"))),
    }
}

/// Checks run two debug cores on this PC with `FERESA_LINK_LOOPBACK=1`, which opens nothing on the
/// network and raises no firewall prompt.
fn link_bind() -> Bind {
    if cfg!(debug_assertions)
        && std::env::var_os("FERESA_LINK_LOOPBACK").is_some_and(|it| it == "1")
    {
        Bind::Loopback
    } else {
        Bind::Lan
    }
}

/// One snapshot of the database, beside a core that may be running on it. The window's updater
/// runs this before it stops the running core, and goes ahead only on success.
fn back_up_once(data_dir: &Path, backup_dir: &Path) -> ExitCode {
    let db_path = data_dir.join(DB_FILE);
    match backup::snapshot_file(&db_path, backup_dir) {
        Ok(path) => {
            println!("{}", path.display());
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("cannot back up the database: {err:#}");
            ExitCode::FAILURE
        }
    }
}

/// The empty folder the title call runs in.
fn make_scratch(data_dir: &Path) -> anyhow::Result<PathBuf> {
    let scratch = data_dir.join("scratch");
    fs::create_dir_all(&scratch).with_context(|| format!("creating {}", scratch.display()))?;
    Ok(scratch)
}

fn init_logging(data_dir: &Path) -> anyhow::Result<()> {
    let logs = data_dir.join("logs");
    fs::create_dir_all(&logs).with_context(|| format!("creating {}", logs.display()))?;
    let path = logs.join("core.log");
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))?;
    tracing_subscriber::fmt()
        .with_writer(Mutex::new(file))
        .with_ansi(false)
        .init();
    Ok(())
}
