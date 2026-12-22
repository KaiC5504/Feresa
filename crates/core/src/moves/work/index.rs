//! Git's own lock on a worktree's index, held for as long as a landing or an undo lasts. Git
//! commits, stages and switches nothing in the folder meanwhile.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use anyhow::Context;
use uuid::Uuid;

use super::LONG;
use super::refs::git_dirs;
use crate::git;
use crate::moves::exchange::{patiently, patiently_blocking};

/// What the lock is linked from.
const SOURCE: &str = "feresa-index-";
/// The index about to be put in place. Never the source's name: where that could not be deleted
/// it is the lock itself.
const NEXT: &str = "feresa-next-index-";

/// The ids whose lock is in use in this process, so not one left behind.
static IN_USE: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn in_use() -> MutexGuard<'static, BTreeSet<String>> {
    IN_USE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Deletes the locks on an index that a landing or an undo cut off in this repository left
/// behind, and names those that will not go. Others stay, git's own and those in use here.
pub async fn clear_locks(repo: &Path) -> anyhow::Result<Vec<String>> {
    let clear_all = async {
        let mut left = Vec::new();
        for git_dir in git_dirs(repo).await? {
            left.extend(clear(&git_dir).await?);
        }
        Ok(left)
    };
    git::with_limit(LONG, clear_all).await
}

/// `clear_locks` for one worktree. Fails when a lock of Feresa's is still there, or this landing is
/// still at work.
pub(super) async fn free(git_dir: &Path, id: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        !in_use().contains(id),
        "the same landing is still at work in {}",
        git_dir.display()
    );
    let left = clear(git_dir).await?;
    let lock = named(&lock(git_dir));
    anyhow::ensure!(!left.contains(&lock), "{lock} cannot be deleted");
    Ok(())
}

async fn clear(git_dir: &Path) -> anyhow::Result<Vec<String>> {
    let mut ids = BTreeSet::new();
    let entries = match std::fs::read_dir(git_dir) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.with_context(|| format!("looking into {}", git_dir.display()))?,
    };
    for entry in entries {
        let name = entry?.file_name().to_string_lossy().into_owned();
        let id = [SOURCE, NEXT]
            .iter()
            .find_map(|kind| name.strip_prefix(kind));
        ids.extend(id.map(str::to_owned));
    }
    let lock = lock(git_dir);
    let mut held = None;
    let read = || {
        held = content(&lock)?;
        Ok(())
    };
    let mut left = Vec::new();
    if let Err(err) = patiently(|| Ok(()), read).await {
        tracing::warn!("cannot read {}: {err:#}", lock.display());
        left.push(named(&lock));
    }
    ids.extend(held.as_deref().and_then(owner));
    ids.retain(|id| Uuid::parse_str(id).is_ok() && !in_use().contains(id));
    for id in ids {
        for name in remove(git_dir, &id).await {
            if !left.contains(&name) {
                left.push(name);
            }
        }
    }
    Ok(left)
}

pub(super) struct IndexLock {
    git_dir: PathBuf,
    id: String,
}

impl IndexLock {
    /// Fails when git is at work there.
    pub(super) async fn take(git_dir: &Path, id: &str) -> anyhow::Result<Self> {
        free(git_dir, id).await?;
        anyhow::ensure!(
            in_use().insert(id.to_owned()),
            "the same landing has just begun in {}",
            git_dir.display()
        );
        // From here on, dropping it takes away whatever has been made.
        let this = Self {
            git_dir: git_dir.to_path_buf(),
            id: id.to_owned(),
        };
        let (source, lock) = (git_dir.join(format!("{SOURCE}{id}")), lock(git_dir));
        std::fs::write(&source, text(id))
            .with_context(|| format!("writing {}", source.display()))?;
        // Linked, so that the lock is never there without the text that tells whose it is.
        let taken = match std::fs::hard_link(&source, &lock) {
            Err(err) if err.kind() != ErrorKind::AlreadyExists => {
                create(&lock, |file| file.write_all(text(id).as_bytes()))
            }
            done => done,
        };
        taken.map_err(|err| {
            let why = match err.kind() {
                ErrorKind::AlreadyExists => "git is at work in",
                _ => "locking the index in",
            };
            anyhow::Error::from(err).context(format!("{why} {}", git_dir.display()))
        })?;
        // One that stays does no harm until the release, which tries again and names it.
        let _ = patiently(|| Ok(()), || gone(std::fs::remove_file(&source))).await;
        Ok(this)
    }

    /// Fails when the lock is not there any more, as after the owner deleted it to go on.
    pub(super) async fn replace_index(&self, with: &Path) -> anyhow::Result<()> {
        let next = self.git_dir.join(format!("{NEXT}{}", self.id));
        std::fs::copy(with, &next).context("writing the index")?;
        let (index, lock) = (self.git_dir.join("index"), lock(&self.git_dir));
        let still_locked = || {
            // One that cannot be read is there.
            let ours = content(&lock).map_or(true, |held| held == Some(text(&self.id).into()));
            anyhow::ensure!(ours, "{} was deleted at the same moment", lock.display());
            Ok(())
        };
        patiently(still_locked, || std::fs::rename(&next, &index))
            .await
            .context("writing the index")
    }

    /// Unlocks the index, and names what will not go.
    pub(super) async fn release(self) -> Vec<String> {
        remove(&self.git_dir, &self.id).await
    }
}

/// For a landing that is dropped half-way.
impl Drop for IndexLock {
    fn drop(&mut self) {
        for file in own_files(&self.git_dir, &self.id) {
            if let Err(err) = remove_once(&file, &self.id) {
                tracing::warn!("cannot delete {}: {err}", file.display());
            }
        }
        in_use().remove(&self.id);
    }
}

/// Everything one landing can have in git's folder for its lock.
fn own_files(git_dir: &Path, id: &str) -> [PathBuf; 3] {
    let beside = |kind| git_dir.join(format!("{kind}{id}"));
    [lock(git_dir), beside(SOURCE), beside(NEXT)]
}

async fn remove(git_dir: &Path, id: &str) -> Vec<String> {
    let mut left = Vec::new();
    for file in own_files(git_dir, id) {
        if let Err(err) = patiently(|| Ok(()), || remove_once(&file, id)).await {
            tracing::warn!("cannot delete {}: {err:#}", file.display());
            left.push(named(&file));
        }
    }
    left
}

/// The lock only when it is this landing's; one that cannot be read may be.
fn remove_once(file: &Path, id: &str) -> std::io::Result<()> {
    if file.ends_with(LOCK) && content(file)?.as_deref() != Some(text(id).as_bytes()) {
        return Ok(());
    }
    gone(std::fs::remove_file(file))
}

fn gone(removed: std::io::Result<()>) -> std::io::Result<()> {
    match removed {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

/// `None` when there is no such file.
fn content(file: &Path) -> std::io::Result<Option<Vec<u8>>> {
    match std::fs::read(file) {
        Ok(content) => Ok(Some(content)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

/// For a drive without hard links. Half written, the lock could not be told from git's own.
fn create(
    lock: &Path,
    write: impl FnOnce(&mut File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let mut file = File::options().write(true).create_new(true).open(lock)?;
    let written = write(&mut file);
    drop(file);
    let Err(err) = written else {
        return Ok(());
    };
    match patiently_blocking(|| Ok(()), || gone(std::fs::remove_file(lock))) {
        Ok(()) => Err(err),
        Err(_) => Err(std::io::Error::other(format!(
            "{err}; {} stays",
            named(lock)
        ))),
    }
}

const LOCK: &str = "index.lock";

fn lock(git_dir: &Path) -> PathBuf {
    git_dir.join(LOCK)
}

fn named(file: &Path) -> String {
    let kind = if file.ends_with(LOCK) { "lock" } else { "file" };
    // Git's own paths have other separators on Windows than the ones made here.
    let file: PathBuf = file.components().collect();
    format!("the {kind} {}", file.display())
}

const OURS: &str = "feresa ";

fn text(id: &str) -> String {
    format!("{OURS}{id}\n")
}

fn owner(held: &[u8]) -> Option<String> {
    let held = std::str::from_utf8(held).ok()?;
    let id = held.strip_prefix(OURS)?.strip_suffix('\n')?;
    Some(id.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> String {
        Uuid::now_v7().to_string()
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let names = std::fs::read_dir(dir).unwrap();
        names
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    }

    #[tokio::test]
    async fn a_lock_is_only_taken_when_free_and_only_released_by_its_landing() {
        let dir = tempfile::tempdir().unwrap();
        let (dir, one) = (dir.path(), id());
        let held = IndexLock::take(dir, &one).await.unwrap();
        // Neither by another landing, nor by an undo beside its own landing.
        for other in [&id(), &one] {
            assert!(IndexLock::take(dir, other).await.is_err());
            assert_eq!(clear(dir).await.unwrap(), [""; 0]);
            assert_eq!(names_in(dir), [LOCK]);
        }
        assert!(free(dir, &one).await.is_err());
        drop(held);
        assert_eq!(names_in(dir), [""; 0]);
        let held = IndexLock::take(dir, &one).await.unwrap();
        assert_eq!(held.release().await, [""; 0]);
        assert_eq!(names_in(dir), [""; 0]);

        for theirs in ["", "DIRC", "feresa x\n", &format!("{}\n", text(&one))] {
            std::fs::write(lock(dir), theirs).unwrap();
            assert!(IndexLock::take(dir, &one).await.is_err());
            assert_eq!(names_in(dir), [LOCK]);
            assert_eq!(std::fs::read_to_string(lock(dir)).unwrap(), theirs);
        }
    }

    #[tokio::test]
    async fn what_another_landing_was_cut_off_with_is_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let (dir, dead) = (dir.path(), id());
        for file in own_files(dir, &dead) {
            std::fs::write(file, text(&dead)).unwrap();
        }
        let held = IndexLock::take(dir, &id()).await.unwrap();
        assert_eq!(names_in(dir), [LOCK]);
        drop(held);
        assert_eq!(names_in(dir), [""; 0]);
    }

    #[tokio::test]
    async fn the_index_is_not_written_into_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let (dir, id) = (dir.path(), id());
        let held = IndexLock::take(dir, &id).await.unwrap();
        // As when the source could not be deleted.
        std::fs::hard_link(lock(dir), &own_files(dir, &id)[1]).unwrap();
        let new = dir.join("new");
        std::fs::write(&new, "DIRC").unwrap();
        held.replace_index(&new).await.unwrap();
        assert_eq!(std::fs::read_to_string(lock(dir)).unwrap(), text(&id));
        assert_eq!(held.release().await, [""; 0]);
        assert_eq!(std::fs::read(dir.join("index")).unwrap(), b"DIRC");
        assert_eq!(names_in(dir).len(), 2);
    }

    #[tokio::test]
    async fn the_index_stays_once_the_lock_is_gone() {
        for theirs in [None, Some("theirs")] {
            let dir = tempfile::tempdir().unwrap();
            let dir = dir.path();
            std::fs::write(dir.join("index"), "old").unwrap();
            std::fs::write(dir.join("new"), "new").unwrap();
            let held = IndexLock::take(dir, &id()).await.unwrap();
            std::fs::remove_file(lock(dir)).unwrap();
            if let Some(theirs) = theirs {
                std::fs::write(lock(dir), theirs).unwrap();
            }
            assert!(held.replace_index(&dir.join("new")).await.is_err());
            assert_eq!(std::fs::read(dir.join("index")).unwrap(), b"old");
            assert_eq!(held.release().await, [""; 0]);
            assert_eq!(lock(dir).exists(), theirs.is_some());
        }
    }

    #[test]
    fn a_lock_that_cannot_be_written_does_not_stay() {
        let dir = tempfile::tempdir().unwrap();
        let half = |file: &mut File| {
            file.write_all(b"fere")?;
            Err(ErrorKind::StorageFull.into())
        };
        let refused = create(&lock(dir.path()), half).unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::StorageFull);
        assert_eq!(names_in(dir.path()), [""; 0]);
    }
}
