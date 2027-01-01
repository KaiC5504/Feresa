//! What goes to another device: the whole test runs of this PC to a laptop, which is faster at them,
//! and every heavy command once this PC is full. It is held as it is about to start, and its Claude
//! told how to run it there. What runs already stays where it is.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use feresa_agents::driver::HookAsk;
use feresa_protocol::{Device, DeviceId, DeviceKind, ProjectId};
use futures_util::future::join_all;
use tokio::time::{Instant, timeout};

use super::cli::{quoted, spelled};
use super::heavy::{STAYS, WholeTests, heavy_part, to_learn, whole_tests};
use super::there::{Place, place_of};
use crate::commands::{Shell, split};
use crate::guard::folders_run_in;
use crate::moves::wire::{Answer, Ask};
use crate::programs::Ran;
use crate::store::prefs;
use crate::{Core, lock};

/// How long a device that could not run a project's command is left alone with that project.
const FAILED: Duration = Duration::from_secs(10 * 60);
/// The most commands remembered as heavy, for each project.
const LEARNED: usize = 100;
/// The CPU time that makes a command a heavy one, two minutes in ticks of 100 ns, and how many
/// threads it kept busy on average, which a server that runs for hours does not.
const HEAVY: u64 = 2 * 60 * 10_000_000;
const HEAVY_THREADS: u64 = 2;
/// A whole test run that took this long here, in ticks of 100 ns, gains from going elsewhere.
const LONG: u64 = 45 * 10_000_000;
/// One that took less there, with getting it there and back, is better off here.
const SHORT_THERE: Duration = Duration::from_secs(25);

/// A device and the project whose command it would run.
pub(super) type With = (DeviceId, String);

impl super::Runs {
    /// Notes how long a whole test run took, by its words.
    fn timed(&self, project: &ProjectId, tests: WholeTests, is_short: bool) {
        let mut short = lock(&self.short);
        let run = (project.clone(), tests.name);
        match is_short {
            true => short.insert(run),
            false => short.remove(&run),
        };
    }

    fn is_short(&self, project: &ProjectId, tests: &WholeTests) -> bool {
        lock(&self.short).contains(&(project.clone(), tests.name.clone()))
    }

    /// Whether the device could be kept for one command: not when another has it already.
    fn keep(&self, with: With, time: Duration) -> bool {
        let mut kept = lock(&self.kept);
        kept.retain(|_, until| *until > Instant::now());
        if kept.contains_key(&with) {
            return false;
        }
        kept.insert(with, Instant::now() + time);
        true
    }

    fn keep_on(&self, with: With, time: Duration) {
        lock(&self.kept).insert(with, Instant::now() + time);
    }

    pub(super) fn let_go(&self, with: &With) {
        lock(&self.kept).remove(with);
    }

    pub(super) fn failed(&self, with: With) {
        self.keep_on(with, FAILED);
    }
}

/// Why a chat's command must not start here now, with how to run it elsewhere. `None` when it is
/// to start: there is room here, it is not heavy, or no other device could take it.
pub(crate) async fn elsewhere(
    core: &Arc<Core>,
    project: &ProjectId,
    ask: &HookAsk,
) -> Option<String> {
    let full = core.load.full();
    let command = ask.input.get("command")?.as_str()?;
    if command.contains(STAYS) || full.is_none() && !command.contains("test") {
        return None;
    }
    let devices = core.devices.list();
    // A laptop's own test runs would only be slower on the PC.
    let has_faster = devices.kind == DeviceKind::Desktop;
    let could = |it: &Device| it.online && (full.is_some() || is_faster(it));
    if full.is_none() && !has_faster || !devices.devices.iter().any(could) {
        return None;
    }
    let shell = Shell::of(&ask.tool);
    let learned = learned(core, project).await;
    let at = match &full {
        Some(_) => heavy_part(command, shell, &learned)?,
        None => {
            let tests = whole_tests(command, shell, &learned)?;
            if core.runs.is_short(project, &tests) {
                return None;
            }
            tests.at
        }
    };
    let folder = folder_of(command, shell, at, &ask.cwd);
    let finding = async {
        let place = place_of(&folder).await;
        let place = place.inspect_err(|err| {
            tracing::info!("a heavy command stays here: {}", err.message);
        });
        let place = place.ok().filter(|it| full.is_some() || it.is_cargos())?;
        let device = with_room(core, &place, could).await;
        if device.is_none() {
            tracing::info!("a heavy command stays here: no device has room");
        }
        device
    };
    let Ok(device) = timeout(core.config.run_limits.find_within, finding).await else {
        tracing::info!("a heavy command stays here: no device was found in time");
        return None;
    };
    told(&core.config.data_dir, full.as_deref(), &device?.name)
}

fn is_faster(device: &Device) -> bool {
    device.kind == DeviceKind::Laptop
}

/// Where the line's command at `at` runs, after any `cd` before it.
fn folder_of(line: &str, shell: Shell, at: usize, cwd: &Path) -> PathBuf {
    let folders = folders_run_in(line, shell, &cwd.to_string_lossy(), std::env::temp_dir());
    // One that the text does not tell is left out, and then nobody knows whose the others are.
    let all_told = folders.len() == split(line, shell).len();
    match folders.get(at).filter(|_| all_told) {
        Some(folder) => PathBuf::from(folder),
        None => cwd.to_owned(),
    }
}

fn told(data_dir: &Path, full: Option<&str>, device: &str) -> Option<String> {
    let run = spelled(data_dir, &quoted(device))?;
    let why = match full {
        Some(full) => format!(
            "Feresa held this command; nothing is wrong with it. This PC is full ({full}) and the \
             owner's {device} has room, so run it there, in Bash:"
        ),
        None => format!(
            "Feresa held this command; nothing is wrong with it. Whole test runs go to the \
             owner's {device} first, which is faster at them and has room. Run the tests there, \
             with what they need from the rest of the line, in Bash:"
        ),
    };
    Some(format!(
        "{why} `{run} '<command>'`. Describe it and put it in the background as you would here. It \
         runs on the files of the folder you start \
         it in, as they are now: change to another folder before it, as in `cd <folder> && {run} \
         '<command>'`, and have no full paths in the quotes. What git ignores, such as \
         node_modules, is not there: install that in the same command. Only the output and the exit code come back. If it \
         has to run on this PC, because it changes or makes something needed here or because \
         {device} could not run it, run it as it was with `{STAYS}` at its end."
    ))
}

/// A device that `could`, says it has room and runs nothing for the project, now kept for it.
async fn with_room(core: &Core, place: &Place, could: impl Fn(&Device) -> bool) -> Option<Device> {
    let project = place.project();
    let online = core.devices.list().devices.into_iter();
    let with = |device: &Device| (device.id.clone(), project.clone());
    let limits = &core.config.run_limits;
    // Until it says that it has room it counts as one without, also when this is given up.
    let free = online.filter(|it| {
        let may = could(it) && !core.runs.tasks.has(&it.id, &project);
        may && core.runs.keep(with(it), limits.no_room_for)
    });
    let asked = free.map(|device| async {
        let room = core.devices.ask(&device.id, Ask::Room).await;
        matches!(room, Ok(Answer::Room { spare: true })).then_some(device)
    });
    let mut with_room = join_all(asked).await.into_iter().flatten();
    let first = with_room.next()?;
    core.runs.keep_on(with(&first), limits.named_for);
    for other in with_room {
        core.runs.let_go(&with(&other));
    }
    Some(first)
}

fn learned_by(project: &ProjectId) -> String {
    format!("heavy:{}", project.0)
}

async fn learned(core: &Core, project: &ProjectId) -> Vec<String> {
    let name = learned_by(project);
    let learned = core.store.call(move |db| prefs::get(db, &name)).await;
    learned
        .inspect_err(|err| tracing::error!("reading which commands are heavy failed: {err:#}"))
        .ok()
        .flatten()
        .unwrap_or_default()
}

fn was_heavy(ran: &Ran) -> bool {
    ran.cpu >= HEAVY && ran.cpu >= ran.took.saturating_mul(HEAVY_THREADS)
}

/// Notes how long a whole test run took on another device, once its tests passed there.
pub(super) async fn passed_there(core: &Core, project: &ProjectId, command: &str, took: Duration) {
    let learned = learned(core, project).await;
    if let Some(tests) = whole_tests(command, Shell::Bash, &learned) {
        core.runs.timed(project, tests, took < SHORT_THERE);
    }
}

/// Remembers a command that kept this PC busy, and that a whole test run took long here. One that was
/// over soon may only not have compiled.
pub(crate) async fn learn(core: Arc<Core>, project: ProjectId, ran: Ran) {
    if ran.took >= LONG && ran.command.contains("test") {
        let learned = learned(&core, &project).await;
        if let Some(tests) = whole_tests(&ran.command, ran.shell, &learned) {
            core.runs.timed(&project, tests, false);
        }
    }
    if !was_heavy(&ran) {
        return;
    }
    let Some(key) = to_learn(&ran.command, ran.shell) else {
        return;
    };
    let name = learned_by(&project);
    let learned = core.store.call(move |db| {
        let mut all: Vec<String> = prefs::get(db, &name)?.unwrap_or_default();
        if all.contains(&key) {
            return Ok(());
        }
        if all.len() == LEARNED {
            all.remove(0);
        }
        tracing::info!(command = key, "learned that a command is heavy");
        all.push(key);
        prefs::set(db, &name, &all)
    });
    if let Err(err) = learned.await {
        tracing::error!("remembering a heavy command failed: {err:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::super::Runs;
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_device_is_kept_for_one_at_a_time_and_left_alone_after_a_failure() {
        const TIME: Duration = Duration::from_secs(30);
        let runs = Runs::default();
        let with = |project: &str| (DeviceId("laptop".into()), project.to_owned());
        assert!(runs.keep(with("a"), TIME));
        assert!(!runs.keep(with("a"), TIME));
        assert!(runs.keep(with("b"), TIME));
        tokio::time::advance(TIME).await;
        assert!(runs.keep(with("a"), TIME));
        runs.let_go(&with("a"));
        assert!(runs.keep(with("a"), TIME));
        runs.failed(with("a"));
        tokio::time::advance(TIME).await;
        assert!(!runs.keep(with("a"), TIME));
        tokio::time::advance(FAILED).await;
        assert!(runs.keep(with("a"), TIME));
    }

    #[test]
    fn a_command_runs_where_the_line_has_changed_to() {
        let folder = |line: &str| {
            let at = heavy_part(line, Shell::Bash, &[]).unwrap();
            folder_of(line, Shell::Bash, at, Path::new(r"D:\w\one"))
        };
        assert_eq!(folder("cargo test"), Path::new("d:/w/one"));
        let other = Path::new("d:/w/two/sub");
        assert_eq!(folder("cd /d/w/two && cd sub && cargo test | tail"), other);
        assert_eq!(folder("cd \"$X\" && cargo test"), Path::new(r"D:\w\one"));
    }

    async fn core() -> (tempfile::TempDir, crate::RunningCore) {
        let dir = tempfile::tempdir().unwrap();
        let config = crate::CoreConfig::new(dir.path().to_path_buf(), true);
        let running = crate::start(config, crate::base_router()).await.unwrap();
        (dir, running)
    }

    #[tokio::test]
    async fn a_command_that_kept_the_pc_busy_is_learned_for_its_project() {
        let (_dir, running) = core().await;
        let (app, other) = (ProjectId("app".into()), ProjectId("other".into()));
        let ran = |command: &str, cpu: u64, took: u64| Ran {
            command: command.into(),
            shell: Shell::Bash,
            cpu,
            took,
        };
        for ran in [
            ran("node render.mjs a", HEAVY, HEAVY / 8),
            ran("node render.mjs b", HEAVY, HEAVY / 8),
            ran("node quick.mjs", HEAVY - 1, HEAVY / 8),
            ran("node server.mjs", HEAVY * 5, HEAVY * 5),
        ] {
            learn(running.core.clone(), app.clone(), ran).await;
        }
        assert_eq!(learned(&running.core, &app).await, ["node render.mjs"]);
        assert_eq!(learned(&running.core, &other).await, [] as [&str; 0]);
        running.stop(crate::Stop::Quit).await;
    }

    #[tokio::test]
    async fn a_whole_test_run_that_is_over_soon_is_known_until_it_takes_long() {
        let (_dir, running) = core().await;
        let app = ProjectId("app".into());
        let short = || {
            let tests = whole_tests("cd x && cargo test -p small", Shell::Bash, &[]).unwrap();
            running.core.runs.is_short(&app, &tests)
        };
        let here = async |took: u64| {
            let ran = Ran {
                command: "cargo test -p small | tail".into(),
                shell: Shell::Bash,
                cpu: 0,
                took,
            };
            learn(running.core.clone(), app.clone(), ran).await;
        };
        let there = |took| passed_there(&running.core, &app, "cargo test -p small", took);
        here(LONG - 1).await;
        assert!(!short(), "it may not have compiled");
        there(Duration::from_secs(5)).await;
        assert!(short());
        here(LONG - 1).await;
        assert!(short());
        here(LONG).await;
        assert!(!short());
        there(Duration::from_secs(5)).await;
        there(SHORT_THERE).await;
        assert!(!short());
        running.stop(crate::Stop::Quit).await;
    }

    #[test]
    fn claude_is_told_the_whole_command_line() {
        let text = told(Path::new(r"C:\data"), Some("CPU 100%"), "My Laptop").unwrap();
        assert!(text.contains("(CPU 100%) and the owner's My Laptop has room"));
        assert!(
            text.contains(" on 'My Laptop' --data-dir C:/data -- '<command>'`"),
            "{text}"
        );
    }
}
