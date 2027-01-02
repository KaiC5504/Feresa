//! A session's own git worktree, removed with the session. Its branch is new and named after the
//! session while nobody else has it, except for a session from GitHub: `issue-<n>`,
//! `issues-<a>-<b>-…` for several issues, or a pull request's head, which may be a branch the
//! owner already had and which the session then keeps.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Context;
use feresa_protocol::{
    GithubKind, GithubLink, OwnWork, Project, RpcError, Session, Worktree, WorktreeCheck,
};

use crate::copied;
use crate::git::{self, Hooks};
use crate::meanwhile::{Moment, reached};
use crate::moves::exchange::gone;
use crate::patience::at_most;
use crate::router::{conflict, unavailable};
use crate::starts::Start;

const FETCH_TIMEOUT: Duration = at_most(20);
/// A pull request's head can be far from anything fetched before.
const PULL_FETCH_TIMEOUT: Duration = Duration::from_secs(60);
/// Checking out a big repository takes long while files are copied for another session.
const ADD_TIMEOUT: Duration = Duration::from_secs(60);
/// A big repository's first status, with nothing in the disk cache, takes far longer than the next.
const STATUS_TIMEOUT: Duration = Duration::from_secs(60);
/// A worktree can hold a build folder or `node_modules` of hundreds of thousands of files.
const REMOVE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const RETRY_PAUSE: Duration = Duration::from_millis(200);
/// How long to wait before each new try at what git could not read.
const LOOK_AGAIN: [Duration; 2] = [Duration::from_millis(200), Duration::from_secs(1)];
/// A look that failed by running into its time limits is not worth several more as long.
const LOOK_AGAIN_WITHIN: Duration = at_most(15);
const WORKTREES: &str = ".feresa-worktrees";
/// Starts the name of a deleted session's folder until its files are gone. No branch can start
/// with a dot, so no worktree has such a name.
const SET_ASIDE: &str = ".deleting-";
const BRANCH_PREFIX: &str = "feresa/";
const SLUG_CHARS: usize = 40;

#[derive(Clone)]
pub struct Made {
    pub path: PathBuf,
    pub branch: String,
    pub base: String,
    /// `false` when the worktree is on a branch the owner already had.
    pub made_branch: bool,
}

/// Adds a worktree for `project` on a new dated branch, next to the project folder. It starts
/// from the default branch, or with `from_own` from what is checked out in the project folder.
pub async fn create(
    project: &Project,
    now_ms: i64,
    from_own: bool,
    going: &Start,
) -> anyhow::Result<Made> {
    let repo = Path::new(&project.path);
    let base = if from_own {
        let known = known_base(repo).await?;
        known.context("the project folder has no current branch")?
    } else {
        base(repo, going).await?
    };
    let start = if from_own { "HEAD" } else { &base };
    let _turn = going.adding().await;
    add_dated(repo, going.hooks, now_ms, base.clone(), start).await
}

/// `create` from the default branch, but with the branch starting at `commit`.
pub async fn create_at(
    project: &Project,
    now_ms: i64,
    commit: &str,
    going: &Start,
) -> anyhow::Result<Made> {
    let repo = Path::new(&project.path);
    let base = base(repo, going).await?;
    let _turn = going.adding().await;
    add_dated(repo, going.hooks, now_ms, base, commit).await
}

/// A checkout of `commit` with no branch and no session, in the folder `name` beside the project's
/// worktrees. One that a stopped core left there goes first.
pub(crate) async fn create_detached(
    project: &Project,
    name: &str,
    commit: &str,
    temps: &Path,
    going: &Start,
) -> anyhow::Result<Made> {
    let repo = Path::new(&project.path);
    let made = Made {
        path: worktrees_root(repo)?.join(name),
        branch: String::new(),
        base: commit.to_owned(),
        made_branch: false,
    };
    if made.path.exists() {
        discard(project, &made, temps).await;
    }
    let _turn = going.adding().await;
    let add = ["worktree", "add", "--force", "--detach"];
    let add = [&add[..], &[path_text(&made.path)?, commit]].concat();
    check_out(repo, going.hooks, &add).await?;
    Ok(made)
}

/// `git worktree add`, which runs a hook for the files it checks out.
async fn check_out(repo: &Path, hooks: Hooks, add: &[&str]) -> anyhow::Result<()> {
    git::with_hooks(hooks, git::run_within(repo, add, ADD_TIMEOUT)).await?;
    Ok(())
}

async fn add_dated(
    repo: &Path,
    hooks: Hooks,
    now_ms: i64,
    base: String,
    start: &str,
) -> anyhow::Result<Made> {
    let root = worktrees_root(repo)?;
    let dated = format!("{BRANCH_PREFIX}{}", local_stamp(now_ms)?);
    for branch in numbered(&dated) {
        let path = root.join(branch.replace('/', "-"));
        if path.exists() || branch_exists(repo, &branch).await? {
            continue;
        }
        return add_new(repo, hooks, NO_TRACK, (branch, path), start, base).await;
    }
    unreachable!("the numbered names never run out")
}

/// Without it a base on a remote becomes the branch's upstream, which would count the branch as
/// pushed and point a plain `git push` at the base.
const NO_TRACK: &str = "--no-track";

/// Adds a worktree on a new branch that begins at `start`.
async fn add_new(
    repo: &Path,
    hooks: Hooks,
    track: &str,
    (branch, path): (String, PathBuf),
    start: &str,
    base: String,
) -> anyhow::Result<Made> {
    let folder = path_text(&path)?;
    let add = ["worktree", "add", track, "-b", &branch, folder, start];
    check_out(repo, hooks, &add).await?;
    Ok(Made {
        path,
        branch,
        base,
        made_branch: true,
    })
}

/// Where a pull request's head lives, as GitHub tells it.
pub struct PullHead {
    pub branch: String,
    /// The branch the pull request merges into.
    pub base: String,
    /// The head branch lives in a fork.
    pub cross_repo: bool,
    pub commit: String,
    /// Who made it, when that is not the owner.
    pub by: Option<String>,
    /// It was made by a workflow of its repository.
    pub by_workflow: bool,
}

impl PullHead {
    /// What may run as its code is checked out.
    fn hooks(&self, going: &Start) -> Hooks {
        match self.by {
            Some(_) => Hooks::Off,
            None => going.hooks,
        }
    }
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
    going: &Start,
) -> anyhow::Result<Made> {
    let repo = Path::new(&project.path);
    let root = worktrees_root(repo)?;
    let n = from.number;
    let head = match (from.kind, head) {
        (GithubKind::Issue, _) => {
            return from_default_branch(repo, &root, &format!("issue-{n}"), going).await;
        }
        (GithubKind::Pull, Some(head)) => head,
        (GithubKind::Pull, None) => anyhow::bail!("pull request #{n} came without its head"),
    };
    let base = format!("origin/{}", head.base);
    // Explicit destinations, so a clone that fetches only one branch still gets these.
    let spec = |branch| format!("+refs/heads/{branch}:refs/remotes/origin/{branch}");
    let base_spec = spec(&head.base);
    if head.cross_repo {
        return from_pull_ref(repo, &root, n, head, (base_spec, base), going).await;
    }
    let remote = format!("origin/{}", head.branch);
    let specs = [spec(&head.branch), base_spec.clone()];
    if let Some(said) = going.fetch(try_fetch(repo, &specs)).await? {
        // A merged pull request's branch is usually deleted; GitHub keeps its head under
        // `refs/pull`. Any other refusal is passed on, so an open pull request's session never
        // ends up on a `pr-<n>` whose pushes miss the pull request.
        if !remote_branch_missing(repo, &head.branch).await {
            return Err(FetchFailed(said).into());
        }
        return from_pull_ref(repo, &root, n, head, (base_spec, base), going).await;
    }
    let _turn = going.adding().await;
    if !branch_exists(repo, &head.branch).await? {
        let new = (head.branch.clone(), free_folder(&root, &head.branch));
        return add_new(repo, head.hooks(going), "--track", new, &remote, base).await;
    }
    if !checked_out(repo, &head.branch).await? && catch_up(repo, &head.branch).await? {
        let path = free_folder(&root, &head.branch);
        let add = ["worktree", "add", path_text(&path)?, &head.branch];
        check_out(repo, head.hooks(going), &add).await?;
        return Ok(Made {
            path,
            branch: head.branch.clone(),
            base,
            made_branch: false,
        });
    }
    let new = free_branch(repo, &root, &format!("pr-{n}")).await?;
    add_new(repo, head.hooks(going), "--track", new, &remote, base).await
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
pub async fn create_for_issues(
    project: &Project,
    numbers: &[u32],
    going: &Start,
) -> anyhow::Result<Made> {
    let repo = Path::new(&project.path);
    let root = worktrees_root(repo)?;
    from_default_branch(repo, &root, &issues_branch(numbers), going).await
}

/// A worktree on a new branch `name`, or `name-2` and on, from the default branch.
async fn from_default_branch(
    repo: &Path,
    root: &Path,
    name: &str,
    going: &Start,
) -> anyhow::Result<Made> {
    let base = base(repo, going).await?;
    let _turn = going.adding().await;
    let new = free_branch(repo, root, name).await?;
    add_new(repo, going.hooks, NO_TRACK, new, &base.clone(), base).await
}

/// A new `pr-<n>` at the pull request's head as GitHub keeps it, `refs/pull/<n>/head`.
async fn from_pull_ref(
    repo: &Path,
    root: &Path,
    n: u32,
    head: &PullHead,
    (base_spec, base): (String, String),
    going: &Start,
) -> anyhow::Result<Made> {
    let mut turn = going.adding().await;
    let (branch, path) = free_branch(repo, root, &format!("pr-{n}")).await?;
    let specs = [
        format!("+refs/pull/{n}/head:refs/heads/{branch}"),
        base_spec,
    ];
    if let Some(said) = going.fetch(try_fetch(repo, &specs)).await? {
        return Err(FetchFailed(said).into());
    }
    turn.goes_on();
    let add = ["worktree", "add", path_text(&path)?, &branch];
    check_out(repo, head.hooks(going), &add).await?;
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

pub(crate) async fn is_ancestor(repo: &Path, ancestor: &str, of: &str) -> anyhow::Result<bool> {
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

pub(crate) async fn rev(repo: &Path, name: &str) -> anyhow::Result<String> {
    git::text(repo, &["rev-parse", "--verify", name]).await
}

pub(crate) fn worktrees_root(repo: &Path) -> anyhow::Result<PathBuf> {
    let name = repo.file_name().context("the project folder has no name")?;
    Ok(repo
        .parent()
        .context("the project folder has no parent folder")?
        .join(WORKTREES)
        .join(name))
}

pub(crate) fn path_text(path: &Path) -> anyhow::Result<&str> {
    path.to_str()
        .context("the worktree folder is not valid text")
}

/// `name`, or `name-2` and on, whichever is neither a branch nor a folder yet.
pub(crate) async fn free_branch(
    repo: &Path,
    root: &Path,
    name: &str,
) -> anyhow::Result<(String, PathBuf)> {
    Ok(free_among(&branches(repo).await?, root, name))
}

/// `free_branch` where these are all the branches there are.
pub(crate) fn free_among(branches: &[String], root: &Path, name: &str) -> (String, PathBuf) {
    let name = outside_others(branches, name);
    numbered(&name)
        .map(|branch| (root.join(branch.replace('/', "-")), branch))
        .find(|(path, branch)| !path.exists() && !taken(branches, branch))
        .map(|(path, branch)| (branch, path))
        .expect("the numbered names never run out")
}

/// `free_among` for a folder that is there already. `besides` is the branch that gets the name,
/// which is not in its own way.
pub(crate) fn free_name(branches: &[String], name: &str, besides: Option<&str>) -> String {
    let mut others = branches.to_vec();
    others.retain(|branch| Some(branch.as_str()) != besides);
    let name = outside_others(&others, name);
    numbered(&name)
        .find(|branch| !taken(&others, branch))
        .expect("the numbered names never run out")
}

/// `topic-a` for `topic/a` where there is a branch `topic`, which leaves no room for branches
/// under it.
fn outside_others(branches: &[String], name: &str) -> String {
    let mut name = name.to_owned();
    while let Some((slash, _)) = name.match_indices('/').find(|(slash, _)| {
        let above = name[..*slash].to_lowercase();
        branches.iter().any(|branch| branch.to_lowercase() == above)
    }) {
        name.replace_range(slash..=slash, "-");
    }
    name
}

/// Whether a new branch of this name would meet one already there. Windows keeps a branch in a
/// file of its name, so `fix` and `Fix` are one branch there, and `fix` cannot sit beside
/// `fix/a`.
fn taken(branches: &[String], name: &str) -> bool {
    let name = name.to_lowercase();
    let under = format!("{name}/");
    branches.iter().any(|branch| {
        let branch = branch.to_lowercase();
        branch == name || branch.starts_with(&under)
    })
}

/// Whether two names are one branch here. Where files go by any spelling, `git switch TOPIC` is on
/// the branch `topic` and says `TOPIC`.
pub(crate) async fn same_name(repo: &Path, a: &str, b: &str) -> anyhow::Result<bool> {
    // What the repository goes by matters only between names that differ in nothing else.
    if a == b || a.to_lowercase() != b.to_lowercase() {
        return Ok(a == b);
    }
    let args = ["config", "--type=bool", "core.ignorecase"];
    // Exits 1 when it is not set.
    let said = git::run_unless(repo, &args, 1).await?;
    Ok(said.is_some_and(|said| said.trim_ascii() == b"true"))
}

pub(crate) async fn branches(repo: &Path) -> anyhow::Result<Vec<String>> {
    let args = ["for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"];
    let names = String::from_utf8_lossy(&git::run(repo, &args).await?).into_owned();
    Ok(names.lines().map(str::to_owned).collect())
}

pub(crate) fn free_folder(root: &Path, branch: &str) -> PathBuf {
    let name = branch.replace('/', "-");
    numbered(&name)
        .map(|name| root.join(name))
        .find(|path| !path.exists())
        .expect("the numbered names never run out")
}

pub(crate) async fn checked_out(repo: &Path, branch: &str) -> anyhow::Result<bool> {
    let list = git::run(repo, &["worktree", "list", "--porcelain"]).await?;
    for line in String::from_utf8_lossy(&list).lines() {
        if let Some(used) = line.trim_end().strip_prefix("branch refs/heads/")
            && same_name(repo, used, branch).await?
        {
            return Ok(true);
        }
    }
    Ok(false)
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
    Ok(Some(last_line(&output.stderr)))
}

fn last_line(stderr: &[u8]) -> String {
    String::from_utf8_lossy(stderr)
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| {
            line.strip_prefix("fatal: ")
                .or_else(|| line.strip_prefix("error: "))
                .unwrap_or(line)
        })
        .unwrap_or("git gave no reason.")
        .to_owned()
}

/// Whether `origin` answers that it has no such branch.
async fn remote_branch_missing(repo: &Path, branch: &str) -> bool {
    let reference = format!("refs/heads/{branch}");
    // `--exit-code` makes git exit 2 when the remote answered without a matching ref.
    let args = ["ls-remote", "--exit-code", "origin", &reference];
    let asked = git::output_within(repo, &args, FETCH_TIMEOUT).await;
    asked.is_ok_and(|output| output.status.code() == Some(2))
}

/// `origin`'s default branch, fetched first; the current branch when there is no `origin`.
async fn base(repo: &Path, going: &Start) -> anyhow::Result<String> {
    let origin = git::output(repo, &["remote", "get-url", "origin"]).await?;
    if origin.status.success()
        && let Some(remote_head) = origin_head(repo).await?
    {
        let branch = remote_head.strip_prefix("origin/").unwrap_or(&remote_head);
        // A failed fetch leaves the local copy of the remote branch, which is still a base.
        let fetch = async {
            match git::output_within(repo, &["fetch", "origin", branch], FETCH_TIMEOUT).await {
                Ok(fetch) if fetch.status.success() => {}
                Ok(fetch) => tracing::info!(
                    "fetching {branch} failed: {}",
                    String::from_utf8_lossy(&fetch.stderr).trim()
                ),
                Err(err) => tracing::info!("{err:#}"),
            }
        };
        going.fetch_once(fetch).await;
        return Ok(remote_head);
    }
    git::current_branch(repo)
        .await
        .context("the project folder has no current branch")
}

/// What is in the project folder and not on its remote.
pub(crate) async fn own_work(repo: &Path) -> anyhow::Result<OwnWork> {
    let remotes = git::run(repo, &["remote"]).await?;
    let has_remote = !remotes.trim_ascii().is_empty();
    let commits = if has_remote {
        let args = ["rev-list", "--count", "HEAD", "--not", "--remotes"];
        git::text(repo, &args).await?.parse()?
    } else {
        0
    };
    let args = ["status", "--porcelain", "-z", "--no-renames"];
    let status = git::run_within(repo, &args, STATUS_TIMEOUT).await?;
    let files = status.iter().filter(|byte| **byte == 0).count();
    Ok(OwnWork {
        has_remote,
        commits,
        files: files.try_into()?,
    })
}

/// What the work in a worktree of `repo` is compared with, as far as this PC knows.
pub(crate) async fn known_base(repo: &Path) -> anyhow::Result<Option<String>> {
    Ok(match origin_head(repo).await? {
        Some(head) => Some(head),
        None => git::current_branch(repo).await,
    })
}

/// What the main branch can be called, as far as this PC knows.
pub(crate) async fn main_names(repo: &Path) -> anyhow::Result<Vec<String>> {
    Ok(match origin_head(repo).await? {
        Some(head) => vec![head.trim_start_matches("origin/").to_owned()],
        None => vec!["main".into(), "master".into()],
    })
}

/// The main branch as it is on this PC, whatever a remote has.
pub(crate) async fn main_here(repo: &Path) -> anyhow::Result<String> {
    for name in main_names(repo).await? {
        if branch_exists(repo, &name).await? {
            return Ok(name);
        }
    }
    let on = git::branch(repo).await;
    on.context("the project has no main branch, and its folder is on none")
}

/// `origin`'s default branch as last fetched, such as `origin/main`.
pub(crate) async fn origin_head(repo: &Path) -> anyhow::Result<Option<String>> {
    let args = ["symbolic-ref", "--short", "refs/remotes/origin/HEAD"];
    let head = git::output(repo, &args).await?;
    let name = || String::from_utf8_lossy(&head.stdout).trim().to_owned();
    Ok(head.status.success().then(name))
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

/// `name`, `name-2`, `name-3` and on.
fn numbered(name: &str) -> impl Iterator<Item = String> {
    std::iter::once(name.to_owned()).chain((2..).map(move |n| format!("{name}-{n}")))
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

/// What the session's branch is called after `git branch -m`; `None` while it has the name the
/// session knows. Read from the worktree's own HEAD log: a branch's log goes along to its copies
/// and stays with it for the next session, so it cannot say whose branch it is.
pub async fn renamed(session: &Session) -> Option<String> {
    let worktree = made_by_feresa(session)?;
    let folder = Path::new(&session.workdir);
    let Ok(Found::Listed(_)) = find(folder).await else {
        return None;
    };
    let log = git::run(folder, &["reflog", "show", "--format=%gs", "HEAD", "--"])
        .await
        .ok()?;
    let log = String::from_utf8_lossy(&log);
    let mut name = worktree.branch.as_str();
    for line in log.lines().rev() {
        if let Some((from, to)) = line
            .strip_prefix("Branch: renamed refs/heads/")
            .and_then(|names| names.split_once(" to refs/heads/"))
            && from == name
        {
            name = to;
        }
    }
    (name != worktree.branch).then(|| name.to_owned())
}

/// How much of a session's own work another device has had.
#[derive(Debug, Clone, PartialEq)]
pub enum Sent {
    Nothing,
    /// The commits up to this one; something here is not as it was sent.
    UpTo(String),
    /// All the worktree holds, on top of this commit. The session's branch can still have others,
    /// when the worktree was on another one.
    All(String),
}

/// What a delete would lose, as the owner is told it and item by item.
pub struct Survey {
    pub check: WorktreeCheck,
    pub losses: Losses,
}

/// Each thing a delete would lose, so one that turned up later is told apart.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Losses {
    /// Paths changed and not committed.
    files: HashSet<String>,
    /// Commits only the worktree has.
    loose: HashSet<String>,
    /// The branch's commits that are on neither its base nor a remote.
    branch: HashSet<String>,
    unmerged: bool,
    /// The pull requests Feresa would not merge any more.
    pub(crate) merging: Vec<u32>,
}

impl Losses {
    /// For a folder whose branch stays.
    pub(crate) fn is_empty(&self) -> bool {
        self.files.is_empty() && self.loose.is_empty()
    }

    /// The files and commits, in no order.
    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.files.iter().chain(&self.loose).map(String::as_str)
    }

    /// Adds what a folder holds that goes too, and whose branch stays.
    pub(crate) fn add(&mut self, folder: Losses) {
        self.files.extend(folder.files);
        self.loose.extend(folder.loose);
    }

    /// Adds files and folders named as in `folder`.
    pub(crate) fn add_files(&mut self, folder: &Path, names: &[String]) {
        self.files
            .extend(names.iter().map(|name| spelled(&folder.join(name))));
    }
}

impl Survey {
    /// Adds what a repository inside the folder holds.
    pub(crate) fn add(&mut self, inner: Survey) {
        self.losses.add(inner.losses);
        self.check.uncommitted = many(&self.losses.files);
        self.check.unbranched = many(&self.losses.loose);
    }
}

/// A path the same whether git or Windows told of it.
fn spelled(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\")
}

/// What deleting the session would lose; `None` when nothing is left of its worktree and branch,
/// or Feresa did not make them. What was `sent` is not lost; with all of it sent, only what sits in
/// the worktree without being part of the session's own work counts.
pub async fn survey(session: &Session, sent: &Sent) -> Result<Option<Survey>, RpcError> {
    let folder = [PathBuf::from(&session.workdir)];
    let looked = patiently(&folder, |_| look(session, sent)).await;
    only(looked).map_err(|err| unreadable(&session.workdir, &err))
}

/// Looks at each folder, and again at those git could not read, as what kept it from that may
/// pass. They share the waits, since many can be broken for good.
async fn patiently<T, F: Future<Output = anyhow::Result<T>>>(
    folders: &[PathBuf],
    look: impl Fn(PathBuf) -> F,
) -> Vec<anyhow::Result<T>> {
    let mut looked = Vec::new();
    let mut too_slow = Vec::new();
    for folder in folders {
        let began = Instant::now();
        looked.push(look(folder.clone()).await);
        too_slow.push(began.elapsed() >= LOOK_AGAIN_WITHIN);
    }
    // From here, as the first looks at many folders take long by themselves.
    let began = Instant::now();
    for pause in LOOK_AGAIN {
        let mut all = looked.iter().zip(&too_slow);
        if all.all(|(looked, too_slow)| looked.is_ok() || *too_slow)
            || began.elapsed() >= LOOK_AGAIN_WITHIN
        {
            break;
        }
        tokio::time::sleep(pause).await;
        reached(Moment::Retry).await;
        for ((folder, looked), too_slow) in folders.iter().zip(&mut looked).zip(&too_slow) {
            if let Err(err) = looked
                && !too_slow
                && began.elapsed() < LOOK_AGAIN_WITHIN
            {
                tracing::warn!("checking {} again: {err:#}", folder.display());
                *looked = look(folder.clone()).await;
            }
        }
    }
    looked
}

fn only<T>(looked: Vec<anyhow::Result<T>>) -> anyhow::Result<T> {
    let mut looked = looked.into_iter();
    looked.next().context("nothing was looked at")?
}

fn unreadable(folder: &str, err: &anyhow::Error) -> RpcError {
    tracing::error!("checking the worktree {folder} failed: {err:#}");
    unavailable(format!(
        "Git could not read the worktree in {folder}, so Feresa cannot tell what deleting it would lose: {err:#}"
    ))
}

async fn look(session: &Session, sent: &Sent) -> anyhow::Result<Option<Survey>> {
    let Some(worktree) = made_by_feresa(session) else {
        return Ok(None);
    };
    let folder = Path::new(&session.workdir);
    let (repo, listed) = match find(folder).await? {
        Found::Gone => return Ok(None),
        Found::Listed(repo) => (repo, true),
        Found::Leftover(repo) => (repo, false),
    };
    let worktrees = worktrees_of(&repo).await?;
    let key = path_key(folder);
    let mut losses = Losses::default();
    if listed {
        losses = held_only_by(folder, matches!(sent, Sent::All(_)), &worktrees).await?;
    } else if let Some(gone) = worktrees.iter().find(|other| other.key == key)
        && commit_exists(&repo, &gone.head).await?
    {
        // The folder went without git, whose record still keeps what a detached HEAD made.
        losses.loose = commits(&repo, &[&[gone.head.as_str()][..], &ELSEWHERE].concat()).await?;
    }
    // Git never deletes a branch another worktree is on.
    let there = branch_exists(&repo, &worktree.branch).await?
        && !worktrees
            .iter()
            .any(|other| other.key != key && other.branch.as_ref() == Some(&worktree.branch));
    if !there && losses.is_empty() {
        return Ok(None);
    }
    if there {
        let had = match sent {
            Sent::UpTo(head) | Sent::All(head) => Some(head.as_str()),
            Sent::Nothing => None,
        };
        let (unpushed, merged) = branch_state(&repo, &worktree.branch, &worktree.base, had).await?;
        losses.branch = unpushed;
        losses.unmerged = !merged;
    }
    let branch = if there { worktree.branch.as_str() } else { "" };
    let mut survey = folder_survey(folder, branch.to_owned(), losses);
    survey.check.branch_kept = false;
    Ok(Some(survey))
}

/// The files and commits that would go with a worktree's folder. With `sent`, its own are on
/// another device too.
async fn held_only_by(folder: &Path, sent: bool, worktrees: &[Entry]) -> anyhow::Result<Losses> {
    let mut losses = Losses::default();
    // Agents make worktrees of their own inside the session's, which go with it, and which
    // `git status` does not show where they are ignored.
    let inside = format!("{}/", path_key(folder));
    let nested = worktrees
        .iter()
        .filter(|other| other.key.starts_with(&inside) && other.path.join(".git").exists());
    let own = (!sent).then_some(folder);
    for folder in own.into_iter().chain(nested.map(|other| &*other.path)) {
        uncommitted_in(folder, &mut losses).await?;
        losses.loose.extend(unbranched_in(folder).await?);
    }
    Ok(losses)
}

/// What removing a worktree a session made besides its own would lose. Its branch stays.
pub(crate) async fn survey_folder(folder: &Path) -> anyhow::Result<Survey> {
    only(survey_folders(&[folder.to_path_buf()]).await)
}

/// `survey_folder` for each of them.
pub(crate) async fn survey_folders(folders: &[PathBuf]) -> Vec<anyhow::Result<Survey>> {
    patiently(folders, look_at_worktree).await
}

async fn look_at_worktree(folder: PathBuf) -> anyhow::Result<Survey> {
    let folder = folder.as_path();
    let worktrees = worktrees_of(&main_repo(folder).await?).await?;
    let key = path_key(folder);
    let entry = worktrees.iter().find(|entry| entry.key == key);
    let entry = entry.context("git does not know the worktree")?;
    let losses = held_only_by(folder, false, &worktrees).await?;
    let branch = entry.branch.clone().unwrap_or_default();
    Ok(folder_survey(folder, branch, losses))
}

/// What deleting each repository or worktree found in a session's temp folder would lose.
pub(crate) async fn survey_repos(repos: &[PathBuf]) -> Vec<anyhow::Result<Survey>> {
    patiently(repos, look_at_repo).await
}

pub(crate) async fn survey_repo(repo: &Path) -> anyhow::Result<Survey> {
    only(survey_repos(&[repo.to_path_buf()]).await)
}

async fn look_at_repo(folder: PathBuf) -> anyhow::Result<Survey> {
    let folder = folder.as_path();
    let mut losses = Losses::default();
    uncommitted_in(folder, &mut losses).await?;
    losses.loose.extend(if folder.join(".git").is_dir() {
        commits_of_clone(folder).await?
    } else {
        unbranched_in(folder).await?
    });
    Ok(folder_survey(folder, String::new(), losses))
}

/// Whether the repository is in `folder` with every remote it has, and theirs, so that nothing in
/// it came from elsewhere.
pub(crate) async fn is_only_in(folder: &Path, repo: &Path) -> bool {
    let folder = path_key(folder);
    let within = |path: &Path| crate::made::holds(&folder, &path_key(path));
    let mut seen = HashSet::new();
    let mut left = vec![repo.to_path_buf()];
    while let Some(repo) = left.pop() {
        if !seen.insert(path_key(&repo)) {
            continue;
        }
        let Some(remotes) = remotes_of(&repo).await else {
            return false;
        };
        if !main_repo(&repo).await.is_ok_and(|main| within(&main)) {
            return false;
        }
        for remote in remotes {
            let path = repo.join(&remote);
            // One in a folder that is gone by now can only be told by its text.
            let told = Path::new(&remote).is_absolute() && !remote.contains("..");
            if !within(&path) || !(told || path.exists()) {
                return false;
            }
            left.extend(path.exists().then_some(path));
        }
    }
    true
}

/// `None` when git cannot tell.
async fn remotes_of(repo: &Path) -> Option<Vec<String>> {
    let names = r"^remote\..*\.(url|pushurl)$";
    let args = ["config", "--local", "-z", "--get-regexp", names];
    let output = git::output(repo, &args).await.ok()?;
    match output.status.code() {
        Some(0) => String::from_utf8_lossy(&output.stdout)
            .split_terminator('\0')
            .map(|entry| Some(entry.split_once('\n')?.1.to_owned()))
            .collect(),
        // Git's answer when nothing matches.
        Some(1) => Some(Vec::new()),
        _ => None,
    }
}

pub(crate) fn nothing_in(folder: &Path) -> Survey {
    folder_survey(folder, String::new(), Losses::default())
}

fn folder_survey(folder: &Path, branch: String, losses: Losses) -> Survey {
    Survey {
        check: WorktreeCheck {
            path: folder.to_string_lossy().into_owned(),
            branch,
            uncommitted: many(&losses.files),
            unbranched: many(&losses.loose),
            unpushed: many(&losses.branch),
            merged: !losses.unmerged,
            branch_kept: true,
        },
        losses,
    }
}

fn many(items: &HashSet<String>) -> u32 {
    u32::try_from(items.len()).unwrap_or(u32::MAX)
}

/// Adds the files not committed in `folder`, and what the repositories inside it hold: git's
/// status has one line for a changed submodule or a clone, whatever is in it. Copies Feresa put
/// there that nobody changed are left out.
async fn uncommitted_in(folder: &Path, losses: &mut Losses) -> anyhow::Result<()> {
    let args = [
        "status",
        "--porcelain",
        "-z",
        // A renamed file would otherwise be a path no earlier status had.
        "--no-renames",
        // Each file of a new folder, which git otherwise names only as the folder.
        "--untracked-files=all",
        "--ignore-submodules=none",
    ];
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let printed = finished(&folder, &args).await?;
        let untracked = printed
            .split('\0')
            .filter_map(|entry| entry.strip_prefix("?? "));
        let copies = copied::untouched(&folder, untracked.map(str::to_owned).collect()).await;
        // The path follows two letters of state and a space.
        for path in printed.split('\0').filter_map(|entry| entry.get(3..)) {
            if copies.contains(path) {
                continue;
            }
            let path = folder.join(path);
            losses.files.insert(spelled(&path));
            let git = path.join(".git");
            if git.is_dir() {
                losses.loose.extend(commits_of_clone(&path).await?);
            }
            // A submodule has a `.git` file; its commits are counted with the worktree's.
            if git.exists() {
                folders.push(path);
            }
        }
    }
    Ok(())
}

/// What git ignores in the folder, files first; a folder ends in a slash and stands for all in it.
pub(crate) async fn ignored_in(folder: &Path) -> anyhow::Result<Vec<String>> {
    let args = [
        "status",
        "--porcelain",
        "-z",
        "--ignored",
        "--untracked-files=normal",
    ];
    let printed = finished(folder, &args).await?;
    let ignored = printed
        .split('\0')
        .filter_map(|entry| entry.strip_prefix("!! "));
    let mut ignored: Vec<String> = ignored.map(str::to_owned).collect();
    ignored.sort_by_key(|name| name.ends_with('/'));
    Ok(ignored)
}

/// Commits that go with a repository of its own inside the worktree, as no remote has them.
async fn commits_of_clone(clone: &Path) -> anyhow::Result<HashSet<String>> {
    let mut found = submodule_commits(clone).await?;
    // `--all` has only the newest stash.
    let stashes = finished(clone, &["stash", "list", "--format=%H"]).await?;
    let mut revisions: Vec<&str> = stashes.lines().collect();
    if commit_exists(clone, "HEAD").await? {
        revisions.push("HEAD");
    }
    revisions.extend(["--all", "--not", "--remotes"]);
    found.extend(commits(clone, &revisions).await?);
    Ok(found)
}

/// What git printed, once it finished well within the time a big worktree takes.
async fn finished(folder: &Path, args: &[&str]) -> anyhow::Result<String> {
    let output = git::output_within(folder, args, STATUS_TIMEOUT).await?;
    anyhow::ensure!(
        output.status.success(),
        "git {} failed: {}",
        args[0],
        last_line(&output.stderr)
    );
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Leaves out the commits that stay when a worktree goes.
const ELSEWHERE: [&str; 4] = ["--not", "--branches", "--remotes", "--tags"];

/// Commits only the worktree has: made on a detached HEAD, or in a submodule, whose repository
/// goes with the worktree, and on no remote.
async fn unbranched_in(folder: &Path) -> anyhow::Result<HashSet<String>> {
    let mut found = submodule_commits(folder).await?;
    if commit_exists(folder, "HEAD").await? {
        found.extend(commits(folder, &[&["HEAD"][..], &ELSEWHERE].concat()).await?);
    }
    Ok(found)
}

async fn submodule_commits(folder: &Path) -> anyhow::Result<HashSet<String>> {
    if !folder.join(".gitmodules").exists() {
        return Ok(HashSet::new());
    }
    let args = [
        "submodule",
        "foreach",
        "--quiet",
        "--recursive",
        "git rev-list HEAD --all --not --remotes --tags",
    ];
    let printed = finished(folder, &args).await?;
    Ok(printed.lines().map(str::to_owned).collect())
}

async fn commits(folder: &Path, revisions: &[&str]) -> anyhow::Result<HashSet<String>> {
    // The closing `--` keeps git from taking a branch for the file or folder of the same name.
    let args = [&["rev-list"][..], revisions, &["--"]].concat();
    let printed = git::text(folder, &args).await?;
    Ok(printed.lines().map(str::to_owned).collect())
}

/// The commits of the session's branch that are on neither its base nor a remote, and whether
/// the branch is merged into its base, here or on `origin` as last fetched, or without GitHub into
/// the main branch here. What is in `had`, the newest commit another device got, counts as both.
async fn branch_state(
    repo: &Path,
    branch: &str,
    base: &str,
    had: Option<&str>,
) -> anyhow::Result<(HashSet<String>, bool)> {
    let branch = format!("refs/heads/{branch}");
    let mut revisions = vec![branch.as_str(), "--not", "--remotes"];
    if commit_exists(repo, base).await? {
        revisions.push(base);
    }
    let mut had_all = false;
    if let Some(had) = had
        && commit_exists(repo, had).await?
    {
        revisions.push(had);
        had_all = is_ancestor(repo, &branch, had).await?;
    }
    let unpushed = commits(repo, &revisions).await?;
    if had_all {
        return Ok((unpushed, true));
    }
    // A session started on a detached HEAD has a bare commit as its base, which keeps nothing.
    for base in [
        format!("refs/heads/{base}"),
        format!("refs/remotes/{base}"),
        format!("refs/remotes/origin/{base}"),
    ] {
        if commit_exists(repo, &base).await? && is_ancestor(repo, &branch, &base).await? {
            return Ok((unpushed, true));
        }
    }
    let name = branch.trim_start_matches("refs/heads/");
    let is_in = is_in_main_here(repo, name).await.unwrap_or_else(|err| {
        tracing::warn!("cannot tell whether {name} is in the main branch here: {err:#}");
        false
    });
    Ok(if is_in {
        (HashSet::new(), true)
    } else {
        (unpushed, false)
    })
}

/// Whether all that HEAD brings is in `base` here or on `origin`, also by a squash or a rebase.
pub(crate) async fn holds_head(folder: &Path, base: &str) -> anyhow::Result<bool> {
    let mut found = false;
    for base in [
        format!("refs/heads/{base}"),
        format!("refs/remotes/{base}"),
        format!("refs/remotes/origin/{base}"),
    ] {
        if !commit_exists(folder, &base).await? {
            continue;
        }
        found = true;
        if holds(folder, &base, "HEAD").await? {
            return Ok(true);
        }
    }
    anyhow::ensure!(found, "there is no branch {base}");
    Ok(false)
}

/// Whether all work up to the commit is in `base`, also by a squash or a rebase. That a merge would
/// change nothing does not say so by itself: it also leaves out what the work took back after a part
/// of it was squashed, and a merge driver of the project can leave out anything.
async fn holds(folder: &Path, base: &str, commit: &str) -> anyhow::Result<bool> {
    if is_ancestor(folder, commit, base).await? {
        return Ok(true);
    }
    Ok(adds_nothing_to(folder, commit, base).await?
        && (is_same_in(folder, base, commit).await?
            || is_picked_into(folder, base, commit).await?))
}

/// Whether every file the work touched is in `base` as the work left it.
async fn is_same_in(folder: &Path, base: &str, commit: &str) -> anyhow::Result<bool> {
    let range = format!("{base}..{commit}");
    let work = format!("{base}...{commit}");
    // With `-c` a merge names only what it has from neither side.
    let log = ["log", "--no-show-signature", "-c", "--format="];
    let named = ["--name-only", "--no-renames", "-z", &range, "--"];
    let mut touched = names(folder, &[&log[..], &named].concat()).await?;
    let diff = ["diff", "--name-only", "--no-renames", "-z"];
    touched.extend(names(folder, &[&diff[..], &[&work, "--"]].concat()).await?);
    let differ = names(folder, &[&diff[..], &[base, commit, "--"]].concat()).await?;
    Ok(touched.is_disjoint(&differ))
}

async fn names(folder: &Path, args: &[&str]) -> anyhow::Result<HashSet<Vec<u8>>> {
    let printed = git::run(folder, args).await?;
    let names = printed
        .split(|byte| *byte == 0)
        .map(<[u8]>::trim_ascii_start);
    Ok(names
        .filter(|name| !name.is_empty())
        .map(<[u8]>::to_vec)
        .collect())
}

/// Whether `base` has a commit with the same changes as the whole work, or one for each of its
/// commits.
async fn is_picked_into(folder: &Path, base: &str, commit: &str) -> anyhow::Result<bool> {
    let from = git::text(folder, &["merge-base", base, commit]).await?;
    let tree = format!("{commit}^{{tree}}");
    let who = [
        "-c",
        "user.name=Feresa",
        "-c",
        "user.email=feresa@localhost",
    ];
    let squash = ["commit-tree", &tree, "-p", &from, "-m", "squashed"];
    let squashed = git::text(folder, &[&who[..], &squash].concat()).await?;
    if all_picked(folder, base, &squashed).await? {
        return Ok(true);
    }
    // `git cherry` leaves merges out, and with them what was changed in one.
    let range = format!("{base}..{commit}");
    let merges = commits(folder, &["--min-parents=2", &range]).await?;
    Ok(merges.is_empty() && all_picked(folder, base, commit).await?)
}

async fn all_picked(folder: &Path, base: &str, commit: &str) -> anyhow::Result<bool> {
    let marked = git::text(folder, &["cherry", base, commit]).await?;
    Ok(!marked.is_empty() && marked.lines().all(|line| line.starts_with('-')))
}

/// Whether merging the commit into `base` would change nothing.
async fn adds_nothing_to(folder: &Path, commit: &str, base: &str) -> anyhow::Result<bool> {
    let args = ["merge-tree", "--write-tree", "--no-messages", base, commit];
    let merged = git::output(folder, &args).await?;
    match merged.status.code() {
        Some(0) => {}
        // The two are in conflict.
        Some(1) => return Ok(false),
        _ => anyhow::bail!("git merge-tree failed: {}", last_line(&merged.stderr)),
    }
    let tree = git::run(folder, &["rev-parse", &format!("{base}^{{tree}}")]).await?;
    Ok(merged.stdout.trim_ascii() == tree.trim_ascii())
}

/// Whether the work up to the commit is in this branch as it is on this PC, also by a squash or a
/// rebase. Commits that change nothing can only be in it themselves.
pub(crate) async fn is_work_in(repo: &Path, commit: &str, branch: &str) -> anyhow::Result<bool> {
    let branch = format!("refs/heads/{branch}");
    if is_ancestor(repo, commit, &branch).await? {
        return Ok(true);
    }
    let work = format!("{branch}...{commit}");
    let changes = git::output(repo, &["diff", "--quiet", &work]).await?;
    Ok(changes.status.code() == Some(1) && holds(repo, &branch, commit).await?)
}

/// Whether the project has no GitHub, where work counts as merged once it is in the main branch on
/// this PC, and has this branch there.
pub(crate) async fn is_in_main_here(repo: &Path, branch: &str) -> anyhow::Result<bool> {
    if git::github_origin(repo).await.is_some() {
        return Ok(false);
    }
    let main = main_here(repo).await?;
    Ok(main != branch && is_work_in(repo, &format!("refs/heads/{branch}"), &main).await?)
}

pub(crate) async fn is_merged(folder: &Path, branch: &str, base: &str) -> anyhow::Result<bool> {
    Ok(branch_state(folder, branch, base, None).await?.1)
}

/// What the owner agreed to lose with a delete.
#[derive(Clone)]
pub enum Agreed {
    Nothing,
    /// These, and nothing that turned up since.
    Losses(Losses),
    /// Whatever there is, also what git cannot tell.
    Anything,
}

impl Agreed {
    /// Whether the owner knows that this pull request will not be merged.
    pub(crate) fn covers_merge(&self, number: u32) -> bool {
        match self {
            Agreed::Anything => true,
            Agreed::Losses(agreed) => agreed.merging.contains(&number),
            Agreed::Nothing => false,
        }
    }

    /// For a folder whose branch stays.
    pub(crate) fn covers(&self, losses: &Losses) -> bool {
        match self {
            Agreed::Anything => true,
            Agreed::Losses(agreed) => {
                losses.files.is_subset(&agreed.files) && losses.loose.is_subset(&agreed.loose)
            }
            Agreed::Nothing => losses.is_empty(),
        }
    }
}

/// Refuses a delete that would lose more than was agreed to, or whose losses git cannot tell.
pub async fn ensure_nothing_lost(
    session: &Session,
    sent: &Sent,
    delete_branch: bool,
    agreed: &Agreed,
) -> Result<(), RpcError> {
    if matches!(agreed, Agreed::Anything) {
        return Ok(());
    }
    let Some(Survey { check, losses }) = survey(session, sent).await? else {
        return Ok(());
    };
    let Agreed::Losses(agreed) = agreed else {
        if check.uncommitted > 0 {
            return Err(conflict(
                "This worktree has changes that are not committed.",
            ));
        }
        if check.unbranched > 0 {
            return Err(conflict(
                "This worktree has commits that are nowhere else, so deleting it would lose them.",
            ));
        }
        if delete_branch && !check.merged {
            return Err(conflict(format!(
                "The branch {} is not merged, so deleting it would lose its commits.",
                check.branch
            )));
        }
        return Ok(());
    };
    let new = if !losses.files.is_subset(&agreed.files) {
        "files that are not committed"
    } else if !losses.loose.is_subset(&agreed.loose)
        || delete_branch
            && losses.unmerged
            && !(agreed.unmerged && losses.branch.is_subset(&agreed.branch))
    {
        "commits"
    } else {
        return Ok(());
    };
    Err(conflict(format!(
        "It has {new} that were not there when Feresa checked. Delete it again to see all it would lose."
    )))
}

/// Removes the worktree Feresa made for the session, and its branch with `delete_branch`. A
/// session in the project folder, or in a worktree someone else made, keeps every file. Once
/// nothing more than `agreed` would be lost, no trouble git has keeps the worktree.
pub async fn remove(
    session: &Session,
    sent: &Sent,
    delete_branch: bool,
    agreed: &Agreed,
) -> Result<Removed, RpcError> {
    let Some(worktree) = made_by_feresa(session) else {
        return Ok(Removed::default());
    };
    ensure_nothing_lost(session, sent, delete_branch, agreed).await?;
    let folder = Path::new(&session.workdir);
    let repo = match find(folder).await {
        Ok(Found::Gone) => return Ok(Removed::default()),
        Ok(Found::Listed(repo) | Found::Leftover(repo)) => Some(repo),
        Err(err) if matches!(agreed, Agreed::Anything) => {
            tracing::warn!("deleting {} without git: {err:#}", session.workdir);
            project_repo(folder)
        }
        Err(err) => return Err(unreadable(&session.workdir, &err)),
    };
    let left = clear(repo.as_deref(), folder).await.map_err(|err| {
        tracing::error!("removing the worktree {} failed: {err:#}", session.workdir);
        unavailable(format!(
            "The worktree folder {} could not be deleted.",
            session.workdir
        ))
    })?;
    let branch_stays = match repo.filter(|_| delete_branch) {
        Some(repo) => delete_branch_of(&repo, &worktree.branch)
            .await
            .err()
            .map(|err| {
                tracing::error!("deleting the branch {} failed: {err:#}", worktree.branch);
                format!(
                    "The session is deleted, but its branch {} stays. Git said: {err:#}",
                    worktree.branch
                )
            }),
        None => None,
    };
    Ok(Removed { left, branch_stays })
}

/// Takes back a worktree just made for a session that will not be.
pub async fn discard(project: &Project, made: &Made, temps: &Path) {
    let repo = Path::new(&project.path);
    let gone = async {
        if let Some(left) = clear(Some(repo), &made.path).await? {
            delete_leftover(&left, &[temps]).await?;
        }
        if made.made_branch {
            delete_branch_of(repo, &made.branch).await?;
        }
        anyhow::Ok(())
    };
    if let Err(err) = gone.await {
        tracing::error!("taking back {} failed: {err:#}", made.path.display());
    }
}

#[derive(Debug, Default)]
pub struct Removed {
    /// The folder whose files are still there, for `delete_leftover`: the worktree's under the
    /// name it was set aside as, or its own while a program holds it.
    pub left: Option<PathBuf>,
    /// Tells the owner why the branch that was to go is still there.
    pub branch_stays: Option<String>,
}

pub(crate) async fn delete_branch_of(repo: &Path, branch: &str) -> anyhow::Result<()> {
    if !branch_exists(repo, branch).await? {
        return Ok(());
    }
    // `-d` measures against the project folder's HEAD, which can be behind the base the branch
    // was just found merged into.
    let output = git::output(repo, &["branch", "-D", branch]).await?;
    anyhow::ensure!(output.status.success(), last_line(&output.stderr));
    Ok(())
}

/// Takes the worktree folder out of the way and drops git's record of it, returning the folder
/// that is left to delete. Deleting the files of a big worktree takes many seconds and renaming it
/// takes none, so only a folder a program holds is deleted here. Git goes first then, from the main
/// repository, as Windows cannot delete the folder git is working in; what git refuses or does not
/// finish is deleted without it. Only a worktree folder under `.feresa-worktrees` is ever renamed.
async fn clear(repo: Option<&Path>, folder: &Path) -> anyhow::Result<Option<PathBuf>> {
    if project_of(folder).is_some()
        && let Some(aside) = move_aside(folder).await
    {
        if let Some(repo) = repo {
            forget_worktree(repo, folder).await;
        }
        return Ok(Some(aside));
    }
    if let Some(repo) = repo
        && forget_worktree(repo, folder).await
        && !folder.exists()
    {
        return Ok(None);
    }
    if !delete_folder(folder).await? {
        return Ok(Some(folder.to_path_buf()));
    }
    if let Some(repo) = repo {
        forget_worktree(repo, folder).await;
    }
    Ok(None)
}

/// Renames a folder to a `SET_ASIDE` name beside it. A process that ended a moment ago can still
/// hold it, so this is tried again for a short while; `None` when it is held still, or not there.
pub(crate) async fn move_aside(folder: &Path) -> Option<PathBuf> {
    const ATTEMPTS: u32 = 5;
    let aside = aside_of(folder)?;
    for attempt in 1..=ATTEMPTS {
        match std::fs::rename(folder, &aside) {
            Ok(()) => return Some(aside),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
            Err(err) if attempt == ATTEMPTS => {
                tracing::info!("{} could not be set aside: {err}", folder.display());
            }
            Err(_) => {
                tokio::time::sleep(RETRY_PAUSE).await;
                reached(Moment::Retry).await;
            }
        }
    }
    None
}

/// A free `SET_ASIDE` name beside the folder.
pub(crate) fn aside_of(folder: &Path) -> Option<PathBuf> {
    let name = format!("{SET_ASIDE}{}", folder.file_name()?.to_str()?);
    numbered(&name)
        .map(|name| folder.with_file_name(name))
        .find(|aside| !aside.exists())
}

/// Has git remove the worktree; also drops the record of one whose folder is gone. Whether git
/// did.
pub(crate) async fn forget_worktree(repo: &Path, folder: &Path) -> bool {
    let path = folder.to_string_lossy();
    // Forced twice, git also removes a locked worktree and one with submodules.
    let args = ["worktree", "remove", "--force", "--force", &path];
    match git::output_within(repo, &args, REMOVE_TIMEOUT).await {
        Ok(output) if output.status.success() => true,
        Ok(output) => {
            tracing::info!(
                "git did not remove the worktree {path}: {}",
                last_line(&output.stderr)
            );
            false
        }
        Err(err) => {
            tracing::warn!("git did not remove the worktree {path}: {err:#}");
            false
        }
    }
}

pub(crate) async fn main_repo(worktree: &Path) -> anyhow::Result<PathBuf> {
    let args = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
    Path::new(&git::text(worktree, &args).await?)
        .parent()
        .map(Path::to_path_buf)
        .context("the worktree's repository has no folder")
}

enum Found {
    /// Neither the folder nor the project it belonged to is there.
    Gone,
    /// Still one of the repository's worktrees.
    Listed(PathBuf),
    /// The folder is gone, or empty and no longer a worktree: a removal git finished except for
    /// the folder itself, which a process working in it held.
    Leftover(PathBuf),
}

/// Where the worktree folder stands, with the repository it belongs to. Fails when that cannot
/// be told, and so neither can what the folder still holds.
async fn find(folder: &Path) -> anyhow::Result<Found> {
    // Without its `.git` file git would answer for whatever repository holds the folder's
    // parent, so the repository is found from the layout.
    let repo = project_repo(folder);
    if !folder.exists() {
        return Ok(repo.map_or(Found::Gone, Found::Leftover));
    }
    let linked = folder.join(".git").exists();
    let Some(repo) = repo else {
        anyhow::ensure!(linked, "the project's repository is gone");
        return Ok(Found::Listed(main_repo(folder).await?));
    };
    match (listed(&repo, folder).await?, linked) {
        (true, true) => Ok(Found::Listed(repo)),
        (false, false) if std::fs::read_dir(folder)?.next().is_none() => Ok(Found::Leftover(repo)),
        (false, false) => anyhow::bail!("the folder is no longer a worktree but has files"),
        (true, false) => anyhow::bail!("the worktree has lost its .git file"),
        (false, true) => anyhow::bail!("{} does not know the worktree", repo.display()),
    }
}

fn project_repo(folder: &Path) -> Option<PathBuf> {
    project_of(folder).filter(|repo| git::is_repo(repo))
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

/// A worktree as git lists it.
struct Entry {
    path: PathBuf,
    key: String,
    head: String,
    /// The one it is on.
    branch: Option<String>,
}

async fn worktrees_of(repo: &Path) -> anyhow::Result<Vec<Entry>> {
    let list = git::run(repo, &["worktree", "list", "--porcelain"]).await?;
    let mut entries: Vec<Entry> = Vec::new();
    for line in String::from_utf8_lossy(&list).lines() {
        if let Some(path) = line.strip_prefix("worktree ") {
            entries.push(Entry {
                path: path.into(),
                key: path_key(Path::new(path)),
                head: String::new(),
                branch: None,
            });
        } else if let Some(entry) = entries.last_mut() {
            if let Some(head) = line.strip_prefix("HEAD ") {
                head.clone_into(&mut entry.head);
            } else if let Some(branch) = line.strip_prefix("branch refs/heads/") {
                entry.branch = Some(branch.to_owned());
            }
        }
    }
    Ok(entries)
}

pub(crate) async fn listed(repo: &Path, folder: &Path) -> anyhow::Result<bool> {
    let key = path_key(folder);
    Ok(worktrees_of(repo)
        .await?
        .iter()
        .any(|entry| entry.key == key))
}

/// Git writes `/` and may spell a folder otherwise than it was given; Windows paths ignore
/// case. A folder that is gone is spelled as its parent is.
pub(crate) fn path_key(path: &Path) -> String {
    let path = dunce::canonicalize(path)
        .ok()
        .or_else(|| {
            let parent = dunce::canonicalize(path.parent()?).ok()?;
            Some(parent.join(path.file_name()?))
        })
        .unwrap_or_else(|| path.to_path_buf());
    path.to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_lowercase()
}

pub(crate) async fn commit_exists(repo: &Path, name: &str) -> anyhow::Result<bool> {
    let commit = format!("{name}^{{commit}}");
    let output = git::output(repo, &["rev-parse", "--verify", "--quiet", &commit]).await?;
    Ok(output.status.success())
}

/// Deletes a worktree folder without git; only ever one under `.feresa-worktrees`. A process
/// that ended a moment ago can still hold it, so this is tried again for a short while; `false`
/// when something holds it still.
async fn delete_folder(folder: &Path) -> anyhow::Result<bool> {
    const ATTEMPTS: u32 = 10;
    anyhow::ensure!(
        project_of(folder).is_some(),
        "{} is not a worktree folder Feresa made",
        folder.display()
    );
    for attempt in 1..=ATTEMPTS {
        match delete_once(folder).await? {
            Ok(()) => return Ok(true),
            Err(err) if attempt == ATTEMPTS => {
                tracing::warn!("{} is still held: {err}", folder.display());
            }
            Err(_) => tokio::time::sleep(RETRY_PAUSE).await,
        }
    }
    Ok(false)
}

async fn delete_once(folder: &Path) -> anyhow::Result<std::io::Result<()>> {
    let doomed = folder.to_path_buf();
    let (done, deleted) = tokio::sync::oneshot::channel();
    // Not `spawn_blocking`: the runtime waits for those before the core can exit, and an update
    // would wait for every file of a big folder.
    std::thread::Builder::new()
        .name("delete-worktree".into())
        .spawn(move || {
            // First, so whatever stays behind no longer passes for a worktree.
            let _ = std::fs::remove_file(doomed.join(".git"));
            let _ = done.send(gone(std::fs::remove_dir_all(&doomed)));
        })?;
    Ok(deleted.await?)
}

/// Deletes a folder `remove` had to leave; `false` when it is still held. A folder that is a
/// worktree again, or a clone, is someone's new one, and stays. `ours` hold the sessions' temp
/// folders and those of the chats without a project.
pub async fn delete_leftover(folder: &Path, ours: &[&Path]) -> anyhow::Result<bool> {
    if is_set_aside(folder) || folder.parent().is_some_and(|it| ours.contains(&it)) {
        return Ok(delete_once(folder).await?.is_ok());
    }
    if project_of(folder).is_none() {
        return Ok(true);
    }
    let git = folder.join(".git");
    // A worktree has a `.git` file; a folder there is a repository of its own.
    if git.is_dir() {
        return Ok(true);
    }
    if git.exists() {
        let Some(repo) = project_repo(folder) else {
            return Ok(false);
        };
        if listed(&repo, folder).await? {
            return Ok(true);
        }
    }
    if folder.exists() && delete_once(folder).await?.is_err() {
        return Ok(false);
    }
    if let Some(repo) = project_repo(folder) {
        forget_worktree(&repo, folder).await;
    }
    Ok(true)
}

/// The folders of a project's deleted sessions whose files are still there.
pub fn set_aside_for(project: &Path) -> Vec<PathBuf> {
    worktrees_root(project).map_or_else(|_| Vec::new(), |root| set_aside_in(&root))
}

pub fn set_aside_in(root: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|folder| is_set_aside(folder))
        .collect()
}

pub(crate) fn is_set_aside(folder: &Path) -> bool {
    folder
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with(SET_ASIDE))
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
    let args = ["for-each-ref", "--format=%(upstream:lstrip=3)", &reference];
    if git::text(folder, &args).await? == worktree.branch {
        return Ok(None);
    }
    let slug = slug(title);
    if slug.is_empty() {
        return Ok(None);
    }
    let wanted = format!("{BRANCH_PREFIX}{slug}");
    for branch in numbered(&wanted) {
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
    let dated = branch.strip_prefix(BRANCH_PREFIX);
    let Some((stamp, suffix)) = dated.and_then(|rest| rest.split_at_checked(13)) else {
        return false;
    };
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    stamp
        .split_once('-')
        .is_some_and(|(day, time)| day.len() == 8 && digits(day) && digits(time))
        && (suffix.is_empty() || suffix.strip_prefix('-').is_some_and(digits))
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
    #[cfg(windows)]
    use crate::meanwhile::meanwhile;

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
            // Its check for upkeep after each commit starts two more programs.
            .args(["-c", "maintenance.auto=false"])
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
            chats: false,
            icon: None,
            created_ms: 0,
        }
    }

    async fn worktree_session(project: &Project) -> Session {
        let made = create(project, crate::store::now_ms(), false, &Start::alone())
            .await
            .unwrap();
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
            works_in: None,
            branch: Some(made.branch),
            pinned: false,
            archived: false,
            status: feresa_protocol::SessionStatus::Idle,
            waiting: None,
            unread: false,
            position: 0,
            pinned_position: None,
            issue: None,
            safe_to_remove: false,
            more_issues: Vec::new(),
            pull: None,
            place: feresa_protocol::SessionPlace::Here,
            epoch: 0,
            became: None,
            created_ms: 0,
            updated_ms: 0,
        }
    }

    async fn check(session: &Session) -> Result<Option<WorktreeCheck>, RpcError> {
        Ok(survey(session, &Sent::Nothing)
            .await?
            .map(|survey| survey.check))
    }

    async fn remove(session: &Session, branch: bool, force: bool) -> Result<Removed, RpcError> {
        let agreed = if force {
            Agreed::Anything
        } else {
            Agreed::Nothing
        };
        super::remove(session, &Sent::Nothing, branch, &agreed).await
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
    async fn a_branch_that_follows_the_title_runs_no_hook() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let session = worktree_session(&project).await;
        let hooks = folders.path().join("hooks");
        std::fs::create_dir(&hooks).unwrap();
        let its_hooks = ["config", "core.hooksPath", hooks.to_str().unwrap()];
        git_in(Path::new(&project.path), &its_hooks);
        let hook = hooks.join("reference-transaction");
        let ran = folders.path().join("ran");
        let to = ran.to_str().unwrap().replace('\\', "/");
        std::fs::write(&hook, format!("#!/bin/sh\necho x >> '{to}'\n")).unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .unwrap();
        git_in(Path::new(&session.workdir), &["branch", "another"]);
        assert!(ran.exists(), "the hook works");
        std::fs::remove_file(&ran).unwrap();

        let renamed = follow_title(&session, "Fix the login bug").await.unwrap();
        assert!(renamed.is_some());
        assert!(!ran.exists());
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
        let made = create_for(&project, &from, None, &Start::alone())
            .await
            .unwrap();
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
        let made = create_for_issues(&project, &[4, 2, 3], &Start::alone())
            .await
            .unwrap();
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

        let again = create_for_issues(&project, &[2, 3, 4], &Start::alone())
            .await
            .unwrap();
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
    async fn a_renamed_branch_is_followed_in_the_worktrees_own_log() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let repo = Path::new(&project.path);
        let session = worktree_session(&project).await;
        let workdir = Path::new(&session.workdir);
        let made = session.worktree.clone().unwrap().branch;
        assert_eq!(renamed(&session).await, None);
        git_in(workdir, &["branch", "-m", "feat/first"]);
        git_in(repo, &["branch", "-m", "feat/first", "feat/second"]);
        assert_eq!(renamed(&session).await.as_deref(), Some("feat/second"));
        // Also when something else has the old name now, or the worktree left the branch.
        git_in(repo, &["branch", &made]);
        git_in(workdir, &["switch", "-q", "--detach"]);
        assert_eq!(renamed(&session).await.as_deref(), Some("feat/second"));
        assert_eq!(renamed(&on_branch(&session, "feat/second")).await, None);
    }

    #[tokio::test]
    async fn a_branch_with_an_earlier_sessions_rename_in_its_log_is_not_this_sessions() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let repo = Path::new(&project.path);
        let session = worktree_session(&project).await;
        let workdir = Path::new(&session.workdir);
        let made = session.worktree.clone().unwrap().branch;
        git_in(repo, &["branch", "old"]);
        git_in(repo, &["branch", "-m", "old", "mine"]);
        let session = on_branch(&session, "old");
        git_in(workdir, &["switch", "-q", "mine"]);
        git_in(repo, &["branch", "-D", &made]);

        assert_eq!(renamed(&session).await, None);
        assert_eq!(check(&session).await.unwrap(), None);
        remove(&session, true, true).await.unwrap();
        assert!(!workdir.exists());
        assert!(branch_exists(repo, "mine").await.unwrap());
    }

    #[tokio::test]
    async fn commits_on_no_branch_are_not_lost_unasked() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let session = worktree_session(&project).await;
        let workdir = Path::new(&session.workdir);
        let made = session.worktree.clone().unwrap().branch;
        git_in(workdir, &["switch", "-q", "--detach"]);
        git_in(workdir, &["commit", "-q", "--allow-empty", "-m", "one"]);

        let found = check(&session).await.unwrap().unwrap();
        assert_eq!((found.branch.as_str(), found.unbranched), (&*made, 1));
        git_in(workdir, &["branch", "-D", &made]);
        let found = check(&session).await.unwrap().unwrap();
        assert_eq!((found.branch.as_str(), found.unbranched), ("", 1));
        let refused = remove(&session, false, false).await.unwrap_err();
        assert_eq!(refused.code, feresa_protocol::ErrorCode::Conflict);
        assert!(workdir.exists());
        remove(&session, false, true).await.unwrap();
        assert!(!workdir.exists());
    }

    #[tokio::test]
    async fn nothing_more_than_was_agreed_to_is_lost() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let session = worktree_session(&project).await;
        let workdir = Path::new(&session.workdir);
        let commit = || git_in(workdir, &["commit", "-q", "--allow-empty", "-m", "work"]);
        let told = async || {
            Agreed::Losses(
                survey(&session, &Sent::Nothing)
                    .await
                    .unwrap()
                    .unwrap()
                    .losses,
            )
        };

        let refused = async |agreed: &Agreed, what: &str| {
            let refused = super::remove(&session, &Sent::Nothing, true, agreed)
                .await
                .unwrap_err();
            assert!(refused.message.contains(what), "{refused:?}");
            assert!(workdir.exists());
        };

        // Merged when the owner was told, and not any more.
        let agreed = told().await;
        commit();
        refused(&agreed, "commits").await;

        // As many commits as before, but another one.
        let agreed = told().await;
        git_in(
            workdir,
            &["commit", "-q", "--amend", "--allow-empty", "-m", "other"],
        );
        refused(&agreed, "commits").await;
        ensure_nothing_lost(&session, &Sent::Nothing, false, &agreed)
            .await
            .unwrap();

        // A second file in a folder that is itself new.
        let folder = workdir.join("new");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("one.txt"), "new").unwrap();
        let agreed = told().await;
        std::fs::write(folder.join("two.txt"), "new").unwrap();
        refused(&agreed, "files").await;
        assert_eq!(check(&session).await.unwrap().unwrap().uncommitted, 2);

        // As many files as before, but another one.
        let agreed = told().await;
        std::fs::rename(folder.join("two.txt"), folder.join("three.txt")).unwrap();
        refused(&agreed, "files").await;

        let agreed = told().await;
        git_in(workdir, &["switch", "-q", "--detach"]);
        commit();
        refused(&agreed, "commits").await;

        // Losing less than was agreed to is fine, and so is a listed file changed further.
        let agreed = told().await;
        std::fs::remove_file(folder.join("one.txt")).unwrap();
        std::fs::write(folder.join("three.txt"), "newer").unwrap();
        super::remove(&session, &Sent::Nothing, true, &agreed)
            .await
            .unwrap();
        assert!(!workdir.exists());
    }

    #[tokio::test]
    async fn a_git_that_fails_for_a_moment_is_asked_again() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let session = worktree_session(&project).await;
        std::fs::write(Path::new(&session.workdir).join("new.txt"), "new").unwrap();
        let head = Path::new(&project.path).join(".git/HEAD");
        let good = std::fs::read(&head).unwrap();
        std::fs::write(&head, "broken").unwrap();

        let refused = check(&session).await.unwrap_err();
        assert!(refused.message.contains("fatal: "), "{refused:?}");

        let mend = move |moment| {
            if moment == Moment::Retry {
                std::fs::write(&head, &good).unwrap();
            }
        };
        let found = meanwhile(mend, check(&session)).await.unwrap().unwrap();
        assert_eq!(found.uncommitted, 1);
    }

    #[tokio::test]
    async fn repositories_git_cannot_read_are_asked_again_together() {
        let folders = tempfile::tempdir().unwrap();
        let repos = ["good", "broken", "for a moment", "broken too"].map(|name| {
            let repo = folders.path().join(name);
            std::fs::create_dir(&repo).unwrap();
            git_in(&repo, &["init", "-q"]);
            std::fs::write(repo.join("new.txt"), "new").unwrap();
            repo
        });
        let head = |at: usize| repos[at].join(".git").join("HEAD");
        let (mended, good) = (head(2), std::fs::read(head(2)).unwrap());
        for at in 1..4 {
            std::fs::write(head(at), "broken").unwrap();
        }
        let waits = std::rc::Rc::new(std::cell::Cell::new(0));
        let counted = waits.clone();
        let mend = move |moment| {
            if moment == Moment::Retry {
                counted.set(counted.get() + 1);
                std::fs::write(&mended, &good).unwrap();
            }
        };
        let found = meanwhile(mend, survey_repos(&repos)).await;
        assert_eq!(waits.get(), LOOK_AGAIN.len());
        let found: Vec<_> = found
            .into_iter()
            .map(|it| it.map(|survey| survey.check.uncommitted))
            .collect();
        for at in [0, 2] {
            assert_eq!(*found[at].as_ref().unwrap(), 1);
        }
        for at in [1, 3] {
            let err = format!("{:#}", found[at].as_ref().unwrap_err());
            assert!(err.contains("not a git repository"), "{err}");
        }
    }

    #[tokio::test]
    async fn work_in_a_clone_inside_the_worktree_counts() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let session = worktree_session(&project).await;
        let workdir = Path::new(&session.workdir);
        let clone = workdir.join("clone");
        std::fs::create_dir(&clone).unwrap();
        git_in(&clone, &["init", "-q"]);
        git_in(&clone, &["commit", "-q", "--allow-empty", "-m", "one"]);
        let told = async || {
            Agreed::Losses(
                survey(&session, &Sent::Nothing)
                    .await
                    .unwrap()
                    .unwrap()
                    .losses,
            )
        };

        assert_eq!(check(&session).await.unwrap().unwrap().unbranched, 1);
        let agreed = told().await;
        git_in(&clone, &["commit", "-q", "--allow-empty", "-m", "two"]);
        assert!(
            super::remove(&session, &Sent::Nothing, false, &agreed)
                .await
                .is_err()
        );
        let agreed = told().await;
        std::fs::write(clone.join("notes.txt"), "new").unwrap();
        assert!(
            super::remove(&session, &Sent::Nothing, false, &agreed)
                .await
                .is_err()
        );
        let agreed = told().await;
        super::remove(&session, &Sent::Nothing, false, &agreed)
            .await
            .unwrap();
        assert!(!workdir.exists());
    }

    #[tokio::test]
    async fn staging_a_rename_loses_nothing_new() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let session = worktree_session(&project).await;
        let workdir = Path::new(&session.workdir);
        std::fs::write(workdir.join("old.txt"), "the same words\n").unwrap();
        git_in(workdir, &["add", "."]);
        git_in(workdir, &["commit", "-q", "-m", "old"]);
        std::fs::rename(workdir.join("old.txt"), workdir.join("new.txt")).unwrap();
        let agreed = Agreed::Losses(
            survey(&session, &Sent::Nothing)
                .await
                .unwrap()
                .unwrap()
                .losses,
        );
        git_in(workdir, &["add", "-A"]);
        super::remove(&session, &Sent::Nothing, false, &agreed)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_branch_based_on_a_bare_commit_never_counts_as_merged() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let repo = Path::new(&project.path);
        git_in(repo, &["switch", "-q", "--detach"]);
        git_in(repo, &["commit", "-q", "--allow-empty", "-m", "loose"]);
        let session = worktree_session(&project).await;
        git_in(repo, &["switch", "-q", "main"]);

        assert!(!check(&session).await.unwrap().unwrap().merged);
        assert!(remove(&session, true, false).await.is_err());
        remove(&session, false, false).await.unwrap();
    }

    #[tokio::test]
    async fn an_unborn_branch_does_not_stop_the_delete() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let session = worktree_session(&project).await;
        let workdir = Path::new(&session.workdir);
        git_in(workdir, &["switch", "-q", "--orphan", "pages"]);
        remove(&session, true, false).await.unwrap();
        assert!(!workdir.exists());
    }

    #[tokio::test]
    async fn a_locked_worktree_and_one_with_submodules_delete() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let locked = worktree_session(&project).await;
        git_in(Path::new(&locked.workdir), &["worktree", "lock", "."]);
        remove(&locked, true, false).await.unwrap();
        assert!(!Path::new(&locked.workdir).exists());

        let library = folders.path().join("library");
        std::fs::create_dir_all(&library).unwrap();
        git_in(&library, &["-c", "init.defaultBranch=main", "init", "-q"]);
        git_in(&library, &["commit", "-q", "--allow-empty", "-m", "first"]);
        let session = worktree_session(&project).await;
        let workdir = Path::new(&session.workdir);
        git_in(
            workdir,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "-q",
                library.to_str().unwrap(),
                "library",
            ],
        );
        git_in(workdir, &["commit", "-q", "-m", "library"]);
        assert_eq!(check(&session).await.unwrap().unwrap().unbranched, 0);
        // Files not committed inside the submodule are told apart, not only that it changed.
        let library = workdir.join("library");
        std::fs::write(library.join("one.txt"), "new").unwrap();
        let told = survey(&session, &Sent::Nothing)
            .await
            .unwrap()
            .unwrap()
            .losses;
        std::fs::write(library.join("two.txt"), "new").unwrap();
        assert!(
            super::remove(&session, &Sent::Nothing, false, &Agreed::Losses(told))
                .await
                .is_err()
        );
        std::fs::remove_file(library.join("one.txt")).unwrap();
        std::fs::remove_file(library.join("two.txt")).unwrap();
        // A commit only the submodule's own repository has goes with the worktree.
        let inside = workdir.join("library");
        git_in(&inside, &["commit", "-q", "--allow-empty", "-m", "mine"]);
        git_in(workdir, &["commit", "-q", "-am", "library moves"]);
        assert_eq!(check(&session).await.unwrap().unwrap().unbranched, 1);
        git_in(&inside, &["reset", "-q", "--hard", "HEAD~1"]);
        git_in(workdir, &["commit", "-q", "-am", "library back"]);
        remove(&session, false, false).await.unwrap();
        assert!(!workdir.exists());
    }

    #[tokio::test]
    async fn a_worktree_git_cannot_read_deletes_only_when_forced() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let repo = Path::new(&project.path);

        // As a removal that was cut off leaves it.
        let cut = worktree_session(&project).await;
        let cut_dir = Path::new(&cut.workdir);
        let branch = cut.worktree.clone().unwrap().branch;
        std::fs::write(cut_dir.join("notes.txt"), "left").unwrap();
        std::fs::remove_file(cut_dir.join(".git")).unwrap();
        let refused = remove(&cut, false, false).await.unwrap_err();
        assert_eq!(refused.code, feresa_protocol::ErrorCode::Unavailable);
        assert!(cut_dir.exists());
        remove(&cut, true, true).await.unwrap();
        assert!(!cut_dir.exists());
        assert!(!listed(repo, cut_dir).await.unwrap());
        assert!(!branch_exists(repo, &branch).await.unwrap());

        // The project's folder was moved away.
        let orphan = worktree_session(&project).await;
        let orphan_dir = Path::new(&orphan.workdir);
        std::fs::rename(repo, folders.path().join("elsewhere")).unwrap();
        assert!(remove(&orphan, false, false).await.is_err());
        assert!(orphan_dir.exists());
        remove(&orphan, true, true).await.unwrap();
        assert!(!orphan_dir.exists());
    }

    #[tokio::test]
    async fn a_branch_checked_out_elsewhere_is_not_offered_and_does_not_stop_the_delete() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let repo = Path::new(&project.path);
        let session = worktree_session(&project).await;
        let workdir = Path::new(&session.workdir);
        let branch = session.worktree.clone().unwrap().branch;
        git_in(workdir, &["switch", "-q", "--detach"]);
        git_in(repo, &["switch", "-q", &branch]);

        assert_eq!(check(&session).await.unwrap(), None);
        let removed = remove(&session, true, false).await.unwrap();
        assert!(!workdir.exists());
        assert!(removed.branch_stays.unwrap().contains(&branch));
        assert!(branch_exists(repo, &branch).await.unwrap());
    }

    #[tokio::test]
    async fn work_in_a_worktree_inside_the_sessions_counts() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let session = worktree_session(&project).await;
        let workdir = Path::new(&session.workdir);
        std::fs::write(workdir.join(".gitignore"), "/agents/\n").unwrap();
        git_in(workdir, &["add", ".gitignore"]);
        git_in(workdir, &["commit", "-q", "-m", "ignore"]);
        git_in(
            workdir,
            &["worktree", "add", "-q", "--detach", "agents/one"],
        );
        let nested = workdir.join("agents").join("one");
        git_in(&nested, &["commit", "-q", "--allow-empty", "-m", "loose"]);
        std::fs::write(nested.join("notes.txt"), "new").unwrap();

        let found = check(&session).await.unwrap().unwrap();
        assert_eq!((found.uncommitted, found.unbranched), (1, 1));
        assert!(remove(&session, false, false).await.is_err());
        assert!(nested.exists());
    }

    #[tokio::test]
    async fn a_folder_that_lost_its_worktree_but_has_files_needs_force() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let session = worktree_session(&project).await;
        let workdir = Path::new(&session.workdir);
        std::fs::write(workdir.join("work.txt"), "mine").unwrap();
        std::fs::remove_file(workdir.join(".git")).unwrap();
        git_in(Path::new(&project.path), &["worktree", "prune"]);
        assert!(remove(&session, false, false).await.is_err());
        assert!(workdir.join("work.txt").exists());
        remove(&session, false, true).await.unwrap();
        assert!(!workdir.exists());
    }

    #[tokio::test]
    async fn commits_of_a_worktree_whose_folder_is_gone_are_not_lost_unasked() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let session = worktree_session(&project).await;
        let workdir = Path::new(&session.workdir);
        git_in(workdir, &["switch", "-q", "--detach"]);
        git_in(workdir, &["commit", "-q", "--allow-empty", "-m", "loose"]);
        std::fs::remove_dir_all(workdir).unwrap();
        assert_eq!(check(&session).await.unwrap().unwrap().unbranched, 1);
        assert!(remove(&session, false, false).await.is_err());
        remove(&session, false, true).await.unwrap();
    }

    #[tokio::test]
    async fn a_base_named_like_a_folder_can_be_checked() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        std::fs::create_dir(Path::new(&project.path).join("main")).unwrap();
        let session = worktree_session(&project).await;
        assert!(check(&session).await.unwrap().unwrap().merged);
    }

    #[tokio::test]
    async fn a_leftover_that_is_a_worktree_or_a_clone_again_stays() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let session = worktree_session(&project).await;
        let workdir = Path::new(&session.workdir);
        assert!(delete_leftover(workdir, &[]).await.unwrap());
        assert!(workdir.join(".git").exists());

        // Without git's record of it, it is what the delete left.
        std::fs::write(workdir.join(".git"), "gitdir: nowhere").unwrap();
        let root = Path::new(&project.path).join(".git").join("worktrees");
        std::fs::remove_dir_all(root).unwrap();
        assert!(delete_leftover(workdir, &[]).await.unwrap());
        assert!(!workdir.exists());

        std::fs::create_dir_all(workdir).unwrap();
        git_in(workdir, &["init", "-q"]);
        std::fs::write(workdir.join("work.txt"), "mine").unwrap();
        assert!(delete_leftover(workdir, &[]).await.unwrap());
        assert!(workdir.join("work.txt").exists());
    }

    #[tokio::test]
    async fn a_worktree_whose_folder_is_gone_still_gives_up_its_branch() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let repo = Path::new(&project.path);
        let session = worktree_session(&project).await;
        let workdir = Path::new(&session.workdir);
        let branch = session.worktree.clone().unwrap().branch;
        git_in(workdir, &["commit", "-q", "--allow-empty", "-m", "one"]);
        std::fs::remove_dir_all(workdir).unwrap();

        assert!(!check(&session).await.unwrap().unwrap().merged);
        assert!(remove(&session, true, false).await.is_err());
        remove(&session, true, true).await.unwrap();
        assert!(!branch_exists(repo, &branch).await.unwrap());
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
    #[tokio::test]
    async fn work_is_in_main_only_with_all_it_changed_and_took_back() {
        let temp = tempfile::tempdir().unwrap();
        let repo = project_in(temp.path());
        let repo = Path::new(&repo.path);
        let git = |args: &[&str]| git_in(repo, args);
        let lines = |first: &str, last: &str| {
            let between: String = (0..20).map(|n| format!("{n}\n")).collect();
            format!("{first}\n{between}{last}\n")
        };
        let commits = |file: &str, text: Option<&str>| {
            match text {
                Some(text) => std::fs::write(repo.join(file), text).unwrap(),
                None => std::fs::remove_file(repo.join(file)).unwrap(),
            }
            git(&["add", "-A"]);
            git(&["commit", "-q", "-m", file]);
        };
        let is_in = async || is_work_in(repo, "work", "main").await.unwrap();
        let squashes = || {
            git(&["switch", "-q", "main"]);
            git(&["merge", "-q", "--squash", "work"]);
            git(&["commit", "-q", "-m", "squashed"]);
        };
        git(&["branch", "-M", "main"]);
        commits("f", Some(&lines("a", "b")));
        commits("notes", Some("none\n"));
        let begins = |from: &str| {
            git(&["switch", "-q", "main"]);
            git(&["reset", "-q", "--hard", from]);
            git(&["switch", "-q", "-C", "work"]);
        };
        let goes_on = lines("A", "B").replace("\n10\n", "\nmain went on\n");
        let start = git(&["rev-parse", "main"]);
        let works = || {
            begins(&start);
            commits("f", Some(&lines("A", "B")));
            commits("extra", Some("extra\n"));
        };

        works();
        assert!(!is_in().await, "not merged at all");
        squashes();
        assert!(is_in().await, "squashed");
        commits("f", Some(&goes_on));
        assert!(is_in().await, "main went on in the same file");

        git(&["switch", "-q", "work"]);
        commits("f", Some(&lines("A", "b")));
        assert!(!is_in().await, "half of a file was put back after that");
        git(&["reset", "-q", "--hard", "HEAD~1"]);
        commits("extra", None);
        assert!(!is_in().await, "a file was deleted after that");

        works();
        git(&["switch", "-q", "main"]);
        commits("other", Some("main\n"));
        git(&["cherry-pick", "main..work"]);
        commits("f", Some(&goes_on));
        assert!(is_in().await, "rebased, and main went on");

        begins(&start);
        commits("notes", Some("the work's\n"));
        commits("kept", Some("kept\n"));
        git(&["switch", "-q", "main"]);
        commits("kept", Some("kept\n"));
        commits("notes", Some("main's\n"));
        commits(".gitattributes", Some("notes merge=ours\n"));
        git(&["config", "merge.ours.driver", "true"]);
        assert!(adds_nothing_to(repo, "work", "main").await.unwrap());
        assert!(!is_in().await, "a merge driver keeps main's notes");
    }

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

        // Held for the whole delete: git lets go of the worktree and its branch, and the folder
        // is left for later.
        let held = worktree_session(&project).await;
        let workdir = PathBuf::from(&held.workdir);
        let branch = held.worktree.clone().unwrap().branch;
        let mut sitter = sit_in(&workdir);
        let removed = remove(&held, true, false).await.unwrap();
        assert_eq!(removed.left.as_deref(), Some(workdir.as_path()));
        assert_eq!(removed.branch_stays, None);
        assert!(!listed(repo, &workdir).await.unwrap());
        assert!(!branch_exists(&branch));
        assert!(!delete_leftover(&workdir, &[]).await.unwrap());
        assert!(workdir.exists());
        sitter.kill().unwrap();
        sitter.wait().unwrap();
        assert!(delete_leftover(&workdir, &[]).await.unwrap());
        assert!(!workdir.exists());

        // Let go during the delete: the folder is set aside once the process has ended.
        let brief = worktree_session(&project).await;
        let workdir = PathBuf::from(&brief.workdir);
        let mut sitter = Some(sit_in(&workdir));
        let let_go = move |moment| {
            if moment == Moment::Retry
                && let Some(mut sitter) = sitter.take()
            {
                sitter.kill().unwrap();
                sitter.wait().unwrap();
            }
        };
        let removed = meanwhile(let_go, remove(&brief, false, true)).await;
        let left = removed.unwrap().left.unwrap();
        assert!(is_set_aside(&left));
        assert!(!workdir.exists());
        assert!(!listed(repo, &workdir).await.unwrap());
    }

    #[tokio::test]
    async fn a_worktree_is_set_aside_at_once_and_its_name_is_free_again() {
        let folders = tempfile::tempdir().unwrap();
        let project = project_in(folders.path());
        let repo = Path::new(&project.path);
        let session = worktree_session(&project).await;
        let workdir = Path::new(&session.workdir);
        let branch = session.worktree.clone().unwrap().branch;
        std::fs::write(workdir.join("notes.txt"), "mine").unwrap();
        // Git keeps its objects read-only, and a clone inside the worktree has its own.
        let clone = workdir.join("clone");
        std::fs::create_dir(&clone).unwrap();
        git_in(&clone, &["init", "-q"]);
        git_in(&clone, &["commit", "-q", "--allow-empty", "-m", "one"]);

        let left = remove(&session, true, true).await.unwrap().left.unwrap();
        assert!(!workdir.exists());
        assert_eq!(left.parent(), workdir.parent());
        assert!(left.join("notes.txt").exists());
        assert!(!listed(repo, workdir).await.unwrap());
        assert!(!branch_exists(repo, &branch).await.unwrap());

        // The same name can be used and deleted again before the first folder's files are gone.
        git_in(
            repo,
            &["worktree", "add", "-q", "-b", &branch, &session.workdir],
        );
        let second = remove(&session, true, false).await.unwrap().left.unwrap();
        assert_ne!(second, left);
        assert!(delete_leftover(&left, &[]).await.unwrap());
        assert!(!left.exists());
        assert!(second.exists());
        assert!(delete_leftover(&second, &[]).await.unwrap());
        assert!(!second.exists());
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
