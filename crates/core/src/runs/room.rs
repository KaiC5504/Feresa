//! The room other devices' commands take on this one's disk: up to a limit, for a day, and only while
//! the disk has enough of it.

use std::collections::BTreeSet;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use feresa_protocol::RpcError;
use tokio::sync::OwnedMutexGuard;
use tokio::time::{MissedTickBehavior, timeout};
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

use super::GB;
use crate::load::drive_of;
use crate::moves::delete_folder;
use crate::router::{bad_request, conflict};
use crate::store::now_ms;
use crate::{Core, CoreConfig, devices, git, lock, made};

/// The folder made in the one the owner picks, so that only what is Feresa's is ever deleted.
const OWN: &str = "feresa-runs";
/// How long a project's name here is, in hex digits.
const KEY: usize = 16;
/// How many folders of one project there can be. Each stays ready for the worktree that used it last.
pub(super) const PLACES: usize = 4;
/// Left alone for so long, a folder goes to another worktree, which builds only what differs there.
const LEFT_ALONE: Duration = Duration::from_secs(20 * 60);
const TIDYING: Duration = Duration::from_secs(5);
const COUNTING: Duration = Duration::from_secs(5 * 60);
/// In percent. Busier than that, a device has enough to do of its own.
const BUSY_CPU: u8 = 50;
const BUSY_RAM: u8 = 80;

/// One folder of another device's project.
pub(super) struct Place {
    pub files: PathBuf,
    pub bundle: PathBuf,
    /// The command's temporary files.
    pub temp: PathBuf,
    /// Its time says when a command last used the folder, and its text for which worktree.
    used: PathBuf,
}

impl Place {
    pub fn of(core: &Core, key: &str) -> Place {
        Place::within(&root(core), key)
    }

    fn within(root: &Path, key: &str) -> Place {
        Place {
            files: root.join(key),
            bundle: root.join(format!("{key}.bundle")),
            temp: root.join(format!("{key}.temp")),
            used: root.join(format!("{key}.used")),
        }
    }
}

/// Where they are until the owner picks another folder.
pub(crate) fn usual_folder(config: &CoreConfig) -> PathBuf {
    config.data_dir.join("runs")
}

fn root(core: &Core) -> PathBuf {
    core.devices.runs_folder()
}

/// Has other devices' commands run in a folder of Feresa's own in the one the owner picked.
pub(crate) async fn set_folder(core: &Arc<Core>, picked: PathBuf) -> Result<(), RpcError> {
    // One that has just ended is still tidied up after.
    let Ok(_changing) = timeout(TIDYING, core.runs.using.write()).await else {
        return Err(conflict(
            "A command of another device runs here. Change the folder once it has ended.",
        ));
    };
    if !picked.is_dir() || drive_of(&picked).is_none() {
        return Err(bad_request("Pick a folder on a drive of this device."));
    }
    let folder = match picked.file_name() {
        Some(name) if name == OWN => picked,
        _ => picked.join(OWN),
    };
    if let Some(repo) = folder.ancestors().find(|it| git::is_repo(it)) {
        return Err(bad_request(format!(
            "{} is a project of its own. Pick a folder outside it.",
            repo.display()
        )));
    }
    if folder == root(core) {
        return Ok(());
    }
    let probe = folder.join(format!("feresa-{}-{}", std::process::id(), now_ms()));
    std::fs::create_dir_all(&folder)
        .and_then(|()| File::create_new(&probe).map(drop))
        .and_then(|()| std::fs::remove_file(&probe))
        .map_err(|err| {
            bad_request(format!(
                "Feresa cannot write in {}: {err}",
                folder.display()
            ))
        })?;
    devices::set_runs_folder(core, folder).await?;
    clear_left(core).await;
    Ok(())
}

/// Clears the folders used before. Only for a caller that holds `using` for itself, as the owner
/// may be going back to one of them.
async fn clear_left(core: &Arc<Core>) {
    for folder in core.devices.runs_left() {
        clear(&folder).await;
        // On a drive that is away nothing can be told.
        let there = folder.ancestors().last().is_some_and(Path::exists);
        if there && keys(&folder).is_empty() {
            devices::forget_runs_left(core, folder).await;
        }
    }
}

/// Deletes what Feresa keeps in a folder it no longer uses, and the folder once nothing is left.
async fn clear(root: &Path) {
    for key in keys(root) {
        let place = Place::within(root, &key);
        delete_folder(&place.files).await;
        delete_folder(&place.temp).await;
        let _ = std::fs::remove_file(place.bundle);
        let _ = std::fs::remove_file(place.used);
    }
    let _ = std::fs::remove_dir(root);
}

/// The projects kept in `root`. Anything the owner puts there is left alone.
fn keys(root: &Path) -> BTreeSet<String> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return BTreeSet::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            Some(name.split('.').next()?.to_owned())
        })
        .filter(|key| key.len() == KEY && key.bytes().all(|it| it.is_ascii_hexdigit()))
        .collect()
}

/// Which of a project's folders a command of `worktree` uses, and the folder's lock unless another
/// command has it: the worktree's own, or else one left alone, a new one, or the one unused longest.
pub(super) fn choose(
    core: &Core,
    keys: Vec<String>,
    worktree: &str,
) -> (String, Option<OwnedMutexGuard<()>>) {
    let _choosing = lock(&core.runs.choosing);
    let hold = |key: &str| core.runs.folder(key).try_lock_owned().ok();
    let last = |key: &str| {
        let used = Place::of(core, key).used;
        let at = std::fs::metadata(&used).and_then(|it| it.modified()).ok()?;
        Some((at, std::fs::read_to_string(used).ok()?))
    };
    let mut ranked = Vec::new();
    for key in keys {
        let rank = match last(&key) {
            Some((_, of)) if of == worktree => {
                let held = hold(&key);
                return (key, held);
            }
            // A clock set back must not keep it for ever.
            Some((at, _)) if at.elapsed().map_or(true, |since| since >= LEFT_ALONE) => (0, at),
            None => (1, SystemTime::UNIX_EPOCH),
            Some((at, _)) => (2, at),
        };
        ranked.push((rank, key));
    }
    ranked.sort();
    for (_, key) in &ranked {
        if let Some(held) = hold(key) {
            // Before `make`, so that the worktree's next command finds it.
            if let Err(err) = mark(core, key, worktree) {
                tracing::warn!("cannot note whose folder this is: {err}");
            }
            return (key.clone(), Some(held));
        }
    }
    let first = ranked.into_iter().next();
    (first.map(|(_, key)| key).unwrap_or_default(), None)
}

/// The folder is `worktree`'s from now on.
fn mark(core: &Core, key: &str, worktree: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(root(core))?;
    std::fs::write(Place::of(core, key).used, worktree)
}

/// Every folder of a project kept here, the one unused longest first.
fn kept(core: &Core) -> Vec<(SystemTime, String)> {
    let used = |key: &str| {
        let place = Place::of(core, key);
        // Without its files, the rest is only what could not be deleted with them.
        let used = place.files.exists().then(|| std::fs::metadata(place.used));
        used?.and_then(|it| it.modified()).ok()
    };
    let mut kept: Vec<_> = keys(&root(core))
        .into_iter()
        .map(|key| (used(&key).unwrap_or(SystemTime::UNIX_EPOCH), key))
        .collect();
    kept.sort();
    kept
}

/// Only for a caller that holds the folder's lock.
async fn remove(core: &Core, key: &str) {
    let place = Place::of(core, key);
    // Without it the project counts as unused for ever, so `keep_small` soon tries again what
    // cannot be deleted now.
    let _ = std::fs::remove_file(place.used);
    delete_folder(&place.files).await;
    delete_folder(&place.temp).await;
    let _ = std::fs::remove_file(place.bundle);
}

/// Removes the project unless a command uses it.
async fn remove_idle(core: &Core, key: &str) {
    if let Ok(_held) = core.runs.folder(key).try_lock_owned() {
        remove(core, key).await;
    }
}

fn free(core: &Core) -> u64 {
    // What cannot be told must not stop every command; one that fills the disk fails by itself.
    (core.config.free_space)(&root(core)).unwrap_or(u64::MAX)
}

fn too_little(core: &Core, needs: u64) -> String {
    let name = core.devices.list().name;
    format!(
        "{name} has only {} GB free, and a command from another device needs {} GB there.",
        free(core) / GB,
        needs.div_ceil(GB)
    )
}

/// Makes sure of enough room to start, at the cost of what other commands left here.
pub(super) async fn make(core: &Core, key: &str, worktree: &str) -> Result<(), String> {
    let place = Place::of(core, key);
    if let Err(err) = mark(core, key, worktree) {
        tracing::error!("cannot keep the files of another device's command: {err}");
        return Err(format!(
            "The files could not be saved in {} there.",
            root(core).display()
        ));
    }
    let limits = &core.config.run_limits;
    let needs = limits.free_to_start;
    if free(core) >= needs {
        return Ok(());
    }
    // The project's own files count as free: the command goes on from them.
    let mut others = Vec::new();
    let (mut own, mut all) = (0, 0_u64);
    for (_, kept) in kept(core) {
        let size = made::size(&Place::of(core, &kept).files, COUNTING).await;
        let size = size.unwrap_or(0);
        all = all.saturating_add(size);
        if kept == key {
            own = size;
        } else {
            others.push(kept);
        }
    }
    if free(core).saturating_add(all) < needs {
        return Err(too_little(core, needs));
    }
    let enough = || {
        let free = free(core);
        free.saturating_add(own) >= needs && free >= limits.free_always.saturating_add(GB)
    };
    for other in others {
        if enough() {
            return Ok(());
        }
        remove_idle(core, &other).await;
    }
    if enough() {
        return Ok(());
    }
    remove(core, key).await;
    let _ = std::fs::write(&place.used, worktree);
    match free(core) >= needs {
        true => Ok(()),
        false => Err(too_little(core, needs)),
    }
}

/// Whether files that arrive in `bytes` fit, which take that again once unpacked.
pub(super) fn fits(core: &Core, bytes: u64) -> Result<(), String> {
    let needs = core
        .config
        .run_limits
        .free_always
        .saturating_add(bytes.saturating_mul(3));
    match free(core) >= needs {
        true => Ok(()),
        false => Err(too_little(core, needs)),
    }
}

pub(super) fn still_enough(core: &Core) -> Result<(), String> {
    if free(core) >= core.config.run_limits.free_always {
        return Ok(());
    }
    let name = core.devices.list().name;
    Err(format!(
        "{name} ran low on disk space, so the command was stopped and its files there deleted."
    ))
}

/// After a command: nothing temporary stays, with `clear` nothing of its project, and of the rest
/// no more than the limit.
pub(super) async fn tidy(core: &Core, key: &str, clear: bool) {
    if clear {
        remove(core, key).await;
    } else {
        let place = Place::of(core, key);
        delete_folder(&place.temp).await;
        let _ = std::fs::remove_file(&place.bundle);
        if place.files.exists() {
            let used = File::options().write(true).open(&place.used);
            let _ = used.and_then(|it| it.set_modified(SystemTime::now()));
        }
    }
    let mut sizes = Vec::new();
    for (_, kept) in kept(core) {
        // A folder that cannot be counted in that time is far too large.
        let size = made::size(&Place::of(core, &kept).files, COUNTING).await;
        sizes.push((kept, size.unwrap_or(u64::MAX)));
    }
    let mut total = sizes
        .iter()
        .fold(0_u64, |sum, (_, size)| sum.saturating_add(*size));
    // This one was used last, so it is the last to go.
    for (kept, size) in sizes {
        if total <= core.config.run_limits.kept {
            return;
        }
        if kept == key {
            remove(core, key).await;
        } else {
            remove_idle(core, &kept).await;
        }
        total = total.saturating_sub(size);
    }
}

/// Deletes what no command has used for a while, also what an earlier core left, and what could
/// not be deleted before. With too little free for the next command the rest goes too, or `spare`
/// would say no for as long as it stays.
pub(crate) async fn keep_small(core: Arc<Core>) {
    let limits = &core.config.run_limits;
    let mut every = tokio::time::interval(limits.look_every);
    every.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        if !core.devices.runs_left().is_empty()
            && let Ok(_changing) = core.runs.using.try_write()
        {
            clear_left(&core).await;
        }
        for (used, key) in kept(&core) {
            // A clock set back must not keep them for ever.
            let old = used
                .elapsed()
                .map_or(true, |since| since >= limits.kept_for);
            if old || free(&core) < limits.free_to_start {
                remove_idle(&core, &key).await;
            }
        }
    }
}

/// Whether a heavy command of another device would do well here.
pub(crate) async fn spare(core: &Core) -> bool {
    let Some(source) = core.config.load_source.clone() else {
        return false;
    };
    // Its drive may be away.
    if std::fs::create_dir_all(root(core)).is_err()
        || core.runs.using.try_read().is_err()
        || on_battery()
        || free(core) < core.config.run_limits.free_to_start
    {
        return false;
    }
    let read = tokio::task::spawn_blocking(move || source.read(false)).await;
    matches!(read, Ok(Ok(now)) if now.cpu < BUSY_CPU && now.ram() < BUSY_RAM)
}

fn on_battery() -> bool {
    const OFFLINE: u8 = 0;
    let mut power = SYSTEM_POWER_STATUS::default();
    // SAFETY: `power` is the struct the call fills in.
    let known = unsafe { GetSystemPowerStatus(&mut power) } != 0;
    known && power.ACLineStatus == OFFLINE
}
