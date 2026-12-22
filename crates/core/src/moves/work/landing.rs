//! Putting packed work into a repository.

use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::arriving::{ignored_with, tree_here};
use super::packing::{Bench, Trees, notes_of, saved_as};
use super::swap::{Stamps, replace_index, swap};
use super::undoing::undo;
use super::upstream::{self, Follow, follow};
use super::{
    FETCH, MOVE_REFS, Work, common_dir, differences, files_of, is_object_id, mark, on_disk,
    settled, text, tree_of, trimmed,
};
use crate::git;
use crate::worktrees;

/// The shortest path Windows programs refuse without long paths turned on.
const LONG_PATH: usize = 260;

pub struct Landing {
    pub repo: PathBuf,
    pub place: LandingPlace,
}

pub enum LandingPlace {
    /// A new worktree on `branch`, or on `branch-2` and on when that one is taken.
    New { branch: String },
    /// Where the session was before, if it is still as `last` left it; otherwise a new worktree.
    Back { folder: PathBuf, last: Work },
}

#[derive(Debug)]
pub struct Landed {
    pub folder: PathBuf,
    pub branch: String,
    /// `false` when the branch was there before.
    pub made_branch: bool,
    pub undo: WorkUndo,
}

/// What a landing changes, and how it was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkUndo {
    pub(super) id: String,
    pub(super) repo: PathBuf,
    pub(super) folder: PathBuf,
    pub(super) branch: String,
    /// Where the landing puts the branch.
    pub(super) head: String,
    /// Where the branch was; `None` when the landing makes it.
    pub(super) branch_was: Option<String>,
    /// What the branch gets to follow on `origin`.
    pub(super) follow: Option<Follow>,
    /// What an old place held; `None` for a new worktree.
    pub(super) place: Option<Place>,
    /// What the folder holds once landed.
    pub(super) lands: Trees,
    pub(super) long_paths: Option<LongPaths>,
    /// The folders above a new worktree that are not there yet.
    pub(super) new_parents: Vec<PathBuf>,
    /// `false` until everything is in place: a landing cut off has only some of it.
    pub(super) landed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Place {
    pub(super) was: Work,
    /// The files that differ between what the place holds and what lands in it.
    pub(super) added: Vec<String>,
    pub(super) changed: Vec<String>,
    pub(super) removed: Vec<String>,
    /// The branch takes a history without its old commit, which a ref then keeps.
    pub(super) rewritten: bool,
    /// The mark of an earlier landing in the same place.
    pub(super) mark_was: Option<String>,
}

/// The repository's own `core.longpaths` before the landing turned it on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct LongPaths {
    pub(super) was: Option<String>,
}

impl WorkUndo {
    pub(super) fn kept_ref(&self) -> String {
        format!("refs/feresa/kept/{}", self.id)
    }
}

/// Lands packed work in a repository, putting everything back as it was if that fails.
pub async fn install(bundle: &Path, work: &Work, to: Landing) -> anyhow::Result<Landed> {
    install_recording(bundle, work, to, |_| Ok(())).await
}

/// `install`, handing out the way back before the first change, for a caller that must be able
/// to undo a landing its own process did not live to finish.
pub async fn install_recording(
    bundle: &Path,
    work: &Work,
    to: Landing,
    record: impl FnOnce(&WorkUndo) -> anyhow::Result<()>,
) -> anyhow::Result<Landed> {
    receive(&to.repo, bundle, work).await?;
    let mut way_back = plan(work, to).await?;
    record(&way_back)?;
    if let Err(err) = land(&way_back, work).await {
        return Err(match undo(&way_back).await {
            Ok(undone) if undone.left.is_empty() => err,
            Ok(undone) => err.context(format!(
                "the landing was undone, except for {}",
                undone.left.join(", ")
            )),
            Err(left) => err.context(format!("the landing could not be undone ({left:#})")),
        });
    }
    way_back.landed = true;
    Ok(Landed {
        folder: way_back.folder.clone(),
        branch: way_back.branch.clone(),
        made_branch: way_back.branch_was.is_none(),
        undo: way_back,
    })
}

/// Brings the bundle's objects in, without a ref or anything else the owner would see.
async fn receive(repo: &Path, bundle: &Path, work: &Work) -> anyhow::Result<()> {
    for id in [&work.head, &work.staged, &work.work] {
        anyhow::ensure!(is_object_id(id), "{id:?} is not a commit id");
    }
    let bundle = std::path::absolute(bundle)?;
    let bundle = text(&bundle)?;
    let heads = settled(repo, &["bundle", "list-heads", bundle]).await?;
    let heads = String::from_utf8_lossy(&heads);
    let reference = heads
        .lines()
        .filter_map(|line| line.split_once(' '))
        .find(|(id, name)| *id == work.work && name.starts_with(MOVE_REFS))
        .map(|(_, name)| name)
        .context("the bundle does not hold this work")?;
    let mut args = FETCH.to_vec();
    args.extend(["--no-tags", bundle, reference]);
    settled(repo, &args).await?;
    for (child, parent) in [(&work.work, &work.staged), (&work.staged, &work.head)] {
        anyhow::ensure!(
            worktrees::rev(repo, &format!("{child}^")).await? == *parent,
            "the bundle's commits do not fit together"
        );
    }
    Ok(())
}

/// Decides where the work goes, changing nothing.
async fn plan(work: &Work, to: Landing) -> anyhow::Result<WorkUndo> {
    let repo = to.repo;
    let notes = notes_of(&repo, &work.work).await?;
    let lands = Trees {
        staged: tree_of(&repo, &work.staged).await?,
        work: tree_here(&repo, work, &notes).await?,
    };
    let (name, place) = match to.place {
        LandingPlace::New { branch } => (branch, None),
        LandingPlace::Back { folder, last } => {
            let same_branch = notes.same_branch.unwrap_or(work.branch == last.branch);
            let place = match reusable(&repo, &folder, &last, &lands.work).await {
                Ok(place) => place,
                Err(err) => {
                    tracing::warn!("not moving back into {}: {err:#}", folder.display());
                    None
                }
            };
            // The project folder's branch, such as `main`, is not for a worktree to take.
            let in_project = worktrees::path_key(&folder) == worktrees::path_key(&repo);
            let name = if same_branch && (place.is_some() || !in_project) {
                last.branch
            } else {
                work.branch.clone()
            };
            (name, place.map(|place| (folder, place, same_branch)))
        }
    };
    let valid = git::output(&repo, &["check-ref-format", "--branch", &name]).await?;
    anyhow::ensure!(valid.status.success(), "{name:?} is not a branch name");
    let root = worktrees::worktrees_root(&repo)?;
    let (branch, branch_was, folder, place) = match place {
        Some((folder, mut place, true)) => {
            let head = place.was.head.clone();
            place.rewritten = !worktrees::is_ancestor(&repo, &head, &work.head).await?;
            (name, Some(head), folder, Some(place))
        }
        place => {
            let was = own_branch(&repo, &name, work).await?;
            let (branch, new_folder) = match was {
                Some(_) => {
                    let folder = worktrees::free_folder(&root, &name);
                    (name, folder)
                }
                None => worktrees::free_branch(&repo, &root, &name).await?,
            };
            match place {
                Some((folder, place, _)) => (branch, was, folder, Some(place)),
                None => (branch, was, new_folder, None),
            }
        }
    };
    let new_parents = match place {
        Some(_) => Vec::new(),
        None => folder
            .ancestors()
            .skip(1)
            .take_while(|parent| !parent.exists())
            .map(Path::to_path_buf)
            .collect(),
    };
    Ok(WorkUndo {
        id: Uuid::now_v7().to_string(),
        head: work.head.clone(),
        follow: upstream::plan(&repo, &branch, notes.upstream).await?,
        long_paths: long_paths(&repo, &folder, &lands.work).await?,
        repo,
        folder,
        branch,
        branch_was,
        place,
        lands,
        new_parents,
        landed: false,
    })
}

/// Where the session's branch is in this repository, if the session can go on with it: it is
/// here under its own name, nobody has it checked out, and it only has to move forward.
async fn own_branch(repo: &Path, name: &str, work: &Work) -> anyhow::Result<Option<String>> {
    let branches = worktrees::branches(repo).await?;
    let same = |branch: &&String| branch.to_lowercase() == name.to_lowercase();
    // Another name is one made up for a session that worked in the project folder, and such a
    // session gets a branch of its own. Windows takes `Fix` and `fix` for one branch.
    if name != work.branch
        || !branches.iter().any(|branch| branch == name)
        || branches.iter().filter(same).count() > 1
        || worktrees::checked_out(repo, name).await?
        || held_by_a_rebase(repo).await?
    {
        return Ok(None);
    }
    let was = worktrees::rev(repo, &format!("refs/heads/{name}")).await?;
    Ok(worktrees::is_ancestor(repo, &was, &work.head)
        .await?
        .then_some(was))
}

/// A rebase or bisect in any worktree detaches HEAD, so its branch does not count as checked out
/// although it is in use.
async fn held_by_a_rebase(repo: &Path) -> anyhow::Result<bool> {
    let common = common_dir(repo).await?;
    let mut dirs = vec![common.clone()];
    if let Ok(linked) = std::fs::read_dir(common.join("worktrees")) {
        dirs.extend(linked.flatten().map(|entry| entry.path()));
    }
    Ok(dirs.iter().any(|dir| {
        ["rebase-merge", "rebase-apply", "BISECT_LOG"]
            .iter()
            .any(|file| dir.join(file).exists())
    }))
}

/// The old place, if `tree` can land in it without touching anything the owner did there since.
async fn reusable(
    repo: &Path,
    folder: &Path,
    last: &Work,
    tree: &str,
) -> anyhow::Result<Option<Place>> {
    if !git::is_repo(folder)
        || worktrees::path_key(&common_dir(folder).await?)
            != worktrees::path_key(&common_dir(repo).await?)
        || !saved_as(folder, last).await?
    {
        return Ok(None);
    }
    // A file kept out of the folder on purpose has nothing on the disk to change.
    let there = Bench::new(folder).await?;
    if !there
        .unlike(&tree_of(repo, &last.work).await?)
        .await?
        .is_empty()
    {
        return Ok(None);
    }
    let mut place = Place {
        was: last.clone(),
        added: Vec::new(),
        changed: Vec::new(),
        removed: Vec::new(),
        rewritten: false,
        mark_was: mark::read(&there.git_dir),
    };
    for (kind, path) in differences(repo, &last.work, tree).await? {
        match kind {
            'A' => place.added.push(path),
            'D' => place.removed.push(path),
            _ => place.changed.push(path),
        }
    }
    // A file taken out of git on the other device and ignored since is no longer git's to delete.
    let ignored = ignored_with(repo, tree, &place.removed).await?;
    place.removed.retain(|path| !ignored.contains(path));
    // An ignored file of the owner's can be where a new one would go.
    let blocked = place.added.iter().any(|path| in_the_way(folder, path));
    Ok((!blocked).then_some(place))
}

/// Whether something on the disk is where a new file would go.
fn in_the_way(folder: &Path, path: &str) -> bool {
    let above = path.match_indices('/').any(|(end, _)| {
        folder
            .join(&path[..end])
            .symlink_metadata()
            .is_ok_and(|it| !it.is_dir())
    });
    above || on_disk(folder, path)
}

/// Git on Windows takes a file with a path this long for deleted unless the repository says
/// otherwise, and the next commit there would delete it.
async fn long_paths(repo: &Path, folder: &Path, tree: &str) -> anyhow::Result<Option<LongPaths>> {
    if !cfg!(windows) || !any_too_long(folder, &files_of(repo, tree).await?) {
        return Ok(None);
    }
    let set = git::output(repo, &["config", "--type=bool", "core.longpaths"]).await?;
    if trimmed(&set.stdout) == "true" {
        return Ok(None);
    }
    Ok(Some(LongPaths {
        was: own_long_paths(repo).await?,
    }))
}

pub(super) fn any_too_long(folder: &Path, files: &[String]) -> bool {
    let longest = files.iter().map(|path| path.encode_utf16().count()).max();
    let folder = folder.to_string_lossy().encode_utf16().count();
    longest.is_some_and(|longest| folder + 1 + longest >= LONG_PATH)
}

/// The setting in the repository itself, whatever the owner's other settings say.
pub(super) async fn own_long_paths(repo: &Path) -> anyhow::Result<Option<String>> {
    let set = git::output(repo, &["config", "--local", "core.longpaths"]).await?;
    Ok(set.status.success().then(|| trimmed(&set.stdout)))
}

/// Carries out the plan. Each step fails rather than writes over what it does not expect.
async fn land(plan: &WorkUndo, work: &Work) -> anyhow::Result<()> {
    let (repo, folder) = (plan.repo.as_path(), plan.folder.as_path());
    let notes = notes_of(repo, &work.work).await?;
    if plan.place.is_none() {
        add_worktree(plan).await?;
    }
    let bench = Bench::new(folder).await?;
    mark::write(&bench.git_dir, &plan.id, &plan.branch)?;
    if plan.long_paths.is_some() {
        git::run(repo, &["config", "core.longpaths", "true"]).await?;
    }
    match &plan.place {
        None => {
            git::run(repo, &["worktree", "unlock", text(folder)?]).await?;
            let args = ["read-tree", "-m", "-u", &plan.lands.work];
            bench.raw("files", &args, &[]).await?;
        }
        Some(place) => {
            if place.rewritten {
                let args = ["update-ref", &plan.kept_ref(), &place.was.head, ""];
                git::run(repo, &args).await?;
            }
            land_in(&bench, plan, place).await?;
        }
    }
    move_branch(plan).await?;
    if let Some(upstream) = &plan.follow {
        follow(repo, &plan.branch, upstream).await?;
    }
    if let Some(path) = bench.unlike(&plan.lands.work).await?.iter().min() {
        anyhow::bail!("{path} did not arrive as it was sent");
    }
    let index = bench.index_of(&plan.lands.staged, &notes).await?;
    replace_index(&bench.git_dir, &index)
}

async fn add_worktree(plan: &WorkUndo) -> anyhow::Result<()> {
    let path = worktrees::path_text(&plan.folder)?;
    // The lock is there from git's first step on, so even a worktree half made can be told from
    // one somebody else has made at this path. It starts without a branch, because git would make
    // that before anything carries the lock.
    let add = [
        "worktree",
        "add",
        "-q",
        "--no-checkout",
        "--lock",
        "--reason",
        &plan.id,
        "--detach",
        path,
        &plan.head,
    ];
    settled(&plan.repo, &add).await?;
    Ok(())
}

async fn land_in(bench: &Bench<'_>, plan: &WorkUndo, place: &Place) -> anyhow::Result<()> {
    let folder = plan.folder.as_path();
    let there = || place.changed.iter().chain(&place.removed);
    let stamps = Stamps::take(folder, there().chain(&place.added));
    let changed = bench
        .unlike(&tree_of(folder, &place.was.work).await?)
        .await?;
    let new = place.added.iter().find(|path| in_the_way(folder, path));
    if let Some(path) = there().find(|path| changed.contains(*path)).or(new) {
        anyhow::bail!("{path} was changed at the same moment");
    }
    let write = [&place.changed[..], &place.added].concat();
    swap(
        bench,
        folder,
        &stamps,
        &plan.lands.work,
        &write,
        &place.removed,
    )
    .await
}

async fn move_branch(plan: &WorkUndo) -> anyhow::Result<()> {
    let branch = format!("refs/heads/{}", plan.branch);
    if plan.branch_was.as_ref() != Some(&plan.head) {
        // Given the old value, or none, so a branch that moved meanwhile is left alone.
        let was = plan.branch_was.as_deref().unwrap_or_default();
        let args = ["update-ref", "-m", "feresa: move", &branch, &plan.head, was];
        git::run(&plan.repo, &args).await?;
    }
    if plan.place.as_ref().map(|place| &place.was.branch) != Some(&plan.branch) {
        let args = ["symbolic-ref", "-m", "feresa: move", "HEAD", &branch];
        git::run(&plan.folder, &args).await?;
    }
    Ok(())
}
