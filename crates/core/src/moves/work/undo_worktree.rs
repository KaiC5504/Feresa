//! Undoing a landing in a new worktree. The folder is moved out of everybody's reach before it
//! is looked through and deleted, so nothing saved meanwhile can be in it.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::Path;

use anyhow::Context;

use super::folders::{Git, delete, files_in};
use super::index::{self, IndexLock};
use super::landing::WorkUndo;
use super::mark::{self, Step};
use super::packing::Bench;
use super::refs::{head_of, moved_by, value_of};
use super::refusals::unfinished;
use super::undoing::{Undone, put_branch_back, put_long_paths_back, stays, the_folder};
use super::{common_dir, files_of, text};
use crate::git;
use crate::moves::exchange::patiently;
use crate::worktrees;

pub(super) async fn undo_worktree(undo: &WorkUndo, undone: &mut Undone) -> anyhow::Result<()> {
    let (repo, folder) = (undo.repo.as_path(), undo.folder.as_path());
    let Some(git_dir) = mark::find(&common_dir(repo).await?, &undo.id)? else {
        if folder.exists() && !worktrees::listed(repo, folder).await? {
            undone.left.push(the_folder(folder));
        }
        return Ok(());
    };
    if mark::has(&git_dir, &undo.id, Step::Removing)? {
        stays(undo, Some(&git_dir), undone).await?;
        return remove_git_dir(&git_dir, &undo.id).await;
    }
    if !undo.landed && !git_dir.join("gitdir").try_exists()? {
        // Git had not even noted where the worktree goes, so whatever is there is not from it.
        if folder.exists() && std::fs::remove_dir(folder).is_err() {
            undone.left.push(the_folder(folder));
        }
        remove_new_parents(undo);
        mark::step(&git_dir, &undo.id, Step::Removing)?;
        return remove_git_dir(&git_dir, &undo.id).await;
    }
    index::free(&git_dir, &undo.id).await?;
    let lock = IndexLock::take(&git_dir, &undo.id).await;
    let done = take_away(undo, &git_dir, lock.is_ok(), undone).await;
    if let Ok(lock) = lock {
        undone.left.extend(lock.release().await);
    }
    done
}

/// Without git's lock on the index, git is at work there, and everything stays.
async fn take_away(
    undo: &WorkUndo,
    git_dir: &Path,
    locked: bool,
    undone: &mut Undone,
) -> anyhow::Result<()> {
    let folder = undo.folder.as_path();
    // Named by the landing, so an undo that was cut off is found again.
    let aside = folder.with_file_name(format!(".feresa-undo-{}", undo.id));
    if !locked || !as_landed(undo, git_dir).await? {
        if aside.exists() {
            return give_back(undo, git_dir, &aside, undone).await;
        }
        return stays(undo, Some(git_dir), undone).await;
    }
    if !aside.try_exists()? && folder.try_exists()? {
        let empty = files_in(folder, Git::File).is_ok_and(|files| files.is_empty());
        if !(linked_to(folder, git_dir) || empty)
            || only_the_landing(undo, git_dir, folder).await?.is_none()
            || patiently(|| Ok(()), || std::fs::rename(folder, &aside))
                .await
                .is_err()
        {
            return stays(undo, Some(git_dir), undone).await;
        }
    }
    if aside.try_exists()? {
        let files = only_the_landing(undo, git_dir, &aside).await?;
        // Once more and last, as a commit or a switch leaves no trace in the files.
        let gone = match files {
            Some(files) if as_landed(undo, git_dir).await? => {
                delete(&aside, &files, Git::File).await?
            }
            _ => false,
        };
        if !gone {
            return give_back(undo, git_dir, &aside, undone).await;
        }
    }
    if folder.exists() {
        undone.left.push(the_folder(folder));
    }
    // Without its branch, git may no longer have a log of `HEAD` to look through.
    mark::step(git_dir, &undo.id, Step::Undoing)?;
    put_branch_back(undo, git_dir, Some(git_dir), undone).await?;
    put_long_paths_back(undo, git_dir, undone).await?;
    remove_new_parents(undo);
    mark::step(git_dir, &undo.id, Step::Removing)?;
    remove_git_dir(git_dir, &undo.id).await
}

async fn give_back(
    undo: &WorkUndo,
    git_dir: &Path,
    aside: &Path,
    undone: &mut Undone,
) -> anyhow::Result<()> {
    let folder = undo.folder.as_path();
    let back = patiently(
        || {
            anyhow::ensure!(!folder.exists(), "{} is there again", folder.display());
            Ok(())
        },
        || std::fs::rename(aside, folder),
    );
    if back.await.is_err() {
        undone.left.push(the_folder(aside));
    }
    stays(undo, Some(git_dir), undone).await
}

/// Only empty ones go.
fn remove_new_parents(undo: &WorkUndo) {
    for parent in &undo.new_parents {
        if std::fs::remove_dir(parent).is_err() {
            break;
        }
    }
}

async fn remove_git_dir(git_dir: &Path, id: &str) -> anyhow::Result<()> {
    patiently(
        || {
            anyhow::ensure!(
                mark::is_on(git_dir, id)?,
                "{} is no longer the landing's",
                git_dir.display()
            );
            Ok(())
        },
        || mark::remove_with(git_dir),
    )
    .await
    .with_context(|| format!("deleting {}", git_dir.display()))
}

/// Whether git's side of the worktree is as the landing left it, or on the way there: in its
/// place, with nothing under way, on the landing's branch, and with no commit that only the log
/// of its `HEAD` knows.
async fn as_landed(undo: &WorkUndo, git_dir: &Path) -> anyhow::Result<bool> {
    // Git's own note of where the worktree is, which follows when the owner moves it.
    let link = std::fs::read_to_string(git_dir.join("gitdir")).unwrap_or_default();
    if place_key(Path::new(link.trim())) != place_key(&undo.folder.join(".git"))
        || unfinished(git_dir).is_some()
    {
        return Ok(false);
    }
    // The landing's own lock is taken off early, so another is the owner's, against just this.
    if mark::locked_by_others(git_dir, &undo.id)? || !only_landed_commits(undo, git_dir).await? {
        return Ok(false);
    }
    let branch = undo.reference();
    match head_of(git_dir).await {
        Some(head) if head == branch => {}
        // Not on its branch yet, or not even with a `HEAD`.
        Some(head) => return Ok(!undo.landed && head == undo.head),
        None => return Ok(!undo.landed && !git_dir.join("HEAD").try_exists()?),
    }
    let now = value_of(&undo.repo, &branch).await?;
    Ok(now == undo.branch_was
        || (now.as_ref() == Some(&undo.head) && moved_by(&undo.repo, &branch, &undo.id).await))
}

async fn only_landed_commits(undo: &WorkUndo, git_dir: &Path) -> anyhow::Result<bool> {
    // Read as a file first: once its branch is gone, git has no log to show for `HEAD`.
    let log = match std::fs::read_to_string(git_dir.join("logs/HEAD")) {
        Ok(log) => log,
        Err(err) if err.kind() != ErrorKind::NotFound => return Ok(false),
        Err(_) if !git_dir.join("HEAD").try_exists()? => return Ok(true),
        Err(_) if mark::has(git_dir, &undo.id, Step::Undoing)? => return Ok(true),
        Err(_) => {
            let at = format!("--git-dir={}", text(git_dir)?);
            let args = [&at, "log", "-g", "--format=- %H", "HEAD", "--"];
            let said = git::output(&undo.repo, &args).await?;
            if !said.status.success() {
                return Ok(false);
            }
            String::from_utf8_lossy(&said.stdout).into_owned()
        }
    };
    let landed = log
        .lines()
        .filter_map(|line| line.split(' ').nth(1))
        .all(|commit| {
            // Zeros are the branch deleted under it, by an undo that was cut off.
            commit == undo.head
                || Some(commit) == undo.branch_was.as_deref()
                || commit.bytes().all(|digit| digit == b'0')
        });
    // Refs of this worktree alone would go with it.
    let at = format!("--git-dir={}", text(git_dir)?);
    let own = ["refs/worktree", "refs/bisect", "refs/rewritten"];
    let args = [&[at.as_str(), "for-each-ref"][..], &own].concat();
    let said = git::output(&undo.repo, &args).await?;
    Ok(landed && said.status.success() && said.stdout.is_empty())
}

/// The files in the worktree, now at `at`, when they are what landed in it, or part of that.
/// `None` when anything else is there, or when that cannot be told.
async fn only_the_landing(
    undo: &WorkUndo,
    git_dir: &Path,
    at: &Path,
) -> anyhow::Result<Option<Vec<String>>> {
    let Ok(files) = files_in(at, Git::File) else {
        return Ok(None);
    };
    // Before git has filled its own folder there is nothing to ask it.
    let has_index = git_dir.join("index").try_exists()?;
    if files.is_empty() && !has_index {
        return Ok(Some(files));
    }
    let Ok(bench) = Bench::with(at, git_dir.to_path_buf()).await else {
        return Ok(None);
    };
    if has_index && bench.staged().await.ok().as_ref() != Some(&undo.lands.staged) {
        return Ok(None);
    }
    let (Ok(landed), Ok(unlike)) = (
        files_of(&undo.repo, &undo.lands.work).await,
        bench.unlike(&undo.lands.work).await,
    ) else {
        return Ok(None);
    };
    let landed: HashSet<_> = landed.into_iter().collect();
    let all = files
        .iter()
        .all(|path| landed.contains(path) && !unlike.contains(path));
    Ok(all.then_some(files))
}

/// `path_key` for a place where there may be nothing.
fn place_key(path: &Path) -> String {
    let there = path.ancestors().find(|above| above.exists());
    let Some(there) = there else {
        return worktrees::path_key(path);
    };
    let rest = path.strip_prefix(there).unwrap_or(Path::new(""));
    let there = dunce::canonicalize(there).unwrap_or_else(|_| there.to_path_buf());
    worktrees::path_key(&there.join(rest))
}

fn linked_to(folder: &Path, git_dir: &Path) -> bool {
    std::fs::read_to_string(folder.join(".git")).is_ok_and(|text| {
        text.trim()
            .strip_prefix("gitdir: ")
            .is_some_and(|to| worktrees::path_key(Path::new(to)) == worktrees::path_key(git_dir))
    })
}
