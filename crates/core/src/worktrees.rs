//! A session's own git worktree, removed with the session. Its branch is new and named after the
//! session while nobody else has it, except for a session from GitHub: `issue-<n>`,
//! `issues-<a>-<b>-…` for several issues, or a pull request's head, which may be a branch the
//! owner already had and which the session then keeps.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context;
use feresa_protocol::{
    GithubKind, GithubLink, Project, RpcError, Session, Worktree, WorktreeCheck,
};

use crate::git;
use crate::router::{conflict, unavailable};

const FETCH_TIMEOUT: Duration = Duration::from_secs(20);
/// A pull request's head can be far from anything fetched before.
const PULL_FETCH_TIMEOUT: Duration = Duration::from_secs(60);
const RETRY_PAUSE: Duration = Duration::from_millis(200);
const WORKTREES: &str = ".feresa-worktrees";
const BRANCH_PREFIX: &str = "feresa/";
const SLUG_CHARS: usize = 40;

pub struct Made {
    pub path: PathBuf,
    pub branch: String,
    pub base: String,
    /// `false` when the worktree is on a branch the owner already had.
    pub made_branch: bool,
}

/// Adds a worktree for `project` on a new dated branch, next to the project folder.
pub async fn create(project: &Project, now_ms: i64) -> anyhow::Result<Made> {
    let repo = Path::new(&project.path);
    let base = base(repo).await?;
    let name = repo.file_name().context("the project folder has no name")?;
    let root = repo
        .parent()
        .context("the project folder has no parent folder")?
        .join(WORKTREES)
        .join(name);
    let dated = format!("{BRANCH_PREFIX}{}", local_stamp(now_ms)?);
    for n in 1.. {
        let branch = numbered(&dated, n);
        let path = root.join(branch.replace('/', "-"));
        if path.exists() || branch_exists(repo, &branch).await? {
            continue;
        }
        let folder = path
            .to_str()
            .context("the worktree folder is not valid text")?;
        // Without `--no-track` a base on a remote becomes the branch's upstream, which would
        // count the branch as pushed and point a plain `git push` at the base.
        git::run(
            repo,
            &[
                "worktree",
                "add",
                "--no-track",
                "-b",
                &branch,
                folder,
                &base,
            ],
        )
        .await?;
        return Ok(Made {
            path,
            branch,
            base,
            made_branch: true,
        });
    }
    unreachable!("the numbered names never run out")
}

/// Where a pull request's head lives, as GitHub tells it.
pub struct PullHead {
    pub branch: String,
    /// The branch the pull request merges into.
    pub base: String,
    /// The head branch lives in a fork.
    pub cross_repo: bool,
}

/// Fetching a pull request from `origin` failed; what git said.
#[derive(Debug)]
pub struct FetchFailed(pub String);

impl std::fmt::Display for FetchFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FetchFailed {}

/// Adds a worktree for a session started from an issue or a pull request. An issue gets a new
/// `issue-<n>` branch from the default branch (`issue-<n>-2` and on when taken). A pull request
/// from this repository is checked out as its own branch, tracking `origin`; a local branch of
/// that name is fast-forwarded to `origin`, never moved back or across. One that is checked out
/// elsewhere or has diverged, a pull request from a fork, and one whose branch is gone from
/// `origin` get `pr-<n>`. None of these is ever renamed after the chat's title.
pub async fn create_for(
    project: &Project,
    from: &GithubLink,
    head: Option<&PullHead>,
) -> anyhow::Result<Made> {
    let repo = Path::new(&project.path);
    let root = worktrees_root(repo)?;
    let n = from.number;
    let head = match (from.kind, head) {
        (GithubKind::Issue, _) => {
            return from_default_branch(repo, &root, &format!("issue-{n}")).await;
        }
        (GithubKind::Pull, Some(head)) => head,
        (GithubKind::Pull, None) => anyhow::bail!("pull request #{n} came without its head"),
    };
    let base = format!("origin/{}", head.base);
    let base_spec = format!("+refs/heads/{0}:refs/remotes/origin/{0}", head.base);
    if head.cross_repo {
        return from_pull_ref(repo, &root, n, base_spec, base).await;
    }
    let remote = format!("origin/{}", head.branch);
    // Explicit destinations, so a clone that fetches only one branch still gets these.
    let head_spec = format!("+refs/heads/{0}:refs/remotes/origin/{0}", head.branch);
    if let Some(said) = try_fetch(repo, &[head_spec, base_spec.clone()]).await? {
        // A merged pull request's branch is usually deleted; GitHub keeps its head under
        // `refs/pull`. Any other refusal is passed on, so an open pull request's session never
        // ends up on a `pr-<n>` whose pushes miss the pull request.
        if remote_branch_missing(repo, &head.branch).await != Some(true) {
            return Err(FetchFailed(said).into());
        }
        return from_pull_ref(repo, &root, n, base_spec, base).await;
    }
    if !branch_exists(repo, &head.branch).await? {
        let path = free_folder(&root, &head.branch);
        let folder = path_text(&path)?;
        git::run(
            repo,
            &[
                "worktree",
                "add",
                "--track",
                "-b",
                &head.branch,
                folder,
                &remote,
            ],
        )
        .await?;
        return Ok(Made {
            path,
            branch: head.branch.clone(),
            base,
            made_branch: true,
        });
    }
    if !checked_out(repo, &head.branch).await? && catch_up(repo, &head.branch).await? {
        let path = free_folder(&root, &head.branch);
        git::run(repo, &["worktree", "add", path_text(&path)?, &head.branch]).await?;
        return Ok(Made {
            path,
            branch: head.branch.clone(),
            base,
            made_branch: false,
        });
    }
    let (branch, path) = free_branch(repo, &root, &format!("pr-{n}")).await?;
    let folder = path_text(&path)?;
    git::run(
        repo,
        &["worktree", "add", "--track", "-b", &branch, folder, &remote],
    )
    .await?;
    Ok(Made {
        path,
        branch,
        base,
        made_branch: true,
    })
}

/// Issues a branch name lists before the rest are only counted, since the name is also the
/// worktree's folder and Windows paths stay short.
const ISSUES_NAMED: usize = 5;

/// `issues-2-3-4`, the numbers ascending; past [`ISSUES_NAMED`], `issues-2-3-4-5-6-and-3-more`.
fn issues_branch(numbers: &[u32]) -> String {
    let mut numbers = numbers.to_vec();
    numbers.sort_unstable();
    let named = numbers
        .iter()
        .take(ISSUES_NAMED)
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join("-");
    match numbers.len().saturating_sub(ISSUES_NAMED) {
        0 => format!("issues-{named}"),
        more => format!("issues-{named}-and-{more}-more"),
    }
}

/// Adds a worktree for one session started from several issues: a new branch named by
/// [`issues_branch`], from the default branch (`-2` and on when taken). Like `issue-<n>`, it is
/// never renamed after the chat's title.
pub async fn create_for_issues(project: &Project, numbers: &[u32]) -> anyhow::Result<Made> {
    let repo = Path::new(&project.path);
    from_default_branch(repo, &worktrees_root(repo)?, &issues_branch(numbers)).await
}

/// A worktree on a new branch `name`, or `name-2` and on, from the default branch.
async fn from_default_branch(repo: &Path, root: &Path, name: &str) -> anyhow::Result<Made> {
    let base = base(repo).await?;
    let (branch, path) = free_branch(repo, root, name).await?;
    let folder = path_text(&path)?;
    git::run(
        repo,
        &[
            "worktree",
            "add",
            "--no-track",
            "-b",
            &branch,
            folder,
            &base,
        ],
    )
    .await?;
    Ok(Made {
        path,
        branch,
        base,
        made_branch: true,
    })
}

/// A new `pr-<n>` at the pull request's head as GitHub keeps it, `refs/pull/<n>/head`.
async fn from_pull_ref(
    repo: &Path,
    root: &Path,
    n: u32,
    base_spec: String,
    base: String,
) -> anyhow::Result<Made> {
    let (branch, path) = free_branch(repo, root, &format!("pr-{n}")).await?;
    fetch(
        repo,
        &[
            format!("+refs/pull/{n}/head:refs/heads/{branch}"),
            base_spec,
        ],
    )
    .await?;
    git::run(repo, &["worktree", "add", path_text(&path)?, &branch]).await?;
    Ok(Made {
        path,
        branch,
        base,
        made_branch: true,
    })
}

/// Fast-forwards a local branch that is behind `origin`'s; `false`, leaving it where it is,
/// when the two have diverged. A branch ahead of `origin` stays as it is.
async fn catch_up(repo: &Path, branch: &str) -> anyhow::Result<bool> {
    let local = format!("refs/heads/{branch}");
    let remote = format!("refs/remotes/origin/{branch}");
    if is_ancestor(repo, &remote, &local).await? {
        return Ok(true);
    }
    if !is_ancestor(repo, &local, &remote).await? {
        return Ok(false);
    }
    let old = rev(repo, &local).await?;
    let new = rev(repo, &remote).await?;
    // Given the old value, so a branch that moved meanwhile is left alone.
    git::run(repo, &["update-ref", &local, &new, &old]).await?;
    Ok(true)
}

async fn is_ancestor(repo: &Path, ancestor: &str, of: &str) -> anyhow::Result<bool> {
    let output = git::output(repo, &["merge-base", "--is-ancestor", ancestor, of]).await?;
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => anyhow::bail!(
            "git merge-base --is-ancestor {ancestor} {of}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ),
    }
}

async fn rev(repo: &Path, name: &str) -> anyhow::Result<String> {
    let out = git::run(repo, &["rev-parse", "--verify", name]).await?;
    Ok(String::from_utf8_lossy(&out).trim().to_owned())
}

fn worktrees_root(repo: &Path) -> anyhow::Result<PathBuf> {
    let name = repo.file_name().context("the project folder has no name")?;
    Ok(repo
        .parent()
        .context("the project folder has no parent folder")?
        .join(WORKTREES)
        .join(name))
}

fn path_text(path: &Path) -> anyhow::Result<&str> {
    path.to_str()
        .context("the worktree folder is not valid text")
}

/// `name`, or `name-2` and on, whichever is neither a branch nor a folder yet.
async fn free_branch(repo: &Path, root: &Path, name: &str) -> anyhow::Result<(String, PathBuf)> {
    for n in 1.. {
        let branch = numbered(name, n);
        let path = root.join(branch.replace('/', "-"));
        if path.exists() || branch_exists(repo, &branch).await? {
            continue;
        }
        return Ok((branch, path));
    }
    unreachable!("the numbered names never run out")
}

fn free_folder(root: &Path, branch: &str) -> PathBuf {
    let name = branch.replace('/', "-");
    (1..)
        .map(|n| root.join(numbered(&name, n)))
        .find(|path| !path.exists())
        .expect("the numbered names never run out")
}

async fn checked_out(repo: &Path, branch: &str) -> anyhow::Result<bool> {
    let list = git::run(repo, &["worktree", "list", "--porcelain"]).await?;
    let wanted = format!("branch refs/heads/{branch}");
    Ok(String::from_utf8_lossy(&list)
        .lines()
        .any(|line| line.trim_end() == wanted))
}

async fn fetch(repo: &Path, specs: &[String]) -> anyhow::Result<()> {
    match try_fetch(repo, specs).await? {
        None => Ok(()),
        Some(said) => Err(FetchFailed(said).into()),
    }
}

/// What git said when it refused the fetch; `None` once fetched. Failing to run git, or a fetch
/// that timed out, is a `FetchFailed` error.
async fn try_fetch(repo: &Path, specs: &[String]) -> anyhow::Result<Option<String>> {
    let mut args = vec!["fetch", "--no-tags", "origin"];
    args.extend(specs.iter().map(String::as_str));
    let output = git::output_within(repo, &args, PULL_FETCH_TIMEOUT)
        .await
        .map_err(|err| FetchFailed(format!("{err:#}")))?;
    if output.status.success() {
        return Ok(None);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let said = stderr
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("git gave no reason.");
    Ok(Some(said.trim().to_owned()))
}

/// Whether `origin` answers that it has no such branch; `None` when it could not be asked.
async fn remote_branch_missing(repo: &Path, branch: &str) -> Option<bool> {
    let output = git::output_within(
        repo,
        &[
            "ls-remote",
            "--exit-code",
            "origin",
            &format!("refs/heads/{branch}"),
        ],
        FETCH_TIMEOUT,
    )
    .await
    .ok()?;
    // `--exit-code` makes git exit 2 when the remote answered without a matching ref.
    match output.status.code() {
        Some(0) => Some(false),
        Some(2) => Some(true),
        _ => None,
    }
}

/// `origin`'s default branch, fetched first; the current branch when there is no `origin`.
async fn base(repo: &Path) -> anyhow::Result<String> {
    let origin = git::output(repo, &["remote", "get-url", "origin"]).await?;
    if origin.status.success() {
        let head = git::output(
            repo,
            &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
        )
        .await?;
        if head.status.success() {
            let remote_head = String::from_utf8_lossy(&head.stdout).trim().to_owned();
            let branch = remote_head.strip_prefix("origin/").unwrap_or(&remote_head);
            // A failed fetch leaves the local copy of the remote branch, which is still a base.
            match git::output_within(repo, &["fetch", "origin", branch], FETCH_TIMEOUT).await {
                Ok(fetch) if fetch.status.success() => {}
                Ok(fetch) => tracing::info!(
                    "fetching {branch} failed: {}",
                    String::from_utf8_lossy(&fetch.stderr).trim()
                ),
                Err(err) => tracing::info!("{err:#}"),
            }
            return Ok(remote_head);
        }
    }
    git::current_branch(repo)
        .await
        .context("the project folder has no current branch")
}

/// The standard library cannot read the machine's time zone; SQLite's `localtime` asks the C
/// runtime, which can.
fn local_stamp(now_ms: i64) -> anyhow::Result<String> {
    let db = rusqlite::Connection::open_in_memory()?;
    Ok(db.query_row(
        "SELECT strftime('%Y%m%d-%H%M', ?1 / 1000, 'unixepoch', 'localtime')",
        [now_ms],
        |row| row.get(0),
    )?)
}

fn numbered(name: &str, n: u32) -> String {
    if n == 1 {
        name.to_owned()
    } else {
        format!("{name}-{n}")
    }
}

async fn branch_exists(repo: &Path, branch: &str) -> anyhow::Result<bool> {
    let reference = format!("refs/heads/{branch}");
    let output = git::output(repo, &["show-ref", "--verify", "--quiet", &reference]).await?;
    Ok(output.status.success())
}

fn made_by_feresa(session: &Session) -> Option<&Worktree> {
    session
        .worktree
        .as_ref()
        .filter(|worktree| worktree.made_by_feresa)
}

/// The branch deleting the session may delete: the one it was made with, or what `git branch -m`
/// in the worktree made of it. `None` when it is gone; a branch the worktree only moved to is
/// someone else's.
async fn session_branch(
    repo: &Path,
    folder: &Path,
    worktree: &Worktree,
) -> anyhow::Result<Option<String>> {
    if branch_exists(repo, &worktree.branch).await? {
        return Ok(Some(worktree.branch.clone()));
    }
    let Some(now) = git::branch(folder).await else {
        return Ok(None);
    };
    let reference = format!("refs/heads/{now}");
    let log = git::run(repo, &["reflog", "show", "--format=%gs", &reference, "--"]).await?;
    let renamed = format!("Branch: renamed refs/heads/{} to ", worktree.branch);
    Ok(String::from_utf8_lossy(&log)
        .lines()
        .any(|line| line.starts_with(&renamed))
        .then_some(now))
}

/// What deleting the session would lose; `None` unless it has a worktree Feresa made that is
/// still there.
pub async fn check(session: &Session) -> Result<Option<WorktreeCheck>, RpcError> {
    look(session)
        .await
        .map_err(|err| unreadable(&session.workdir, &err))
}

fn unreadable(folder: &str, err: &anyhow::Error) -> RpcError {
    tracing::error!("checking the worktree {folder} failed: {err:#}");
    unavailable(format!(
        "Git could not read the worktree in {folder}, so Feresa cannot tell what deleting it would lose. The core log has the details."
    ))
}

fn not_removed(folder: &str, err: &anyhow::Error) -> RpcError {
    tracing::error!("removing the worktree {folder} failed: {err:#}");
    unavailable(format!(
        "The worktree folder {folder} could not be deleted. Close any program that is using it, then delete the session again."
    ))
}

async fn look(session: &Session) -> anyhow::Result<Option<WorktreeCheck>> {
    let Some(worktree) = made_by_feresa(session) else {
        return Ok(None);
    };
    let folder = Path::new(&session.workdir);
    let (repo, uncommitted, branch) = match find(folder).await? {
        Found::Gone => return Ok(None),
        Found::Listed(repo) => {
            let status = git::run(folder, &["status", "--porcelain"]).await?;
            let uncommitted = String::from_utf8_lossy(&status)
                .lines()
                .filter(|line| !line.is_empty())
                .count();
            let branch = session_branch(&repo, folder, worktree).await?;
            (repo, uncommitted, branch)
        }
        // What git left of the worktree is no longer tracked work; only the branch can lose
        // something.
        Found::Leftover(repo) => {
            if !branch_exists(&repo, &worktree.branch).await? {
                return Ok(None);
            }
            (repo, 0, Some(worktree.branch.clone()))
        }
    };
    let has_base = commit_exists(&repo, &worktree.base).await?;
    // Commits already on the base, or on any remote, are not lost with the branch.
    let mut not = vec!["--not", "--remotes"];
    if has_base {
        not.push(&worktree.base);
    }
    // With the session's branch gone, only commits no branch has are lost with the folder.
    let (from, tip) = match &branch {
        Some(branch) => (repo.as_path(), branch.as_str()),
        None => {
            not.push("--branches");
            (folder, "HEAD")
        }
    };
    let unpushed = git::run(from, &[&["rev-list", "--count", tip][..], &not].concat()).await?;
    let unpushed = String::from_utf8_lossy(&unpushed)
        .trim()
        .parse()
        .context("git rev-list --count printed something other than a number")?;
    let merged = match &branch {
        None => true,
        Some(_) if !has_base => false,
        Some(branch) => {
            let merged = git::run(
                &repo,
                &[
                    "branch",
                    "--merged",
                    &worktree.base,
                    "--format=%(refname:short)",
                ],
            )
            .await?;
            String::from_utf8_lossy(&merged)
                .lines()
                .any(|line| line.trim() == branch)
        }
    };
    Ok(Some(WorktreeCheck {
        path: session.workdir.clone(),
        branch: branch.unwrap_or_default(),
        uncommitted: u32::try_from(uncommitted).unwrap_or(u32::MAX),
        unpushed,
        merged,
        branch_kept: false,
    }))
}

/// Refuses, unless `force`, a delete that would lose uncommitted work or an unmerged branch.
pub async fn ensure_nothing_lost(
    session: &Session,
    delete_branch: bool,
    force: bool,
) -> Result<(), RpcError> {
    if force {
        return Ok(());
    }
    let Some(check) = check(session).await? else {
        return Ok(());
    };
    if check.uncommitted > 0 {
        return Err(conflict(
            "This worktree has changes that are not committed.",
        ));
    }
    if delete_branch && !check.merged {
        return Err(conflict(format!(
            "The branch {} is not merged, so deleting it would lose its commits.",
            check.branch
        )));
    }
    Ok(())
}

/// Removes the worktree Feresa made for the session, and its branch with `delete_branch`. A
/// session in the project folder, or in a worktree someone else made, keeps every file.
pub async fn remove(session: &Session, delete_branch: bool, force: bool) -> Result<(), RpcError> {
    let Some(worktree) = made_by_feresa(session) else {
        return Ok(());
    };
    let folder = Path::new(&session.workdir);
    let unread = |err| unreadable(&session.workdir, &err);
    let kept = |err| not_removed(&session.workdir, &err);
    let found = find(folder).await.map_err(unread)?;
    if matches!(found, Found::Gone) {
        return Ok(());
    }
    ensure_nothing_lost(session, delete_branch, force).await?;
    let (repo, branch) = match found {
        Found::Gone => return Ok(()),
        Found::Listed(repo) => {
            // Read while the folder is there to say which branch it is on.
            let branch = session_branch(&repo, folder, worktree)
                .await
                .map_err(unread)?;
            remove_worktree(&repo, folder, force).await.map_err(kept)?;
            (repo, branch)
        }
        Found::Leftover(repo) => {
            delete_leftover(folder).await.map_err(kept)?;
            let branch = &worktree.branch;
            let there = branch_exists(&repo, branch).await.map_err(unread)?;
            (repo, there.then(|| branch.clone()))
        }
    };
    if let Some(branch) = branch.filter(|_| delete_branch) {
        // `-d` measures against the project folder's HEAD, which can be behind the base the
        // branch was just found merged into.
        git::run(&repo, &["branch", "-D", &branch])
            .await
            .map_err(|err| {
                tracing::error!("deleting the branch {branch} failed: {err:#}");
                unavailable(format!(
                    "The worktree folder is deleted, but git could not delete the branch {branch}. Delete the session again to keep the branch and remove the session."
                ))
            })?;
    }
    Ok(())
}

async fn main_repo(worktree: &Path) -> anyhow::Result<PathBuf> {
    let common = git::run(
        worktree,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .await?;
    let common = PathBuf::from(String::from_utf8_lossy(&common).trim());
    common
        .parent()
        .map(Path::to_path_buf)
        .context("the worktree's repository has no folder")
}

enum Found {
    Gone,
    /// Still one of the repository's worktrees.
    Listed(PathBuf),
    /// A folder git no longer counts as a worktree: a removal git finished except for the
    /// folder itself, which a process working in it held.
    Leftover(PathBuf),
}

/// Where the worktree folder stands, with the repository it belongs to.
async fn find(folder: &Path) -> anyhow::Result<Found> {
    if !folder.exists() {
        return Ok(Found::Gone);
    }
    // A leftover folder may have lost its `.git` file, and git would then answer for whatever
    // repository holds the folder's parent, so the repository is found from the layout.
    match project_of(folder) {
        Some(repo) if git::is_repo(&repo) => Ok(if listed(&repo, folder).await? {
            Found::Listed(repo)
        } else {
            Found::Leftover(repo)
        }),
        _ => Ok(Found::Listed(main_repo(folder).await?)),
    }
}

/// The project folder of a worktree `create` made: `<parent>\.feresa-worktrees\<project
/// folder name>\<branch>`.
fn project_of(folder: &Path) -> Option<PathBuf> {
    let root = folder.parent()?;
    let name = root.file_name()?;
    let worktrees = root.parent()?;
    if worktrees.file_name()? != WORKTREES {
        return None;
    }
    Some(worktrees.parent()?.join(name))
}

async fn listed(repo: &Path, folder: &Path) -> anyhow::Result<bool> {
    let list = git::run(repo, &["worktree", "list", "--porcelain"]).await?;
    let wanted = path_key(folder);
    Ok(String::from_utf8_lossy(&list)
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .any(|path| path_key(Path::new(path)) == wanted))
}

/// Git writes `/` and may spell a folder otherwise than it was given; Windows paths ignore
/// case.
fn path_key(path: &Path) -> String {
    let path = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    path.to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_lowercase()
}

async fn commit_exists(repo: &Path, name: &str) -> anyhow::Result<bool> {
    let commit = format!("{name}^{{commit}}");
    let output = git::output(repo, &["rev-parse", "--verify", "--quiet", &commit]).await?;
    Ok(output.status.success())
}

/// Removes the worktree from the main repository: Windows cannot delete the folder git is
/// working in. A process that ended a moment ago can still hold the folder, so removal is
/// tried again for a short while; once git has let go of the worktree but not the folder,
/// only the folder is left to delete.
async fn remove_worktree(repo: &Path, folder: &Path, force: bool) -> anyhow::Result<()> {
    const ATTEMPTS: u32 = 10;
    let path = folder.to_string_lossy();
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(&path);
    for attempt in 1.. {
        let Err(err) = git::run(repo, &args).await else {
            return Ok(());
        };
        if !listed(repo, folder).await? {
            return delete_leftover(folder).await;
        }
        if attempt == ATTEMPTS {
            return Err(err);
        }
        tokio::time::sleep(RETRY_PAUSE).await;
    }
    unreachable!("the last attempt returns")
}

/// Deletes what is left of a worktree folder git has already let go of; only ever a folder
/// under `.feresa-worktrees`.
async fn delete_leftover(folder: &Path) -> anyhow::Result<()> {
    const ATTEMPTS: u32 = 10;
    anyhow::ensure!(
        project_of(folder).is_some(),
        "{} is not a worktree folder Feresa made",
        folder.display()
    );
    for attempt in 1.. {
        let doomed = folder.to_path_buf();
        let deleted = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(doomed)).await?;
        match deleted {
            Ok(()) => return Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) if attempt == ATTEMPTS => {
                return Err(err).with_context(|| format!("deleting {}", folder.display()));
            }
            Err(_) => tokio::time::sleep(RETRY_PAUSE).await,
        }
    }
    unreachable!("the last attempt returns")
}

/// Renames the branch of a worktree Feresa made after the session's title, while the branch
/// still has its dated name and has not been pushed under it. The folder keeps its name.
/// `None` when nothing was renamed.
pub async fn follow_title(session: &Session, title: &str) -> anyhow::Result<Option<String>> {
    let Some(worktree) = made_by_feresa(session) else {
        return Ok(None);
    };
    if !is_dated(&worktree.branch) {
        return Ok(None);
    }
    let folder = Path::new(&session.workdir);
    // Pushed means an upstream of the same name; an upstream of another name is where the
    // branch started from, not where it went.
    let reference = format!("refs/heads/{}", worktree.branch);
    let upstream = git::run(
        folder,
        &["for-each-ref", "--format=%(upstream:lstrip=3)", &reference],
    )
    .await?;
    if String::from_utf8_lossy(&upstream).trim() == worktree.branch {
        return Ok(None);
    }
    let slug = slug(title);
    if slug.is_empty() {
        return Ok(None);
    }
    let wanted = format!("{BRANCH_PREFIX}{slug}");
    for n in 1.. {
        let branch = numbered(&wanted, n);
        if branch_exists(folder, &branch).await? {
            continue;
        }
        git::run(folder, &["branch", "-m", &worktree.branch, &branch]).await?;
        return Ok(Some(branch));
    }
    unreachable!("the numbered names never run out")
}

/// `feresa/<yyyymmdd-hhmm>`, with or without a `-<n>` suffix.
fn is_dated(branch: &str) -> bool {
    let Some(rest) = branch.strip_prefix(BRANCH_PREFIX) else {
        return false;
    };
    let (stamp, suffix) = match rest.get(13..) {
        Some(suffix) => (&rest[..13], suffix),
        None => return false,
    };
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let stamp_ok = stamp.len() == 13
        && digits(&stamp[..8])
        && stamp.as_bytes()[8] == b'-'
        && digits(&stamp[9..]);
    stamp_ok && (suffix.is_empty() || suffix.strip_prefix('-').is_some_and(digits))
}

fn slug(title: &str) -> String {
    let mut slug = String::new();
    for c in title.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    // Only ASCII is left, so cutting by bytes cuts by characters.
    slug.truncate(SLUG_CHARS);
    slug.trim_end_matches('-').to_owned()
}

#[cfg(test)]
#[expect(clippy::disallowed_methods, reason = "no engine runs in these tests")]
mod tests {
    use super::*;

    #[test]
    fn slugs_keep_latin_letters_and_digits() {
        assert_eq!(slug("Fix the Login bug!"), "fix-the-login-bug");
        assert_eq!(slug("  --Ship v2.0 -- now "), "ship-v2-0-now");
        assert_eq!(slug("修复登录"), "");
        assert_eq!(slug("🚀✨"), "");
        assert_eq!(slug("Café crème"), "caf-cr-me");
        let long = slug(&"word ".repeat(20));
        assert!(long.len() <= SLUG_CHARS && !long.ends_with('-'), "{long}");
    }

    #[test]
    fn only_the_first_dated_names_count_as_dated() {
        assert!(is_dated("feresa/20261220-1336"));
        assert!(is_dated("feresa/20261220-1336-2"));
        assert!(!is_dated("feresa/fix-login"));
        assert!(!is_dated("feresa/20261220-1336-"));
        assert!(!is_dated("feresa/20261220-13"));
        assert!(!is_dated("main"));
    }

    fn git_in(folder: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(args)
            .current_dir(folder)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn project_in(parent: &Path) -> Project {
        let repo = parent.join("app");
        std::fs::create_dir_all(&repo).unwrap();
        git_in(&repo, &["-c", "init.defaultBranch=main", "init", "-q"]);
        git_in(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
        Project {
            id: feresa_protocol::ProjectId("p1".into()),
            name: "app".into(),
            path: repo.to_str().unwrap().into(),
            is_git: true,
            github: None,
            position: 0,
            collapsed: false,
            created_ms: 0,
        }
    }

    async fn worktree_session(project: &Project) -> Session {
        let made = create(project, crate::store::now_ms()).await.unwrap();
        Session {
            id: feresa_protocol::SessionId("s1".into()),
            project_id: project.id.clone(),
            title: "New session".into(),
            workdir: made.path.to_str().unwrap().into(),
            worktree: Some(Worktree {
                branch: made.branch.clone(),
                base: made.base,
                made_by_feresa: true,
            }),
            branch: Some(made.branch),
            pinned: false,
            archived: false,
            status: feresa_protocol::SessionStatus::Idle,
            unread: false,
            position: 0,
            pinned_position: None,
            issue: None,
            more_issues: Vec::new(),
            pull: None,
            created_ms: 0,
            updated_ms: 0,
        }
    }

    fn on_branch(session: &Session, branch: &str) -> Session {
        let mut session = session.clone();
        session.worktree.as_mut().unwrap().branch = branch.into();
        session
    }

    #[tokio::test]
    async fn the_branch_follows_claudes_title_until_it_is_pushed() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let session = worktree_session(&project).await;
        let workdir = Path::new(&session.workdir).to_path_buf();
        let folder_name = workdir.file_name().unwrap().to_owned();

        let renamed = follow_title(&session, "Fix the login bug").await.unwrap();
        assert_eq!(renamed.as_deref(), Some("feresa/fix-the-login-bug"));
        assert_eq!(
            git_in(&workdir, &["symbolic-ref", "--short", "HEAD"]),
            "feresa/fix-the-login-bug"
        );
        assert_eq!(workdir.file_name().unwrap(), folder_name);
        assert!(workdir.exists());
        // Once named, the branch keeps its name.
        let named = on_branch(&session, "feresa/fix-the-login-bug");
        assert_eq!(follow_title(&named, "Another title").await.unwrap(), None);

        // A taken name gets a number.
        let second = worktree_session(&project).await;
        assert_eq!(
            follow_title(&second, "Fix the login bug")
                .await
                .unwrap()
                .as_deref(),
            Some("feresa/fix-the-login-bug-2")
        );

        // A pushed branch keeps its dated name.
        let origin = folders.path().join("origin.git");
        std::fs::create_dir_all(&origin).unwrap();
        git_in(&origin, &["init", "-q", "--bare"]);
        let pushed = worktree_session(&project).await;
        let pushed_dir = Path::new(&pushed.workdir);
        let branch = pushed.worktree.clone().unwrap().branch;
        git_in(
            pushed_dir,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        git_in(pushed_dir, &["push", "-q", "-u", "origin", &branch]);
        assert_eq!(follow_title(&pushed, "Ship it").await.unwrap(), None);
        assert_eq!(
            git_in(pushed_dir, &["symbolic-ref", "--short", "HEAD"]),
            branch
        );

        // A worktree someone else made is left alone.
        let mut theirs = worktree_session(&project).await;
        theirs.worktree.as_mut().unwrap().made_by_feresa = false;
        assert_eq!(follow_title(&theirs, "Fix it").await.unwrap(), None);
    }

    #[tokio::test]
    async fn an_issue_branch_keeps_its_name_when_the_title_changes() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let from = GithubLink {
            kind: GithubKind::Issue,
            number: 58,
            title: "Crash on start".into(),
            url: "https://github.com/acme/app/issues/58".into(),
            state: None,
            head: None,
        };
        let made = create_for(&project, &from, None).await.unwrap();
        assert_eq!(made.branch, "issue-58");
        let mut session = worktree_session(&project).await;
        session.workdir = made.path.to_str().unwrap().into();
        session.worktree.as_mut().unwrap().branch = made.branch.clone();
        assert_eq!(follow_title(&session, "Fix the crash").await.unwrap(), None);
        assert_eq!(
            git_in(&made.path, &["symbolic-ref", "--short", "HEAD"]),
            "issue-58"
        );
    }

    #[tokio::test]
    async fn several_issues_share_one_branch_named_after_them_all() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let repo = Path::new(&project.path);
        let made = create_for_issues(&project, &[4, 2, 3]).await.unwrap();
        assert_eq!(
            (made.branch.as_str(), made.base.as_str()),
            ("issues-2-3-4", "main")
        );
        assert!(made.made_branch);
        assert_eq!(
            git_in(&made.path, &["symbolic-ref", "--short", "HEAD"]),
            "issues-2-3-4"
        );
        assert_eq!(
            git_in(&made.path, &["rev-parse", "HEAD"]),
            git_in(repo, &["rev-parse", "main"])
        );
        let reference = "refs/heads/issues-2-3-4";
        assert_eq!(
            git_in(repo, &["for-each-ref", "--format=%(upstream)", reference]),
            ""
        );

        let again = create_for_issues(&project, &[2, 3, 4]).await.unwrap();
        assert_eq!(again.branch, "issues-2-3-4-2");
        assert_ne!(again.path, made.path);
    }

    #[test]
    fn a_branch_for_many_issues_names_five_and_counts_the_rest() {
        assert_eq!(issues_branch(&[6, 2, 4, 3, 5]), "issues-2-3-4-5-6");
        assert_eq!(
            issues_branch(&[30, 2, 3, 4, 5, 6, 7, 8]),
            "issues-2-3-4-5-6-and-3-more"
        );
    }

    #[tokio::test]
    async fn a_title_with_no_latin_letters_keeps_the_dated_branch() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let session = worktree_session(&project).await;
        let branch = session.worktree.clone().unwrap().branch;
        for title in ["修复登录", "🚀✨", "—"] {
            assert_eq!(
                follow_title(&session, title).await.unwrap(),
                None,
                "{title}"
            );
        }
        assert_eq!(
            git_in(
                Path::new(&session.workdir),
                &["symbolic-ref", "--short", "HEAD"]
            ),
            branch
        );
    }

    #[tokio::test]
    async fn a_branch_made_from_origins_head_has_no_upstream_and_follows_the_title() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let repo = Path::new(&project.path);
        let origin = folders.path().join("origin.git");
        std::fs::create_dir_all(&origin).unwrap();
        git_in(&origin, &["init", "-q", "--bare"]);
        git_in(repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
        git_in(repo, &["push", "-q", "origin", "main"]);
        git_in(repo, &["remote", "set-head", "origin", "main"]);

        let session = worktree_session(&project).await;
        let worktree = session.worktree.clone().unwrap();
        assert_eq!(worktree.base, "origin/main");
        let reference = format!("refs/heads/{}", worktree.branch);
        assert_eq!(
            git_in(repo, &["for-each-ref", "--format=%(upstream)", &reference]),
            ""
        );
        assert_eq!(
            follow_title(&session, "Fix the login bug")
                .await
                .unwrap()
                .as_deref(),
            Some("feresa/fix-the-login-bug")
        );

        // A branch that tracks the base, as one made before `--no-track` does, is not pushed.
        let tracking = worktree_session(&project).await;
        let branch = tracking.worktree.clone().unwrap().branch;
        git_in(
            Path::new(&tracking.workdir),
            &["branch", "--set-upstream-to=origin/main", &branch],
        );
        assert_eq!(
            follow_title(&tracking, "Ship it").await.unwrap().as_deref(),
            Some("feresa/ship-it")
        );
    }

    #[tokio::test]
    async fn without_a_remote_only_commits_past_the_base_are_unpushed() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let session = worktree_session(&project).await;
        let fresh = check(&session).await.unwrap().unwrap();
        assert_eq!((fresh.unpushed, fresh.merged), (0, true));

        let workdir = Path::new(&session.workdir);
        git_in(workdir, &["commit", "-q", "--allow-empty", "-m", "one"]);
        git_in(workdir, &["commit", "-q", "--allow-empty", "-m", "two"]);
        let ahead = check(&session).await.unwrap().unwrap();
        assert_eq!((ahead.unpushed, ahead.merged), (2, false));
    }

    #[tokio::test]
    async fn a_branch_renamed_in_the_worktree_is_still_the_sessions() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let repo = Path::new(&project.path);
        let session = worktree_session(&project).await;
        let workdir = Path::new(&session.workdir);
        git_in(workdir, &["branch", "-m", "feat/first"]);
        git_in(workdir, &["branch", "-m", "feat/second"]);
        git_in(workdir, &["commit", "-q", "--allow-empty", "-m", "one"]);

        let found = check(&session).await.unwrap().unwrap();
        assert_eq!(found.branch, "feat/second");
        assert_eq!((found.unpushed, found.merged), (1, false));
        let refused = remove(&session, true, false).await.unwrap_err();
        assert!(
            refused.message.contains("feat/second"),
            "{}",
            refused.message
        );

        remove(&session, true, true).await.unwrap();
        assert!(!workdir.exists());
        assert!(!branch_exists(repo, "feat/second").await.unwrap());
    }

    #[tokio::test]
    async fn a_worktree_moved_to_another_branch_never_takes_that_branch_with_it() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let repo = Path::new(&project.path);
        git_in(repo, &["branch", "mine"]);
        let session = worktree_session(&project).await;
        let workdir = Path::new(&session.workdir);
        let made = session.worktree.clone().unwrap().branch;
        git_in(workdir, &["switch", "-q", "mine"]);
        git_in(workdir, &["branch", "-D", &made]);
        std::fs::write(workdir.join("notes.txt"), "new").unwrap();

        let found = check(&session).await.unwrap().unwrap();
        assert_eq!(found.branch, "");
        assert_eq!(
            (found.uncommitted, found.unpushed, found.merged),
            (1, 0, true)
        );
        assert!(remove(&session, true, false).await.is_err());

        remove(&session, true, true).await.unwrap();
        assert!(!workdir.exists());
        assert!(branch_exists(repo, "mine").await.unwrap());
    }

    #[tokio::test]
    async fn commits_on_no_branch_are_counted_once_the_sessions_branch_is_gone() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let session = worktree_session(&project).await;
        let workdir = Path::new(&session.workdir);
        let made = session.worktree.clone().unwrap().branch;
        git_in(workdir, &["switch", "-q", "--detach"]);
        git_in(workdir, &["branch", "-D", &made]);
        git_in(workdir, &["commit", "-q", "--allow-empty", "-m", "one"]);

        let found = check(&session).await.unwrap().unwrap();
        assert_eq!((found.branch.as_str(), found.unpushed), ("", 1));
        remove(&session, true, false).await.unwrap();
        assert!(!workdir.exists());
    }

    #[tokio::test]
    async fn a_branch_merged_on_origin_goes_while_the_local_main_is_behind() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let repo = Path::new(&project.path);
        let origin = folders.path().join("origin.git");
        std::fs::create_dir_all(&origin).unwrap();
        git_in(&origin, &["init", "-q", "--bare"]);
        git_in(repo, &["remote", "add", "origin", origin.to_str().unwrap()]);
        git_in(repo, &["push", "-q", "origin", "main"]);
        git_in(repo, &["remote", "set-head", "origin", "main"]);
        let session = worktree_session(&project).await;
        let worktree = session.worktree.clone().unwrap();
        assert_eq!(worktree.base, "origin/main");
        let workdir = Path::new(&session.workdir);
        git_in(workdir, &["commit", "-q", "--allow-empty", "-m", "one"]);
        git_in(workdir, &["push", "-q", "origin", "HEAD:main"]);

        remove(&session, true, false).await.unwrap();
        assert!(!workdir.exists());
        assert!(!branch_exists(repo, &worktree.branch).await.unwrap());
    }

    /// A process sitting in the folder, as an agent or shell that is still ending does.
    fn sit_in(folder: &Path) -> std::process::Child {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("ping")
            .args(["-n", "60", "127.0.0.1"])
            .current_dir(folder)
            .stdout(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap()
    }

    #[tokio::test]
    async fn a_process_in_the_folder_does_not_leave_the_delete_stuck() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let repo = Path::new(&project.path);
        let branch_exists = |branch: &str| {
            let reference = format!("refs/heads/{branch}");
            std::process::Command::new("git")
                .args(["show-ref", "--verify", "--quiet", &reference])
                .current_dir(repo)
                .status()
                .unwrap()
                .success()
        };

        // Held for the whole delete: git lets go of the worktree but cannot delete the folder.
        let held = worktree_session(&project).await;
        let workdir = PathBuf::from(&held.workdir);
        let branch = held.worktree.clone().unwrap().branch;
        let mut sitter = sit_in(&workdir);
        let refused = remove(&held, true, true).await.unwrap_err();
        assert_eq!(refused.code, feresa_protocol::ErrorCode::Unavailable);
        assert!(
            refused.message.contains(&held.workdir),
            "{}",
            refused.message
        );
        assert!(workdir.exists());
        assert!(!listed(repo, &workdir).await.unwrap());
        // Asking again works, rather than failing in a folder that is no longer a repository.
        let left = check(&held).await.unwrap().unwrap();
        assert_eq!((left.uncommitted, left.merged), (0, true));
        sitter.kill().unwrap();
        sitter.wait().unwrap();
        remove(&held, true, false).await.unwrap();
        assert!(!workdir.exists());
        assert!(!branch_exists(&branch));

        // Let go during the delete: the folder goes once the process has ended.
        let brief = worktree_session(&project).await;
        let workdir = PathBuf::from(&brief.workdir);
        let mut sitter = sit_in(&workdir);
        let ender = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            sitter.kill().unwrap();
            sitter.wait().unwrap();
        });
        remove(&brief, false, true).await.unwrap();
        ender.join().unwrap();
        assert!(!workdir.exists());
        assert!(!listed(repo, &workdir).await.unwrap());
    }

    #[test]
    fn only_folders_under_feresa_worktrees_belong_to_a_project() {
        assert_eq!(
            project_of(Path::new(
                r"D:\work\.feresa-worktrees\app\feresa-20261220-1336"
            )),
            Some(PathBuf::from(r"D:\work\app"))
        );
        assert_eq!(project_of(Path::new(r"D:\work\app\feresa-1")), None);
        assert_eq!(project_of(Path::new(r"D:\")), None);
    }
}
