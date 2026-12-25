use std::fs;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use feresa_helper_protocol::is_program;
use serde::{Deserialize, Serialize};

use crate::places::DEV;
use crate::update;

const INSTANCE_FILE: &str = "core.json";
const START_WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(25);
const CONNECT_WAIT: Duration = Duration::from_millis(250);
/// How long the core an update replaced may take to be gone, or to go on in place of the new one.
const CHANGE_OVER_WAIT: Duration = Duration::from_secs(4);

const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const ERROR_ACCESS_DENIED: i32 = 5;
/// feresa-core's exit code when another core holds the data folder's lock.
const ALREADY_RUNNING: i32 = 3;

/// Where the page's socket goes. No `Debug`, so the token cannot end up in a log by accident.
#[derive(Serialize)]
pub struct Endpoint {
    pub port: u16,
    pub token: String,
    /// The core is the one from before an update, put back because the new one failed to start.
    pub rolled_back: bool,
}

/// A window's way to its core.
pub struct Link {
    data_dir: PathBuf,
    core_exe: PathBuf,
    state: Mutex<Linked>,
}

struct Linked {
    /// Until the first check after an update, which may have swapped the core.
    after_update: bool,
    /// The core from before the update was put back; every endpoint says so from then on.
    rolled_back: bool,
}

impl Link {
    pub fn new(data_dir: PathBuf, core_exe: PathBuf, after_update: bool) -> Self {
        let state = Mutex::new(Linked {
            after_update,
            rolled_back: false,
        });
        Self {
            data_dir,
            core_exe,
            state,
        }
    }

    /// An update swapped the core under a window that stays.
    pub fn updated(&self) {
        let mut linked = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        linked.after_update = true;
        linked.rolled_back = false;
    }

    pub fn endpoint(&self) -> Result<Endpoint, String> {
        // One check at a time, so two callers never start two cores.
        let mut linked = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let (data_dir, core_exe) = (&self.data_dir, &self.core_exe);
        let mut endpoint = if std::mem::take(&mut linked.after_update) {
            ensure_core_after_update(data_dir, core_exe, DEV, feresa_protocol::PROTOCOL_VERSION)
        } else {
            ensure_core(data_dir, core_exe, DEV)
        }?;
        linked.rolled_back |= endpoint.rolled_back;
        endpoint.rolled_back = linked.rolled_back;
        Ok(endpoint)
    }
}

/// Uses a running core if its instance file answers, otherwise starts one and waits for it.
pub fn ensure_core(data_dir: &Path, core_exe: &Path, dev: bool) -> Result<Endpoint, String> {
    ensure_core_within(data_dir, core_exe, dev, START_WAIT).map_err(|failed| failed.message)
}

/// `ensure_core` for the first core a window started by an update reaches. When the core it
/// starts could not run or exited before answering, and the core the update replaced fits the
/// data and `protocol` (this window's), that one goes back in and is started instead. A core
/// still starting when the wait ends is left alone: it may be part way through a migration.
pub fn ensure_core_after_update(
    data_dir: &Path,
    core_exe: &Path,
    dev: bool,
    protocol: u32,
) -> Result<Endpoint, String> {
    ensure_core_after_update_within(data_dir, core_exe, dev, protocol, START_WAIT)
}

fn ensure_core_after_update_within(
    data_dir: &Path,
    core_exe: &Path,
    dev: bool,
    protocol: u32,
    wait: Duration,
) -> Result<Endpoint, String> {
    let failed = match ensure_core_within(data_dir, core_exe, dev, wait) {
        Ok(endpoint) => return Ok(endpoint),
        Err(failed) if !failed.stopped => return Err(failed.message),
        Err(failed) => failed.message,
    };
    let Some(install_dir) = core_exe.parent() else {
        return Err(failed);
    };
    if !update::old_core_fits(install_dir, data_dir, protocol) {
        return Err(failed);
    }
    update::put_back_core(install_dir).map_err(|undo| format!("{failed} {undo}"))?;
    let mut endpoint = ensure_core_within(data_dir, core_exe, dev, wait).map_err(|again| {
        format!(
            "{failed} The core from before the update was put back, and it did not start either: {}",
            again.message
        )
    })?;
    endpoint.rolled_back = true;
    Ok(endpoint)
}

/// Why no core answered. `stopped` when the core started for it is known not to be running: it
/// could not start, or exited for any reason but another core holding the data folder.
struct NoCore {
    message: String,
    stopped: bool,
}

#[derive(Deserialize)]
struct InstanceFile {
    port: u16,
    token: String,
    pid: u32,
    /// The core an update brought failed, and this is the one from before it.
    #[serde(default)]
    went_back: bool,
}

fn ensure_core_within(
    data_dir: &Path,
    core_exe: &Path,
    dev: bool,
    wait: Duration,
) -> Result<Endpoint, NoCore> {
    let instance = data_dir.join(INSTANCE_FILE);
    if let Some(endpoint) = from_before_an_update(&instance, core_exe) {
        return Ok(endpoint);
    }
    // The core removes its file only on a clean stop, so after a reboot or a kill it is stale.
    let mut stale = fs::read(&instance).ok();
    if let Some(endpoint) = stale.as_deref().and_then(|text| answering(text, core_exe)) {
        return Ok(endpoint);
    }
    let mut core = start(data_dir, core_exe, dev, false).map_err(|message| NoCore {
        message,
        stopped: true,
    })?;
    let mut core_running = true;
    let deadline = Instant::now() + wait;
    loop {
        if let Some(text) = fs::read(&instance)
            .ok()
            .filter(|text| Some(text) != stale.as_ref())
            && let Some(endpoint) = answering(&text, core_exe)
        {
            return Ok(endpoint);
        }
        if core_running && let Ok(Some(status)) = core.try_wait() {
            core_running = false;
            // Another core holds the data folder and may still be starting, or the file we
            // took for stale is its own: keep checking, and that file too.
            if status.code() != Some(ALREADY_RUNNING) {
                return Err(NoCore {
                    message: format!(
                        "The Feresa core ({}) exited with code {} before it answered; its log is in {}.",
                        core_exe.display(),
                        status
                            .code()
                            .map_or("unknown".into(), |code| code.to_string()),
                        data_dir.join("logs").display()
                    ),
                    stopped: true,
                });
            }
            stale = None;
        }
        if Instant::now() >= deadline {
            return Err(NoCore {
                message: format!(
                    "The Feresa core ({}) did not answer within {} s; its log is in {}.",
                    core_exe.display(),
                    wait.as_secs(),
                    data_dir.join("logs").display()
                ),
                stopped: false,
            });
        }
        thread::sleep(POLL);
    }
}

fn answering(text: &[u8], core_exe: &Path) -> Option<Endpoint> {
    let file: InstanceFile = serde_json::from_slice(text).ok()?;
    // Before the port: a dead port costs the whole connect wait, and after a reboot something
    // else may hold it.
    match runs(file.pid, core_exe)? {
        Runs::Installed => reach(file),
        Runs::Replaced if file.went_back => went_back(file, core_exe),
        Runs::Replaced => None,
    }
}

/// The core that failed goes, as its program would be started next time.
fn went_back(file: InstanceFile, core_exe: &Path) -> Option<Endpoint> {
    let mut endpoint = reach(file)?;
    if let Some(Err(err)) = core_exe.parent().map(update::put_back_core) {
        eprintln!("{err}");
    }
    endpoint.rolled_back = true;
    Some(endpoint)
}

fn reach(file: InstanceFile) -> Option<Endpoint> {
    TcpStream::connect_timeout(
        &SocketAddr::from((Ipv4Addr::LOCALHOST, file.port)),
        CONNECT_WAIT,
    )
    .ok()?;
    Some(Endpoint {
        port: file.port,
        token: file.token,
        rolled_back: false,
    })
}

/// While `core.json` names a core whose program an update has replaced, another one is about to
/// take over, or has failed to. Starting one then would only get in the way. One that is still
/// there after that never heard of the update.
fn from_before_an_update(instance: &Path, core_exe: &Path) -> Option<Endpoint> {
    let deadline = Instant::now() + CHANGE_OVER_WAIT;
    loop {
        let text = fs::read(instance).ok()?;
        let file: InstanceFile = serde_json::from_slice(&text).ok()?;
        if !matches!(runs(file.pid, core_exe)?, Runs::Replaced) {
            return None;
        }
        if file.went_back {
            return went_back(file, core_exe);
        }
        if Instant::now() >= deadline {
            return reach(file);
        }
        thread::sleep(POLL);
    }
}

enum Runs {
    Installed,
    /// A copy that an update set aside while it ran.
    Replaced,
}

/// Whether the process is alive and runs a program named like `core_exe`, so a reused pid does
/// not pass.
fn runs(pid: u32, core_exe: &Path) -> Option<Runs> {
    let image = image_of(pid)?;
    let (running, expected) = (
        image.file_name()?.to_str()?,
        core_exe.file_name()?.to_str()?,
    );
    if running.eq_ignore_ascii_case(expected) {
        Some(Runs::Installed)
    } else {
        is_program(running, expected).then_some(Runs::Replaced)
    }
}

/// The program a live process runs; `None` once it has exited or when it cannot be asked.
pub fn image_of(pid: u32) -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::STILL_ACTIVE;
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };

    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if raw.is_null() {
        return None;
    }
    let process = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut code = 0u32;
    if unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) } == 0
        || code != STILL_ACTIVE as u32
    {
        return None;
    }
    let mut name = [0u16; 1024];
    let mut len = name.len() as u32;
    let named = unsafe {
        QueryFullProcessImageNameW(
            process.as_raw_handle(),
            PROCESS_NAME_WIN32,
            name.as_mut_ptr(),
            &mut len,
        )
    };
    if named == 0 {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&name[..len as usize])))
}

/// The core gets its own hidden console and leaves the app's job, so closing the app leaves it
/// running. As the `next` one it waits beside the running core for its turn.
pub(crate) fn start(
    data_dir: &Path,
    core_exe: &Path,
    dev: bool,
    next: bool,
) -> Result<Child, String> {
    let mut command = Command::new(core_exe);
    command
        .arg("--data-dir")
        .arg(data_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if dev {
        command.arg("--dev");
    }
    if next {
        command.arg("--next");
    }
    let flags = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP;
    let spawned = match command
        .creation_flags(flags | CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
    {
        // A job that forbids breaking away refuses the whole start; the core then shares the job.
        Err(err) if err.raw_os_error() == Some(ERROR_ACCESS_DENIED) => {
            command.creation_flags(flags).spawn()
        }
        other => other,
    };
    spawned.map_err(|err: io::Error| {
        format!(
            "Cannot start the Feresa core ({}): {err}",
            core_exe.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::net::TcpListener;
    use std::os::windows::io::OwnedHandle;
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::SystemTime;

    use super::*;

    /// `cargo test` builds the examples into `target\<profile>\examples`, a few folders above the test.
    fn stand_in() -> PathBuf {
        let test_exe = std::env::current_exe().unwrap();
        test_exe
            .ancestors()
            .map(|dir| dir.join("examples").join("stand_in_core.exe"))
            .find(|exe| exe.is_file())
            .expect("cargo test builds examples/stand_in_core.exe")
    }

    fn write_instance(dir: &Path, port: u16, token: &str, pid: u32) {
        let file =
            format!(r#"{{"port":{port},"token":"{token}","pid":{pid},"protocol_version":1}}"#);
        fs::write(dir.join("core.json"), file).unwrap();
    }

    /// Ends the stand-in the call started, if it started one, so a failed assert leaves none behind.
    fn finish(dir: &Path, started: Result<Endpoint, String>) -> Endpoint {
        let endpoint = started.unwrap_or_else(|err| panic!("{err}"));
        if endpoint.token == "fresh" {
            let file: serde_json::Value =
                serde_json::from_slice(&fs::read(dir.join("core.json")).unwrap()).unwrap();
            let pid = file["pid"].to_string();
            Command::new("taskkill")
                .args(["/PID", &pid, "/F"])
                .output()
                .unwrap();
        }
        endpoint
    }

    /// The pid of a stand-in that has already exited. Hold the handle so the pid is not reused.
    fn exited_stand_in() -> (u32, OwnedHandle) {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("stand-in.mode"), "exit 0").unwrap();
        let mut child = Command::new(stand_in())
            .arg("--data-dir")
            .arg(dir.path())
            .spawn()
            .unwrap();
        child.wait().unwrap();
        (child.id(), child.into())
    }

    #[test]
    fn uses_a_core_that_answers() {
        let dir = tempfile::tempdir().unwrap();
        let core = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = core.local_addr().unwrap().port();
        // This test's own process plays the running core; starting one would fail.
        let test_exe = std::env::current_exe().unwrap();
        let core_exe = Path::new("no-such-folder").join(test_exe.file_name().unwrap());
        write_instance(dir.path(), port, "running", std::process::id());

        let endpoint =
            ensure_core(dir.path(), &core_exe, false).unwrap_or_else(|err| panic!("{err}"));
        assert_eq!(endpoint.port, port);
        assert_eq!(endpoint.token, "running");
    }

    #[test]
    fn starts_one_when_the_file_is_stale() {
        let dir = tempfile::tempdir().unwrap();
        let stale_port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let (exited_pid, _exited) = exited_stand_in();
        write_instance(dir.path(), stale_port, "stale", exited_pid);
        fs::write(dir.path().join("stand-in.mode"), "serve").unwrap();

        let checking = Instant::now();
        let stale = answering(
            &fs::read(dir.path().join("core.json")).unwrap(),
            &stand_in(),
        );
        let checked_in = checking.elapsed();
        let started = ensure_core(dir.path(), &stand_in(), true);
        let returned = SystemTime::now();
        let endpoint = finish(dir.path(), started);
        let written = fs::metadata(dir.path().join("core.json"))
            .unwrap()
            .modified()
            .unwrap();

        assert_ne!(endpoint.port, stale_port);
        assert_eq!(endpoint.token, "fresh");
        // A dead port costs a full connect wait on Windows; the dead pid must spare it.
        assert!(stale.is_none());
        assert!(
            checked_in < Duration::from_millis(100),
            "checking the stale file took {checked_in:?}"
        );
        let noticed = returned.duration_since(written).unwrap_or_default();
        assert!(
            noticed < Duration::from_millis(100),
            "the new core.json was taken up {noticed:?} after it was written"
        );
    }

    #[test]
    fn ignores_a_stale_file_whose_port_is_taken() {
        let dir = tempfile::tempdir().unwrap();
        let squatter = TcpListener::bind("127.0.0.1:0").unwrap();
        let stale_port = squatter.local_addr().unwrap().port();
        let (exited_pid, _exited) = exited_stand_in();
        write_instance(dir.path(), stale_port, "stale", exited_pid);
        fs::write(dir.path().join("stand-in.mode"), "serve").unwrap();

        let started = ensure_core(dir.path(), &stand_in(), true);
        let endpoint = finish(dir.path(), started);
        assert_ne!(endpoint.port, stale_port);
        assert_eq!(endpoint.token, "fresh");
    }

    #[test]
    fn says_when_the_core_exits_before_answering() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("stand-in.mode"), "exit 7").unwrap();

        let err = ensure_core_within(dir.path(), &stand_in(), false, Duration::from_secs(3))
            .err()
            .expect("a core that exits is an error")
            .message;
        assert!(err.contains("exited with code 7"), "{err}");
        assert!(err.contains("stand_in_core.exe"), "{err}");
    }

    #[test]
    fn keeps_waiting_when_another_core_holds_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("stand-in.mode"), "exit 3").unwrap();

        let err = ensure_core_within(dir.path(), &stand_in(), false, Duration::from_secs(1))
            .err()
            .expect("no core ever answers")
            .message;
        assert!(err.contains("did not answer within 1 s"), "{err}");
    }

    /// An install folder where an update just swapped the core: the stand-in as the core before,
    /// saying it speaks protocol 2 and knows 5 database steps, and a changed copy as the new one.
    fn swapped_install() -> tempfile::TempDir {
        let install = tempfile::tempdir().unwrap();
        fs::copy(stand_in(), install.path().join("feresa-core.old.exe")).unwrap();
        let mut new_core = fs::read(stand_in()).unwrap();
        new_core.extend_from_slice(b"the new core");
        fs::write(install.path().join("feresa-core.exe"), new_core).unwrap();
        fs::write(
            install.path().join("stand-in.version"),
            "feresa-core 0.1.0 (protocol 2, schema 5)",
        )
        .unwrap();
        install
    }

    fn database(dir: &Path, schema: u32) {
        let mut header = vec![0u8; 100];
        header[..16].copy_from_slice(b"SQLite format 3\0");
        header[60..64].copy_from_slice(&schema.to_be_bytes());
        fs::write(dir.join("feresa.db"), header).unwrap();
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_new_core_that_fails_before_migrating_is_rolled_back() {
        let install = swapped_install();
        let data = tempfile::tempdir().unwrap();
        database(data.path(), 5);
        // The new core exits at once; the one put back serves.
        fs::write(data.path().join("stand-in.mode"), "exit 7\nserve").unwrap();
        let core_exe = install.path().join("feresa-core.exe");

        let started = ensure_core_after_update(data.path(), &core_exe, false, 2);
        let endpoint = finish(data.path(), started);
        assert!(endpoint.rolled_back);
        assert_eq!(endpoint.token, "fresh");
        assert_eq!(fs::read(&core_exe).unwrap(), fs::read(stand_in()).unwrap());
        assert_eq!(
            names(install.path()),
            ["feresa-core.exe", "stand-in.version"]
        );

        // The core before also runs when the new one cannot start at all.
        let install = swapped_install();
        let data = tempfile::tempdir().unwrap();
        database(data.path(), 5);
        fs::write(data.path().join("stand-in.mode"), "serve").unwrap();
        fs::write(install.path().join("feresa-core.exe"), "not a program").unwrap();
        let started = ensure_core_after_update(
            data.path(),
            &install.path().join("feresa-core.exe"),
            false,
            2,
        );
        assert!(finish(data.path(), started).rolled_back);
    }

    /// The core from before an update, running from where the update set its program aside.
    fn spare(install: &Path, data: &Path) -> Child {
        fs::write(data.join("stand-in.mode"), "serve").unwrap();
        let core = Command::new(install.join("feresa-core.old.exe"))
            .arg("--data-dir")
            .arg(data)
            .spawn()
            .unwrap();
        feresa_testing::until_blocking("the spare to serve", || data.join("core.json").is_file());
        core
    }

    #[test]
    fn the_core_before_that_went_on_is_used_and_put_back() {
        let install = swapped_install();
        let data = tempfile::tempdir().unwrap();
        let mut spare = spare(install.path(), data.path());
        let core_exe = install.path().join("feresa-core.exe");
        let written = fs::read_to_string(data.path().join("core.json")).unwrap();
        fs::write(
            data.path().join("core.json"),
            written.replace('}', r#","went_back":true}"#),
        )
        .unwrap();

        // Starting another one fails the test: it would exit at once.
        fs::write(data.path().join("stand-in.mode"), "exit 7").unwrap();
        let endpoint = ensure_core(data.path(), &core_exe, false);
        let again = ensure_core(data.path(), &core_exe, false);
        spare.kill().unwrap();
        spare.wait().unwrap();
        assert!(endpoint.unwrap_or_else(|err| panic!("{err}")).rolled_back);
        assert_eq!(fs::read(&core_exe).unwrap(), fs::read(stand_in()).unwrap());
        // Its program has its own name again, so nothing more went back.
        assert!(!again.unwrap_or_else(|err| panic!("{err}")).rolled_back);
    }

    #[test]
    fn a_core_whose_program_was_replaced_is_given_time_to_hand_over() {
        let install = swapped_install();
        let data = tempfile::tempdir().unwrap();
        let mut spare = spare(install.path(), data.path());
        let core_exe = install.path().join("feresa-core.exe");
        let asked = Instant::now();
        let endpoint = ensure_core(data.path(), &core_exe, false);
        let waited = asked.elapsed();
        spare.kill().unwrap();
        spare.wait().unwrap();
        // It never went, so it is still the core.
        assert!(!endpoint.unwrap_or_else(|err| panic!("{err}")).rolled_back);
        assert!(waited >= CHANGE_OVER_WAIT);
        assert_ne!(fs::read(&core_exe).unwrap(), fs::read(stand_in()).unwrap());
    }

    #[test]
    fn a_new_core_that_migrated_is_not_rolled_back() {
        let refused = |schema: u32, log: Option<&[u8]>, protocol: u32| {
            let install = swapped_install();
            let data = tempfile::tempdir().unwrap();
            database(data.path(), schema);
            if let Some(log) = log {
                fs::write(data.path().join("feresa.db-wal"), log).unwrap();
            }
            fs::write(data.path().join("stand-in.mode"), "exit 7\nserve").unwrap();
            let core_exe = install.path().join("feresa-core.exe");
            let err = ensure_core_after_update(data.path(), &core_exe, false, protocol)
                .err()
                .expect("the failed core stays");
            assert!(err.contains("exited with code 7"), "{err}");
            assert_ne!(fs::read(&core_exe).unwrap(), fs::read(stand_in()).unwrap());
            assert_eq!(
                names(install.path()),
                ["feresa-core.exe", "feresa-core.old.exe", "stand-in.version"]
            );
        };
        // The database is past what the core before knows.
        refused(6, None, 2);
        // Its log may hold a step the header does not show yet.
        refused(5, Some(&[0u8; 4096]), 2);
        // The window speaks a protocol the core before does not.
        refused(5, None, 3);
    }

    #[test]
    fn a_core_that_is_still_starting_is_not_rolled_back() {
        let install = swapped_install();
        let data = tempfile::tempdir().unwrap();
        database(data.path(), 5);
        fs::write(data.path().join("stand-in.mode"), "silent").unwrap();
        let core_exe = install.path().join("feresa-core.exe");

        let err = ensure_core_after_update_within(
            data.path(),
            &core_exe,
            false,
            2,
            Duration::from_secs(1),
        )
        .err()
        .expect("a core that never answers is an error");
        let pid = fs::read_to_string(data.path().join("stand-in.pid")).unwrap();
        Command::new("taskkill")
            .args(["/PID", pid.trim(), "/F"])
            .output()
            .unwrap();
        assert!(err.contains("did not answer within 1 s"), "{err}");
        assert!(install.path().join("feresa-core.old.exe").is_file());
    }

    #[test]
    fn gives_up_after_the_wait_with_a_clear_message() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("stand-in.mode"), "silent").unwrap();

        let err = ensure_core_within(dir.path(), &stand_in(), false, Duration::from_secs(1))
            .err()
            .expect("a core that never answers is an error")
            .message;
        assert!(err.contains("did not answer within 1 s"), "{err}");
        assert!(err.contains("stand_in_core.exe"), "{err}");
    }
}
