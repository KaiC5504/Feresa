//! Undoing a landing in the session's old place, file by file.

use std::collections::HashSet;
use std::path::Path;

use super::landing::{Place, WorkUndo};
use super::mark::{self, Step};
use super::packing::{Bench, notes_of};
use super::refs::{head_of, moved_by, used_elsewhere, value_of};
use super::refusals::{refuse_reason, unfinished};
use super::swap::{Stamps, clean_up, index_lock, release_index, replace_index, swap};
use super::undoing::{Undone, put_branch_back, put_long_paths_back, stays};
use super::{HEADS, differences, on_disk, tree_of};
use crate::git;

/// The landing's files in an old place, by what is on the disk now.
#[derive(Default)]
struct Found {
    /// As they landed, so to be deleted or written back.
    delete: Vec<String>,
    write: Vec<String>,
    /// Neither as they were nor as they landed.
    changed: Vec<String>,
}

pub(super) async fn undo_place(
    undo: &WorkUndo,
    place: &Place,
    undone: &mut Undone,
) -> anyhow::Result<()> {
    let folder = undo.folder.as_path();
    let was = &place.was;
    if !git::is_repo(folder) {
        let now = value_of(&undo.repo, &undo.reference()).await?;
        if now.is_some() && now != undo.branch_was {
            undone.left.push(format!("the branch {}", undo.branch));
        }
        return Ok(());
    }
    let bench = Bench::new(folder).await?;
    let git_dir = bench.git_dir.as_path();
    if !mark::is_on(git_dir, &undo.id) {
        return Ok(());
    }
    undone
        .left
        .extend(clean_up(git_dir, folder, &undo.id).await);
    release_index(git_dir, &undo.id)?;
    anyhow::ensure!(
        !index_lock(git_dir).exists(),
        "git is at work in {}",
        folder.display()
    );

    let stamps = Stamps::take(folder, place.touched());
    let listing = bench.listing().await?;
    let staged = bench.staged().await.ok();
    let was_staged = tree_of(folder, &was.staged).await?;
    let index_landed = staged.as_ref() == Some(&undo.lands.staged);
    let found = if unfinished(git_dir).is_none()
        && on_known_branch(undo, place, git_dir).await?
        && (index_landed || staged.as_ref() == Some(&was_staged))
    {
        look(undo, place, &bench).await?
    } else {
        None
    };
    let Some(found) = found else {
        stays(undo, git_dir, undone).await?;
        if place.rewritten && value_of(folder, &undo.kept_ref()).await?.is_some() {
            undone.kept.push(undo.kept_ref());
        }
        return Ok(());
    };
    for path in &found.changed {
        undone.left.push(folder.join(path).display().to_string());
    }
    mark::step(git_dir, &undo.id, Step::Undoing)?;
    swap(
        &bench,
        folder,
        &undo.id,
        &stamps,
        &was.work,
        &found.write,
        &found.delete,
    )
    .await?;
    if index_landed {
        let notes = notes_of(folder, &was.work).await?;
        let index = bench.index_of(&was.staged, &notes).await?;
        replace_index(&bench, &undo.id, &index, &listing).await?;
    }
    put_head_back(undo, place, git_dir, undone).await?;
    let old = format!("{HEADS}{}", was.branch);
    if value_of(folder, &undo.kept_ref()).await?.is_some() {
        if value_of(folder, &old).await?.as_ref() == Some(&was.head) {
            let args = ["update-ref", "-d", &undo.kept_ref(), &was.head];
            git::run(folder, &args).await?;
        } else {
            undone.kept.push(undo.kept_ref());
        }
    }
    put_long_paths_back(undo, git_dir, undone).await?;
    mark::put_back(git_dir, place.mark_was.as_deref())
}

/// The branch the place was on, with its name, its commit and its settings.
async fn put_head_back(
    undo: &WorkUndo,
    place: &Place,
    git_dir: &Path,
    undone: &mut Undone,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        on_known_branch(undo, place, git_dir).await?,
        "the branch of {} was changed at the same moment",
        undo.folder.display()
    );
    let (new, old) = (undo.reference(), format!("{HEADS}{}", place.was.branch));
    if place.renamed {
        if value_of(&undo.repo, &new).await?.is_some() {
            put_branch_back(undo, git_dir, undone).await?;
            let args = ["branch", "-m", &undo.branch, &place.was.branch];
            git::run(&undo.repo, &args).await?;
        }
        return Ok(());
    }
    if head_of(git_dir).await.as_ref() != Some(&old) {
        let args = ["symbolic-ref", "-m", "feresa: move undone", "HEAD", &old];
        git::run(&undo.folder, &args).await?;
    }
    put_branch_back(undo, git_dir, undone).await
}

/// Whether the place is where the landing or an undo could have left it, and not where the
/// owner has taken it, and can go back to the branch it was on.
async fn on_known_branch(undo: &WorkUndo, place: &Place, git_dir: &Path) -> anyhow::Result<bool> {
    let (repo, was) = (undo.repo.as_path(), &place.was);
    let (new, old) = (undo.reference(), format!("{HEADS}{}", was.branch));
    if used_elsewhere(repo, &old, Some(git_dir)).await? {
        return Ok(false);
    }
    let head = head_of(git_dir).await;
    let on = |branch: &String| head.as_ref() == Some(branch);
    let stepped = mark::has(git_dir, &undo.id, Step::Head);
    let new_at = value_of(repo, &new).await?;
    let landed = new_at.as_ref() == Some(&undo.head)
        && (undo.branch_was.as_ref() == Some(&undo.head) || moved_by(repo, &new, &undo.id).await);
    let as_it_was = new_at.as_ref() == Some(&was.head);
    if new == old {
        return Ok(on(&new) && (landed || as_it_was));
    }
    let old_at = value_of(repo, &old).await?;
    let old_as_it_was = old_at.as_ref() == Some(&was.head);
    Ok(if place.renamed {
        // Git renames the branch first and `HEAD` after it.
        let renamed = stepped && old_at.is_none() && (landed || as_it_was);
        (on(&old) || on(&new)) && (renamed || (old_as_it_was && new_at.is_none()))
    } else {
        old_as_it_was && (on(&old) || (stepped && on(&new) && landed))
    })
}

/// Sorts the landing's files. `None` when the place as a whole is to stay: the landing was
/// complete, and the owner has worked in it since.
async fn look(undo: &WorkUndo, place: &Place, bench: &Bench<'_>) -> anyhow::Result<Option<Found>> {
    let folder = undo.folder.as_path();
    let old = bench.unlike(&place.was.work).await?;
    let Ok(new) = bench.unlike(&undo.lands.work).await else {
        return Ok(None);
    };
    let partly = !undo.landed || mark::has(&bench.git_dir, &undo.id, Step::Undoing);
    let mut found = Found::default();
    for path in place.added.iter().filter(|path| on_disk(folder, path)) {
        match new.contains(path) {
            false => found.delete.push(path.clone()),
            true => found.changed.push(path.clone()),
        }
    }
    for path in place.changed.iter().filter(|path| old.contains(*path)) {
        // Cut off while it was being replaced, a file is not there at all.
        match new.contains(path) && !(partly && !on_disk(folder, path)) {
            false => found.write.push(path.clone()),
            true => found.changed.push(path.clone()),
        }
    }
    for path in place.removed.iter().filter(|path| old.contains(*path)) {
        match on_disk(folder, path) {
            false => found.write.push(path.clone()),
            true => found.changed.push(path.clone()),
        }
    }
    if !partly && (!found.changed.is_empty() || worked_in(undo, place, bench, &new).await?) {
        return Ok(None);
    }
    Ok(Some(found))
}

/// Whether any file besides the landing's own differs from what landed.
async fn worked_in(
    undo: &WorkUndo,
    place: &Place,
    bench: &Bench<'_>,
    new: &HashSet<String>,
) -> anyhow::Result<bool> {
    let folder = undo.folder.as_path();
    if refuse_reason(folder).await?.is_some() {
        return Ok(true);
    }
    let now = bench.trees().await?.work;
    let touched: HashSet<_> = place.touched().collect();
    // A file that landed and is ignored here is missing from `now`, but not from the disk.
    Ok(differences(folder, &undo.lands.work, &now)
        .await?
        .iter()
        .any(|(kind, path)| !touched.contains(path) && (*kind == 'A' || new.contains(path))))
}
