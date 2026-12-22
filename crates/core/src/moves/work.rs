//! Carrying a session's work in progress in a git bundle. Two commits kept away from the owner's
//! branches hold it: what is staged, and on top of that every file git does not ignore, byte for
//! byte.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;

use anyhow::Context;
use feresa_protocol::SessionId;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::is_signing_key;
use crate::git::{self, Extra};
use crate::worktrees;

/// Hashing, bundling or writing out a large project takes minutes.
const LONG: Duration = Duration::from_secs(20 * 60);
const MOVE_REFS: &str = "refs/feresa/move/";
const KEPT_REFS: &str = "refs/feresa/kept/";
/// Says, in git's own folder for a worktree, which landing made it.
const MARK: &str = "feresa-landing";
/// The shortest path Windows programs refuse without long paths turned on.
const LONG_PATH: usize = 260;
/// Over the owner's settings that would leave a file out or start a watcher that holds the
/// folder.
const SETTLED: &[&str] = &[
    "-c",
    "core.longpaths=true",
    "-c",
    "core.fsmonitor=false",
    "-c",
    "core.sparseCheckout=false",
    "-c",
    "core.splitIndex=false",
    "-c",
    "add.ignoreErrors=false",
];

/// A session's work as commits of its repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Work {
    pub branch: String,
    /// The branch's own newest commit.
    pub head: String,
    /// On top of `head`: what is staged.
    pub staged: String,
    /// On top of `staged`: every file as it is on the disk, ignored ones aside.
    pub work: String,
    /// `origin`'s default branch, such as `origin/main`.
    pub base: Option<String>,
}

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Trees {
    staged: String,
    work: String,
}

/// What two trees cannot say about a folder, kept in the message of the `work` commit.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Notes {
    /// Makes each packing its own commit, so a second one within a second is never an empty
    /// bundle.
    id: String,
    /// Files that differ from what is staged by the packing side's own line-end rules.
    changed: Vec<String>,
    intent_to_add: Vec<String>,
    assume_unchanged: Vec<String>,
    skip_worktree: Vec<String>,
}

/// Why this folder's work cannot be moved, as a sentence for the owner.
pub async fn refuse_reason(folder: &Path) -> anyhow::Result<Option<String>> {
    if !git::is_repo(folder) {
        return Ok(Some(
            "This session's folder is not a git repository, so it cannot be moved.".into(),
        ));
    }
    let git_dir = PathBuf::from(line(folder, &["rev-parse", "--absolute-git-dir"]).await?);
    if let Some(what) = unfinished(&git_dir) {
        return Ok(Some(format!(
            "A {what} is not finished in this folder. Finish it or abort it, then move."
        )));
    }
    if !worktrees::commit_exists(folder, "HEAD").await? {
        return Ok(Some(
            "This project has no commits yet. Make the first one, then move.".into(),
        ));
    }
    match git::head(folder).await {
        git::Head::Branch(_) => {}
        git::Head::Detached => {
            return Ok(Some(
                "This folder is not on a branch (git calls it a detached HEAD). Switch to a branch, then move."
                    .into(),
            ));
        }
        git::Head::Unknown => anyhow::bail!("git cannot say what {} is on", folder.display()),
    }
    if is_shallow(folder).await? {
        return Ok(Some(
            "This project is a shallow clone, without its whole history. Run `git fetch --unshallow`, then move."
                .into(),
        ));
    }
    if is_partial(folder).await? {
        return Ok(Some(
            "This project is a partial clone, without all of its files' history, so it cannot be moved."
                .into(),
        ));
    }
    let listed = settled(folder, &["ls-files", "-v", "-s", "-z"]).await?;
    let tracked = entries(&listed);
    if let Some(entry) = tracked.iter().find(|entry| entry.stage != "0") {
        return Ok(Some(format!(
            "Some files still have conflicts, such as {}. Resolve them, then move.",
            entry.path
        )));
    }
    if let Some(entry) = tracked.iter().find(|entry| entry.mode == "160000") {
        return Ok(Some(format!(
            "This project has a submodule at {}, and projects with submodules cannot be moved.",
            entry.path
        )));
    }
    let untracked = paths(&settled(folder, &["ls-files", "-o", "--exclude-standard", "-z"]).await?);
    let mut all: Vec<String> = tracked.into_iter().map(|entry| entry.path).collect();
    let look = {
        let (folder, tracked) = (folder.to_path_buf(), all.clone());
        let untracked = untracked.clone();
        move || trouble_on_disk(&folder, &tracked, &untracked)
    };
    if let Some(reason) = tokio::task::spawn_blocking(look).await? {
        return Ok(Some(reason));
    }
    all.extend(untracked);
    if uses_lfs(folder, &all).await? {
        return Ok(Some(
            "This project uses Git LFS, and projects with Git LFS cannot be moved.".into(),
        ));
    }
    let keys: Vec<_> = all
        .into_iter()
        .filter(|path| is_signing_key(Path::new(path)))
        .collect();
    if !keys.is_empty() {
        let args = ["ls-tree", "-r", "--name-only", "-z", "HEAD"];
        let committed: HashSet<_> = paths(&settled(folder, &args).await?).into_iter().collect();
        if let Some(key) = keys.iter().find(|key| !committed.contains(*key)) {
            return Ok(Some(format!(
                "{key} looks like a signing key, which Feresa never sends, and git does not ignore it. Add it to .gitignore, then move."
            )));
        }
    }
    Ok(None)
}

fn unfinished(git_dir: &Path) -> Option<&'static str> {
    [
        ("MERGE_HEAD", "merge"),
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
        ("sequencer", "cherry-pick or revert"),
        ("BISECT_LOG", "bisect"),
    ]
    .into_iter()
    .find(|(file, _)| git_dir.join(file).exists())
    .map(|(_, what)| what)
}

async fn is_shallow(repo: &Path) -> anyhow::Result<bool> {
    Ok(line(repo, &["rev-parse", "--is-shallow-repository"]).await? == "true")
}

async fn is_partial(repo: &Path) -> anyhow::Result<bool> {
    let keys = r"^(extensions\.partialclone|remote\..*\.(promisor|partialclonefilter))$";
    let found = git::output(repo, &["config", "--get-regexp", keys]).await?;
    Ok(found.status.success())
}

/// What `git add` would fail on, or would silently take or leave behind.
fn trouble_on_disk(folder: &Path, tracked: &[String], untracked: &[String]) -> Option<String> {
    let nested = |path: &str| {
        format!(
            "There is another repository inside this one, at {path}. Move it out or add it to .gitignore, then move."
        )
    };
    for path in untracked {
        if let Some(path) = path.strip_suffix('/') {
            return Some(nested(path));
        }
        // Not found means it went away since git listed it, as an agent's temporary files do.
        if let Err(err) = folder.join(path).symlink_metadata()
            && err.kind() != ErrorKind::NotFound
        {
            return Some(format!(
                "Git cannot read {path}, so the folder cannot be packed. Delete it or add it to .gitignore, then move."
            ));
        }
    }
    let mut seen = HashSet::new();
    for path in tracked.iter().chain(untracked) {
        let mut path = path.as_str();
        while let Some((parent, _)) = path.rsplit_once('/') {
            if !seen.insert(parent) {
                break;
            }
            path = parent;
        }
    }
    let mut folders: Vec<_> = seen.into_iter().collect();
    folders.sort_unstable();
    for path in folders {
        let inner = folder.join(path);
        // Git walks through a Windows junction as if the files behind it were the project's.
        if inner.symlink_metadata().is_ok_and(|it| it.is_symlink()) {
            return Some(format!(
                "{path} is a link to a folder elsewhere, and links are never sent. Add it to .gitignore, then move."
            ));
        }
        if inner.join(".git").symlink_metadata().is_ok() {
            return Some(nested(path));
        }
    }
    None
}

async fn uses_lfs(folder: &Path, files: &[String]) -> anyhow::Result<bool> {
    let mut rules = Vec::new();
    let info = [
        "rev-parse",
        "--path-format=absolute",
        "--git-path",
        "info/attributes",
    ];
    rules.extend(std::fs::read(line(folder, &info).await?).ok());
    for path in files {
        if path != ".gitattributes" && !path.ends_with("/.gitattributes") {
            continue;
        }
        rules.push(match std::fs::read(folder.join(path)) {
            Ok(text) => text,
            Err(_) => settled(folder, &["cat-file", "blob", &format!(":{path}")])
                .await
                .unwrap_or_default(),
        });
    }
    Ok(rules.iter().any(|text| {
        String::from_utf8_lossy(text).lines().any(|line| {
            !line.trim_start().starts_with('#')
                && line.split_whitespace().any(|word| word == "filter=lfs")
        })
    }))
}

/// The commits a repository has, so a bundle for it can leave them out. None for a shallow or
/// partial clone, which lacks things behind the commits it has.
pub async fn tips(repo: &Path) -> anyhow::Result<Vec<String>> {
    if is_shallow(repo).await? || is_partial(repo).await? {
        return Ok(Vec::new());
    }
    let format = "--format=%(objecttype) %(objectname)%0a%(*objecttype) %(*objectname)";
    let listed = git::run(repo, &["for-each-ref", format]).await?;
    let mut tips: Vec<_> = String::from_utf8_lossy(&listed)
        .lines()
        .filter_map(|line| line.strip_prefix("commit "))
        .map(str::to_owned)
        .collect();
    tips.sort_unstable();
    tips.dedup();
    Ok(tips)
}

/// Bundles the folder's work into `out`, without what the commits in `known` bring along. With
/// `whole`, all branches, tags and what is known of `origin` go too. The owner's branch, index
/// and files are only read.
pub async fn pack(
    folder: &Path,
    session: &SessionId,
    known: &[String],
    whole: bool,
    out: &Path,
) -> anyhow::Result<Work> {
    if let Some(reason) = refuse_reason(folder).await? {
        anyhow::bail!(reason);
    }
    let branch = git::branch(folder)
        .await
        .context("the folder is not on a branch")?;
    let head = worktrees::rev(folder, "HEAD").await?;
    let bench = Bench::new(folder).await?;
    let (trees, notes) = bench.trees_and_notes().await?;
    let staged = commit(folder, &trees.staged, &head, "What was staged").await?;
    let message = format!(
        "Every file as it was on the disk\n\n{}",
        serde_json::to_string(&notes)?
    );
    let work = commit(folder, &trees.work, &staged, &message).await?;
    let reference = format!("{MOVE_REFS}{}", session.0);
    git::run(folder, &["update-ref", &reference, &work]).await?;

    let out = std::path::absolute(out)?;
    let mut args = vec!["bundle", "create", "-q", text(&out)?, &reference];
    if whole {
        args.extend(["--branches", "--tags", "--remotes=origin"]);
    }
    args.push("--stdin");
    let mut not = String::new();
    for commit in commits_here(folder, known).await? {
        not.push_str(&format!("^{commit}\n"));
    }
    run(folder, &args, not.as_bytes(), &[]).await?;
    Ok(Work {
        branch,
        head,
        staged,
        work,
        base: worktrees::origin_head(folder).await?,
    })
}

async fn commits_here(repo: &Path, known: &[String]) -> anyhow::Result<Vec<String>> {
    let asked: String = known
        .iter()
        .filter(|id| is_object_id(id))
        .map(|id| format!("{id}\n"))
        .collect();
    if asked.is_empty() {
        return Ok(Vec::new());
    }
    let args = ["cat-file", "--batch-check=%(objectname) %(objecttype)"];
    let said = run(repo, &args, asked.as_bytes(), &[]).await?;
    Ok(String::from_utf8_lossy(&said)
        .lines()
        .filter_map(|line| line.strip_suffix(" commit"))
        .map(str::to_owned)
        .collect())
}

async fn commit(folder: &Path, tree: &str, parent: &str, message: &str) -> anyhow::Result<String> {
    let (name, email) = (OsStr::new("Feresa"), OsStr::new("feresa@localhost"));
    let said = run(
        folder,
        &[
            "-c",
            "i18n.commitEncoding=UTF-8",
            "commit-tree",
            tree,
            "-p",
            parent,
            "-F",
            "-",
        ],
        message.as_bytes(),
        &[
            ("GIT_AUTHOR_NAME", name),
            ("GIT_AUTHOR_EMAIL", email),
            ("GIT_COMMITTER_NAME", name),
            ("GIT_COMMITTER_EMAIL", email),
        ],
    )
    .await?;
    Ok(trimmed(&said))
}

/// Whether the folder still holds exactly this work: the same branch at the same commit, the
/// same staged and the same on the disk. Ignored files do not count.
pub async fn saved_as(folder: &Path, work: &Work) -> anyhow::Result<bool> {
    if refuse_reason(folder).await?.is_some()
        || git::branch(folder).await.as_ref() != Some(&work.branch)
        || worktrees::rev(folder, "HEAD").await? != work.head
        || !worktrees::commit_exists(folder, &work.staged).await?
        || !worktrees::commit_exists(folder, &work.work).await?
    {
        return Ok(false);
    }
    let was = Trees {
        staged: worktrees::rev(folder, &format!("{}^{{tree}}", work.staged)).await?,
        work: worktrees::rev(folder, &format!("{}^{{tree}}", work.work)).await?,
    };
    Ok(Bench::new(folder).await?.trees().await? == was)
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

const FETCH: &[&str] = &[
    "fetch",
    "-q",
    "--no-write-fetch-head",
    "--no-auto-maintenance",
    "--no-recurse-submodules",
];

/// Decides where the work goes, changing nothing.
async fn plan(work: &Work, to: Landing) -> anyhow::Result<WorkUndo> {
    let repo = to.repo;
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

fn on_disk(folder: &Path, path: &str) -> bool {
    folder.join(path).symlink_metadata().is_ok()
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

async fn notes_of(repo: &Path, work: &str) -> anyhow::Result<Notes> {
    let commit = settled(repo, &["cat-file", "commit", work]).await?;
    let commit = String::from_utf8(commit).context("the work's notes are not valid text")?;
    let notes = commit.lines().last().unwrap_or_default();
    serde_json::from_str(notes).context("the work's notes cannot be read")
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

/// Only from where the landing put it, so a branch the owner has moved stays.
async fn put_branch_back(undo: &WorkUndo) -> anyhow::Result<()> {
    let branch = format!("refs/heads/{}", undo.branch);
    if !worktrees::commit_exists(&undo.repo, &branch).await?
        || worktrees::rev(&undo.repo, &branch).await? != undo.head
    {
        return Ok(());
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
                return Ok(true);
            }
            if to_old.iter().any(|(_, path)| to_new.contains(path)) {
                let kept = commit(folder, &now.work, &head, "Before a landing was undone").await?;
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

/// Makes a project from a bundle packed with `whole`, as a clone would: `origin` with this
/// address, its default branch (such as `main`) checked out. The folder must be new or empty.
pub async fn set_up_project(
    bundle: &Path,
    folder: &Path,
    origin: Option<&str>,
    origin_head: Option<&str>,
) -> anyhow::Result<()> {
    let existed = folder.exists();
    if existed {
        anyhow::ensure!(
            std::fs::read_dir(folder)?.next().is_none(),
            "{} is already there and is not empty",
            folder.display()
        );
    }
    std::fs::create_dir_all(folder)?;
    let made = fill_project(bundle, folder, origin, origin_head).await;
    if made.is_err() {
        std::fs::remove_dir_all(folder)
            .with_context(|| format!("deleting {}", folder.display()))?;
        if existed {
            std::fs::create_dir(folder)?;
        }
    }
    made
}

async fn fill_project(
    bundle: &Path,
    folder: &Path,
    origin: Option<&str>,
    origin_head: Option<&str>,
) -> anyhow::Result<()> {
    let bundle = std::path::absolute(bundle)?;
    git::run(folder, &["init", "-q"]).await?;
    if cfg!(windows) {
        git::run(folder, &["config", "core.longpaths", "true"]).await?;
    }
    let mut args = FETCH.to_vec();
    args.extend([
        "--update-head-ok",
        "--no-tags",
        text(&bundle)?,
        "refs/heads/*:refs/heads/*",
        "refs/tags/*:refs/tags/*",
        "refs/remotes/origin/*:refs/remotes/origin/*",
        // Arrives as a plain ref, where a clone has a name for the default branch.
        "^refs/remotes/origin/HEAD",
    ]);
    settled(folder, &args).await?;
    if let Some(url) = origin {
        let fetch = "+refs/heads/*:refs/remotes/origin/*";
        for (key, value) in [("remote.origin.url", url), ("remote.origin.fetch", fetch)] {
            let set = git::output(folder, &["config", key, value]).await?;
            // The address can hold a password, so it is not repeated in the error.
            anyhow::ensure!(set.status.success(), "git could not set {key}");
        }
    }
    let branches = worktrees::branches(folder).await?;
    let default = match origin_head {
        Some(name) => {
            let remote = format!("refs/remotes/origin/{name}");
            let known = worktrees::commit_exists(folder, &remote).await?;
            if known {
                let head = "refs/remotes/origin/HEAD";
                git::run(folder, &["symbolic-ref", head, &remote]).await?;
            }
            if known && !branches.iter().any(|branch| branch == name) {
                let branch = format!("refs/heads/{name}");
                git::run(folder, &["update-ref", &branch, &remote, ""]).await?;
            }
            if known && origin.is_some() {
                let upstream = format!("--set-upstream-to=origin/{name}");
                git::run(folder, &["branch", "-q", &upstream, name]).await?;
            }
            known.then(|| name.to_owned())
        }
        None => None,
    };
    let checked_out = default
        .or_else(|| {
            let usual = [origin_head.unwrap_or("main"), "main", "master"];
            let named = |name: &&str| branches.iter().any(|branch| branch == name);
            usual.into_iter().find(named).map(str::to_owned)
        })
        .or_else(|| branches.first().cloned())
        .context("the bundle holds no branch")?;
    let branch = format!("refs/heads/{checked_out}");
    git::run(folder, &["symbolic-ref", "HEAD", &branch]).await?;
    settled(folder, &["reset", "-q", "--hard"]).await?;
    Ok(())
}

#[derive(Clone, Copy)]
enum Bytes {
    AsTheyAre,
    ByTheOwnersRules,
}

/// Throwaway indexes over a folder. Each starts from a tree, without the times and sizes a used
/// index remembers, so git reads every file instead of trusting that nothing changed.
struct Bench<'a> {
    folder: &'a Path,
    dir: PathBuf,
    /// The empty tree, read in place of every `.gitattributes` so none of them converts a file.
    no_attributes: String,
}

impl Drop for Bench<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl<'a> Bench<'a> {
    async fn new(folder: &'a Path) -> anyhow::Result<Self> {
        let no_attributes = line(folder, &["hash-object", "-t", "tree", "--stdin"]).await?;
        let dir = std::env::temp_dir().join(format!("feresa-move-{}", Uuid::now_v7()));
        std::fs::create_dir(&dir).with_context(|| format!("making {}", dir.display()))?;
        Ok(Self {
            folder,
            dir,
            no_attributes,
        })
    }

    async fn output(
        &self,
        index: &str,
        bytes: Bytes,
        args: &[&str],
        stdin: &[u8],
    ) -> anyhow::Result<Output> {
        let index = self.dir.join(index);
        let attributes = format!("--attr-source={}", self.no_attributes);
        let as_they_are = [
            attributes.as_str(),
            "-c",
            "core.attributesFile=",
            "-c",
            "core.autocrlf=false",
            "-c",
            "core.safecrlf=false",
        ];
        let args = match bytes {
            Bytes::AsTheyAre => [&as_they_are[..], args].concat(),
            Bytes::ByTheOwnersRules => args.to_vec(),
        };
        let env = [
            ("GIT_INDEX_FILE", index.as_os_str()),
            // One warning is recognised by its words.
            ("LC_ALL", OsStr::new("C")),
        ];
        output(self.folder, &args, stdin, &env).await
    }

    async fn raw(&self, index: &str, args: &[&str], stdin: &[u8]) -> anyhow::Result<Vec<u8>> {
        let said = self.output(index, Bytes::AsTheyAre, args, stdin).await?;
        git::succeeded(self.folder, args, said.status, &said.stderr)?;
        // Git skips a folder it cannot open and still succeeds, which would drop its files.
        let warned = String::from_utf8_lossy(&said.stderr);
        if let Some(line) = warned
            .lines()
            .find(|line| line.contains("could not open directory"))
        {
            anyhow::bail!("{line}");
        }
        Ok(said.stdout)
    }

    async fn refresh(&self, index: &str, bytes: Bytes) -> anyhow::Result<()> {
        let said = self.output(index, bytes, REFRESH, &[]).await?;
        refreshed(self.folder, &said)
    }

    async fn trees(&self) -> anyhow::Result<Trees> {
        Ok(self.read_folder().await?.0)
    }

    async fn trees_and_notes(&self) -> anyhow::Result<(Trees, Notes)> {
        let (trees, mut notes, absent) = self.read_folder().await?;
        self.raw("owner", &["read-tree", &trees.staged], &[])
            .await?;
        self.refresh("owner", Bytes::ByTheOwnersRules).await?;
        let args = ["diff-files", "--name-only", "-z"];
        let said = self
            .output("owner", Bytes::ByTheOwnersRules, &args, &[])
            .await?;
        git::succeeded(self.folder, &args, said.status, &said.stderr)?;
        notes.changed = paths(&said.stdout);
        notes.changed.retain(|path| !absent.contains(path));
        notes.id = Uuid::now_v7().to_string();
        Ok((trees, notes))
    }

    /// The folder's two trees, what its index says besides them, and the files its index says are
    /// left out of the folder on purpose, as a sparse checkout does.
    async fn read_folder(&self) -> anyhow::Result<(Trees, Notes, HashSet<String>)> {
        let args = ["rev-parse", "--path-format=absolute", "--git-path", "index"];
        let index = line(self.folder, &args).await?;
        match std::fs::copy(&index, self.dir.join("copy")) {
            Err(err) if err.kind() != ErrorKind::NotFound => {
                return Err(err).with_context(|| format!("copying {index}"));
            }
            _ => {}
        }
        let staged = trimmed(&self.raw("copy", &["write-tree"], &[]).await?);
        let listed = self
            .raw("copy", &["ls-files", "-v", "-s", "-z"], &[])
            .await?;
        let in_tree = ["ls-tree", "-r", "--name-only", "-z", &staged];
        let in_tree: HashSet<_> = paths(&self.raw("copy", &in_tree, &[]).await?)
            .into_iter()
            .collect();

        let mut notes = Notes::default();
        let mut absent = HashMap::new();
        for entry in entries(&listed) {
            let there = on_disk(self.folder, &entry.path);
            // Git writes no tree entry for a file that is only announced.
            if !in_tree.contains(&entry.path) {
                if there {
                    notes.intent_to_add.push(entry.path);
                }
                continue;
            }
            if entry.tag.is_ascii_lowercase() {
                notes.assume_unchanged.push(entry.path.clone());
            }
            if entry.tag.eq_ignore_ascii_case(&'S') {
                if there {
                    notes.skip_worktree.push(entry.path);
                } else {
                    absent.insert(entry.path, (entry.mode, entry.id));
                }
            }
        }

        self.raw("work", &["read-tree", &staged], &[]).await?;
        self.raw("work", &["add", "-A"], &[]).await?;
        if !notes.intent_to_add.is_empty() {
            let args = [
                LITERALLY,
                "add",
                "-f",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ];
            self.raw("work", &args, &nul_list(&notes.intent_to_add))
                .await?;
        }
        if !absent.is_empty() {
            let kept: String = absent
                .iter()
                .map(|(path, (mode, id))| format!("{mode} {id} 0\t{path}\0"))
                .collect();
            self.raw(
                "work",
                &["update-index", "-z", "--index-info"],
                kept.as_bytes(),
            )
            .await?;
        }
        let work = trimmed(&self.raw("work", &["write-tree"], &[]).await?);
        Ok((Trees { staged, work }, notes, absent.into_keys().collect()))
    }

    /// The files of a commit that are not on the disk byte for byte.
    async fn unlike(&self, commit: &str) -> anyhow::Result<Vec<String>> {
        self.raw("check", &["read-tree", commit], &[]).await?;
        self.refresh("check", Bytes::AsTheyAre).await?;
        let said = self
            .raw("check", &["diff-files", "--name-only", "-z"], &[])
            .await?;
        Ok(paths(&said))
    }

    /// Writes files as a commit has them; one already there only with `over`.
    async fn write_out(&self, commit: &str, files: &[String], over: bool) -> anyhow::Result<()> {
        let files: Vec<_> = files
            .iter()
            .filter(|path| over || !on_disk(self.folder, path))
            .cloned()
            .collect();
        if files.is_empty() {
            return Ok(());
        }
        self.raw("out", &["read-tree", commit], &[]).await?;
        let mut args = vec!["checkout-index", "-z", "--stdin"];
        if over {
            args.push("-f");
        }
        self.raw("out", &args, &nul_list(&files)).await?;
        Ok(())
    }
}

/// A file name with `*` in it is a name, not a pattern.
const LITERALLY: &str = "--literal-pathspecs";
const REFRESH: &[&str] = &["update-index", "-q", "--refresh"];

type Env<'a> = &'a [(&'a str, &'a OsStr)];

struct Entry {
    tag: char,
    mode: String,
    id: String,
    stage: String,
    path: String,
}

/// What `ls-files -v -s -z` prints: `<tag> <mode> <id> <stage>\t<path>`.
fn entries(listed: &[u8]) -> Vec<Entry> {
    paths(listed)
        .into_iter()
        .filter_map(|entry| {
            let (about, path) = entry.split_once('\t')?;
            let mut about = about.split(' ');
            Some(Entry {
                tag: about.next()?.chars().next()?,
                mode: about.next()?.to_owned(),
                id: about.next()?.to_owned(),
                stage: about.next()?.to_owned(),
                path: path.to_owned(),
            })
        })
        .collect()
}

/// The files that differ from the folder's own index, by the owner's rules.
async fn changed_files(folder: &Path) -> anyhow::Result<Vec<String>> {
    let said = output(folder, REFRESH, &[], &[]).await?;
    refreshed(folder, &said)?;
    let args = ["diff-files", "--name-only", "-z"];
    Ok(paths(&settled(folder, &args).await?))
}

fn refreshed(folder: &Path, said: &Output) -> anyhow::Result<()> {
    // Exits 1 when some file has changed.
    if said.status.code() == Some(1) {
        return Ok(());
    }
    git::succeeded(folder, REFRESH, said.status, &said.stderr)
}

async fn output(
    folder: &Path,
    args: &[&str],
    stdin: &[u8],
    env: Env<'_>,
) -> anyhow::Result<Output> {
    let extra = Extra {
        limit: LONG,
        stdin,
        env,
    };
    git::output_with(folder, &[SETTLED, args].concat(), &extra).await
}

async fn run(folder: &Path, args: &[&str], stdin: &[u8], env: Env<'_>) -> anyhow::Result<Vec<u8>> {
    let said = output(folder, args, stdin, env).await?;
    git::succeeded(folder, args, said.status, &said.stderr)?;
    Ok(said.stdout)
}

async fn settled(folder: &Path, args: &[&str]) -> anyhow::Result<Vec<u8>> {
    run(folder, args, &[], &[]).await
}

async fn line(folder: &Path, args: &[&str]) -> anyhow::Result<String> {
    Ok(trimmed(&git::run(folder, args).await?))
}

fn trimmed(said: &[u8]) -> String {
    String::from_utf8_lossy(said).trim().to_owned()
}

fn text(path: &Path) -> anyhow::Result<&str> {
    path.to_str()
        .with_context(|| format!("{} is not valid text", path.display()))
}

fn paths(listed: &[u8]) -> Vec<String> {
    listed
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect()
}

fn nul_list(files: &[String]) -> Vec<u8> {
    let mut list = Vec::new();
    for file in files {
        list.extend_from_slice(file.as_bytes());
        list.push(0);
    }
    list
}

fn is_object_id(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}
