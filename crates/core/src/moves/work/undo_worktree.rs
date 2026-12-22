//! Undoing a landing in a new worktree. The folder is moved out of everybody's reach before it
//! is looked through and deleted, so nothing saved meanwhile can be in it.

use std::collections::HashSet;
use std::path::Path;

use anyhow::Context;

use super::landing::WorkUndo;
use super::mark::{self, Step};
use super::packing::Bench;
use super::refs::{head_of, moved_by, value_of};
use super::refusals::unfinished;
use super::swap::{Git, files_in, index_lock, release_index};
use super::undoing::{Undone, put_branch_back, put_long_paths_back, stays, the_folder};
use super::{common_dir, files_of};
use crate::moves::exchange::patiently;
use crate::worktrees;

pub(super) async fn undo_worktree(undo: &WorkUndo, undone: &mut Undone) -> anyhow::Result<()> {
    let (repo, folder) = (undo.repo.as_path(), undo.folder.as_path());
    let Some(git_dir) = mark::find(&common_dir(repo).await?, &undo.id) else {
        if folder.exists() && !worktrees::listed(repo, folder).await? {
            undone.left.push(the_folder(folder));
        }
        return Ok(());
    };
    if mark::has(&git_dir, &undo.id, Step::Removing) {
        return remove_git_dir(&git_dir, &undo.id).await;
    }
    if !undo.landed && !git_dir.join("gitdir").exists() {
        // Git had not even noted where the worktree goes, so whatever is there is not from it.
        if folder.exists() && std::fs::remove_dir(folder).is_err() {
            undone.left.push(the_folder(folder));
        }
        remove_new_parents(undo);
        mark::step(&git_dir, &undo.id, Step::Removing)?;
        return remove_git_dir(&git_dir, &undo.id).await;
    }
    release_index(&git_dir, &undo.id)?;

    // Named by the landing, so an undo that was cut off is found again.
    let aside = folder.with_file_name(format!(".feresa-undo-{}", undo.id));
    if !as_landed(undo, &git_dir).await? {
        if aside.exists() {
            return give_back(undo, &git_dir, &aside, undone).await;
        }
        return stays(undo, &git_dir, undone).await;
    }
    if !aside.exists() && folder.exists() {
        let empty = files_in(folder, Git::File).is_ok_and(|files| files.is_empty());
        if !(linked_to(folder, &git_dir) || empty)
            || !only_the_landing(undo, &git_dir, folder).await?
            || patiently(|| Ok(()), || std::fs::rename(folder, &aside))
                .await
                .is_err()
        {
            return stays(undo, &git_dir, undone).await;
        }
    }
    if aside.exists() {
        if !only_the_landing(undo, &git_dir, &aside).await? {
            return give_back(undo, &git_dir, &aside, undone).await;
        }
        patiently(|| Ok(()), || std::fs::remove_dir_all(&aside))
            .await
            .with_context(|| format!("deleting {}", aside.display()))?;
    }
    if folder.exists() {
        undone.left.push(the_folder(folder));
    }
    put_branch_back(undo, &git_dir, undone).await?;
    put_long_paths_back(undo, &git_dir, undone).await?;
    remove_new_parents(undo);
    mark::step(&git_dir, &undo.id, Step::Removing)?;
    remove_git_dir(&git_dir, &undo.id).await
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
    stays(undo, git_dir, undone).await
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
                mark::is_on(git_dir, id),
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
/// place, with nothing under way, and on the landing's branch.
async fn as_landed(undo: &WorkUndo, git_dir: &Path) -> anyhow::Result<bool> {
    // Git's own note of where the worktree is, which follows when the owner moves it.
    let link = std::fs::read_to_string(git_dir.join("gitdir")).unwrap_or_default();
    if place_key(Path::new(link.trim())) != place_key(&undo.folder.join(".git"))
        || unfinished(git_dir).is_some()
        || index_lock(git_dir).exists()
    {
        return Ok(false);
    }
    let branch = undo.reference();
    match head_of(git_dir).await {
        Some(head) if head == branch => {}
        // Not on its branch yet.
        head => return Ok(!undo.landed && head.is_none_or(|head| head == undo.head)),
    }
    let now = value_of(&undo.repo, &branch).await?;
    Ok(now == undo.branch_was
        || (now.as_ref() == Some(&undo.head) && moved_by(&undo.repo, &branch, &undo.id).await))
}

/// Whether there is nothing in the worktree, now at `at`, but what landed in it, or part of
/// that. Not being able to tell counts as no.
async fn only_the_landing(undo: &WorkUndo, git_dir: &Path, at: &Path) -> anyhow::Result<bool> {
    let Ok(files) = files_in(at, Git::File) else {
        return Ok(false);
    };
    // Before git has filled its own folder there is nothing to ask it.
    if files.is_empty() && !git_dir.join("index").exists() {
        return Ok(true);
    }
    let Ok(bench) = Bench::with(at, git_dir.to_path_buf()).await else {
        return Ok(false);
    };
    if git_dir.join("index").exists()
        && bench.staged().await.ok().as_ref() != Some(&undo.lands.staged)
    {
        return Ok(false);
    }
    let (Ok(landed), Ok(unlike)) = (
        files_of(&undo.repo, &undo.lands.work).await,
        bench.unlike(&undo.lands.work).await,
    ) else {
        return Ok(false);
    };
    let landed: HashSet<_> = landed.into_iter().collect();
    Ok(files
        .iter()
        .all(|path| landed.contains(path) && !unlike.contains(path)))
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
