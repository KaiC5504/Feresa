//! Putting packed work into a repository, and taking it out again.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::packing::{Bench, Bytes, Notes, Trees, commit, notes_of, saved_as};
use super::refusals::refuse_reason;
use super::upstream::{self, Follow, follow, unfollow};
use super::{
    FETCH, LITERALLY, MOVE_REFS, REFRESH, Work, is_object_id, line, nul_list, on_disk, output,
    paths, refreshed, run, settled, text, trimmed,
};
use crate::git;
use crate::worktrees;

const KEPT_REFS: &str = "refs/feresa/kept/";
/// Says, in git's own folder for a worktree, which landing made it.
const MARK: &str = "feresa-landing";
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

/// How to put a repository back as it was before a landing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkUndo {
    id: String,
    repo: PathBuf,
    folder: PathBuf,
    branch: String,
    /// Where the landing puts the branch.
    head: String,
    /// The commit whose files land.
    work: String,
    /// Where the branch was; `None` when the landing makes it.
    branch_was: Option<String>,
    /// What the branch gets to follow on `origin`.
    follow: Option<Follow>,
    /// What an old place held; `None` for a new worktree.
    place: Option<Place>,
    /// The repository gets `core.longpaths`.
    long_paths: bool,
    /// What the folder held once landed; `None` until then.
    landed: Option<Trees>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Place {
    was: Work,
    /// The paths that differ between what the place holds and what lands in it.
    added: Vec<String>,
    changed: Vec<String>,
    removed: Vec<String>,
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
    match land(&way_back, work).await {
        Ok(trees) => way_back.landed = Some(trees),
        Err(err) => {
            return Err(match undo(&way_back).await {
                Ok(()) => err,
                Err(left) => err.context(format!("the landing could not be undone ({left:#})")),
            });
        }
    }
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
    let upstream = notes_of(&repo, &work.work).await?.upstream;
    let branch = match to.place {
        LandingPlace::New { branch } => branch,
        LandingPlace::Back { folder, last } => {
            let place = match reusable(&repo, &folder, &last, work).await {
                Ok(place) => place,
                Err(err) => {
                    tracing::warn!("not moving back into {}: {err:#}", folder.display());
                    None
                }
            };
            if let Some(place) = place {
                return Ok(WorkUndo {
                    id: Uuid::now_v7().to_string(),
                    long_paths: needs_long_paths(&repo, &folder, work).await?,
                    follow: upstream::plan(&repo, &last.branch, upstream).await?,
                    repo,
                    folder,
                    branch: last.branch,
                    head: work.head.clone(),
                    work: work.work.clone(),
                    branch_was: Some(last.head),
                    place: Some(place),
                    landed: None,
                });
            }
            // The session's own branch here, unless that is the project folder's, such as `main`.
            if worktrees::path_key(&folder) == worktrees::path_key(&repo) {
                work.branch.clone()
            } else {
                last.branch
            }
        }
    };
    let valid = git::output(&repo, &["check-ref-format", "--branch", &branch]).await?;
    anyhow::ensure!(valid.status.success(), "{branch:?} is not a branch name");
    let root = worktrees::worktrees_root(&repo)?;
    let branch_was = own_branch(&repo, &branch, work).await?;
    let (branch, folder) = match branch_was {
        Some(_) => {
            let folder = worktrees::free_folder(&root, &branch);
            (branch, folder)
        }
        None => worktrees::free_branch(&repo, &root, &branch).await?,
    };
    Ok(WorkUndo {
        id: Uuid::now_v7().to_string(),
        long_paths: needs_long_paths(&repo, &folder, work).await?,
        follow: upstream::plan(&repo, &branch, upstream).await?,
        repo,
        folder,
        branch,
        head: work.head.clone(),
        work: work.work.clone(),
        branch_was,
        place: None,
        landed: None,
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

async fn common_dir(folder: &Path) -> anyhow::Result<PathBuf> {
    let args = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
    Ok(line(folder, &args).await?.into())
}

/// The old place, if `work` can land in it without touching anything the owner did there since.
async fn reusable(
    repo: &Path,
    folder: &Path,
    last: &Work,
    work: &Work,
) -> anyhow::Result<Option<Place>> {
    if !git::is_repo(folder)
        || worktrees::path_key(&common_dir(folder).await?)
            != worktrees::path_key(&common_dir(repo).await?)
        || !saved_as(folder, last).await?
    {
        return Ok(None);
    }
    let mut place = Place {
        was: last.clone(),
        added: Vec::new(),
        changed: Vec::new(),
        removed: Vec::new(),
    };
    for (kind, path) in differences(repo, &last.work, &work.work).await? {
        match kind {
            'A' => place.added.push(path),
            'D' => place.removed.push(path),
            _ => place.changed.push(path),
        }
    }
    // Git writes over an ignored file without a word.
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

async fn differences(repo: &Path, from: &str, to: &str) -> anyhow::Result<Vec<(char, String)>> {
    let args = [
        "diff-tree",
        "-r",
        "-z",
        "--no-renames",
        "--name-status",
        from,
        to,
    ];
    let said = paths(&settled(repo, &args).await?);
    Ok(said
        .as_chunks()
        .0
        .iter()
        .map(|[kind, path]| (kind.chars().next().unwrap_or('M'), path.clone()))
        .collect())
}

/// Git on Windows takes a file with a path this long for deleted unless the repository says
/// otherwise, and the next commit there would delete it.
async fn needs_long_paths(repo: &Path, folder: &Path, work: &Work) -> anyhow::Result<bool> {
    if !cfg!(windows) {
        return Ok(false);
    }
    let args = ["ls-tree", "-r", "--name-only", "-z", &work.work];
    let longest = paths(&settled(repo, &args).await?)
        .iter()
        .map(|path| path.encode_utf16().count())
        .max()
        .unwrap_or(0);
    let folder = folder.to_string_lossy().encode_utf16().count();
    if folder + 1 + longest < LONG_PATH {
        return Ok(false);
    }
    let set = git::output(repo, &["config", "--type=bool", "core.longpaths"]).await?;
    Ok(trimmed(&set.stdout) != "true")
}

/// Carries out the plan. Each step fails rather than writes over what it does not expect.
async fn land(plan: &WorkUndo, work: &Work) -> anyhow::Result<Trees> {
    let (repo, folder) = (plan.repo.as_path(), plan.folder.as_path());
    let notes = notes_of(repo, &work.work).await?;
    if plan.long_paths {
        git::run(repo, &["config", "core.longpaths", "true"]).await?;
    }
    if plan.place.is_none() {
        let path = worktrees::path_text(folder)?;
        // The lock is there from git's first step on, so even a worktree half made can be told
        // from one somebody else has made at this path.
        let add = [
            "worktree",
            "add",
            "-q",
            "--no-checkout",
            "--lock",
            "--reason",
            &plan.id,
        ];
        let on = match plan.branch_was {
            Some(_) => vec![path, &plan.branch],
            None => vec!["--no-track", "-b", &plan.branch, path, &plan.head],
        };
        settled(repo, &[&add[..], &on].concat()).await?;
        let git_dir = line(folder, &["rev-parse", "--absolute-git-dir"]).await?;
        std::fs::write(Path::new(&git_dir).join(MARK), &plan.id)?;
        git::run(repo, &["worktree", "unlock", path]).await?;
    }
    let bench = Bench::new(folder).await?;
    match &plan.place {
        None => {
            bench
                .raw("files", &["read-tree", "-m", "-u", &work.work], &[])
                .await?;
        }
        Some(place) => {
            let was = &place.was.work;
            bench.raw("files", &["read-tree", was], &[]).await?;
            bench.refresh("files", Bytes::AsTheyAre).await?;
            bench
                .raw("files", &["read-tree", "-m", "-u", was, &work.work], &[])
                .await?;
            if let Some(path) = place.removed.iter().find(|path| on_disk(folder, path)) {
                anyhow::bail!("{path} could not be deleted; a program may have it open");
            }
        }
    }
    if let Some(was) = &plan.branch_was
        && *was != plan.head
    {
        let branch = format!("refs/heads/{}", plan.branch);
        // Given the old value, so a branch that moved meanwhile is left alone.
        let args = ["update-ref", "-m", "feresa: move", &branch, &plan.head, was];
        git::run(repo, &args).await?;
    }
    if let Some(upstream) = &plan.follow {
        follow(repo, &plan.branch, upstream).await?;
    }
    if let Some(path) = bench.unlike(&work.work).await?.first() {
        anyhow::bail!("{path} did not arrive as it was sent");
    }
    settle(&bench, &work.staged, &notes).await?;
    if let Some(place) = &plan.place {
        keep_newly_ignored(&bench, place).await?;
    }
    bench.trees().await
}

/// Makes the folder's own index what was staged, and `git status` say what it said on the
/// packing side.
async fn settle(bench: &Bench<'_>, staged: &str, notes: &Notes) -> anyhow::Result<()> {
    let folder = bench.folder;
    settled(folder, &["read-tree", staged]).await?;
    // Unchanged there but a change by the rules here, as when line ends are set differently.
    let there: HashSet<_> = notes.changed.iter().collect();
    let mut only_here = changed_files(folder).await?;
    only_here.retain(|path| !there.contains(path));
    let marks: [(&[&str], &[String]); 4] = [
        (&["checkout-index", "-f", "-u", "-z", "--stdin"], &only_here),
        (
            &[
                LITERALLY,
                "add",
                "-N",
                "-f",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ],
            &notes.intent_to_add,
        ),
        (
            &["update-index", "--assume-unchanged", "-z", "--stdin"],
            &notes.assume_unchanged,
        ),
        (
            &["update-index", "--skip-worktree", "-z", "--stdin"],
            &notes.skip_worktree,
        ),
    ];
    for (args, files) in marks {
        if !files.is_empty() {
            run(folder, args, &nul_list(files), &[]).await?;
        }
    }
    Ok(())
}

/// A file taken out of git on the other device and ignored since is no longer git's to delete
/// here.
async fn keep_newly_ignored(bench: &Bench<'_>, place: &Place) -> anyhow::Result<()> {
    if place.removed.is_empty() {
        return Ok(());
    }
    let list = nul_list(&place.removed);
    let args = ["check-ignore", "-z", "--stdin"];
    let said = output(bench.folder, &args, &list, &[]).await?;
    // Exits 1 when none of them is ignored.
    if said.status.code() != Some(1) {
        git::succeeded(bench.folder, &args, said.status, &said.stderr)?;
        bench
            .write_out(&place.was.work, &paths(&said.stdout), false)
            .await?;
    }
    Ok(())
}

/// Puts the repository back as it was before the landing. What the owner did there since stays:
/// a folder or a branch that is no longer as it landed is left alone. Safe to do again.
pub async fn undo(undo: &WorkUndo) -> anyhow::Result<()> {
    let done = match &undo.place {
        None => undo_worktree(undo).await?,
        Some(place) => undo_place(undo, place).await?,
    };
    if !done {
        tracing::warn!(
            "{} was changed since the session landed there, so it stays",
            undo.folder.display()
        );
        return Ok(());
    }
    if undo.long_paths {
        let args = ["config", "--unset", "core.longpaths"];
        let unset = git::output(&undo.repo, &args).await?;
        // Exits 5 when it was not set.
        if unset.status.code() != Some(5) {
            git::succeeded(&undo.repo, &args, unset.status, &unset.stderr)?;
        }
    }
    Ok(())
}

/// `false` when the owner has worked in the new worktree since.
async fn undo_worktree(undo: &WorkUndo) -> anyhow::Result<bool> {
    let (repo, folder) = (undo.repo.as_path(), undo.folder.as_path());
    if worktrees::listed(repo, folder).await? {
        if !made_by(repo, &undo.id).await? {
            return Ok(false);
        }
        if let Some(landed) = &undo.landed
            && folder.exists()
            && (refuse_reason(folder).await?.is_some()
                || Bench::new(folder).await?.trees().await? != *landed)
        {
            return Ok(false);
        }
        // Fails when there is no lock, which only a landing cut off early leaves.
        let path = worktrees::path_text(folder)?;
        git::output(repo, &["worktree", "unlock", path]).await?;
        worktrees::remove_worktree(repo, folder, true).await?;
    } else if folder.exists() {
        worktrees::delete_leftover(folder).await?;
    }
    for parent in folder.ancestors().skip(1).take(2) {
        // Only ever an empty folder, which the landing may have made.
        let _ = std::fs::remove_dir(parent);
    }
    if !worktrees::checked_out(repo, &undo.branch).await? {
        put_branch_back(undo).await?;
    }
    Ok(true)
}

/// Whether the landing with this id made one of the repository's worktrees.
async fn made_by(repo: &Path, id: &str) -> anyhow::Result<bool> {
    let Ok(linked) = std::fs::read_dir(common_dir(repo).await?.join("worktrees")) else {
        return Ok(false);
    };
    Ok(linked.flatten().any(|entry| {
        [MARK, "locked"].iter().any(|file| {
            std::fs::read_to_string(entry.path().join(file)).is_ok_and(|text| text.trim() == id)
        })
    }))
}

/// With what it follows, and only from where the landing put it: a branch the owner has moved
/// stays.
async fn put_branch_back(undo: &WorkUndo) -> anyhow::Result<()> {
    let branch = format!("refs/heads/{}", undo.branch);
    if !worktrees::commit_exists(&undo.repo, &branch).await?
        || worktrees::rev(&undo.repo, &branch).await? != undo.head
    {
        return Ok(());
    }
    // Before the branch, which tells an undo cut off here that this is still to do.
    if let Some(upstream) = &undo.follow {
        unfollow(&undo.repo, &undo.branch, upstream).await?;
    }
    let args = match &undo.branch_was {
        Some(was) if *was == undo.head => return Ok(()),
        Some(was) => vec![
            "update-ref",
            "-m",
            "feresa: move undone",
            &branch,
            was,
            &undo.head,
        ],
        None => vec!["update-ref", "-d", &branch, &undo.head],
    };
    git::run(&undo.repo, &args).await?;
    Ok(())
}

/// `false` when the owner has worked in the old place since.
async fn undo_place(undo: &WorkUndo, place: &Place) -> anyhow::Result<bool> {
    let folder = undo.folder.as_path();
    let was = &place.was;
    // A landing cut off half-way can look refusable by itself, with files whose commit is not
    // there yet.
    if !git::is_repo(folder) || (undo.landed.is_some() && refuse_reason(folder).await?.is_some()) {
        return Ok(false);
    }
    let head = worktrees::rev(folder, "HEAD").await?;
    if git::branch(folder).await.as_ref() != Some(&undo.branch)
        || (head != undo.head && head != was.head)
    {
        return Ok(false);
    }
    let bench = Bench::new(folder).await?;
    let now = bench.trees().await?;
    let was_staged = worktrees::rev(folder, &format!("{}^{{tree}}", was.staged)).await?;
    let to_old = differences(folder, &now.work, &was.work).await?;
    let to_restore: Vec<String> = match &undo.landed {
        Some(landed) => {
            if !ours(folder, &now, landed, &was_staged, &to_old).await? {
                return Ok(false);
            }
            to_old
                .iter()
                .filter(|(kind, _)| *kind != 'D')
                .map(|(_, path)| path.clone())
                .collect()
        }
        // Cut off half-way: files are old, new or half written, and only the ones the landing
        // was to touch are its own.
        None => {
            let to_new: HashSet<_> = differences(folder, &now.work, &undo.work)
                .await?
                .into_iter()
                .map(|(_, path)| path)
                .collect();
            // The index is the last thing to land, after the branch has moved.
            let new_staged = worktrees::rev(folder, &format!("{}^^{{tree}}", undo.work)).await?;
            let index_landed = now.staged == new_staged && new_staged != was_staged;
            if head == was.head && !index_landed && untouched(folder, place, &to_new) {
                put_branch_back(undo).await?;
                return Ok(true);
            }
            if to_old.iter().any(|(_, path)| to_new.contains(path)) {
                let kept =
                    commit(folder, &now.work, &[&head], "Before a landing was undone").await?;
                let reference = format!("{KEPT_REFS}{}", Uuid::now_v7());
                git::run(folder, &["update-ref", &reference, &kept]).await?;
            }
            let own: HashSet<_> = place.changed.iter().chain(&place.removed).collect();
            to_old
                .iter()
                .filter(|(kind, path)| *kind != 'D' && own.contains(path))
                .map(|(_, path)| path.clone())
                .collect()
        }
    };
    for path in &place.added {
        remove_file(folder, path)?;
    }
    // A file git no longer counts, being ignored, can still be there: that one is the owner's.
    let missing: HashSet<_> = to_old
        .iter()
        .filter(|(kind, _)| *kind == 'A')
        .map(|(_, path)| path)
        .collect();
    let (missing, changed): (Vec<_>, Vec<_>) = to_restore
        .into_iter()
        .partition(|path| missing.contains(path));
    bench.write_out(&was.work, &changed, true).await?;
    bench.write_out(&was.work, &missing, false).await?;
    put_branch_back(undo).await?;
    let notes = notes_of(folder, &was.work).await?;
    settle(&bench, &was.staged, &notes).await?;
    Ok(true)
}

/// Whether everything in the place is as it landed, or already as it was before, which is how
/// an undo that failed half-way leaves it.
async fn ours(
    folder: &Path,
    now: &Trees,
    landed: &Trees,
    was_staged: &str,
    to_old: &[(char, String)],
) -> anyhow::Result<bool> {
    if now == landed {
        return Ok(true);
    }
    if now.staged != landed.staged && now.staged != was_staged {
        return Ok(false);
    }
    let not_old: HashSet<_> = to_old.iter().map(|(_, path)| path).collect();
    // Git clears away what a landing long ago held, and then nothing says the changes are its own.
    let Ok(since) = differences(folder, &now.work, &landed.work).await else {
        return Ok(false);
    };
    Ok(!since.iter().any(|(_, path)| not_old.contains(path)))
}

/// Whether a landing stopped before it wrote any file: git checks them all first, and refuses
/// when the owner has just changed or made one. Nothing there has the new content then.
fn untouched(folder: &Path, place: &Place, to_new: &HashSet<String>) -> bool {
    let mut written = place.added.iter().chain(&place.changed);
    written.all(|path| to_new.contains(path))
        && place.removed.iter().all(|path| on_disk(folder, path))
}

/// Deletes a file and the folders that leaves empty.
fn remove_file(folder: &Path, path: &str) -> anyhow::Result<()> {
    match std::fs::remove_file(folder.join(path)) {
        Err(err) if err.kind() != ErrorKind::NotFound => {
            return Err(err).with_context(|| format!("deleting {path}"));
        }
        _ => {}
    }
    for (end, _) in path.rmatch_indices('/') {
        if std::fs::remove_dir(folder.join(&path[..end])).is_err() {
            break;
        }
    }
    Ok(())
}

/// The files that differ from the folder's own index, by the owner's rules.
async fn changed_files(folder: &Path) -> anyhow::Result<Vec<String>> {
    let said = output(folder, REFRESH, &[], &[]).await?;
    refreshed(folder, &said)?;
    let args = ["diff-files", "--name-only", "-z"];
    Ok(paths(&settled(folder, &args).await?))
}
