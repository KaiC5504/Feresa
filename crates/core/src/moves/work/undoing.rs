//! Taking a landing out of a repository again. It removes only what carries the landing's mark
//! and still holds exactly what landed; anything in doubt stays, and is named.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::Context;

use super::landing::{Place, WorkUndo, any_too_long, own_long_paths};
use super::packing::{Bench, notes_of};
use super::refusals::{refuse_reason, unfinished};
use super::swap::{Stamps, patiently, remove_empty_parents, replace_index, swap};
use super::upstream::unfollow;
use super::{
    Work, common_dir, differences, files_of, mark, on_disk, paths, settled, tree_of, trimmed,
};
use crate::git;
use crate::worktrees;

/// What an undo did not put back, for the owner to know.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Undone {
    /// What stays, changed or made since the landing: a folder, a file, a branch or a setting.
    pub left: Vec<String>,
    /// Refs that hold commits a branch no longer has.
    pub kept: Vec<String>,
}

/// Puts the repository back as it was before the landing. Doing it again, or after a landing
/// that never began, changes nothing.
pub async fn undo(undo: &WorkUndo) -> anyhow::Result<Undone> {
    let mut undone = Undone::default();
    match &undo.place {
        None => undo_worktree(undo, &mut undone).await?,
        Some(place) => undo_place(undo, place, &mut undone).await?,
    }
    if !undone.left.is_empty() {
        tracing::warn!("undoing a landing left {}", undone.left.join(", "));
    }
    if !undone.kept.is_empty() {
        tracing::warn!("undoing a landing kept {}", undone.kept.join(", "));
    }
    Ok(undone)
}

fn the_folder(folder: &Path) -> String {
    format!("the folder {}", folder.display())
}

async fn undo_worktree(undo: &WorkUndo, undone: &mut Undone) -> anyhow::Result<()> {
    let (repo, folder) = (undo.repo.as_path(), undo.folder.as_path());
    let Some(git_dir) = mark::find(&common_dir(repo).await?, &undo.id) else {
        if folder.exists() && !worktrees::listed(repo, folder).await? {
            undone.left.push(the_folder(folder));
        }
        return Ok(());
    };
    if !only_the_landing(undo, &git_dir).await? {
        undone.left.push(the_folder(folder));
        return Ok(());
    }
    for path in files_in(folder)? {
        let file = folder.join(&path);
        patiently(|| std::fs::remove_file(&file))
            .await
            .with_context(|| format!("deleting {path}"))?;
        remove_empty_parents(folder, &path);
    }
    if !files_in(folder)?.is_empty() {
        undone.left.push(the_folder(folder));
        return Ok(());
    }
    put_branch_back(undo, undone).await?;
    put_long_paths_back(undo, undone).await?;
    if folder.exists() {
        remove_empty_folders(folder);
        let link = folder.join(".git");
        if link.exists() {
            std::fs::remove_file(link)?;
        }
        // Fails while a program is working in it, and when anything has appeared there.
        patiently(|| std::fs::remove_dir(folder))
            .await
            .with_context(|| format!("deleting {}", folder.display()))?;
    }
    // The mark goes with this, so it comes last: until then an undo cut off can go on.
    let path = worktrees::path_text(folder)?;
    git::output(repo, &["worktree", "unlock", path]).await?;
    git::run(repo, &["worktree", "remove", "--force", path]).await?;
    for parent in &undo.new_parents {
        if std::fs::remove_dir(parent).is_err() {
            break;
        }
    }
    Ok(())
}

/// Whether a new worktree holds nothing but what landed in it, or part of that. Not being able
/// to tell counts as no.
async fn only_the_landing(undo: &WorkUndo, git_dir: &Path) -> anyhow::Result<bool> {
    let folder = undo.folder.as_path();
    // Git's own note of where the worktree is, which follows when the owner moves it.
    let link = std::fs::read_to_string(git_dir.join("gitdir")).unwrap_or_default();
    if worktrees::path_key(Path::new(link.trim())) != worktrees::path_key(&folder.join(".git"))
        || unfinished(git_dir).is_some()
        || !branch_as_landed(undo, git_dir).await?
    {
        return Ok(false);
    }
    let Ok(files) = files_in(folder) else {
        return Ok(false);
    };
    if !linked_to(folder, git_dir) {
        return Ok(files.is_empty());
    }
    let bench = Bench::new(folder).await?;
    if git_dir.join("index").exists()
        && bench.staged().await.ok().as_ref() != Some(&undo.lands.staged)
    {
        return Ok(false);
    }
    if files.is_empty() {
        return Ok(true);
    }
    let (Ok(landed), Ok(unlike)) = (
        files_of(folder, &undo.lands.work).await,
        bench.unlike(&undo.lands.work).await,
    ) else {
        return Ok(false);
    };
    let landed: HashSet<_> = landed.into_iter().collect();
    Ok(files
        .iter()
        .all(|path| landed.contains(path) && !unlike.contains(path)))
}

/// Whether the worktree is on the landing's branch, or not on it yet, and the branch where the
/// landing put it, where it was before, or already gone again.
async fn branch_as_landed(undo: &WorkUndo, git_dir: &Path) -> anyhow::Result<bool> {
    let head = std::fs::read_to_string(git_dir.join("HEAD")).unwrap_or_default();
    let branch = format!("refs/heads/{}", undo.branch);
    let not_yet = !undo.landed && head.trim() == undo.head;
    if !not_yet && head.trim().strip_prefix("ref: ") != Some(&branch) {
        return Ok(false);
    }
    let now = value_of(&undo.repo, &branch).await?;
    Ok(now.as_ref() == Some(&undo.head) || now == undo.branch_was)
}

fn linked_to(folder: &Path, git_dir: &Path) -> bool {
    std::fs::read_to_string(folder.join(".git")).is_ok_and(|text| {
        text.trim()
            .strip_prefix("gitdir: ")
            .is_some_and(|to| worktrees::path_key(Path::new(to)) == worktrees::path_key(git_dir))
    })
}

/// Every file in the folder, ignored ones and other repositories' included.
fn files_in(folder: &Path) -> anyhow::Result<Vec<String>> {
    fn walk(folder: &Path, above: &str, into: &mut Vec<String>) -> anyhow::Result<()> {
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_str().context("a file name is not valid text")?;
            let path = format!("{above}{name}");
            if entry.file_type()?.is_dir() {
                walk(&entry.path(), &format!("{path}/"), into)?;
            } else if path != ".git" {
                into.push(path);
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    if folder.exists() {
        walk(folder, "", &mut files)?;
    }
    Ok(files)
}

fn remove_empty_folders(folder: &Path) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            remove_empty_folders(&entry.path());
            let _ = std::fs::remove_dir(entry.path());
        }
    }
}

async fn value_of(repo: &Path, reference: &str) -> anyhow::Result<Option<String>> {
    if !worktrees::commit_exists(repo, reference).await? {
        return Ok(None);
    }
    Ok(Some(worktrees::rev(repo, reference).await?))
}

/// With what it follows, and only from where the landing put it.
async fn put_branch_back(undo: &WorkUndo, undone: &mut Undone) -> anyhow::Result<()> {
    let branch = format!("refs/heads/{}", undo.branch);
    let now = value_of(&undo.repo, &branch).await?;
    if now.as_ref() != Some(&undo.head) {
        if now != undo.branch_was {
            undone.left.push(format!("the branch {}", undo.branch));
        }
        return Ok(());
    }
    // Before the branch, which tells an undo cut off here that this is still to do.
    if let Some(upstream) = &undo.follow {
        unfollow(&undo.repo, &undo.branch, upstream).await?;
    }
    let message = "feresa: move undone";
    let args = match &undo.branch_was {
        Some(was) if *was == undo.head => return Ok(()),
        Some(was) => vec!["update-ref", "-m", message, &branch, was, &undo.head],
        None => vec!["update-ref", "-d", &branch, &undo.head],
    };
    git::run(&undo.repo, &args).await?;
    Ok(())
}

async fn put_long_paths_back(undo: &WorkUndo, undone: &mut Undone) -> anyhow::Result<()> {
    let Some(setting) = &undo.long_paths else {
        return Ok(());
    };
    if own_long_paths(&undo.repo).await?.as_deref() != Some("true") {
        return Ok(());
    }
    if long_paths_elsewhere(undo).await? {
        undone
            .left
            .push("the setting core.longpaths, which another folder needs".into());
        return Ok(());
    }
    let args = match &setting.was {
        Some(was) => vec!["config", "--local", "core.longpaths", was],
        None => vec!["config", "--local", "--unset", "core.longpaths"],
    };
    git::run(&undo.repo, &args).await?;
    Ok(())
}

async fn long_paths_elsewhere(undo: &WorkUndo) -> anyhow::Result<bool> {
    let list = git::run(&undo.repo, &["worktree", "list", "--porcelain"]).await?;
    let emptied = undo
        .place
        .is_none()
        .then(|| worktrees::path_key(&undo.folder));
    for folder in String::from_utf8_lossy(&list)
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .map(PathBuf::from)
    {
        if emptied.as_ref() == Some(&worktrees::path_key(&folder)) || !folder.exists() {
            continue;
        }
        let args = ["ls-files", "-c", "-o", "--exclude-standard", "-z"];
        // A folder that cannot be read may need it.
        let Ok(files) = settled(&folder, &args).await else {
            return Ok(true);
        };
        if any_too_long(&folder, &paths(&files)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The landing's files in an old place, by what is on the disk now.
#[derive(Default)]
struct Found {
    /// As they landed, so to be deleted or written back.
    delete: Vec<String>,
    write: Vec<String>,
    /// Neither as they were nor as they landed.
    changed: Vec<String>,
}

async fn undo_place(undo: &WorkUndo, place: &Place, undone: &mut Undone) -> anyhow::Result<()> {
    let folder = undo.folder.as_path();
    let was = &place.was;
    if !git::is_repo(folder) {
        let now = value_of(&undo.repo, &format!("refs/heads/{}", undo.branch)).await?;
        if now != undo.branch_was {
            undone.left.push(format!("the branch {}", undo.branch));
        }
        return Ok(());
    }
    let bench = Bench::new(folder).await?;
    if !mark::is_on(&bench.git_dir, &undo.id) {
        return Ok(());
    }
    let touched = place
        .added
        .iter()
        .chain(&place.changed)
        .chain(&place.removed);
    let stamps = Stamps::take(folder, touched);
    let staged = bench.staged().await.ok();
    let was_staged = tree_of(folder, &was.staged).await?;
    let index_landed = staged.as_ref() == Some(&undo.lands.staged);
    let found = if unfinished(&bench.git_dir).is_none()
        && place_on_known_branch(undo, was).await?
        && (index_landed || staged.as_ref() == Some(&was_staged))
    {
        look(undo, place, &bench).await?
    } else {
        None
    };
    let Some(found) = found else {
        undone.left.push(the_folder(folder));
        if place.rewritten && value_of(folder, &undo.kept_ref()).await?.is_some() {
            undone.kept.push(undo.kept_ref());
        }
        return Ok(());
    };
    for path in &found.changed {
        undone.left.push(folder.join(path).display().to_string());
    }
    swap(
        &bench,
        folder,
        &stamps,
        &was.work,
        &found.write,
        &found.delete,
    )
    .await?;
    if index_landed {
        let notes = notes_of(folder, &was.work).await?;
        let index = bench.index_of(&was.staged, &notes).await?;
        replace_index(&bench.git_dir, &index)?;
    }
    if git::branch(folder).await.as_ref() != Some(&was.branch) {
        let branch = format!("refs/heads/{}", was.branch);
        let args = ["symbolic-ref", "-m", "feresa: move undone", "HEAD", &branch];
        git::run(folder, &args).await?;
    }
    put_branch_back(undo, undone).await?;
    if value_of(folder, &undo.kept_ref()).await?.is_some() {
        let branch = format!("refs/heads/{}", was.branch);
        if value_of(folder, &branch).await?.as_ref() == Some(&was.head) {
            let args = ["update-ref", "-d", &undo.kept_ref(), &was.head];
            git::run(folder, &args).await?;
        } else {
            undone.kept.push(undo.kept_ref());
        }
    }
    put_long_paths_back(undo, undone).await?;
    mark::put_back(&bench.git_dir, place.mark_was.as_deref())
}

/// Whether the place is where the landing or an undo could have left it, and not where the
/// owner has taken it.
async fn place_on_known_branch(undo: &WorkUndo, was: &Work) -> anyhow::Result<bool> {
    let folder = undo.folder.as_path();
    let branch = git::branch(folder).await;
    let head = trimmed(&git::output(folder, &["rev-parse", "HEAD"]).await?.stdout);
    Ok((branch.as_ref() == Some(&undo.branch) && head == undo.head)
        || (branch.as_ref() == Some(&was.branch) && head == was.head))
}

/// Sorts the landing's files. `None` when the place as a whole is to stay: the landing was
/// complete, and the owner has worked in it since.
async fn look(undo: &WorkUndo, place: &Place, bench: &Bench<'_>) -> anyhow::Result<Option<Found>> {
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
        match new.contains(path) {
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
    if undo.landed && (!found.changed.is_empty() || worked_in(undo, place, bench, &new).await?) {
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
    let touched: HashSet<_> = place
        .added
        .iter()
        .chain(&place.changed)
        .chain(&place.removed)
        .collect();
    // A file that landed and is ignored here is missing from `now`, but not from the disk.
    Ok(differences(folder, &undo.lands.work, &now)
        .await?
        .iter()
        .any(|(kind, path)| !touched.contains(path) && (*kind == 'A' || new.contains(path))))
}
