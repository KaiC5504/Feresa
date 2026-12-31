//! Whether a device is ready for work: its tools, sign-ins, disk and sleep, and how it stands with
//! the other devices. A check only looks, and one that could not run says so.

use std::collections::BTreeSet;
use std::future::Future;
use std::io;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::Arc;
use std::time::Duration;

use feresa_agents::LocateError;
use feresa_protocol::{
    CheckLine, CheckUp, CheckUpState, CheckedDevice, Device, DeviceCheckUp, DeviceId,
    DeviceUpdateState, RpcError,
};
use serde::{Deserialize, Serialize};
use tokio::time::timeout;

use crate::Core;
use crate::claude_update::newer;
use crate::devices::files::no_answer;
use crate::moves::wire::{Answer, Ask, Reply};
use crate::router::blocking;
use crate::store::{now_ms, prefs, projects};

mod mac;
mod machine;
mod needs;

pub use machine::{Machine, Power, ThisPc, Tool};

const KEYS: &str = "device.check_up.";
/// Long enough for a PC that is overloaded, where a program can take seconds to start.
const LIMIT: Duration = Duration::from_secs(20);
const GB: u64 = 1 << 30;
/// The owner's pick. Below 12 GB commands of other devices are refused.
const ENOUGH_FREE: u64 = 30 * GB;
const TOO_LONG: &str = "It took too long to answer.";
const NO_ANSWER: &str = "It ended with an error.";

/// What a device answers when another one asks how ready it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Findings {
    pub lines: Vec<CheckLine>,
    /// The version of its Claude Code, once it is known.
    pub claude: Option<String>,
    /// The devices it is paired with, and whether it reaches each.
    pub reaches: Vec<(DeviceId, bool)>,
}

pub(crate) fn fine(what: &str, says: impl Into<String>) -> CheckLine {
    CheckLine {
        what: what.into(),
        state: CheckUpState::Fine,
        says: says.into(),
        todo: None,
        command: None,
    }
}

fn problem(what: &str, says: impl Into<String>, todo: impl Into<String>) -> CheckLine {
    CheckLine {
        state: CheckUpState::Problem,
        todo: Some(todo.into()),
        ..fine(what, says)
    }
}

fn unknown(what: &str, why: impl Into<String>) -> CheckLine {
    CheckLine {
        state: CheckUpState::Unknown,
        todo: Some(why.into()),
        ..fine(what, format!("{what} could not be checked"))
    }
}

fn with(line: CheckLine, command: &str) -> CheckLine {
    CheckLine {
        command: Some(command.into()),
        ..line
    }
}

/// The line `check` comes to, or that it took too long.
async fn in_time(limit: Duration, what: &str, check: impl Future<Output = CheckLine>) -> CheckLine {
    let line = timeout(limit, check).await;
    line.unwrap_or_else(|_| unknown(what, TOO_LONG))
}

fn key(of: &CheckedDevice) -> String {
    match of {
        CheckedDevice::Here => format!("{KEYS}here"),
        CheckedDevice::Paired { device_id } => format!("{KEYS}{}", device_id.0),
        CheckedDevice::Mac => format!("{KEYS}mac"),
    }
}

pub(crate) fn forget(db: &rusqlite::Connection, id: &DeviceId) -> anyhow::Result<()> {
    let device_id = id.clone();
    prefs::remove(db, &key(&CheckedDevice::Paired { device_id }))
}

/// How the last check of each device went.
pub(crate) async fn last(core: &Arc<Core>) -> Result<Vec<DeviceCheckUp>, RpcError> {
    let paired = core.devices.list().devices.into_iter();
    let paired = paired.map(|it| (CheckedDevice::Paired { device_id: it.id }, it.online));
    let mut all = vec![(CheckedDevice::Here, true)];
    all.extend(paired);
    if mac::is_known(core).await {
        all.push((CheckedDevice::Mac, false));
    }
    core.db(move |db| {
        let known = all.into_iter().map(|(of, reached)| {
            let last = prefs::get(db, &key(&of))?;
            Ok(DeviceCheckUp { of, reached, last })
        });
        known.collect()
    })
    .await
}

/// Checks the device now. One that is off answers with its last check.
pub(crate) async fn run(core: &Arc<Core>, of: CheckedDevice) -> Result<DeviceCheckUp, RpcError> {
    let lines = match &of {
        CheckedDevice::Here => Some(here(core).await),
        CheckedDevice::Paired { device_id } => there(core, device_id).await?,
        CheckedDevice::Mac => mac::check(core).await,
    };
    let key = key(&of);
    let Some(lines) = lines else {
        let last = core.db(move |db| prefs::get(db, &key)).await?;
        let reached = false;
        return Ok(DeviceCheckUp { of, reached, last });
    };
    let checked = CheckUp {
        checked_ms: now_ms(),
        lines,
    };
    let kept = checked.clone();
    let paired = of.clone();
    let shared = core.clone();
    core.db(move |db| {
        // It may have been unpaired meanwhile, and nothing is kept of it then.
        if let CheckedDevice::Paired { device_id } = &paired
            && !shared.devices.is_paired(device_id)
        {
            return Ok(());
        }
        prefs::set(db, &key, &kept)
    })
    .await?;
    Ok(DeviceCheckUp {
        of,
        reached: true,
        last: Some(checked),
    })
}

async fn here(core: &Arc<Core>) -> Vec<CheckLine> {
    let mut lines = findings(core).await.lines;
    let devices = core.devices.list();
    let newer = devices
        .devices
        .iter()
        .find(|it| it.built_ms > devices.built_ms);
    let version = match newer {
        Some(than) => format!("Older than on {}", than.name),
        None => "Newest".into(),
    };
    let on = devices.devices.iter().filter(|it| it.online);
    let on: Vec<_> = on.map(|it| it.name.as_str()).collect();
    lines.push(fine(
        "Feresa",
        match on[..] {
            [] => version,
            _ => format!("{version}, reaches {}", on.join(" and ")),
        },
    ));
    lines
}

/// `None` when the device is off.
async fn there(core: &Arc<Core>, id: &DeviceId) -> Result<Option<Vec<CheckLine>>, RpcError> {
    let device = core.devices.paired(id)?;
    if !device.online {
        return Ok(None);
    }
    let asked = core.devices.ask(id, Ask::CheckUp);
    let (answer, own) = tokio::join!(asked, claude_version(core));
    let mut found = match answer {
        Ok(Answer::CheckedUp(found)) => found,
        Ok(other) => {
            let why = Reply::Answer(other).refusal(&device.name);
            return Ok(Some(vec![unknown(&device.name, why)]));
        }
        Err(err) => {
            tracing::warn!("a device did not say how ready it is: {err}");
            // It may have gone off meanwhile, which is no fault of its own.
            if !core.devices.paired(id)?.online {
                return Ok(None);
            }
            return Ok(Some(vec![unknown(
                &device.name,
                no_answer(&device.name, &err),
            )]));
        }
    };
    if let (Some(own), Some(theirs)) = (own, &found.claude)
        && newer(&own, theirs)
        && let Some(line) = found.lines.iter_mut().find(|it| it.what == CLAUDE)
        && line.state == CheckUpState::Fine
    {
        *line = with(
            problem(
                CLAUDE,
                format!("{CLAUDE} {theirs} is too old"),
                format!("This device has {own}, so no session can move there. Update it with"),
            ),
            "claude update",
        );
    }
    let all = core.devices.list();
    found.lines.push(feresa(&device, all.built_ms));
    found.lines.extend(unreached(&all.devices, &found.reaches));
    Ok(Some(found.lines))
}

/// How its version stands to the one here, which was `built_ms`.
fn feresa(device: &Device, built_ms: Option<i64>) -> CheckLine {
    const WHAT: &str = "Feresa";
    let reached = "reached from here";
    match (&device.update, device.built_ms) {
        (Some(update), _) => match &update.state {
            DeviceUpdateState::Failed { why } => {
                problem(WHAT, "The newest Feresa did not get there", why.clone())
            }
            _ => fine(WHAT, format!("Is being updated, {reached}")),
        },
        (None, None) => unknown(WHAT, "It did not say which version it is."),
        (None, Some(theirs)) if built_ms.is_some_and(|own| theirs < own) => {
            fine(WHAT, format!("Older than here, {reached}"))
        }
        (None, Some(_)) => fine(WHAT, format!("Newest, {reached}")),
    }
}

/// A line for each device that is on and that this one does not reach.
fn unreached(all: &[Device], reaches: &[(DeviceId, bool)]) -> Vec<CheckLine> {
    let gone = all.iter().filter(|it| it.online);
    let gone = gone.filter(|it| reaches.contains(&(it.id.clone(), false)));
    gone.map(|it| {
        problem(
            "Network",
            format!("It does not reach {}", it.name),
            "Put both on the same network, and let Feresa through the firewall on both.",
        )
    })
    .collect()
}

async fn claude_version(core: &Core) -> Option<String> {
    let home = timeout(LIMIT, core.config.claude_home.status()).await;
    Some(home.ok()?.ok()?.version)
}

pub(crate) async fn answer(core: &Arc<Core>) -> Answer {
    Answer::CheckedUp(findings(core).await)
}

/// All that this device can tell of itself.
async fn findings(core: &Arc<Core>) -> Findings {
    let projects = core.db(|db| projects::list(db)).await;
    let projects = projects.map_err(|_| "Feresa could not read its projects.");
    let folders = projects.clone().unwrap_or_default();
    let folders: Vec<_> = folders
        .into_iter()
        .map(|it| (it.name, PathBuf::from(it.path)))
        .collect();

    let looked = folders.clone();
    let tools = async {
        let needs = match projects {
            // A project's drive can be on the network, and gone.
            Ok(_) => match timeout(LIMIT, blocking(move || needs::of(&looked))).await {
                Ok(needs) => needs.map_err(|_| NO_ANSWER),
                Err(_) => Err(TOO_LONG),
            },
            Err(why) => Err(why),
        };
        match needs {
            Ok(needs) => {
                let lines = needs
                    .iter()
                    .map(|(tool, need)| in_time(LIMIT, tool.name(), needed(core, *tool, need)));
                futures_util::future::join_all(lines).await
            }
            Err(why) => vec![unknown("What the projects need", why)],
        }
    };
    let ((claude, version), gh, git, tools, disks, sleep) = tokio::join!(
        claude(core),
        in_time(LIMIT, GITHUB, github(core)),
        in_time(LIMIT, "Git", git(core)),
        tools,
        disks(core, folders),
        in_time(LIMIT, "Sleep", sleep(core)),
    );
    let mut lines = vec![claude, gh, git];
    lines.extend(tools);
    lines.extend(disks);
    lines.push(sleep);
    let paired = core.devices.list().devices.into_iter();
    Findings {
        lines,
        claude: version,
        reaches: paired.map(|it| (it.id, it.online)).collect(),
    }
}

const CLAUDE: &str = "Claude Code";
const GITHUB: &str = "GitHub CLI";
const INSTALL: &str = "Install it, then quit Feresa and open it again.";

async fn claude(core: &Core) -> (CheckLine, Option<String>) {
    let Ok(home) = timeout(LIMIT, core.config.claude_home.status()).await else {
        return (unknown(CLAUDE, TOO_LONG), None);
    };
    match home {
        Ok(home) => {
            let line = if home.signed_in {
                fine(CLAUDE, format!("{}, signed in", home.version))
            } else {
                let out = problem(CLAUDE, "Claude Code is signed out", "Sign in with");
                with(out, "claude auth login")
            };
            (line, Some(home.version))
        }
        Err(err) => {
            let missing = matches!(err.downcast_ref(), Some(LocateError::NotFound { .. }));
            if missing {
                return (problem(CLAUDE, "Claude Code is missing", INSTALL), None);
            }
            tracing::warn!("cannot check Claude Code: {err:#}");
            (
                unknown(CLAUDE, "It did not say whether it is signed in."),
                None,
            )
        }
    }
}

async fn github(core: &Core) -> CheckLine {
    use crate::github::{GhError, GhOutput};

    let ask = |args: &[&str]| {
        let args = args.iter().map(|it| (*it).to_owned()).collect();
        core.config.gh.run(args, None)
    };
    let text = |said: GhOutput| {
        let said = [said.stdout, said.stderr].concat();
        String::from_utf8_lossy(&said).to_lowercase()
    };
    let said = match ask(&["auth", "status", "--hostname", "github.com"]).await {
        Ok(said) if said.status == 0 => return fine(GITHUB, "Signed in"),
        Ok(said) => text(said),
        Err(GhError::Missing) => return problem(GITHUB, "GitHub CLI is missing", INSTALL),
        Err(GhError::TimedOut) => return unknown(GITHUB, TOO_LONG),
        Err(err) => {
            tracing::warn!("cannot check gh: {err}");
            return unknown(GITHUB, NO_ANSWER);
        }
    };
    // Without internet `gh` calls a good sign-in invalid too, so only GitHub's own refusal counts.
    let signed_out = said.contains("not logged in")
        || match ask(&["api", "user", "--hostname", "github.com", "--silent"]).await {
            Ok(said) => said.status != 0 && text(said).contains("http 401"),
            Err(_) => false,
        };
    if !signed_out {
        return unknown(GITHUB, "GitHub did not answer.");
    }
    let out = problem(GITHUB, "GitHub CLI is signed out", "Sign in with");
    with(out, "gh auth login")
}

async fn git(core: &Core) -> CheckLine {
    /// What moving a session needs.
    const OLDEST: &str = "2.41";
    let need = needs::Need {
        by: "Moving a session".into(),
        at_least: Some(OLDEST.into()),
    };
    needed(core, Tool::Git, &need).await
}

async fn needed(core: &Core, tool: Tool, need: &needs::Need) -> CheckLine {
    let name = tool.name();
    let has = match core.config.machine.version(tool).await {
        Ok(Some(has)) => has,
        Ok(None) => {
            let todo = format!("{} needs it. {INSTALL}", need.by);
            return problem(name, format!("{name} is missing"), todo);
        }
        Err(err) => {
            tracing::warn!("cannot check {name}: {err}");
            return unknown(name, NO_ANSWER);
        }
    };
    let Some(numbers) = needs::numbers(&has) else {
        return unknown(name, "It did not say which version it is.");
    };
    match &need.at_least {
        Some(least) if needs::numbers(least) > Some(numbers) => {
            let todo = format!("{} needs {least}.", need.by);
            let old = |todo| problem(name, format!("{name} {has} is too old"), todo);
            match tool.update() {
                Some(command) => with(old(format!("{todo} Update it with")), command),
                None => old(format!("{todo} Install a newer one.")),
            }
        }
        _ => fine(name, has),
    }
}

/// The drives with projects, with Feresa's data and where commands of other devices run.
async fn disks(core: &Core, projects: Vec<(String, PathBuf)>) -> Vec<CheckLine> {
    let mut folders = vec![core.config.data_dir.clone(), core.devices.runs_folder()];
    folders.extend(projects.into_iter().map(|(_, folder)| folder));
    let drives: BTreeSet<char> = folders.iter().filter_map(|it| drive_of(it)).collect();
    let free_space = core.config.free_space;
    let looks = drives.into_iter().map(|drive| async move {
        let root = PathBuf::from(format!("{drive}:\\"));
        let free = tokio::task::spawn_blocking(move || free_space(&root));
        // A drive on the network can take minutes to say that it is gone.
        let free = timeout(LIMIT, free).await;
        (drive, free.map(|it| it.map_err(io::Error::from).flatten()))
    });
    let looked = futures_util::future::join_all(looks).await;
    let mut lines = Vec::new();
    let mut enough = Vec::new();
    for (drive, free) in looked {
        let what = format!("Disk {drive}:");
        match free {
            Err(_) => lines.push(unknown(&what, TOO_LONG)),
            Ok(Err(_)) => lines.push(unknown(&what, "It may not be connected.")),
            Ok(Ok(free)) if free < ENOUGH_FREE => lines.push(problem(
                &what,
                format!("Only {} GB free on {drive}:", free / GB),
                "Free up some space. Under 12 GB, it takes no commands from other devices.",
            )),
            Ok(Ok(free)) => enough.push(format!("{} GB free on {drive}:", free / GB)),
        }
    }
    if !enough.is_empty() {
        lines.insert(0, fine("Disk", enough.join(", ")));
    }
    lines
}

fn drive_of(folder: &Path) -> Option<char> {
    match folder.components().next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                Some(char::from(letter).to_ascii_uppercase())
            }
            _ => None,
        },
        _ => None,
    }
}

async fn sleep(core: &Core) -> CheckLine {
    const WHAT: &str = "Sleep";
    let machine = core.config.machine.clone();
    let power = match blocking(move || machine.power()).await {
        Ok(Ok(power)) => power,
        Ok(Err(err)) => {
            tracing::warn!("cannot read the power settings: {err}");
            return unknown(WHAT, "Windows did not say when it goes to sleep.");
        }
        Err(_) => return unknown(WHAT, NO_ANSWER),
    };
    if !power.plugged_in {
        return problem(
            WHAT,
            "It runs on battery",
            "Plug it in. On battery it can go to sleep, and takes no commands from other devices.",
        );
    }
    if core.phones.keeps_awake() {
        return fine(WHAT, "Kept awake by Feresa while plugged in");
    }
    let rests = [
        (power.sleeps_after, "goes to sleep", "standby"),
        (power.hibernates_after, "hibernates", "hibernate"),
    ];
    let rests = rests
        .into_iter()
        .filter_map(|(after, does, setting)| Some((after?, does, setting)));
    match rests.min() {
        None => fine(WHAT, "Never while plugged in"),
        Some((after, does, setting)) => {
            let minutes = after.as_secs().div_ceil(60);
            let says = format!("It {does} after {minutes} minutes");
            let rests = problem(WHAT, says, "Turn that off while it is plugged in with");
            with(rests, &format!("powercfg /change {setting}-timeout-ac 0"))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::future::pending;

    use super::*;

    #[tokio::test]
    async fn a_check_that_takes_too_long_is_unknown() {
        let line = in_time(Duration::from_millis(1), "Python", pending()).await;
        assert_eq!(line.state, CheckUpState::Unknown);
        assert_eq!(line.says, "Python could not be checked");
        assert_eq!(line.todo.as_deref(), Some(TOO_LONG));
    }

    #[test]
    fn a_folder_on_the_network_has_no_drive() {
        assert_eq!(drive_of(Path::new(r"d:\Repos")), Some('D'));
        assert_eq!(drive_of(Path::new(r"\\?\C:\a")), Some('C'));
        assert_eq!(drive_of(Path::new(r"\\server\share\a")), None);
    }
}
