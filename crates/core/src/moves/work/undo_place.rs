//! Undoing a landing in the session's old place, file by file.

use std::collections::HashSet;
use std::path::Path;

use super::index::{self, IndexLock};
use super::landing::{Place, WorkUndo};
use super::mark::{self, Step};
use super::packing::{Bench, Notes};
use super::refs::{Refs, head_of, move_back, move_ref, moved_by, rename, used_elsewhere, value_of};
use super::refusals::{look, unfinished};
use super::swap::{Stamps, Swap, clean_up};
use super::undoing::{
    Undone, branch_stays, put_branch_back, put_long_paths_back, stays, the_folder,
};
use super::{HEADS, commits, differences, files_of, git_dir_of, on_disk, there};
use crate::git;

/// The landing's files in an old place, by what is on the disk now.
#[derive(Default)]
struct Found {
    /// As they landed, so to be deleted or written back.
    delete: Vec<String>,
    write: Vec<String>,
    /// Neither as they were nor as they landed, or part of a commit by now.
    changed: Vec<String>,
}

pub(super) async fn undo_place(
    undo: &WorkUndo,
    place: &Place,
    undone: &mut Undone,
) -> anyhow::Result<()> {
    let folder = undo.folder.as_path();
    if !git::is_repo(folder) {
        stays(undo, None, undone).await?;
        let kept = value_of(&undo.repo, &undo.kept_ref()).await?;
        undone.kept.extend(kept.map(|_| undo.kept_ref()));
        return Ok(());
    }
    let bench = Bench::new(folder, git_dir_of(folder)?, &undo.head)?;
    let git_dir = bench.git_dir.as_path();
    index::free(git_dir, &undo.id).await?;
    if !mark::is_on(git_dir, &undo.id)? {
        return Ok(());
    }
    let lock = IndexLock::take(git_dir, &undo.id).await?;
    let done = take_back(undo, place, &bench, &lock, undone).await;
    let locks = lock.release().await;
    done?;
    undone.left.extend(locks);
    let scratch = clean_up(git_dir, folder, &undo.id).await;
    undone.left.extend(scratch);
    Ok(())
}

/// Under git's lock on the index.
async fn take_back(
    undo: &WorkUndo,
    place: &Place,
    bench: &Bench<'_>,
    lock: &IndexLock,
    undone: &mut Undone,
) -> anyhow::Result<()> {
    let (folder, git_dir, was) = (bench.folder, bench.git_dir.as_path(), &place.was);
    let stamps = Stamps::take(folder, place.touched());
    let staged = bench.staged().await.ok();
    let [was_staged, was_work] = commits(folder, [&was.staged, &was.work]).await?;
    let was_staged = there(was_staged)?.tree()?;
    let index_landed = staged.as_ref() == Some(&undo.lands.staged);
    let index_known = index_landed || staged.as_ref() == Some(&was_staged);
    let sound = in_order(undo, place, git_dir).await?;
    let step = |step| mark::has(git_dir, &undo.id, step);
    // A landing that was cut off is taken back file by file, a complete one only as a whole.
    let whole = !step(Step::Undoing)? && (undo.landed || (step(Step::Landed)? && !sound));
    let found = match whole && !(sound && index_known) {
        true => None,
        false => sort(undo, place, bench, whole).await?,
    };
    let Some(mut found) = found else {
        stays(undo, Some(git_dir), undone).await?;
        return keep(undo, &was.work, undone).await;
    };
    if !sound {
        found.leave_committed(bench, &was.head).await?;
    }
    mark::step(git_dir, &undo.id, Step::Undoing)?;
    let swap = Swap {
        folder,
        id: &undo.id,
        stamps: &stamps,
        tree: &was.work,
        write: &found.write,
        delete: &found.delete,
    };
    let unchanged = async || {
        anyhow::ensure!(
            in_order(undo, place, git_dir).await? == sound,
            "the branch of {} was changed at the same moment",
            folder.display()
        );
        Ok(())
    };
    swap.run(bench, unchanged).await?;

    let mut all_back = found.changed.is_empty();
    for path in &found.changed {
        undone.left.push(folder.join(path).display().to_string());
    }
    if index_landed && sound {
        let notes = Notes::of(&there(was_work)?)?;
        let index = bench.index_of(&was_staged, &notes).await?;
        lock.replace_index(&index).await?;
    } else if step(Step::Index)? && staged.as_ref() != Some(&was_staged) {
        undone
            .left
            .push(format!("what is staged in {}", folder.display()));
        all_back = false;
    }
    if sound {
        put_head_back(undo, place, git_dir, undone).await?;
    } else {
        put_branch_back_alone(undo, place, git_dir, undone).await?;
    }
    let old = value_of(&undo.repo, &format!("{HEADS}{}", was.branch)).await?;
    if !all_back {
        keep(undo, &was.work, undone).await?;
    } else if place.rewritten && old.as_ref() != Some(&was.head) {
        keep(undo, &was.head, undone).await?;
    } else if let Some(kept) = value_of(&undo.repo, &undo.kept_ref()).await? {
        move_back(&undo.repo, &undo.kept_ref(), None, &kept).await?;
    }
    put_long_paths_back(undo, git_dir, undone).await?;
    mark::put_back(git_dir, place.mark_was.as_deref())
}

/// Keeps a commit nothing else may hold, and names the ref.
async fn keep(undo: &WorkUndo, commit: &str, undone: &mut Undone) -> anyhow::Result<()> {
    let (repo, kept) = (undo.repo.as_path(), undo.kept_ref());
    let now = value_of(repo, &kept).await?;
    if now.as_deref() != Some(commit) {
        move_ref(repo, &kept, commit, now.as_deref(), &undo.id).await?;
    }
    undone.kept.push(kept);
    Ok(())
}

impl Found {
    /// A file that is as in the commit the folder is on now belongs to that, also when the
    /// landing brought the same, and so does the lack of one that the old commit had.
    async fn leave_committed(&mut self, bench: &Bench<'_>, old: &str) -> anyhow::Result<()> {
        let folder = bench.folder;
        let files_at = async |commit| -> anyhow::Result<HashSet<_>> {
            Ok(files_of(folder, commit).await?.into_iter().collect())
        };
        let (committed, before) = (files_at("HEAD").await?, files_at(old).await?);
        // Line ends can differ from the commit's although the owner's git sees no change.
        bench
            .own_in(folder, "head", &["read-tree", "HEAD"], &[])
            .await?;
        let changed = bench.changed_in(folder, "head").await?;
        let changed: HashSet<_> = changed.into_iter().collect();
        for files in [&mut self.delete, &mut self.write] {
            let theirs = |path: &mut String| match committed.contains(path) {
                true => !changed.contains(path),
                false => before.contains(path) && !on_disk(folder, path),
            };
            self.changed.extend(files.extract_if(.., theirs));
        }
        Ok(())
    }
}

/// The branch the place was on, with its name, its commit and its settings.
async fn put_head_back(
    undo: &WorkUndo,
    place: &Place,
    git_dir: &Path,
    undone: &mut Undone,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        in_order(undo, place, git_dir).await?,
        "the branch of {} was changed at the same moment",
        undo.folder.display()
    );
    let own = Some(git_dir);
    if place.renamed {
        if value_of(&undo.repo, &undo.reference()).await?.is_some()
            && put_branch_back(undo, git_dir, own, undone).await?
        {
            rename(&undo.repo, &undo.branch, &place.was.branch).await?;
        }
        return Ok(());
    }
    let old = format!("{HEADS}{}", place.was.branch);
    if head_of(git_dir).await.as_ref() != Some(&old) {
        let args = ["symbolic-ref", "-m", "feresa: move undone", "HEAD", &old];
        git::run(&undo.folder, &args).await?;
    }
    put_branch_back(undo, git_dir, own, undone).await?;
    Ok(())
}

/// In a place that is not as expected any more. The folder stays on what it is on now, and the
/// branch only goes back when nobody is on it, this folder included.
async fn put_branch_back_alone(
    undo: &WorkUndo,
    place: &Place,
    git_dir: &Path,
    undone: &mut Undone,
) -> anyhow::Result<()> {
    let (repo, old) = (undo.repo.as_path(), &place.was.branch);
    let new = undo.reference();
    let back = put_branch_back(undo, git_dir, None, undone).await?;
    if !mark::has(git_dir, &undo.id, Step::Head)? {
        return Ok(());
    }
    if place.renamed {
        if !back || value_of(repo, &new).await?.is_none() {
            return Ok(());
        }
        let free = value_of(repo, &format!("{HEADS}{old}")).await?.is_none();
        if free && !used_elsewhere(repo, &new, None).await? {
            return rename(repo, &undo.branch, old).await;
        }
        return branch_stays(undo, Some(git_dir), undone).await;
    }
    if head_of(git_dir).await.as_ref() == Some(&new) {
        undone.left.push(format!(
            "{} on the branch {} instead of {old}",
            the_folder(&undo.folder),
            undo.branch
        ));
    }
    Ok(())
}

/// Whether the place is on the branch the landing or an undo could have left it on, and not
/// where the owner has taken it, and can go back to the branch it was on.
async fn in_order(undo: &WorkUndo, place: &Place, git_dir: &Path) -> anyhow::Result<bool> {
    let (repo, was) = (undo.repo.as_path(), &place.was);
    let (new, old) = (undo.reference(), format!("{HEADS}{}", was.branch));
    let own = Some(git_dir);
    if unfinished(git_dir).is_some()
        || used_elsewhere(repo, &old, own).await?
        || (place.renamed && used_elsewhere(repo, &new, own).await?)
    {
        return Ok(false);
    }
    let head = head_of(git_dir).await;
    let on = |branch: &String| head.as_ref() == Some(branch);
    let stepped = mark::has(git_dir, &undo.id, Step::Head)?;
    let refs = Refs::read(repo, &[&new, &old]).await?;
    let new_at = refs.value_of(&new);
    let landed = new_at == Some(&undo.head)
        && (undo.branch_was.as_ref() == Some(&undo.head) || moved_by(repo, &new, &undo.id).await);
    let as_it_was = new_at == Some(&was.head);
    if new == old {
        return Ok(on(&new) && (landed || as_it_was));
    }
    let old_at = refs.value_of(&old);
    let old_as_it_was = old_at == Some(&was.head);
    Ok(if place.renamed {
        // Git renames the branch first and `HEAD` after it.
        let renamed = stepped && old_at.is_none() && (landed || as_it_was);
        (on(&old) || on(&new)) && (renamed || (old_as_it_was && new_at.is_none()))
    } else {
        old_as_it_was && (on(&old) || (stepped && on(&new) && landed))
    })
}

/// Sorts the landing's files. `None` when the place as a whole is to stay: it can only go back
/// as a whole, and the owner has worked in it since.
async fn sort(
    undo: &WorkUndo,
    place: &Place,
    bench: &Bench<'_>,
    whole: bool,
) -> anyhow::Result<Option<Found>> {
    let folder = undo.folder.as_path();
    let old = bench.unlike(&place.was.work).await?;
    let Ok(new) = bench.unlike(&undo.lands.work).await else {
        return Ok(None);
    };
    let mut found = Found::default();
    for path in place.added.iter().filter(|path| on_disk(folder, path)) {
        match new.contains(path) {
            false => found.delete.push(path.clone()),
            true => found.changed.push(path.clone()),
        }
    }
    for path in place.changed.iter().filter(|path| old.contains(*path)) {
        // Cut off while it was being replaced, a file is not there at all.
        match new.contains(path) && (whole || on_disk(folder, path)) {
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
    if whole && (!found.changed.is_empty() || worked_in(undo, place, &new).await?) {
        return Ok(None);
    }
    Ok(Some(found))
}

/// Whether any file besides the landing's own differs from what landed.
async fn worked_in(undo: &WorkUndo, place: &Place, new: &HashSet<String>) -> anyhow::Result<bool> {
    let folder = undo.folder.as_path();
    let Ok(looked) = look(folder).await? else {
        return Ok(true);
    };
    let now = looked.bench.trees(&looked.tracked).await?.work;
    let touched: HashSet<_> = place.touched().collect();
    // A file that landed and is ignored here is missing from `now`, but not from the disk.
    Ok(differences(folder, &undo.lands.work, &now)
        .await?
        .iter()
        .any(|(kind, path)| !touched.contains(path) && (*kind == 'A' || new.contains(path))))
}
