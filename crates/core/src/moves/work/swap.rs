//! Changing files in a folder the owner may be working in: each is replaced whole or not at
//! all, and only while it is still as it was when it was checked.

use std::collections::HashMap;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::Context;
use uuid::Uuid;

use super::packing::Bench;

/// A virus scanner or an indexer opens a file for a moment after it is written.
const ATTEMPTS: u32 = 10;
const RETRY_PAUSE: Duration = Duration::from_millis(100);

/// When files were last written and how long they are; `None` for one that is not there.
pub(super) struct Stamps(HashMap<String, Option<(SystemTime, u64)>>);

impl Stamps {
    /// Taken before the files are compared, so a change during that shows as well.
    pub(super) fn take<'p>(folder: &Path, files: impl Iterator<Item = &'p String>) -> Self {
        Self(
            files
                .map(|path| (path.clone(), stamp(&folder.join(path))))
                .collect(),
        )
    }

    fn check(&self, folder: &Path, path: &str) -> anyhow::Result<()> {
        let now = stamp(&folder.join(path));
        anyhow::ensure!(
            self.0.get(path) == Some(&now),
            "{path} was changed at the same moment"
        );
        Ok(())
    }
}

fn stamp(file: &Path) -> Option<(SystemTime, u64)> {
    let about = file.symlink_metadata().ok()?;
    Some((about.modified().ok()?, about.len()))
}

/// Deletes files and writes others as a tree has them.
pub(super) async fn swap(
    bench: &Bench<'_>,
    folder: &Path,
    stamps: &Stamps,
    tree: &str,
    write: &[String],
    delete: &[String],
) -> anyhow::Result<()> {
    // Beside the repository's own files, to be on the same drive as the folder.
    let new = Temporary(bench.git_dir.join(format!("feresa-{}", Uuid::now_v7())));
    std::fs::create_dir(&new.0)?;
    bench.write_into(&new.0, tree, write).await?;
    for path in delete {
        stamps.check(folder, path)?;
        let file = folder.join(path);
        if stamp(&file).is_some() {
            patiently(|| std::fs::remove_file(&file))
                .await
                .with_context(|| format!("deleting {path}"))?;
        }
        remove_empty_parents(folder, path);
    }
    for path in write {
        stamps.check(folder, path)?;
        let file = folder.join(path);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let from = new.0.join(path);
        patiently(|| put(&from, &file))
            .await
            .with_context(|| format!("writing {path}"))?;
    }
    Ok(())
}

fn put(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::rename(from, to) {
        // A worktree can be on another drive than its repository.
        Err(err) if err.kind() == ErrorKind::CrossesDevices && !from.is_symlink() => {
            let near = to.with_file_name(format!(".feresa-{}", Uuid::now_v7()));
            let put = std::fs::copy(from, &near).and_then(|_| std::fs::rename(&near, to));
            if put.is_err() {
                let _ = std::fs::remove_file(&near);
            }
            put
        }
        done => done,
    }
}

struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Puts an index in place the way git does, which fails while git is at work there.
pub(super) fn replace_index(git_dir: &Path, index: &Path) -> anyhow::Result<()> {
    let lock = git_dir.join("index.lock");
    let bytes = std::fs::read(index)?;
    let mut file = std::fs::File::options()
        .write(true)
        .create_new(true)
        .open(&lock)
        .context("git is at work in the folder")?;
    let put = file
        .write_all(&bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| {
            drop(file);
            std::fs::rename(&lock, git_dir.join("index"))
        });
    if put.is_err() {
        let _ = std::fs::remove_file(&lock);
    }
    put.context("writing the index")
}

pub(super) async fn patiently(
    mut attempt: impl FnMut() -> std::io::Result<()>,
) -> std::io::Result<()> {
    for _ in 1..ATTEMPTS {
        match attempt() {
            Err(err) if err.kind() != ErrorKind::NotFound => {
                tokio::time::sleep(RETRY_PAUSE).await;
            }
            done => return done,
        }
    }
    attempt()
}

pub(super) fn remove_empty_parents(folder: &Path, path: &str) {
    for (end, _) in path.rmatch_indices('/') {
        if std::fs::remove_dir(folder.join(&path[..end])).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_changed_since_it_was_looked_at_is_noticed() {
        let folder = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| std::fs::write(folder.path().join(path), text);
        write("edited", "a").unwrap();
        write("same", "a").unwrap();
        let files = ["edited", "same", "made"].map(String::from);
        let stamps = Stamps::take(folder.path(), files.iter());
        write("edited", "ab").unwrap();
        write("made", "a").unwrap();
        assert!(stamps.check(folder.path(), "edited").is_err());
        assert!(stamps.check(folder.path(), "made").is_err());
        assert!(stamps.check(folder.path(), "same").is_ok());
    }
}
