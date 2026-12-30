//! Whose the commits in a repository are. The default branch's are the project's own; of the rest,
//! the ones a session brought with somebody else's pull request are kept by their ids, and for the
//! ones on a branch that was fetched GitHub says who pushed them.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use feresa_protocol::{GithubRepo, RpcError};
use futures_util::future::try_join_all;
use tokio::time::{Instant, timeout_at};

use crate::github::{self, Push};
use crate::guard::github_repo;
use crate::store::outside::{self as store, Pull, Whose};
use crate::{Core, git, worktrees};

const REMOTES: &str = "refs/remotes/";
const NO_COMMIT: &str = "0000000000000000000000000000000000000000";
const WORKFLOW: &str = "github-actions[bot]";
/// Git takes this many names in one call before Windows finds the line too long.
const MOST_NAMES: usize = 200;

/// The commit it names, and nothing when it names none or the folder is in no repository.
pub(super) async fn commit(folder: &Path, rev: &str) -> anyhow::Result<Option<String>> {
    let rev = format!("{rev}^{{commit}}");
    let args = ["rev-parse", "--verify", "--quiet", "--end-of-options", &rev];
    let said = git::output(folder, &args).await?;
    let id = || String::from_utf8_lossy(&said.stdout).trim().to_owned();
    Ok(said.status.success().then(id))
}

pub(super) async fn is_in(folder: &Path, commit: &str, of: &str) -> bool {
    if commit == of {
        return true;
    }
    let args = ["merge-base", "--is-ancestor", commit, of];
    let said = git::output(folder, &args).await;
    said.is_ok_and(|said| said.status.success())
}

/// The branch whose code is the project's own.
async fn base(folder: &Path) -> anyhow::Result<Option<String>> {
    if let Some(head) = worktrees::origin_head(folder).await?
        && let Some(id) = commit(folder, &format!("{REMOTES}{head}")).await?
    {
        return Ok(Some(id));
    }
    for branch in ["main", "master"] {
        if let Some(id) = commit(folder, &format!("refs/heads/{branch}")).await? {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

struct Commit {
    id: String,
    parents: Vec<String>,
}

/// What these have and the project's own code does not, newest first.
async fn beyond(folder: &Path, tips: &[String], without: &[String]) -> anyhow::Result<Vec<Commit>> {
    let mut found: Vec<Commit> = Vec::new();
    let mut seen = HashSet::new();
    for tips in tips.chunks(MOST_NAMES) {
        let mut args = vec!["rev-list", "--topo-order", "--parents", "--ignore-missing"];
        args.extend(tips.iter().map(String::as_str));
        args.push("--not");
        args.extend(without.iter().map(String::as_str));
        args.push("--");
        for line in git::text(folder, &args).await?.lines() {
            let mut ids = line.split(' ').map(str::to_owned);
            if let Some(id) = ids.next().filter(|id| !id.is_empty())
                && seen.insert(id.clone())
            {
                let parents = ids.collect();
                found.push(Commit { id, parents });
            }
        }
    }
    Ok(found)
}

/// The ones none of whose parents is among them: what has any of them has one of these.
fn roots(commits: &[&Commit]) -> Vec<String> {
    let all: HashSet<&str> = commits.iter().map(|it| it.id.as_str()).collect();
    let is_root = |it: &&&Commit| !it.parents.iter().any(|id| all.contains(id.as_str()));
    let roots = commits.iter().filter(is_root);
    roots.map(|it| it.id.clone()).collect()
}

/// A branch of a remote, as it was last fetched or pushed.
struct Branch {
    reference: String,
    tip: String,
    /// `None` for a remote that is not on GitHub.
    repo: Option<GithubRepo>,
    name: String,
}

/// The remotes by their names, each with its repository when that is on GitHub.
async fn remotes(folder: &Path) -> anyhow::Result<Vec<(String, Option<GithubRepo>)>> {
    let args = ["config", "--get-regexp", r"^remote\..*\.url$"];
    let urls = git::run_unless(folder, &args, 1).await?.unwrap_or_default();
    let mut remotes: Vec<(String, Option<GithubRepo>)> = Vec::new();
    for line in String::from_utf8_lossy(&urls).lines() {
        let Some((key, url)) = line.split_once(' ') else {
            continue;
        };
        let name = key.strip_prefix("remote.");
        let Some(name) = name.and_then(|name| name.strip_suffix(".url")) else {
            continue;
        };
        let repo = match super::code::repo_of(url) {
            // Git can have a short form of the address.
            None => {
                let whole = git::text(folder, &["remote", "get-url", name]).await;
                whole.ok().and_then(|url| super::code::repo_of(&url))
            }
            repo => repo,
        };
        remotes.push((name.to_owned(), repo));
    }
    Ok(remotes)
}

async fn origin(folder: &Path) -> Option<GithubRepo> {
    let remotes = remotes(folder).await.ok()?;
    let origin = remotes.into_iter().find(|(name, _)| name == "origin");
    origin?.1
}

async fn branches(folder: &Path, with: &[String]) -> anyhow::Result<Vec<Branch>> {
    let remotes = remotes(folder).await?;
    let format = "--format=%(objectname) %(refname)";
    let mut args = vec!["for-each-ref", format];
    if with.len() <= MOST_NAMES {
        args.extend(with.iter().flat_map(|id| ["--contains", id]));
    }
    args.push(REMOTES);
    let said = git::text(folder, &args).await?;
    let found = said.lines().filter_map(|line| {
        let (tip, reference) = line.split_once(' ')?;
        let path = reference.strip_prefix(REMOTES)?;
        let its = remotes.iter().filter_map(|(remote, repo)| {
            let name = path.strip_prefix(remote.as_str())?.strip_prefix('/')?;
            Some((name, repo))
        });
        let (name, repo) = its.min_by_key(|(name, _)| name.len())?;
        (name != "HEAD").then(|| Branch {
            reference: reference.to_owned(),
            tip: tip.to_owned(),
            repo: repo.clone(),
            name: name.to_owned(),
        })
    });
    Ok(found.collect())
}

/// When a branch of a remote got a commit here, and whether that was by a push from this PC.
struct Event {
    at: i64,
    tip: String,
    pushed: bool,
}

async fn events(folder: &Path, branch: &Branch) -> anyhow::Result<Vec<Event>> {
    let format = "--format=%H %gd %gs";
    let args = ["reflog", "show", "--date=unix", format, &branch.reference];
    let said = git::text(folder, &[&args[..], &["--"]].concat()).await?;
    let mut events: Vec<Event> = said
        .lines()
        .filter_map(|line| {
            let (tip, rest) = line.split_once(' ')?;
            let (at, what) = rest.split_once("@{")?.1.split_once('}')?;
            Some(Event {
                at: at.parse().ok()?,
                tip: tip.to_owned(),
                pushed: what.trim() == "update by push",
            })
        })
        .collect();
    // A clone writes no log, and one that was cut short may not tell of the newest.
    if events.first().is_none_or(|newest| newest.tip != branch.tip) {
        events.push(Event {
            at: events.first().map_or(0, |newest| newest.at),
            tip: branch.tip.clone(),
            pushed: false,
        });
    }
    Ok(events)
}

/// Gives each commit to the first of `steps` that has it, and leaves out the ones none has.
async fn first_with<T: Clone + PartialEq>(
    folder: &Path,
    base: &[String],
    mut left: HashSet<String>,
    steps: Vec<(String, T)>,
) -> anyhow::Result<HashMap<String, T>> {
    let mut found = HashMap::new();
    for same in steps.chunk_by(|a, b| a.1 == b.1) {
        if left.is_empty() {
            break;
        }
        let tips: Vec<String> = same.iter().map(|(tip, _)| tip.clone()).collect();
        for commit in beyond(folder, &tips, base).await? {
            if left.remove(&commit.id) {
                found.insert(commit.id, same[0].1.clone());
            }
        }
    }
    Ok(found)
}

/// Who pushed the commits that came with a fetch: `None` for the owner, and `Some` without an
/// author where GitHub cannot say. The ones made here are left out.
async fn pushed_by(
    core: &Core,
    folder: &Path,
    base: &[String],
    commits: &[&Commit],
    until: Instant,
) -> anyhow::Result<HashMap<String, Option<Whose>>> {
    let all: HashSet<String> = commits.iter().map(|it| it.id.clone()).collect();
    let mut branches = branches(folder, &roots(commits)).await?;
    branches.retain(|branch| branch.repo.is_some());
    let mut log = Vec::new();
    let mut fetched = Vec::new();
    for branch in branches {
        let events = events(folder, &branch).await?;
        let is_fetched = events.iter().any(|event| !event.pushed);
        log.extend(events);
        if is_fetched {
            fetched.push(branch);
        }
    }
    if fetched.is_empty() {
        return Ok(HashMap::new());
    }
    log.sort_by_key(|event| event.at);
    let log = log.into_iter().map(|event| (event.tip, event.pushed));
    let came = first_with(folder, base, all, log.collect()).await?;
    let came = came.into_iter().filter(|(_, pushed)| !pushed);
    let came: HashSet<String> = came.map(|(id, _)| id).collect();
    if came.is_empty() {
        return Ok(HashMap::new());
    }
    let asked = timeout_at(until, pushes_of(core, folder, &fetched)).await;
    let (pushes, is_known) = match asked {
        Ok(Ok(pushes)) => (pushes, true),
        Ok(Err(err)) => {
            tracing::warn!("who pushed a branch is not known: {}", err.message);
            (Vec::new(), false)
        }
        Err(_) => (Vec::new(), false),
    };
    let mut found = first_with(folder, base, came.clone(), pushes).await?;
    if !is_known {
        found.clear();
    }
    let repo = fetched[0].repo.as_ref().map(super::repo_key);
    let unsure = Whose {
        repo: repo.unwrap_or_default(),
        number: 0,
        author: String::new(),
    };
    for id in came {
        found.entry(id).or_insert_with(|| Some(unsure.clone()));
    }
    Ok(found)
}

/// Every push to these branches, the oldest first, with whose it was.
async fn pushes_of(
    core: &Core,
    folder: &Path,
    branches: &[Branch],
) -> Result<Vec<(String, Option<Whose>)>, RpcError> {
    let own = origin(folder).await;
    let own = own.as_ref().map(super::repo_key);
    let viewer = viewer(core).await?;
    let on_github = || {
        let named = branches.iter();
        named.filter_map(|branch| Some((branch, branch.repo.as_ref()?)))
    };
    let mut steps = Vec::new();
    let is_own = |repo: &GithubRepo| own.as_ref() == Some(&super::repo_key(repo));
    if let Some(own) = own.as_deref().and_then(github_repo)
        && on_github().any(|(_, repo)| !is_own(repo))
        && let Some((parent, default)) = github::parent(core, &own).await?
    {
        // The project the owner's is a fork of is as much its own code as their default branch.
        let its = on_github().filter(|(branch, repo)| {
            super::repo_key(repo) == super::repo_key(&parent) && branch.name == default
        });
        steps.extend(its.map(|(branch, _)| (String::new(), branch.tip.clone(), None)));
    }
    let asked = on_github().map(async |(branch, repo)| {
        let pushes = github::pushes(core, repo, &branch.name).await?;
        Ok::<_, RpcError>((repo, pushes))
    });
    for (repo, pushes) in try_join_all(asked).await? {
        let earlier = pushes.iter().min_by(|a, b| a.at.cmp(&b.at));
        // What was there before the first push GitHub tells of is nobody's it can name.
        if let Some(first) = earlier.filter(|push| push.before != NO_COMMIT) {
            let whose = Whose {
                repo: super::repo_key(repo),
                number: 0,
                author: String::new(),
            };
            steps.push((first.at.clone(), first.before.clone(), Some(whose)));
        }
        for push in pushes {
            let whose = (!is_owners(&push, &viewer, is_own(repo))).then(|| Whose {
                repo: super::repo_key(repo),
                number: 0,
                author: push.by.clone(),
            });
            steps.push((push.at, push.after, whose));
        }
    }
    steps.sort_by(|a, b| a.0.cmp(&b.0));
    let steps = steps.into_iter().filter(|(_, tip, _)| tip != NO_COMMIT);
    Ok(steps.map(|(_, tip, whose)| (tip, whose)).collect())
}

async fn viewer(core: &Core) -> Result<String, RpcError> {
    let status = github::status(core).await?;
    let unknown = || crate::router::github_unavailable("GitHub CLI is not signed in.");
    status.login.ok_or_else(unknown)
}

fn is_owners(push: &Push, viewer: &str, in_own_repo: bool) -> bool {
    push.by.eq_ignore_ascii_case(viewer) || (in_own_repo && push.by == WORKFLOW)
}

/// Whether one of these branches has something by somebody else that is not here yet.
pub(super) async fn has_news(core: &Core, folder: &Path, names: &[String], until: Instant) -> bool {
    let look = async {
        let Some(own) = origin(folder).await else {
            return Ok(false);
        };
        let viewer = viewer(core).await?;
        for name in names {
            for push in github::pushes(core, &own, name).await? {
                if push.after != NO_COMMIT
                    && !is_owners(&push, &viewer, true)
                    && matches!(commit(folder, &push.after).await, Ok(None))
                {
                    return Ok(true);
                }
            }
        }
        Ok::<_, RpcError>(false)
    };
    // The next command tells, once the branch is there.
    matches!(timeout_at(until, look).await, Ok(Ok(true)) | Err(_))
}

/// The branch of `origin` that a bare `git pull` takes, and the default one, by their names.
pub(super) async fn pulled(folder: &Path) -> (Option<String>, Option<String>) {
    let name = |full: String| full.strip_prefix("origin/").map(str::to_owned);
    let args = ["rev-parse", "--abbrev-ref", "@{upstream}"];
    let upstream = git::text(folder, &args).await.ok().and_then(name);
    let default = worktrees::origin_head(folder).await.ok().flatten();
    (upstream, default.and_then(name))
}

/// The newest commits of a fork's branches, when it is a remote here.
pub(super) async fn tips_of(folder: &Path, repo: &str) -> anyhow::Result<Vec<String>> {
    let branches = branches(folder, &[]).await?;
    let is_its = |it: &Branch| {
        it.repo
            .as_ref()
            .is_some_and(|it| super::repo_key(it) == repo)
    };
    let its = branches.into_iter().filter(is_its);
    Ok(its.map(|branch| branch.tip).collect())
}

/// Keeps whose the commits are that a pull request brought. What it stands on is not its own: the
/// branch it is for, and what was pushed from this PC.
pub(super) async fn keep(
    core: &Core,
    folder: &Path,
    tips: &[String],
    whose: Whose,
    onto: &str,
) -> anyhow::Result<()> {
    let mut without: Vec<String> = base(folder).await?.into_iter().collect();
    if !onto.is_empty() {
        without.extend(commit(folder, &format!("{REMOTES}origin/{onto}")).await?);
    }
    let commits = beyond(folder, tips, &without).await?;
    let all: Vec<&Commit> = commits.iter().collect();
    if all.is_empty() {
        return Ok(());
    }
    let mut pushed = Vec::new();
    for branch in branches(folder, &roots(&all)).await? {
        let events = events(folder, &branch).await?;
        let events = events.into_iter().filter(|event| event.pushed);
        pushed.extend(events.map(|event| event.tip));
    }
    let own: HashSet<String> = match pushed.is_empty() {
        true => HashSet::new(),
        false => {
            let own = beyond(folder, &pushed, &without).await?;
            own.into_iter().map(|it| it.id).collect()
        }
    };
    let ids = commits.into_iter().map(|it| it.id);
    let its: Vec<_> = ids
        .filter(|id| !own.contains(id))
        .map(|id| (id, Some(whose.clone())))
        .collect();
    remember(core, its).await
}

async fn remember(core: &Core, commits: Vec<(String, Option<Whose>)>) -> anyhow::Result<()> {
    let keep = move |db: &mut rusqlite::Connection| {
        let tx = db.transaction()?;
        store::keep_commits(&tx, &commits)?;
        Ok(tx.commit()?)
    };
    core.store.call(keep).await
}

/// The code by others in what `rev` stands for, each with its newest commit there. Without
/// `until`, GitHub is not asked for the ones that are not known yet.
pub(super) async fn whose(
    core: &Core,
    folder: &Path,
    rev: &str,
    until: Option<Instant>,
) -> anyhow::Result<Vec<Pull>> {
    let Some(tip) = commit(folder, rev).await? else {
        return Ok(Vec::new());
    };
    let base: Vec<String> = base(folder).await?.into_iter().collect();
    let commits = beyond(folder, &[tip], &base).await?;
    if commits.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = commits.iter().map(|it| it.id.clone()).collect();
    let mut known = core
        .store
        .call(move |db| store::whose_are(db, &ids))
        .await?;
    let new: Vec<&Commit> = commits
        .iter()
        .filter(|it| !known.contains_key(&it.id))
        .collect();
    if let Some(until) = until.filter(|_| !new.is_empty()) {
        let found = pushed_by(core, folder, &base, &new, until).await?;
        let is_sure = |whose: &Option<Whose>| whose.as_ref().is_none_or(|it| !it.author.is_empty());
        let sure = found.iter().filter(|(_, whose)| is_sure(whose));
        let sure: Vec<_> = sure.map(|(id, it)| (id.clone(), it.clone())).collect();
        remember(core, sure).await?;
        known.extend(found);
    }
    let mut pulls: Vec<(Pull, Vec<&str>)> = Vec::new();
    for commit in &commits {
        let Some(Some(whose)) = known.get(&commit.id) else {
            continue;
        };
        let is_it =
            |(pull, _): &&mut (Pull, _)| (&pull.repo, pull.number) == (&whose.repo, whose.number);
        if let Some((pull, ids)) = pulls.iter_mut().find(is_it) {
            ids.push(&commit.id);
            if !pull.author.split(", ").any(|by| by == whose.author) && !whose.author.is_empty() {
                let by = [pull.author.as_str(), &whose.author];
                let by = by.into_iter().filter(|by| !by.is_empty());
                pull.author = by.collect::<Vec<_>>().join(", ");
            }
            continue;
        }
        let pull = Pull {
            repo: whose.repo.clone(),
            number: whose.number,
            author: whose.author.clone(),
            head: commit.id.clone(),
            files: None,
            here: true,
            allowed: false,
        };
        pulls.push((pull, vec![&commit.id]));
    }
    let mut found = Vec::new();
    for (pull, ids) in pulls {
        let files = Some(touched(folder, &ids).await?);
        found.push(Pull { files, ..pull });
    }
    Ok(found)
}

/// The files the commits change that something runs by itself. Of a merge only what it changes
/// itself counts.
async fn touched(folder: &Path, ids: &[&str]) -> anyhow::Result<Vec<String>> {
    let args = [
        "diff-tree",
        "--stdin",
        "--root",
        "-r",
        "-c",
        "-z",
        "--no-commit-id",
        "--name-only",
        "--no-renames",
        "--diff-filter=d",
    ];
    let list = format!("{}\n", ids.join("\n"));
    let extra = git::Extra {
        stdin: list.as_bytes(),
        ..git::Extra::default()
    };
    let said = git::output_with(folder, &args, &extra).await?;
    git::succeeded(folder, &args, said.status, &said.stderr)?;
    let mut files: Vec<String> = Vec::new();
    for path in said.stdout.split(|byte| *byte == 0) {
        let path = String::from_utf8_lossy(path);
        if super::code::runs_by_itself(&path) && !files.iter().any(|it| *it == path) {
            files.push(path.into_owned());
        }
    }
    Ok(files)
}
