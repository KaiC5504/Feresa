//! Changing files in a folder the owner may be working in. A file is first moved out of the way
//! and looked at once more there, and nothing is ever written over one that is there.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::Context;

use super::folders::remove_empty_parents;
use super::packing::Bench;
use super::undoing::the_folder;
use super::{line, text};
use crate::git;
use crate::moves::exchange::{has_links, hold, patiently, put, there};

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

/// What to do to a folder: write files as a tree has them, and delete others.
pub(super) struct Swap<'s> {
    pub(super) folder: &'s Path,
    pub(super) id: &'s str,
    pub(super) stamps: &'s Stamps,
    pub(super) tree: &'s str,
    pub(super) write: &'s [String],
    pub(super) delete: &'s [String],
}

impl Swap<'_> {
    /// `ready` is asked right before the first file changes, when all that takes long is done.
    pub(super) async fn run(
        &self,
        bench: &Bench<'_>,
        ready: impl AsyncFnOnce() -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let scratch = Scratch::new(&bench.git_dir, self.folder, self.id).await?;
        let new = scratch.dir.join("new");
        std::fs::create_dir(&new)?;
        bench.write_into(&new, self.tree, self.write).await?;
        ready().await?;
        for path in self.delete {
            self.exchange(&scratch, path, None).await?;
            remove_empty_parents(self.folder, path);
        }
        for path in self.write {
            self.exchange(&scratch, path, Some(&new.join(path))).await?;
        }
        Ok(())
    }

    async fn exchange(
        &self,
        scratch: &Scratch,
        path: &str,
        new: Option<&Path>,
    ) -> anyhow::Result<()> {
        let (file, old) = (self.folder.join(path), scratch.dir.join(OLD));
        let was = self.stamps.of(path);
        let unchanged = || self.stamps.check(self.folder, path);
        unchanged()?;
        // Held until the file is deleted, so no program can still write to it by then.
        let mut held = None;
        if was.is_some() {
            let set_aside = || {
                // A handle from the last attempt would keep this one out as well.
                held = None;
                held = hold(&file)?;
                std::fs::rename(&file, &old)
            };
            patiently(unchanged, set_aside)
                .await
                .with_context(|| format!("changing {path}"))?;
            if stamp(&old) != was {
                drop(held);
                scratch.give_back(&file).await?;
                anyhow::bail!("{path} was changed at the same moment");
            }
        }
        if let Some(new) = new {
            let write = || {
                file.parent().map_or(Ok(()), std::fs::create_dir_all)?;
                put(new, &file, scratch.links)
            };
            if let Err(err) = patiently(|| Ok(()), write).await {
                drop(held);
                if was.is_some() {
                    scratch.give_back(&file).await?;
                }
                return Err(err.context(format!("writing {path}")));
            }
        }
        if was.is_some() {
            patiently(|| Ok(()), || std::fs::remove_file(&old)).await?;
        }
        Ok(())
    }
}

const OLD: &str = "old";

/// A folder on the same drive as the one being changed.
struct Scratch {
    dir: PathBuf,
    links: bool,
}

impl Scratch {
    async fn new(git_dir: &Path, folder: &Path, id: &str) -> anyhow::Result<Self> {
        // A worktree's `.git` is a file, and linking to it works only within one drive.
        let dot_git = folder.join(".git");
        for place in places(git_dir, folder) {
            let Some(dir) = (1..)
                .map(|n| place.join(format!("{}{n}", prefix(id))))
                .find(|dir| !there(dir))
            else {
                continue;
            };
            std::fs::create_dir(&dir).with_context(|| format!("making {}", dir.display()))?;
            let mut scratch = Self { dir, links: false };
            scratch.links = has_links(&scratch.dir)?;
            let probe = scratch.dir.join("near");
            let link = || std::fs::hard_link(&dot_git, &probe);
            if !scratch.links || !dot_git.is_file() || patiently(|| Ok(()), link).await.is_ok() {
                let _ = std::fs::remove_file(probe);
                return Ok(scratch);
            }
        }
        anyhow::bail!("there is no room beside {} to work in", folder.display())
    }

    async fn give_back(&self, file: &Path) -> anyhow::Result<()> {
        let old = self.dir.join(OLD);
        patiently(|| Ok(()), || put(&old, file, self.links))
            .await
            .with_context(|| {
                format!(
                    "{} was changed twice at the same moment; what it held first is in {}",
                    file.display(),
                    old.display()
                )
            })?;
        // Linked back, it has this name as well.
        if self.links {
            let _ = patiently(|| Ok(()), || std::fs::remove_file(&old)).await;
        }
        Ok(())
    }
}

/// What was set aside may be the only copy, also when a landing is dropped half-way.
impl Drop for Scratch {
    fn drop(&mut self) {
        if !there(&self.dir.join(OLD)) {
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

/// Deletes what is left of a landing's or undo's scratch folders. Names a file that is nowhere
/// else, and a folder that will not go.
pub(super) async fn clean_up(git_dir: &Path, folder: &Path, id: &str) -> Vec<String> {
    let mut kept = Vec::new();
    for place in places(git_dir, folder) {
        for entry in std::fs::read_dir(place).into_iter().flatten().flatten() {
            if !entry.file_name().to_string_lossy().starts_with(&prefix(id)) {
                continue;
            }
            let old = entry.path().join(OLD);
            if there(&old) && !known(folder, &old).await.unwrap_or(false) {
                kept.push(format!("the file {}", old.display()));
                continue;
            }
            let remove = || std::fs::remove_dir_all(entry.path());
            if patiently(|| Ok(()), remove).await.is_err() {
                kept.push(the_folder(&entry.path()));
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

    #[cfg(windows)]
    #[tokio::test]
    async fn a_file_on_its_way_back_outlives_a_cancel() {
        use std::os::windows::fs::OpenOptionsExt;
        const SHARE_READ_AND_WRITE: u32 = 3;
        let folder = tempfile::tempdir().unwrap();
        let scratch = Scratch {
            dir: folder.path().join("scratch"),
            links: false,
        };
        let old = scratch.dir.join(OLD);
        std::fs::create_dir(&scratch.dir).unwrap();
        std::fs::write(&old, "the owner's").unwrap();
        let held = std::fs::File::options()
            .read(true)
            .share_mode(SHARE_READ_AND_WRITE)
            .open(&old)
            .unwrap();
        let file = folder.path().join("file");
        let back = scratch.give_back(&file);
        let limit = std::time::Duration::from_millis(50);
        assert!(tokio::time::timeout(limit, back).await.is_err());
        drop(held);
        drop(scratch);
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "the owner's");
    }

    #[tokio::test]
    async fn no_file_changes_when_the_place_is_no_longer_ready() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let text = |path: &str| std::fs::read_to_string(folder.join(path)).unwrap();
        git::run(folder, &["init", "-q"]).await.unwrap();
        git::run(folder, &["config", "core.autocrlf", "false"])
            .await
            .unwrap();
        std::fs::write(folder.join("a.txt"), "new").unwrap();
        git::run(folder, &["add", "a.txt"]).await.unwrap();
        let tree = line(folder, &["write-tree"]).await.unwrap();
        std::fs::write(folder.join("a.txt"), "old").unwrap();
        std::fs::write(folder.join("b.txt"), "b").unwrap();
        let (write, delete) = (["a.txt".to_owned()], ["b.txt".to_owned()]);
        let swap = Swap {
            folder,
            id: "id",
            stamps: &Stamps::take(folder, write.iter().chain(&delete)),
            tree: &tree,
            write: &write,
            delete: &delete,
        };
        let bench = Bench::new(folder, folder.join(".git"), &tree).unwrap();
        let changed = async || anyhow::bail!("changed");
        assert!(swap.run(&bench, changed).await.is_err());
        assert_eq!((text("a.txt"), text("b.txt")), ("old".into(), "b".into()));
        swap.run(&bench, async || Ok(())).await.unwrap();
        assert_eq!(text("a.txt"), "new");
        assert!(!there(&folder.join("b.txt")));
    }
}
