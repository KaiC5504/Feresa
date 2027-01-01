//! This device's session has the command, and another device runs it.

use std::collections::HashMap;
use std::path::Path;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use feresa_link::{Stream, frame};
use feresa_protocol::{
    Device, DeviceRunEnded, DeviceRunOutput, DeviceRunParams, DeviceTaskState, OnDeviceRunOutput,
    ProgramLeft, RpcError, Session,
};
use tokio::io::AsyncRead;
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep, timeout};

use super::extra::passed_there;
use super::tasks::{Asked, By, Shown};
use super::{Load, Run, Said, SmallFile, Wanted, What, copy, say};
use crate::Core;
use crate::devices::SILENCE;
use crate::events::Conn;
use crate::git;
use crate::made;
use crate::moves::ignored;
use crate::moves::wire::{Opening, STANDSTILL, one_line};
use crate::moves::work::{Snapshot, snapshot};
use crate::router::{bad_request, conflict, internal, unavailable};
use crate::store::sessions;

const MB: u64 = 1 << 20;
/// The ignored files a command may need are settings, which are small.
const EACH: u64 = MB;
const IN_ALL: u64 = 5 * MB;
/// Runs are for when this PC is overloaded, where git's usual limit is soon over.
const PATIENT: Duration = Duration::from_secs(2 * 60);
/// A device at work says so every three seconds.
const QUIET: Duration = Duration::from_secs(5);

/// How a command there ended.
enum Went {
    Ended {
        code: i32,
        /// Whether it printed that tests passed, and of none that failed.
        passed: bool,
    },
    /// It was asked to stop; with something left, not all of it ended.
    Stopped(Vec<ProgramLeft>),
    /// The link was cut to stop it.
    Cut,
}

/// Runs the command there and passes its output on to `conn`. Dropping this stops it.
pub(crate) async fn run(
    core: &Arc<Core>,
    conn: &Conn,
    params: DeviceRunParams,
) -> Result<DeviceRunEnded, RpcError> {
    let device = named(core, &params.device)?;
    let place = git::with_limit(PATIENT, place_of(Path::new(&params.folder))).await?;
    let begun = Instant::now();
    let session = match &params.temp {
        Some(temp) => session_of(core, temp).await,
        None => None,
    };
    let project = place.project();
    let of = session.as_ref().map(|it| it.project_id.clone());
    let session = session.map(|it| it.id);
    let shown = core
        .runs
        .tasks
        .begin(&device, &project, session, &params.command);
    let with = (device.id.clone(), project);
    core.runs.let_go(&with);
    let waited = shown.waited();
    // Apart from this, so that a command nobody waits for any more is still seen to end.
    let (core, conn) = (core.clone(), conn.clone());
    let ran = tokio::spawn(async move {
        let went = tokio::select! {
            went = send(&core, &conn, &device, place, params.command.clone(), &shown) => went,
            () = shown.hung_up() => Ok(Went::Cut),
        };
        let passed = matches!(went, Ok(Went::Ended { passed: true, .. }));
        let ended = settle(&device, &shown, went);
        // Bash's own codes for a program that is not there or does not start.
        let no_tool = matches!(ended, Ok(DeviceRunEnded { code: 126 | 127 }));
        if no_tool || ended.is_err() && shown.stopped_by().is_none() {
            core.runs.failed(with);
        }
        if let Some(of) = of.filter(|_| passed) {
            passed_there(&core, &of, &params.command, begun.elapsed()).await;
        }
        ended
    });
    let ran = ran.await.map_err(|err| internal(err.into()));
    drop(waited);
    ran?
}

/// Shows how it went, and says it to whoever ran the command.
fn settle(
    device: &Device,
    shown: &Shown,
    went: Result<Went, RpcError>,
) -> Result<DeviceRunEnded, RpcError> {
    let failed = |why: String| DeviceTaskState::Failed { why };
    let left = match went {
        Ok(Went::Ended { code, .. }) => {
            shown.code(code);
            shown.end(match code {
                0 => DeviceTaskState::Done,
                code => failed(format!("Exit code {code}")),
            });
            return Ok(DeviceRunEnded { code });
        }
        Err(err) => {
            shown.end(failed(err.message.clone()));
            return Err(err);
        }
        Ok(Went::Stopped(left)) => left.first().map(|it| it.why.clone()),
        Ok(Went::Cut) => shown.runs().then(|| {
            let name = &device.name;
            format!("Cut off here, but {name} did not say that it ended there.")
        }),
    };
    let who = match shown.stopped_by() {
        Some(By::Claude) => "This command was stopped with stop_program.",
        Some(By::Left) => "The command was stopped.",
        Some(By::Owner) | None => {
            "The owner stopped this command in Feresa. Do not run it again, there or here, unless \
             they ask."
        }
    };
    shown.end(match &left {
        Some(why) => failed(why.clone()),
        None => DeviceTaskState::Stopped,
    });
    Err(conflict(match left {
        Some(why) => format!("{who} It may still run: {why}"),
        None => who.to_owned(),
    }))
}

/// The session whose Claude was given the folder `temp` for its temporary files.
async fn session_of(core: &Core, temp: &str) -> Option<Session> {
    let sessions = core.store.call(|db| sessions::list(db, None)).await;
    let sessions = sessions
        .inspect_err(|err| tracing::warn!("cannot tell whose command this is: {err:#}"))
        .ok()?;
    let of_session = |session: &Session| {
        let folder = made::temp_dir(core, &session.id);
        let name = folder.file_name();
        Path::new(temp).iter().any(|part| Some(part) == name)
    };
    sessions.into_iter().find(of_session)
}

/// The next thing the device says besides how busy it is.
async fn hear(from: &mut (impl AsyncRead + Unpin), shown: &Shown) -> std::io::Result<Said> {
    loop {
        let mut said = pin!(frame::read(from));
        let said = tokio::select! {
            said = &mut said => said?,
            () = sleep(QUIET) => {
                shown.silent(true);
                let said = timeout(SILENCE - QUIET, said).await??;
                shown.silent(false);
                said
            }
        };
        match said {
            Said::Busy(load) => shown.load(Some(*load)),
            said => return Ok(said),
        }
    }
}

async fn send(
    core: &Arc<Core>,
    conn: &Conn,
    device: &Device,
    place: Place,
    command: String,
    shown: &Shown,
) -> Result<Went, RpcError> {
    let name = &device.name;
    let project = place.project();
    let worktree = place.top.to_lowercase();
    let Place { top, folder, .. } = place;
    let top = Path::new(&top);

    let lost = |err: std::io::Error| {
        tracing::warn!("a command on {name} was cut off: {err}");
        unavailable(format!(
            "{name} stopped answering, so the command was cut off."
        ))
    };
    let opening = Opening::Run(Run { project, worktree });
    let stream = core.devices.open(&device.id, &opening).await;
    let mut stream = stream.map_err(lost)?;
    let note = |text: String| tell(conn, true, format!("feresa: {text}\n").as_bytes());
    let mut waiting = false;
    let have = loop {
        match hear(&mut stream.recv, shown).await {
            Ok(Said::Ready { have }) => break have,
            Ok(Said::Failed(why)) => return Err(conflict(one_line(&why))),
            Ok(Said::Waiting) if !waiting => {
                waiting = true;
                shown.state(DeviceTaskState::Waiting);
                note(format!("waiting for another command on {name}"));
            }
            Ok(_) => {}
            // A build without runs drops the stream, as one that went away does.
            Err(err) => return Err(lost(err)),
        }
    };
    shown.state(DeviceTaskState::Sending);
    // It says nothing until it has the files.
    shown.load(None);

    let dir = std::env::temp_dir().join(format!("feresa-run-{}", uuid::Uuid::now_v7()));
    std::fs::create_dir(&dir).map_err(|err| internal(err.into()))?;
    let _gone_after = Scratch(&dir);
    let bundle = dir.join("files");
    // The other device waits for as long as it hears that this one is still at it.
    let packing = async {
        let taken = snapshot(top, have.as_deref(), &bundle).await?;
        let (files, big) = small_files(top).await?;
        anyhow::Ok((taken, files, big))
    };
    let (taken, files, big) = packing.await.map_err(internal)?;
    let Snapshot {
        commit,
        reference,
        left_out,
    } = taken.map_err(bad_request)?;
    let mut left_out: Vec<_> = left_out
        .into_iter()
        .map(|path| format!("{path} (a key or sign-in file)"))
        .collect();
    left_out.extend(big);
    if !left_out.is_empty() {
        note(format!("not sent: {}", left_out.join(", ")));
    }
    let opening = async {
        let file = tokio::fs::File::open(&bundle).await?;
        let bytes = file.metadata().await?.len();
        anyhow::Ok((file, bytes))
    };
    let (mut file, bytes) = opening.await.map_err(internal)?;
    let load = Load {
        command,
        folder,
        commit,
        reference,
        bundle: bytes,
        files,
    };
    say(&mut stream, &load).await.map_err(lost)?;
    let moved = |done| shown.sent(done, bytes);
    copy(&mut file, &mut stream.send, bytes, moved)
        .await
        .map_err(lost)?;
    drop(file);
    shown.state(DeviceTaskState::Running);
    note(format!("sent {:.1} MB to {name}", bytes as f64 / MB as f64));

    let Stream { send, recv } = &mut stream;
    let mut asks: Option<mpsc::Receiver<Asked>> = None;
    let mut unanswered: HashMap<u32, Asked> = HashMap::new();
    let mut last_ask = 0;
    let mut results = Results::default();
    loop {
        let mut next = pin!(hear(recv, shown));
        let said = loop {
            let ask = async { asks.as_mut()?.recv().await };
            tokio::select! {
                // What is asked goes first: output may never stop coming.
                biased;
                Some(asked) = ask => {
                    last_ask += 1;
                    let wanted = Wanted { ask: last_ask, what: asked.what.clone() };
                    let written = timeout(STANDSTILL, frame::write(send, &wanted)).await;
                    written.map_err(std::io::Error::from).flatten().map_err(lost)?;
                    unanswered.insert(last_ask, asked);
                }
                said = &mut next => break said,
            }
        };
        match said {
            Ok(Said::Output { err, data }) => {
                shown.printed(err, &data);
                results.take(&data);
                tell(conn, err, &data);
            }
            Ok(Said::Started) => asks = Some(shown.answers()),
            Ok(said @ (Said::Listed { ask, .. } | Said::Stopped { ask, .. })) => {
                let Some(asked) = unanswered.remove(&ask) else {
                    continue;
                };
                let all = match &said {
                    Said::Stopped { went, .. } if asked.what == What::StopAll => {
                        Some(went.as_ref().map(|it| it.left.clone()).unwrap_or_default())
                    }
                    _ => None,
                };
                let _ = asked.answer.send(said);
                if let Some(left) = all {
                    return Ok(Went::Stopped(left));
                }
            }
            Ok(Said::Ended { code }) => {
                let passed = code == 0 && results.passed && !results.failed;
                return Ok(Went::Ended { code, passed });
            }
            Ok(Said::Failed(why)) => return Err(conflict(one_line(&why))),
            Ok(_) => {}
            Err(err) => return Err(lost(err)),
        }
    }
}

/// What a test run printed of its results, as its exit code is that of a `tail` behind it.
#[derive(Default)]
struct Results {
    passed: bool,
    failed: bool,
    /// The end of what was printed, in which a word may have begun.
    begun: Vec<u8>,
}

impl Results {
    fn take(&mut self, printed: &[u8]) {
        const PASSED: &[u8] = b" passed";
        const FAILED: &[u8] = b"FAIL";
        self.begun.extend(printed);
        let has = |word: &[u8]| self.begun.windows(word.len()).any(|it| it == word);
        let (passed, failed) = (has(PASSED), has(FAILED));
        self.passed |= passed;
        self.failed |= failed;
        let keep = self.begun.len().saturating_sub(PASSED.len() - 1);
        self.begun.drain(..keep);
    }
}

/// Where a command runs: its folder is below the worktree's `top`, and `project` is the same for
/// all of a repository's worktrees.
#[derive(Debug)]
pub(super) struct Place {
    top: String,
    project: String,
    folder: String,
}

impl Place {
    pub fn project(&self) -> String {
        self.project.to_lowercase()
    }

    /// Cargo gets what a project needs by itself, so its tests run on any device.
    pub fn is_cargos(&self) -> bool {
        Path::new(&self.top).join("Cargo.toml").is_file()
    }
}

pub(super) async fn place_of(cwd: &Path) -> Result<Place, RpcError> {
    let not_git = || bad_request("Only a folder of a git repository can run elsewhere.");
    if !cwd.is_absolute() {
        return Err(bad_request("The folder has to be a full path."));
    }
    if !cwd.is_dir() {
        return Err(not_git());
    }
    let asked = [
        "rev-parse",
        "--path-format=absolute",
        "--show-toplevel",
        "--git-common-dir",
    ];
    let said = git::output(cwd, &asked).await.map_err(|err| {
        tracing::warn!("cannot tell the repository of {}: {err:#}", cwd.display());
        unavailable("Git did not answer on this PC. Run it again.")
    })?;
    if !said.status.success() {
        return Err(not_git());
    }
    let said = String::from_utf8_lossy(&said.stdout).into_owned();
    let mut lines = said.lines();
    let (Some(top), Some(project)) = (lines.next(), lines.next()) else {
        return Err(not_git());
    };
    let prefix = git::run(cwd, &["rev-parse", "--show-prefix"]).await;
    let prefix = prefix.map_err(internal)?;
    let folder = String::from_utf8_lossy(&prefix);
    Ok(Place {
        top: top.to_owned(),
        project: project.to_owned(),
        folder: folder.trim_end_matches(['\r', '\n', '/']).to_owned(),
    })
}

fn tell(conn: &Conn, err: bool, data: &[u8]) {
    conn.send::<OnDeviceRunOutput>(&DeviceRunOutput {
        err,
        data: STANDARD.encode(data),
    });
}

struct Scratch<'a>(&'a Path);

impl Drop for Scratch<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0);
    }
}

fn named(core: &Core, name: &str) -> Result<Device, RpcError> {
    if let Some(device) = core.devices.by_name(name) {
        if !device.online {
            return Err(unavailable(format!("{} is not online.", device.name)));
        }
        return Ok(device);
    }
    let paired = core.devices.list().devices;
    let names: Vec<_> = paired.iter().map(|it| it.name.as_str()).collect();
    Err(bad_request(if names.is_empty() {
        "No other device is paired. The owner pairs one on Feresa's Devices page.".into()
    } else {
        format!("No device is called {name}. Paired: {}.", names.join(", "))
    }))
}

/// The ignored files that go along, and those that stay behind, each with why.
async fn small_files(top: &Path) -> anyhow::Result<(Vec<SmallFile>, Vec<String>)> {
    let picked = ignored::pick(top).await?;
    let top = top.to_path_buf();
    let read = move || {
        let (mut files, mut big, mut taken) = (Vec::new(), picked.left_out, 0);
        for path in picked.files {
            let name = path.to_string_lossy().replace('\\', "/");
            let Ok(about) = std::fs::metadata(top.join(&path)) else {
                continue;
            };
            if about.len() > EACH || taken + about.len() > IN_ALL {
                big.push(format!("{name} (too large)"));
                continue;
            }
            let Ok(content) = std::fs::read(top.join(&path)) else {
                big.push(format!("{name} (could not be read)"));
                continue;
            };
            taken += content.len() as u64;
            files.push(SmallFile {
                path: name,
                content,
            });
        }
        (files, big)
    };
    Ok(tokio::task::spawn_blocking(read).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_run_passed_when_it_says_so() {
        let passed = |printed: &[&str]| {
            let mut results = Results::default();
            printed.iter().for_each(|it| results.take(it.as_bytes()));
            results.passed && !results.failed
        };
        assert!(passed(&[
            "test result: ok. 5 pas",
            "sed; 0 failed; 0 ignored"
        ]));
        assert!(passed(&[
            "Summary [ 1.2s] 5 tests run: 5 passed, 0 skipped"
        ]));
        assert!(!passed(&["error: could not compile `a`"]));
        assert!(!passed(&[
            "test result: ok. 5 passed",
            "test b ... FA",
            "ILED"
        ]));
    }

    #[tokio::test]
    async fn a_git_that_takes_too_long_does_not_make_a_folder_no_repository() {
        let folder = tempfile::tempdir().unwrap();
        let slow = git::with_limit(Duration::ZERO, place_of(folder.path())).await;
        let why = "Git did not answer on this PC. Run it again.";
        assert_eq!(slow.unwrap_err().message, why);
        let none = place_of(folder.path()).await;
        let why = "Only a folder of a git repository can run elsewhere.";
        assert_eq!(none.unwrap_err().message, why);
    }
}
