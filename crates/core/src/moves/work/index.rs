//! Git's own lock on a worktree's index, held for as long as a landing or an undo lasts. Git
//! commits, stages and switches nothing in the folder meanwhile.

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::Context;

use crate::moves::exchange::patiently;

pub(super) struct IndexLock {
    git_dir: PathBuf,
    id: String,
}

impl IndexLock {
    /// Fails when git is at work there.
    pub(super) fn take(git_dir: &Path, id: &str) -> anyhow::Result<Self> {
        release(git_dir, id)?;
        let ours = own(git_dir, id);
        std::fs::write(&ours, text(id))?;
        // Linked, so that the lock is never there without the text that tells whose it is.
        let taken = match std::fs::hard_link(&ours, lock(git_dir)) {
            Err(err) if err.kind() != ErrorKind::AlreadyExists => create(git_dir, id),
            done => done,
        };
        let _ = std::fs::remove_file(ours);
        taken.with_context(|| format!("git is at work in {}", git_dir.display()))?;
        Ok(Self {
            git_dir: git_dir.to_path_buf(),
            id: id.to_owned(),
        })
    }

    pub(super) async fn replace_index(&self, with: &Path) -> anyhow::Result<()> {
        let next = own(&self.git_dir, &self.id);
        std::fs::copy(with, &next).context("writing the index")?;
        let index = self.git_dir.join("index");
        patiently(|| Ok(()), || std::fs::rename(&next, &index))
            .await
            .context("writing the index")
    }
}

impl Drop for IndexLock {
    fn drop(&mut self) {
        if let Err(err) = release(&self.git_dir, &self.id) {
            tracing::warn!("{err:#}");
        }
    }
}

/// Takes away the lock of this landing, also one it was cut off with, and nobody else's.
pub(super) fn release(git_dir: &Path, id: &str) -> anyhow::Result<()> {
    let _ = std::fs::remove_file(own(git_dir, id));
    let lock = lock(git_dir);
    if std::fs::read(&lock).is_ok_and(|held| held == text(id).as_bytes()) {
        std::fs::remove_file(&lock)
            .with_context(|| format!("unlocking the index in {}", git_dir.display()))?;
    }
    Ok(())
}

fn create(git_dir: &Path, id: &str) -> std::io::Result<()> {
    let mut file = std::fs::File::options()
        .write(true)
        .create_new(true)
        .open(lock(git_dir))?;
    file.write_all(text(id).as_bytes())
}

fn lock(git_dir: &Path) -> PathBuf {
    git_dir.join("index.lock")
}

fn own(git_dir: &Path, id: &str) -> PathBuf {
    git_dir.join(format!("feresa-index-{id}"))
}

fn text(id: &str) -> String {
    format!("feresa {id}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lock_is_only_taken_when_free_and_only_released_by_its_landing() {
        let dir = tempfile::tempdir().unwrap();
        let held = IndexLock::take(dir.path(), "one").unwrap();
        assert!(IndexLock::take(dir.path(), "two").is_err());
        release(dir.path(), "two").unwrap();
        assert!(lock(dir.path()).exists());
        drop(held);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

        std::fs::write(lock(dir.path()), "").unwrap();
        assert!(IndexLock::take(dir.path(), "one").is_err());
        assert!(lock(dir.path()).exists());
    }
}
