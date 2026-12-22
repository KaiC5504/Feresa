//! Putting packed work into a repository.

use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::arriving::{ignored_with, tree_here};
use super::index::IndexLock;
use super::lineage::{self, Lineage};
use super::mark::{self, Step};
use super::packing::{Bench, Notes, Trees, holding};
use super::refs::{self, Refs, git_dirs, move_back, move_ref, used_elsewhere, value_of};
use super::refusals::unfinished;
use super::settings::{self, Setting, Settings};
use super::swap::{Stamps, Swap, clean_up};
use super::undoing::{Undone, undo};
use super::upstream::{self, Fetched, ORIGIN, fetch};
use super::{
    FETCH, HEADS, LONG, MOVE_REFS, Work, commits, common_dir, differences, files_of, git_dir_of,
    is_object_id, on_disk, settled, text, there,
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
    /// What the landing made for itself and could not delete again, such as git's lock on the
    /// index, which `clear_locks` deletes later.
    pub left: Vec<String>,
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
    /// What the branch follows on `origin`, and its line.
    pub(super) settings: Vec<Setting>,
    pub(super) fetched: Option<Fetched>,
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
    /// The branch gets another name.
    pub(super) renamed: bool,
    /// The branch takes a history without its old commit, which a ref then keeps.
    pub(super) rewritten: bool,
    /// The mark of an earlier landing in the same place.
    pub(super) mark_was: Option<String>,
}

impl Place {
    pub(super) fn touched(&self) -> impl Iterator<Item = &String> {
        let there = self.changed.iter().chain(&self.removed);
        there.chain(&self.added)
    }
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
    git::with_limit(LONG, install_it(bundle, work, to, record)).await
}

async fn install_it(
    bundle: &Path,
    work: &Work,
    to: Landing,
    record: impl FnOnce(&WorkUndo) -> anyhow::Result<()>,
) -> anyhow::Result<Landed> {
    let (sent, notes) = receive(&to.repo, bundle, work).await?;
    let mut way_back = plan(work, &sent, &notes, to).await?;
    record(&way_back)?;
    let left = match land(&way_back, &notes).await {
        Ok(left) => left,
        Err(err) => {
            return Err(match undo(&way_back).await {
                Ok(undone) if undone == Undone::default() => err,
                Ok(Undone { mut left, kept }) => {
                    left.extend(kept.iter().map(|kept| format!("what {kept} holds")));
                    err.context(format!(
                        "the landing was undone, except for {}",
                        left.join(", ")
                    ))
                }
                Err(left) => err.context(format!("the landing could not be undone ({left:#})")),
            });
        }
    };
    way_back.landed = true;
    Ok(Landed {
        folder: way_back.folder.clone(),
        branch: way_back.branch.clone(),
        made_branch: way_back.branch_was.is_none(),
        undo: way_back,
        left,
    })
}

/// Brings the bundle's objects in, without a ref or anything else the owner would see, and
/// answers what they hold.
async fn receive(repo: &Path, bundle: &Path, work: &Work) -> anyhow::Result<(Trees, Notes)> {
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
    let [staged, all] = commits(repo, [&work.staged, &work.work]).await?;
    let (staged, all) = (there(staged)?, there(all)?);
    for (child, parent) in [(&all, &work.staged), (&staged, &work.head)] {
        anyhow::ensure!(
            child.parent()? == *parent,
            "the bundle's commits do not fit together"
        );
    }
    let sent = Trees {
        staged: staged.tree()?,
        work: all.tree()?,
    };
    Ok((sent, Notes::of(&all)?))
}

/// Decides where the work goes, changing nothing.
async fn plan(work: &Work, sent: &Trees, notes: &Notes, to: Landing) -> anyhow::Result<WorkUndo> {
    let repo = to.repo;
    let files = files_of(&repo, &sent.work).await?;
    let lands = Trees {
        staged: sent.staged.clone(),
        work: tree_here(&repo, sent, &files, notes).await?,
    };
    let lineage = Lineage {
        line: work.line.clone(),
        name: notes.name.clone(),
    };
    anyhow::ensure!(
        Uuid::parse_str(&lineage.line).is_ok(),
        "{:?} is not a branch's line",
        lineage.line
    );
    let mut upstream = notes.upstream.clone();
    let (name, place) = match to.place {
        LandingPlace::New { branch } => (branch, None),
        LandingPlace::Back { folder, last } => {
            let place = reusable(&repo, &folder, &last, &lands.work)
                .await
                .with_context(|| format!("looking at {}", folder.display()))?;
            // The project folder's branch, such as `main`, is not for a worktree to take, nor
            // to be called otherwise.
            let in_project = worktrees::path_key(&folder) == worktrees::path_key(&repo);
            let its_own = work.line == last.line;
            if in_project && its_own && place.is_some() {
                // It lands under a made-up name elsewhere, which is not for `main` to follow.
                upstream = None;
            }
            let last_work = match !in_project && its_own {
                true => commits(&repo, [&last.work]).await?,
                false => [None],
            };
            let renamed = match &last_work {
                [Some(last)] => Notes::of(last)?.name != notes.name,
                [None] => false,
            };
            let name = if renamed {
                notes.name.clone()
            } else if its_own && (place.is_some() || !in_project) {
                last.branch
            } else {
                work.branch.clone()
            };
            let place = place.map(|mut place| {
                place.renamed = renamed;
                (folder, place, its_own)
            });
            (name, place)
        }
    };
    for name in [&name, &notes.name] {
        let valid = git::is_ref_name(name) && name != "HEAD";
        anyhow::ensure!(valid, "{name:?} is not a branch name");
    }
    let refs = Refs::read(&repo, &[HEADS, ORIGIN]).await?;
    let settings_now = Settings::read(&repo).await?;
    let branches = refs.below(HEADS);
    let root = worktrees::worktrees_root(&repo)?;
    let (branch, branch_was, folder, place) = match place {
        Some((folder, mut place, true)) => {
            let head = place.was.head.clone();
            place.rewritten = !worktrees::is_ancestor(&repo, &head, &work.head).await?;
            let name = if place.renamed {
                worktrees::free_name(&branches, &name, Some(&place.was.branch))
            } else {
                name
            };
            (name, Some(head), folder, Some(place))
        }
        place => {
            let was = own_branch(&repo, &refs, &settings_now, &name, work, &lineage).await?;
            match (place, &was) {
                (Some((folder, place, _)), Some(_)) => (name, was, folder, Some(place)),
                (Some((folder, place, _)), None) => {
                    let name = worktrees::free_name(&branches, &name, None);
                    (name, None, folder, Some(place))
                }
                (None, Some(_)) => {
                    let folder = worktrees::free_folder(&root, &name);
                    (name, was, folder, None)
                }
                (None, None) => {
                    let (name, folder) = worktrees::free_among(&branches, &root, &name);
                    (name, None, folder, None)
                }
            }
        }
    };
    // What the branch is called until the landing renames it.
    let now = match &place {
        Some(place) if place.renamed => &place.was.branch,
        _ => &branch,
    };
    let (mut settings, fetched) =
        upstream::plan(&repo, &refs, &settings_now, now, upstream).await?;
    settings.extend(lineage::plan(&settings_now, now, &branch, &lineage)?);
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
        settings,
        fetched,
        long_paths: long_paths(&repo, &folder, &files).await?,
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
async fn own_branch(
    repo: &Path,
    refs: &Refs,
    settings: &Settings,
    name: &str,
    work: &Work,
    lineage: &Lineage,
) -> anyhow::Result<Option<String>> {
    let Some(was) = refs.value_of(&format!("{HEADS}{name}")) else {
        return Ok(None);
    };
    let branches = refs.below(HEADS);
    let same = |branch: &&String| branch.to_lowercase() == name.to_lowercase();
    // Another name is one made up for a session that worked in the project folder, and such a
    // session gets a branch of its own. Windows takes `Fix` and `fix` for one branch.
    let its_own =
        name == lineage.name || lineage::line_of(settings, name)?.as_ref() == Some(&lineage.line);
    if !its_own
        || branches.iter().filter(same).count() > 1
        || worktrees::checked_out(repo, name).await?
        || held_by_a_rebase(repo)?
    {
        return Ok(None);
    }
    let forward = *was == work.head || worktrees::is_ancestor(repo, was, &work.head).await?;
    Ok(forward.then(|| was.clone()))
}

/// A rebase or bisect in any worktree detaches HEAD, so its branch does not count as checked out
/// although it is in use.
fn held_by_a_rebase(repo: &Path) -> anyhow::Result<bool> {
    Ok(git_dirs(repo)?.iter().any(|dir| {
        ["rebase-merge", "rebase-apply", "BISECT_LOG"]
            .iter()
            .any(|file| dir.join(file).try_exists().unwrap_or(true))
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
        || cut_from_its_repository(folder)
        || worktrees::path_key(&common_dir(folder)?) != worktrees::path_key(&common_dir(repo)?)
    {
        return Ok(None);
    }
    let Some((there, was)) = holding(folder, last).await? else {
        return Ok(None);
    };
    let branch = format!("{HEADS}{}", last.branch);
    let unlike = there.unlike(&was.work).await?;
    // A file kept out of the folder on purpose has nothing on the disk to change.
    if !unlike.is_empty() || used_elsewhere(repo, &branch, Some(&there.git_dir)).await? {
        return Ok(None);
    }
    let mut place = Place {
        was: last.clone(),
        added: Vec::new(),
        changed: Vec::new(),
        removed: Vec::new(),
        renamed: false,
        rewritten: false,
        mark_was: mark::read(&there.git_dir)?,
    };
    for (kind, path) in differences(repo, &was.work, tree).await? {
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

/// Whether git's own folder for the worktree is gone, as after `git worktree prune`.
fn cut_from_its_repository(folder: &Path) -> bool {
    std::fs::read_to_string(folder.join(".git")).is_ok_and(|link| {
        link.trim()
            .strip_prefix("gitdir: ")
            .is_some_and(|git_dir| !folder.join(git_dir).exists())
    })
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
async fn long_paths(
    repo: &Path,
    folder: &Path,
    files: &[String],
) -> anyhow::Result<Option<LongPaths>> {
    if !cfg!(windows) || !any_too_long(folder, files) {
        return Ok(None);
    }
    let set = settings::get(repo, &["--type=bool", "core.longpaths"]).await?;
    if set.as_deref() == Some("true") {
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
    settings::get(repo, &["--local", "core.longpaths"]).await
}

/// Carries out the plan, and names what it could not clear away behind it.
async fn land(plan: &WorkUndo, notes: &Notes) -> anyhow::Result<Vec<String>> {
    if plan.place.is_none() {
        add_worktree(plan).await?;
    }
    let bench = Bench::new(&plan.folder, git_dir_of(&plan.folder)?, &plan.head)?;
    let lock = IndexLock::take(&bench.git_dir, &plan.id).await?;
    let landed = land_locked(plan, notes, &bench, &lock).await;
    let mut left = lock.release().await;
    landed?;
    left.extend(clean_up(&bench.git_dir, &plan.folder, &plan.id).await);
    if !left.is_empty() {
        tracing::warn!("a landing left {}", left.join(", "));
    }
    Ok(left)
}

/// Each step fails rather than writes over what it does not expect.
async fn land_locked(
    plan: &WorkUndo,
    notes: &Notes,
    bench: &Bench<'_>,
    lock: &IndexLock,
) -> anyhow::Result<()> {
    let (repo, folder) = (plan.repo.as_path(), plan.folder.as_path());
    let mut stamps = None;
    if let Some(place) = &plan.place {
        // Before the mark, so that undo has nothing to say about a place never touched.
        stamps = Some(Stamps::take(folder, place.touched()));
        still_as_planned(bench, repo, place).await?;
    }
    mark::write(&bench.git_dir, &plan.id)?;
    if let Some(setting) = &plan.long_paths {
        anyhow::ensure!(
            own_long_paths(repo).await? == setting.was,
            "the setting core.longpaths was changed at the same moment"
        );
        mark::step(&bench.git_dir, &plan.id, Step::LongPaths)?;
        git::run(repo, &["config", "--local", "core.longpaths", "true"]).await?;
    }
    if let (Some(place), Some(stamps)) = (&plan.place, &stamps) {
        // Until everything is in place, what is put aside must not hang on the session's own
        // ref, which its next packing moves on.
        move_ref(repo, &plan.kept_ref(), &place.was.work, None, &plan.id).await?;
        let write = [&place.changed[..], &place.added].concat();
        let swap = Swap {
            folder,
            id: &plan.id,
            stamps,
            tree: &plan.lands.work,
            write: &write,
            delete: &place.removed,
        };
        let unmoved = async || on_its_branch(repo, place, &bench.git_dir).await;
        swap.run(bench, unmoved).await?;
    } else {
        mark::unlock(&bench.git_dir).await?;
        bench.write_all(&plan.lands.work).await?;
    }
    move_branch(plan, &bench.git_dir).await?;
    if let Some(fetched) = &plan.fetched {
        fetch(repo, fetched, &plan.id).await?;
    }
    mark::step(&bench.git_dir, &plan.id, Step::Settings)?;
    settings::apply(repo, &plan.branch, &plan.settings).await?;
    if let Some(path) = bench.unlike(&plan.lands.work).await?.iter().min() {
        anyhow::bail!("{path} did not arrive as it was sent");
    }
    let index = bench.index_of(&plan.lands.staged, notes).await?;
    mark::step(&bench.git_dir, &plan.id, Step::Index)?;
    lock.replace_index(&index).await?;
    mark::step(&bench.git_dir, &plan.id, Step::Landed)?;
    match &plan.place {
        Some(place) if place.rewritten => {
            let was = Some(place.was.work.as_str());
            move_ref(repo, &plan.kept_ref(), &place.was.head, was, &plan.id).await
        }
        Some(place) => move_back(repo, &plan.kept_ref(), None, &place.was.work).await,
        None => Ok(()),
    }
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

async fn still_as_planned(bench: &Bench<'_>, repo: &Path, place: &Place) -> anyhow::Result<()> {
    let folder = bench.folder;
    on_its_branch(repo, place, &bench.git_dir).await?;
    let [staged, all] = commits(folder, [&place.was.staged, &place.was.work]).await?;
    anyhow::ensure!(
        bench.staged().await? == there(staged)?.tree()?,
        "something was staged at the same moment"
    );
    let changed = bench.unlike(&there(all)?.tree()?).await?;
    let mut touched = place.changed.iter().chain(&place.removed);
    let new = place.added.iter().find(|path| in_the_way(folder, path));
    if let Some(path) = touched.find(|path| changed.contains(*path)).or(new) {
        anyhow::bail!("{path} was changed at the same moment");
    }
    Ok(())
}

/// Fails unless the place is on the branch it was packed on, at the same commit.
async fn on_its_branch(repo: &Path, place: &Place, git_dir: &Path) -> anyhow::Result<()> {
    let branch = format!("{HEADS}{}", place.was.branch);
    let unmoved = unfinished(git_dir).is_none()
        && refs::head_of(git_dir).await.as_ref() == Some(&branch)
        && value_of(repo, &branch).await?.as_ref() == Some(&place.was.head);
    anyhow::ensure!(
        unmoved,
        "the branch {} was changed at the same moment",
        place.was.branch
    );
    Ok(())
}

async fn move_branch(plan: &WorkUndo, git_dir: &Path) -> anyhow::Result<()> {
    let (repo, branch) = (plan.repo.as_path(), plan.reference());
    if let Some(place) = &plan.place {
        on_its_branch(repo, place, git_dir).await?;
    }
    let old = plan.place.as_ref().map(|place| &place.was.branch);
    if old.is_some_and(|old| *old != plan.branch) {
        mark::step(git_dir, &plan.id, Step::Head)?;
    }
    if let Some(place) = plan.place.as_ref().filter(|place| place.renamed) {
        refs::rename(repo, &place.was.branch, &plan.branch).await?;
    }
    // Moved under a worktree that is on it, the branch would make its files look changed.
    anyhow::ensure!(
        !used_elsewhere(repo, &branch, Some(git_dir)).await?,
        "the branch {} is in use in another folder",
        plan.branch
    );
    let was = plan.branch_was.as_deref();
    if was != Some(&plan.head) {
        move_ref(repo, &branch, &plan.head, was, &plan.id).await?;
    } else {
        anyhow::ensure!(
            value_of(repo, &branch).await?.as_deref() == was,
            "the branch {} was changed at the same moment",
            plan.branch
        );
    }
    if refs::head_of(git_dir).await.as_ref() != Some(&branch) {
        if let Some(place) = &plan.place {
            on_its_branch(repo, place, git_dir).await?;
        }
        let args = ["symbolic-ref", "-m", "feresa: move", "HEAD", &branch];
        git::run(&plan.folder, &args).await?;
    }
    Ok(())
}
