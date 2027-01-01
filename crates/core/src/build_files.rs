//! Keeps the build files of the sessions' worktrees small while the sessions go on: past a limit
//! the old copies in Cargo's folder go, and the whole folder when that is not enough. In a
//! project's own folder only builds nothing has used for long go. Only what nothing is building,
//! testing or running just then is touched.

mod old;
pub(crate) mod programs;
mod unused;

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use feresa_protocol::MadeKind;
use tokio::time::{Instant, MissedTickBehavior};

use crate::store::{projects, sessions};
use crate::worktrees::{self, path_key};
use crate::{Core, git, leftovers, made};
pub use unused::clear_unused;
pub(crate) use unused::is_cargos_own;

const COUNT_EVERY: Duration = Duration::from_secs(10 * 60);
const RETRY_EVERY: Duration = Duration::from_secs(60);
/// A project whose one full build passes the limit would otherwise start from nothing every time.
const CLEAR_ALL_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

const TAG: &str = "CACHEDIR.TAG";
const TAGGED_BY_CARGO: &str = "cache directory tag created by cargo";
/// Every build takes these, whichever of them its version of Cargo knows.
const LOCKS: [&str; 3] = [".cargo-lock", ".cargo-artifact-lock", ".cargo-build-lock"];

struct Rules {
    /// In bytes, for each of Cargo's folders.
    limit: u64,
    /// A command can use what it built a moment after the build, when nothing shows it is still
    /// going, so all of a folder goes only when it is quiet this much later too.
    still_quiet_after: Duration,
}

const RULES: Rules = Rules {
    limit: 20 << 30,
    still_quiet_after: Duration::from_secs(30),
};

#[derive(Default)]
struct Seen {
    due: Option<Instant>,
    /// When all of each of its Cargo folders went.
    cleared: HashMap<PathBuf, Instant>,
}

#[derive(Debug, PartialEq)]
enum Outcome {
    /// Something builds, tests or runs there.
    Busy,
    /// What was set aside, for deleting; `None` when nothing was.
    Done(Option<PathBuf>),
}

pub async fn keep_small(core: Arc<Core>) {
    let mut every = tokio::time::interval_at(Instant::now() + COUNT_EVERY, RETRY_EVERY);
    every.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut seen: HashMap<PathBuf, Seen> = HashMap::new();
    loop {
        every.tick().await;
        let worktrees = match session_worktrees(&core).await {
            Ok(worktrees) => worktrees,
            Err(err) => {
                tracing::warn!("cannot tell which worktrees to keep small: {err:#}");
                continue;
            }
        };
        seen.retain(|worktree, _| worktrees.contains(worktree));
        for worktree in worktrees {
            let seen = seen.entry(worktree.clone()).or_default();
            if seen.due.is_some_and(|due| due > Instant::now()) {
                continue;
            }
            let busy = keep_worktree_small(&core, &worktree, seen, &RULES)
                .await
                .unwrap_or_else(|err| {
                    let worktree = worktree.display();
                    tracing::warn!("the build files of {worktree} stay for now: {err:#}");
                    false
                });
            seen.due = Some(Instant::now() + if busy { RETRY_EVERY } else { COUNT_EVERY });
        }
    }
}

/// The worktrees Feresa made for the sessions that run here, and those their commands added.
async fn session_worktrees(core: &Core) -> anyhow::Result<HashSet<PathBuf>> {
    let (sessions, projects) = core
        .store
        .call(|db| {
            let mut here = Vec::new();
            for session in sessions::list(db, None)? {
                if sessions::runs_here(db, &session.id)? {
                    here.push(session);
                }
            }
            Ok((here, projects::list(db)?))
        })
        .await?;
    let mut found = Vec::new();
    for session in sessions {
        let made = made::present(core, &session.id).await?;
        let worktrees = made
            .into_iter()
            .filter(|row| row.kind == MadeKind::Worktree);
        found.extend(worktrees.map(|row| row.path));
        if session.worktree.is_some_and(|tree| tree.made_by_feresa) {
            found.push(session.workdir.into());
        }
    }
    let projects: HashSet<String> = projects
        .iter()
        .map(|project| path_key(Path::new(&project.path)))
        .collect();
    let mut keys = HashSet::new();
    // A main checkout has a `.git` folder where a worktree has a file.
    found.retain(|path| path.join(".git").is_file() && !is_link(path));
    found.retain(|path| {
        let key = path_key(path);
        !projects.contains(&key) && keys.insert(key)
    });
    Ok(found.into_iter().collect())
}

/// Whether something there was busy, so that it is worth another look soon.
async fn keep_worktree_small(
    core: &Core,
    worktree: &Path,
    seen: &mut Seen,
    rules: &Rules,
) -> anyhow::Result<bool> {
    let mut busy = false;
    for target in targets(worktree).await? {
        if !is_over(&target, rules.limit).await || !is_only_output(worktree, &target).await? {
            continue;
        }
        let shown = target.display();
        match apart(worktree, &target, clear_old).await? {
            Outcome::Busy => {
                busy = true;
                continue;
            }
            Outcome::Done(None) => {}
            Outcome::Done(Some(aside)) => {
                tracing::info!("cleared the old copies in {shown}");
                delete(core, aside).await?;
            }
        }
        let lately = seen
            .cleared
            .get(&target)
            .is_some_and(|at| at.elapsed() < CLEAR_ALL_EVERY);
        if lately || !is_over(&target, rules.limit).await {
            continue;
        }
        tokio::time::sleep(rules.still_quiet_after).await;
        match apart(worktree, &target, clear_all).await? {
            Outcome::Busy => busy = true,
            Outcome::Done(None) => {}
            Outcome::Done(Some(aside)) => {
                tracing::info!("cleared all of {shown}");
                seen.cleared.insert(target.clone(), Instant::now());
                delete(core, aside).await?;
            }
        }
    }
    Ok(busy)
}

/// Cargo's folders in the worktree, each beside a `Cargo.toml` of the project.
async fn targets(worktree: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let args = ["ls-files", "-z", "--", "Cargo.toml", "*/Cargo.toml"];
    let manifests = git::run(worktree, &args).await?;
    Ok(String::from_utf8_lossy(&manifests)
        .split_terminator('\0')
        .map(|manifest| worktree.join(manifest).with_file_name("target"))
        .filter(|target| is_cargos(target))
        .collect())
}

pub(crate) fn is_cargos(target: &Path) -> bool {
    !is_link(target)
        && fs::read_to_string(target.join(TAG)).is_ok_and(|tag| tag.contains(TAGGED_BY_CARGO))
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|found| found.is_symlink())
}

async fn is_over(target: &Path, limit: u64) -> bool {
    made::size(target, made::LONG_SIZE_TIMEOUT)
        .await
        .is_some_and(|bytes| bytes > limit)
}

/// Whether git ignores the folder and has no file in it.
async fn is_only_output(worktree: &Path, target: &Path) -> anyhow::Result<bool> {
    let target = worktrees::path_text(target)?;
    let ignored = git::output(worktree, &["check-ignore", "--quiet", "--", target]).await?;
    if !ignored.status.success() {
        return Ok(false);
    }
    let tracked = git::run(worktree, &["ls-files", "--", target]).await?;
    Ok(tracked.is_empty())
}

async fn delete(core: &Core, aside: PathBuf) -> anyhow::Result<()> {
    let aside = worktrees::path_text(&aside)?.to_owned();
    core.store.call(move |db| leftovers::add(db, aside)).await?;
    core.leftover_added.notify_one();
    Ok(())
}

async fn apart(
    worktree: &Path,
    target: &Path,
    clear: fn(&Path, &Path) -> io::Result<Outcome>,
) -> anyhow::Result<Outcome> {
    let (worktree, target) = (worktree.to_path_buf(), target.to_path_buf());
    crate::unused::apart("clear-build-files", move || clear(&worktree, &target)).await
}

/// Moves the old copies out while Cargo's own locks are held, so a build that starts meanwhile
/// waits for the few seconds this takes.
fn clear_old(worktree: &Path, target: &Path) -> io::Result<Outcome> {
    let profiles = profiles(target);
    let Some(_locks) = lock(&profiles)? else {
        return Ok(Outcome::Busy);
    };
    let old: Vec<PathBuf> = profiles.iter().flat_map(|dir| old::copies(dir)).collect();
    if old.is_empty() {
        return Ok(Outcome::Done(None));
    }
    // Cargo lets go of its locks before it runs what it built, so they alone do not tell; and as
    // late as this, since Windows moves a folder with a running program in it.
    if programs::any_of(worktree, target)? {
        return Ok(Outcome::Busy);
    }
    let aside = aside(worktree)?;
    fs::create_dir(&aside)?;
    for (n, copy) in old.iter().enumerate() {
        if let Err(err) = fs::rename(copy, aside.join(n.to_string())) {
            tracing::info!("{} stays: {err}", copy.display());
        }
    }
    Ok(Outcome::Done(Some(aside)))
}

fn clear_all(worktree: &Path, target: &Path) -> io::Result<Outcome> {
    clear_folder(worktree, target, &profiles(target), aside(worktree)?)
}

/// Moves a folder with these profiles in it to `aside`, unless something uses it.
fn clear_folder(
    worktree: &Path,
    target: &Path,
    profiles: &[PathBuf],
    aside: PathBuf,
) -> io::Result<Outcome> {
    if let Some(repo) = repository_in(target, profiles)? {
        tracing::info!("{} stays: {} is in it", target.display(), repo.display());
        return Ok(Outcome::Done(None));
    }
    let Some(locks) = lock(profiles)? else {
        return Ok(Outcome::Busy);
    };
    if programs::any_of(worktree, target)? {
        return Ok(Outcome::Busy);
    }
    // Windows moves no folder with an open file in it, so the locks go first; a build that takes
    // them right then keeps the folder where it is in the same way.
    drop(locks);
    match fs::rename(target, &aside) {
        Ok(()) => Ok(Outcome::Done(Some(aside))),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Outcome::Done(None)),
        Err(err) => {
            tracing::info!("{} is in use: {err}", target.display());
            Ok(Outcome::Busy)
        }
    }
}

/// A clone or worktree someone put into Cargo's folder, whose work git here knows nothing of. What
/// a build script cloned is build output, and so is what CMake cloned into its `_deps`.
pub(crate) fn repository_in(target: &Path, profiles: &[PathBuf]) -> io::Result<Option<PathBuf>> {
    let built: HashSet<PathBuf> = profiles.iter().map(|dir| dir.join("build")).collect();
    let mut left = vec![target.to_path_buf()];
    while let Some(dir) = left.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            if entry.file_name() == ".git" {
                return Ok(Some(dir));
            }
            if entry.file_type()?.is_dir()
                && entry.file_name() != "_deps"
                && !built.contains(&entry.path())
            {
                left.push(entry.path());
            }
        }
    }
    Ok(None)
}

/// Beside the worktree, so on its drive and out of sight of its git.
fn aside(worktree: &Path) -> io::Result<PathBuf> {
    worktrees::aside_of(worktree).ok_or_else(|| io::Error::other("the worktree has no name"))
}

/// The folders Cargo locks on their own, such as `debug` and `x86_64-pc-windows-msvc\release`.
pub(crate) fn profiles(target: &Path) -> Vec<PathBuf> {
    const DEEPEST: usize = 3;
    let mut found = Vec::new();
    let mut level = vec![target.to_path_buf()];
    for _ in 0..DEEPEST {
        let inside = level.iter().flat_map(|dir| folders(dir));
        let (profiles, others) = inside.partition(|dir| dir.join(LOCKS[0]).exists());
        found.extend::<Vec<PathBuf>>(profiles);
        level = others;
    }
    found
}

/// Without links to folders.
fn folders(dir: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .collect()
}

/// Cargo's locks on all of `profiles`; `None` while something builds there.
fn lock(profiles: &[PathBuf]) -> io::Result<Option<Vec<File>>> {
    let mut held = Vec::new();
    for path in profiles
        .iter()
        .flat_map(|dir| LOCKS.map(|lock| dir.join(lock)))
    {
        let file = match File::options().read(true).write(true).open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err),
        };
        match file.try_lock() {
            Ok(()) => held.push(file),
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(err)) => return Err(err),
        }
    }
    Ok(Some(held))
}

#[cfg(test)]
mod tests;
