//! Changing files in a folder the owner may be working in. A file is first moved out of the way
//! and looked at once more there, and nothing is ever written over one that is there.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::Context;

use super::packing::Bench;
use super::{line, text};
use crate::git;

/// A virus scanner or an indexer opens a file for a moment after it is written.
const ATTEMPTS: u32 = 10;
const RETRY_PAUSE: Duration = Duration::from_millis(100);

type Stamp = Option<(SystemTime, u64)>;

/// When files were last written and how long they are; `None` for one that is not there.
pub(super) struct Stamps(HashMap<String, Stamp>);

impl Stamps {
    /// Taken before the files are compared, so a change during that shows as well.
    pub(super) fn take<'p>(folder: &Path, files: impl Iterator<Item = &'p String>) -> Self {
        Self(
            files
                .map(|path| (path.clone(), stamp(&folder.join(path))))
                .collect(),
        )
    }

    fn of(&self, path: &str) -> Stamp {
        self.0.get(path).copied().flatten()
    }

    fn check(&self, folder: &Path, path: &str) -> anyhow::Result<()> {
        anyhow::ensure!(
            stamp(&folder.join(path)) == self.of(path),
            "{path} was changed at the same moment"
        );
        Ok(())
    }
}

fn stamp(file: &Path) -> Stamp {
    let about = file.symlink_metadata().ok()?;
    Some((about.modified().ok()?, about.len()))
}

/// Deletes files and writes others as a tree has them.
pub(super) async fn swap(
    bench: &Bench<'_>,
    folder: &Path,
    id: &str,
    stamps: &Stamps,
    tree: &str,
    write: &[String],
    delete: &[String],
) -> anyhow::Result<()> {
    let mut scratch = Scratch::new(&bench.git_dir, folder, id)?;
    let new = scratch.dir.join("new");
    std::fs::create_dir(&new)?;
    bench.write_into(&new, tree, write).await?;
    for path in delete {
        exchange(&mut scratch, folder, stamps, path, None).await?;
        remove_empty_parents(folder, path);
    }
    for path in write {
        exchange(&mut scratch, folder, stamps, path, Some(&new.join(path))).await?;
    }
    Ok(())
}

async fn exchange(
    scratch: &mut Scratch,
    folder: &Path,
    stamps: &Stamps,
    path: &str,
    new: Option<&Path>,
) -> anyhow::Result<()> {
    let (file, old) = (folder.join(path), scratch.dir.join(OLD));
    let was = stamps.of(path);
    let unchanged = || stamps.check(folder, path);
    unchanged()?;
    if was.is_some() {
        patiently(unchanged, || std::fs::rename(&file, &old))
            .await
            .with_context(|| format!("changing {path}"))?;
        if stamp(&old) != was {
            scratch.give_back(&file)?;
            anyhow::bail!("{path} was changed at the same moment");
        }
    }
    if let Some(new) = new {
        let write = || {
            file.parent().map_or(Ok(()), std::fs::create_dir_all)?;
            put(new, &file)
        };
        if let Err(err) = patiently(|| Ok(()), write).await {
            if was.is_some() {
                scratch.give_back(&file)?;
            }
            return Err(err.context(format!("writing {path}")));
        }
    }
    if was.is_some() {
        patiently(|| Ok(()), || std::fs::remove_file(&old)).await?;
    }
    Ok(())
}

/// Moves a file to where there is none.
fn put(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::hard_link(from, to) {
        // A drive without hard links, where a rename would write over a file.
        Err(err) if err.kind() != ErrorKind::AlreadyExists && !there(to) => {
            std::fs::rename(from, to)
        }
        done => done,
    }
}

fn there(file: &Path) -> bool {
    file.symlink_metadata().is_ok()
}

const OLD: &str = "old";

/// A folder on the same drive as the one being changed.
struct Scratch {
    dir: PathBuf,
    /// It holds the only copy of something.
    keep: bool,
}

impl Scratch {
    fn new(git_dir: &Path, folder: &Path, id: &str) -> anyhow::Result<Self> {
        // A worktree's `.git` is a file, and linking to it works only within one drive.
        let link = folder.join(".git");
        for place in places(git_dir, folder) {
            let Some(dir) = (1..)
                .map(|n| place.join(format!("{}{n}", prefix(id))))
                .find(|dir| !there(dir))
            else {
                continue;
            };
            std::fs::create_dir(&dir).with_context(|| format!("making {}", dir.display()))?;
            let scratch = Self { dir, keep: false };
            let probe = scratch.dir.join("probe");
            if !link.is_file() || std::fs::hard_link(&link, &probe).is_ok() {
                let _ = std::fs::remove_file(probe);
                return Ok(scratch);
            }
        }
        anyhow::bail!("there is no room beside {} to work in", folder.display())
    }

    fn give_back(&mut self, file: &Path) -> anyhow::Result<()> {
        let old = self.dir.join(OLD);
        if let Err(err) = put(&old, file) {
            self.keep = true;
            return Err(err).with_context(|| {
                format!(
                    "{} was changed twice at the same moment; what it held first is in {}",
                    file.display(),
                    old.display()
                )
            });
        }
        Ok(())
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

fn prefix(id: &str) -> String {
    format!("feresa-{id}-")
}

fn places<'p>(git_dir: &'p Path, folder: &'p Path) -> impl Iterator<Item = &'p Path> {
    [Some(git_dir), folder.parent()].into_iter().flatten()
}

/// Deletes what a landing or undo that was cut off left of its scratch folders, and names a file
/// that is nowhere else.
pub(super) async fn clean_up(git_dir: &Path, folder: &Path, id: &str) -> Vec<String> {
    let mut kept = Vec::new();
    for place in places(git_dir, folder) {
        for entry in std::fs::read_dir(place).into_iter().flatten().flatten() {
            if !entry.file_name().to_string_lossy().starts_with(&prefix(id)) {
                continue;
            }
            let old = entry.path().join(OLD);
            if !there(&old) || known(folder, &old).await.unwrap_or(false) {
                let _ = std::fs::remove_dir_all(entry.path());
            } else {
                kept.push(format!("the file {}", old.display()));
            }
        }
    }
    kept
}

/// Whether git has the file's content.
async fn known(repo: &Path, file: &Path) -> anyhow::Result<bool> {
    if file.is_symlink() {
        return Ok(false);
    }
    let id = line(repo, &["hash-object", "--no-filters", text(file)?]).await?;
    let there = git::output(repo, &["cat-file", "-e", &id]).await?;
    Ok(there.status.success())
}

fn own_index(git_dir: &Path, id: &str) -> PathBuf {
    git_dir.join(format!("feresa-index-{id}"))
}

/// Puts an index in place the way git does, which fails while git is at work there. `was` is
/// what the one it replaces must still say.
pub(super) async fn replace_index(
    bench: &Bench<'_>,
    id: &str,
    index: &Path,
    was: &[u8],
) -> anyhow::Result<()> {
    release_index(&bench.git_dir, id)?;
    let (ours, lock) = (own_index(&bench.git_dir, id), index_lock(&bench.git_dir));
    // Whole before it becomes the lock, so that a lock left behind can be told by its content.
    std::fs::copy(index, &ours).context("writing the index")?;
    let locked = match std::fs::hard_link(&ours, &lock) {
        Err(err) if err.kind() != ErrorKind::AlreadyExists => create(&ours, &lock),
        done => done,
    };
    let put = async {
        locked.context("git is at work in the folder")?;
        let replaced = async {
            anyhow::ensure!(
                bench.listing().await? == was,
                "something was staged at the same moment"
            );
            let index = bench.git_dir.join("index");
            patiently(|| Ok(()), || std::fs::rename(&lock, &index))
                .await
                .context("writing the index")
        }
        .await;
        if replaced.is_err() {
            let _ = std::fs::remove_file(&lock);
        }
        replaced
    }
    .await;
    let _ = std::fs::remove_file(&ours);
    put
}

fn create(from: &Path, to: &Path) -> std::io::Result<()> {
    let bytes = std::fs::read(from)?;
    let mut file = std::fs::File::options()
        .write(true)
        .create_new(true)
        .open(to)?;
    file.write_all(&bytes)?;
    file.sync_all()
}

pub(super) fn index_lock(git_dir: &Path) -> PathBuf {
    git_dir.join("index.lock")
}

/// Takes away the index lock this landing left when it was cut off, and nobody else's.
pub(super) fn release_index(git_dir: &Path, id: &str) -> anyhow::Result<()> {
    let (ours, lock) = (own_index(git_dir, id), index_lock(git_dir));
    let Ok(bytes) = std::fs::read(&ours) else {
        return Ok(());
    };
    if std::fs::read(&lock).is_ok_and(|lock| lock == bytes) {
        std::fs::remove_file(&lock).context("unlocking the index")?;
    }
    std::fs::remove_file(&ours).context("unlocking the index")
}

/// Tries for a while, as long as `check` holds.
pub(super) async fn patiently(
    check: impl Fn() -> anyhow::Result<()>,
    mut attempt: impl FnMut() -> std::io::Result<()>,
) -> anyhow::Result<()> {
    for _ in 1..ATTEMPTS {
        check()?;
        match attempt() {
            Err(err) if !matches!(err.kind(), ErrorKind::NotFound | ErrorKind::AlreadyExists) => {
                tokio::time::sleep(RETRY_PAUSE).await;
            }
            done => return Ok(done?),
        }
    }
    check()?;
    Ok(attempt()?)
}

pub(super) fn remove_empty_parents(folder: &Path, path: &str) {
    for (end, _) in path.rmatch_indices('/') {
        if std::fs::remove_dir(folder.join(&path[..end])).is_err() {
            break;
        }
    }
}

/// Every file in the folder, ignored ones and other repositories' included. Only its own `.git`
/// is left out, when `git` is what that is.
pub(super) fn files_in(folder: &Path, git: Git) -> anyhow::Result<Vec<String>> {
    fn walk(folder: &Path, above: &str, git: Git, into: &mut Vec<String>) -> anyhow::Result<()> {
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            let is_dir = entry.file_type()?.is_dir();
            let name = entry.file_name();
            if above.is_empty() && name == OsStr::new(".git") && is_dir == (git == Git::Folder) {
                continue;
            }
            let name = name.to_str().context("a file name is not valid text")?;
            let path = format!("{above}{name}");
            if is_dir {
                walk(&entry.path(), &format!("{path}/"), git, into)?;
            } else {
                into.push(path);
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    if folder.exists() {
        walk(folder, "", git, &mut files)?;
    }
    Ok(files)
}

/// What `.git` is: a folder in a project's own folder, a file in a worktree.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Git {
    Folder,
    File,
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

    #[tokio::test]
    async fn an_index_that_changed_since_is_not_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let git = async |args: &[&str]| git::run(folder.path(), args).await.unwrap();
        git(&["init", "-q"]).await;
        let bench = Bench::new(folder.path()).await.unwrap();
        let before = bench.listing().await.unwrap();
        std::fs::write(folder.path().join("a.txt"), "a").unwrap();
        git(&["add", "a.txt"]).await;
        let index = bench.git_dir.join("index");
        let staged = std::fs::read(&index).unwrap();
        let next = folder.path().join("next");
        std::fs::write(&next, "ours").unwrap();
        assert!(replace_index(&bench, "id", &next, &before).await.is_err());
        assert_eq!(std::fs::read(&index).unwrap(), staged);
        assert!(!index_lock(&bench.git_dir).exists());
        let now = bench.listing().await.unwrap();
        replace_index(&bench, "id", &next, &now).await.unwrap();
        assert_eq!(std::fs::read(&index).unwrap(), b"ours");
    }

    #[test]
    fn a_file_is_never_put_over_another() {
        let folder = tempfile::tempdir().unwrap();
        let (from, to) = (folder.path().join("from"), folder.path().join("to"));
        std::fs::write(&from, "ours").unwrap();
        std::fs::write(&to, "theirs").unwrap();
        assert!(put(&from, &to).is_err());
        assert_eq!(std::fs::read(&to).unwrap(), b"theirs");
        std::fs::remove_file(&to).unwrap();
        put(&from, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"ours");
    }
}
