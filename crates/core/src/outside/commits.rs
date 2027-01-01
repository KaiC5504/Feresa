//! Whose the commits in a repository are. The default branch's are the project's own; of the rest,
//! the ones a session brought with somebody else's pull request are kept by their ids, and for the
//! ones on a branch that was fetched GitHub says who pushed them.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use feresa_protocol::{FileChange, GithubRepo, RpcError, SessionId};
use futures_util::stream::{self, StreamExt, TryStreamExt};
use tokio::time::{Instant, timeout_at};

use super::merged;
use crate::github::{self, Changed, Push};
use crate::guard;
use crate::store::outside::{self as store, Known, Printed, Pull, Undecided, Whose};
use crate::{Core, git, worktrees};

const REMOTES: &str = "refs/remotes/";
const NO_COMMIT: &str = "0000000000000000000000000000000000000000";
const WORKFLOW: &str = "github-actions[bot]";
/// Git takes this many names in one call before Windows finds the line too long.
const MOST_NAMES: usize = 200;
/// Programs started side by side, and branches GitHub is asked about at most.
const AT_ONCE: usize = 6;
const MOST_ASKED: usize = 40;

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
pub(super) async fn base(folder: &Path) -> anyhow::Result<Option<String>> {
    if let Some(head) = worktrees::origin_head(folder).await?
        && let Some(id) = commit(folder, &format!("{REMOTES}{head}")).await?
    {
        return Ok(Some(id));
    }
    // A branch here can have a stranger's code merged in, so it only stands in without a remote.
    let has_origin = remotes(folder).await?.iter().any(|(it, _)| it == "origin");
    let at = match has_origin {
        true => "refs/remotes/origin/",
        false => "refs/heads/",
    };
    for branch in ["main", "master"] {
        if let Some(id) = commit(folder, &format!("{at}{branch}")).await? {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

struct Commit {
    id: String,
    parents: Vec<String>,
    /// Who wrote it and when, which stays as it is rebased or picked.
    written: String,
}

impl Commit {
    fn known(&self, whose: Option<Whose>) -> Known {
        Known {
            id: self.id.clone(),
            whose,
            written: self.written.clone(),
        }
    }

    /// Theirs by what is in it.
    fn made_of(&self, whose: &Whose) -> Known {
        Known {
            written: String::new(),
            ..self.known(Some(whose.clone()))
        }
    }
}

/// What these have and the project's own code does not, newest first.
async fn beyond(folder: &Path, tips: &[String], without: &[String]) -> anyhow::Result<Vec<Commit>> {
    let mut found: Vec<Commit> = Vec::new();
    let mut seen = HashSet::new();
    for tips in tips.chunks(MOST_NAMES) {
        let format = "--format=%H%x1f%P%x1f%ae %at";
        let mut args = vec!["rev-list", "--topo-order", "--ignore-missing", format];
        args.extend(tips.iter().map(String::as_str));
        args.push("--not");
        args.extend(without.iter().map(String::as_str));
        args.push("--");
        for line in git::text(folder, &args).await?.lines() {
            // Git writes a line of its own before each of these.
            let parts: Vec<&str> = line.splitn(3, '\u{1f}').collect();
            let [id, parents, written] = parts[..] else {
                continue;
            };
            if seen.insert(id.to_owned()) {
                found.push(Commit {
                    id: id.to_owned(),
                    parents: parents.split_whitespace().map(str::to_owned).collect(),
                    written: written.to_owned(),
                });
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

pub(super) async fn origin(folder: &Path) -> Option<GithubRepo> {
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

/// What Git logged of a branch or of HEAD.
struct Logged {
    at: i64,
    tip: String,
    what: String,
}

/// The newest first.
async fn logged(folder: &Path, reference: &str) -> anyhow::Result<Vec<Logged>> {
    let format = "--format=%H %gd %gs";
    let args = ["reflog", "show", "--date=unix", format, reference, "--"];
    let said = git::text(folder, &args).await?;
    let read = said.lines().filter_map(|line| {
        let (tip, rest) = line.split_once(' ')?;
        let (at, what) = rest.split_once("@{")?.1.split_once('}')?;
        Some(Logged {
            at: at.parse().ok()?,
            tip: tip.to_owned(),
            what: what.trim().to_owned(),
        })
    });
    Ok(read.collect())
}

/// When a branch of a remote got a commit here, and whether that was by a push from this PC.
struct Event {
    at: i64,
    tip: String,
    pushed: bool,
}

async fn events(folder: &Path, branch: &Branch) -> anyhow::Result<Vec<Event>> {
    let logged = logged(folder, &branch.reference).await?.into_iter();
    let mut events: Vec<Event> = logged
        .map(|Logged { at, tip, what }| Event {
            at,
            tip,
            pushed: what == "update by push",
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
    let mut with = branches(folder, &roots(commits)).await?;
    with.retain(|branch| branch.repo.is_some());
    let logs: Vec<_> = with.iter().map(|branch| events(folder, branch)).collect();
    let logs = stream::iter(logs).buffered(AT_ONCE);
    let log: Vec<Vec<Event>> = logs.try_collect().await?;
    let mut fetched = Vec::new();
    for (events, branch) in log.iter().zip(with) {
        if events.iter().any(|event| !event.pushed) {
            fetched.push(branch);
        }
    }
    if fetched.is_empty() {
        return Ok(HashMap::new());
    }
    let mut log: Vec<Event> = log.into_iter().flatten().collect();
    log.sort_by_key(|event| event.at);
    let log = log.into_iter().map(|event| (event.tip, event.pushed));
    let all = commits.iter().map(|it| it.id.clone()).collect();
    let came = first_with(folder, base, all, log.collect()).await?;
    let came = came.into_iter().filter(|(_, pushed)| !pushed);
    let mut came: HashSet<String> = came.map(|(id, _)| id).collect();
    if came.is_empty() {
        return Ok(HashMap::new());
    }
    let own = origin(folder).await;
    let mut found = HashMap::new();
    // The project the owner's is a fork of is as much its own code as their default branch.
    if let Ok(Some(tip)) = timeout_at(until, parents_tip(core, folder, own.as_ref())).await {
        for commit in beyond(folder, &[tip], base).await? {
            if came.remove(&commit.id) {
                found.insert(commit.id, None);
            }
        }
    }
    if came.is_empty() {
        return Ok(found);
    }
    let left: Vec<&Commit> = commits
        .iter()
        .filter(|it| came.contains(&it.id))
        .copied()
        .collect();
    let mut with = branches(folder, &roots(&left)).await?;
    with.retain(|branch| fetched.iter().any(|it| it.reference == branch.reference));
    let (pushes, failed) = pushes_of(core, &with, own.as_ref(), until).await;
    let by = first_with(folder, base, came.clone(), pushes).await?;
    // Somebody may have pushed these there before anybody GitHub did tell of.
    let not_told = match failed.is_empty() {
        true => Vec::new(),
        false => beyond(folder, &failed, base).await?,
    };
    let not_told: HashSet<String> = not_told.into_iter().map(|it| it.id).collect();
    let repo = own.as_ref().or(fetched[0].repo.as_ref());
    let unsure = Whose {
        repo: repo.map(super::repo_key).unwrap_or_default(),
        number: 0,
        author: String::new(),
    };
    for id in came {
        let whose = match by.get(&id) {
            Some(None) if !not_told.contains(&id) => None,
            Some(Some(whose)) => Some(whose.clone()),
            _ => Some(unsure.clone()),
        };
        found.insert(id, whose);
    }
    Ok(found)
}

/// Where the default branch is of the repository that the owner's is a fork of, when it is a
/// remote here.
async fn parents_tip(core: &Core, folder: &Path, own: Option<&GithubRepo>) -> Option<String> {
    let (remote, default) = parent(core, folder, own?).await?;
    let tip = commit(folder, &format!("{REMOTES}{remote}/{default}")).await;
    tip.ok().flatten()
}

/// The remote with the repository that the owner's is a fork of, and its default branch.
async fn parent(core: &Core, folder: &Path, own: &GithubRepo) -> Option<(String, String)> {
    let mut others = remotes(folder).await.ok()?;
    others.retain(|(_, repo)| is_other(repo.as_ref(), own));
    if others.is_empty() {
        return None;
    }
    let (parent, default) = match github::parent(core, own).await {
        Ok(parent) => parent?,
        Err(err) => {
            tracing::warn!("whose fork a repository is, is not known: {}", err.message);
            return None;
        }
    };
    others.retain(|(_, repo)| !is_other(repo.as_ref(), &parent));
    let (remote, _) = others.into_iter().next()?;
    Some((remote, default))
}

/// Whether it is a repository on GitHub and not this one.
fn is_other(repo: Option<&GithubRepo>, than: &GithubRepo) -> bool {
    repo.is_some_and(|repo| super::repo_key(repo) != super::repo_key(than))
}

/// The repository a branch is in and the pushes to it, if GitHub tells them in time.
async fn asked_pushes(
    core: &Core,
    branch: &Branch,
    until: Instant,
) -> Option<(String, Vec<github::Push>)> {
    let repo = branch.repo.as_ref()?;
    match timeout_at(until, github::pushes(core, repo, &branch.name)).await {
        Ok(Ok(pushes)) => Some((super::repo_key(repo), pushes)),
        Ok(Err(err)) => {
            tracing::warn!("who pushed a branch is not known: {}", err.message);
            None
        }
        Err(_) => None,
    }
}

/// Every push to these branches, the oldest first, with whose it was, and the newest commits of
/// the branches GitHub did not tell about.
async fn pushes_of(
    core: &Core,
    branches: &[Branch],
    own: Option<&GithubRepo>,
    until: Instant,
) -> (Vec<(String, Option<Whose>)>, Vec<String>) {
    let tips = |of: &[Branch]| of.iter().map(|branch| branch.tip.clone()).collect();
    let Ok(Ok(viewer)) = timeout_at(until, viewer(core)).await else {
        return (Vec::new(), tips(branches));
    };
    let (asked, too_many) = branches.split_at(branches.len().min(MOST_ASKED));
    let mut failed: Vec<String> = tips(too_many);
    let own = own.map(super::repo_key);
    let mut steps = Vec::new();
    let answers = asked.iter().map(|branch| asked_pushes(core, branch, until));
    let answers = stream::iter(answers.collect::<Vec<_>>()).buffered(AT_ONCE);
    let answers: Vec<_> = answers.collect().await;
    for (branch, answer) in asked.iter().zip(answers) {
        let Some((repo, pushes)) = answer else {
            failed.push(branch.tip.clone());
            continue;
        };
        let by = |author: &str| Whose {
            repo: repo.clone(),
            number: 0,
            author: author.to_owned(),
        };
        let earliest = pushes.iter().min_by(|a, b| a.at.cmp(&b.at));
        // What was there before the first push GitHub tells of is nobody's it can name.
        if let Some(first) = earliest.filter(|push| push.before != NO_COMMIT) {
            steps.push((first.at.clone(), first.before.clone(), Some(by(""))));
        }
        for push in pushes {
            let is_own = is_owners(&push, &viewer, own.as_ref() == Some(&repo));
            let whose = (!is_own).then(|| by(&push.by));
            steps.push((push.at, push.after, whose));
        }
    }
    steps.sort_by(|a, b| a.0.cmp(&b.0));
    let steps = steps.into_iter().filter(|(_, tip, _)| tip != NO_COMMIT);
    let steps = steps.map(|(_, tip, whose)| (tip, whose)).collect();
    (steps, failed)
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

/// Whether a fetch from these remotes can bring code of a fork. An empty name stands for the one
/// that Git takes by itself, and `*` for all of them.
pub(super) async fn reaches_forks(
    core: &Core,
    folder: &Path,
    from: &[String],
    names: &[String],
    until: Instant,
) -> bool {
    let Some(own) = origin(folder).await else {
        return false;
    };
    let args = ["rev-parse", "--abbrev-ref", "@{upstream}"];
    let upstream = git::text(folder, &args).await.unwrap_or_default();
    let is_asked = |remote: &str| {
        let is_upstreams = || {
            let branch = upstream.strip_prefix(remote);
            branch.is_some_and(|branch| branch.starts_with('/'))
        };
        from.iter().any(|it| match it.as_str() {
            "*" => true,
            "" => is_upstreams(),
            name => name == remote,
        })
    };
    let mut forks = remotes(folder).await.unwrap_or_default();
    forks.retain(|(name, repo)| is_asked(name) && is_other(repo.as_ref(), &own));
    if forks.is_empty() {
        return false;
    }
    let parent = timeout_at(until, parent(core, folder, &own)).await;
    let Some((parent, default)) = parent.ok().flatten() else {
        return true;
    };
    let at_parent = format!("{parent}/");
    let is_default =
        |name: &String| *name == parent || name.strip_prefix(&at_parent).unwrap_or(name) == default;
    forks.iter().any(|(name, _)| *name != parent) || !names.iter().all(is_default)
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
    let its = commits.iter().filter(|it| !own.contains(&it.id));
    let its = its.map(|it| it.known(Some(whose.clone())));
    remember(core, its.collect()).await
}

async fn remember(core: &Core, commits: Vec<Known>) -> anyhow::Result<()> {
    if commits.is_empty() {
        return Ok(());
    }
    let keep = move |db: &mut rusqlite::Connection| {
        let tx = db.transaction()?;
        store::keep_commits(&tx, &commits)?;
        Ok(tx.commit()?)
    };
    core.store.call(keep).await
}

/// Whose these commits are as far as that is kept.
async fn known_of(
    core: &Core,
    commits: &[Commit],
) -> anyhow::Result<HashMap<String, Option<Whose>>> {
    let asked: Vec<Known> = commits.iter().map(|it| it.known(None)).collect();
    let find = move |db: &mut rusqlite::Connection| {
        let tx = db.transaction()?;
        let known = store::whose_are(&tx, asked)?;
        tx.commit()?;
        Ok(known)
    };
    core.store.call(find).await
}

async fn log_of(folder: &Path, branch: &str) -> anyhow::Result<String> {
    let args = ["reflog", "show", "--format=%H %gs", branch, "--"];
    git::text(folder, &args).await
}

/// Pull requests that were fetched into a branch here outside of any session, by what Git logged
/// of it, with the commit each brought.
async fn fetched_here(
    folder: &Path,
    commits: &[&Commit],
) -> anyhow::Result<Vec<(GithubRepo, u32, String)>> {
    let roots = roots(commits);
    let mut args = vec!["for-each-ref", "--format=%(refname)"];
    if roots.len() <= MOST_NAMES {
        args.extend(roots.iter().flat_map(|id| ["--contains", id]));
    }
    args.push("refs/heads/");
    let branches = git::text(folder, &args).await?;
    let logs = branches.lines().map(|branch| log_of(folder, branch));
    let logs = stream::iter(logs.collect::<Vec<_>>()).buffered(AT_ONCE);
    let logs: Vec<String> = logs.try_collect().await?;
    let remotes = remotes(folder).await?;
    let mut found: Vec<(GithubRepo, u32, String)> = Vec::new();
    for line in logs.iter().flat_map(|log| log.lines()) {
        let Some((tip, what)) = line.split_once(' ') else {
            continue;
        };
        let words: Vec<&str> = what.split_whitespace().collect();
        if !matches!(words.first(), Some(&("fetch" | "pull"))) {
            continue;
        }
        let number = words
            .iter()
            .find_map(|word| guard::pull_ref(word).flatten());
        let named = |word: &&str| {
            let remote = remotes.iter().find(|(name, _)| name == word);
            let remote = remote.and_then(|(_, repo)| repo.clone());
            remote.or_else(|| super::code::repo_of(word))
        };
        let (Some(number), Some(repo)) = (number, words.iter().find_map(named)) else {
            continue;
        };
        // A merge is made here, and only its second parent came.
        let tip = match what.contains("Merge made") {
            true => format!("{tip}^2"),
            false => tip.to_owned(),
        };
        found.push((repo, number, tip));
    }
    Ok(found)
}

/// Whose the pull requests are that somebody fetched outside of any session.
async fn look_up_fetched(
    core: &Core,
    folder: &Path,
    base: &[String],
    commits: &[&Commit],
    until: Instant,
) -> anyhow::Result<HashMap<String, Option<Whose>>> {
    let own = origin(folder).await.as_ref().map(super::repo_key);
    let mut left: HashSet<&str> = commits.iter().map(|it| it.id.as_str()).collect();
    let mut found = HashMap::new();
    for (repo, number, tip) in fetched_here(folder, commits).await? {
        let Some(tip) = commit(folder, &tip).await? else {
            continue;
        };
        let mut its = beyond(folder, std::slice::from_ref(&tip), base).await?;
        its.retain(|it| left.contains(it.id.as_str()));
        if its.is_empty() {
            continue;
        }
        let key = super::repo_key(&repo);
        let is_own = own.as_ref() == Some(&key);
        let looked_up = super::code::looked_up(core, &repo, number, is_own, until).await;
        let mut known = HashMap::new();
        match looked_up {
            Some((pull, _)) if pull.author.is_empty() => {
                let whose = Whose {
                    repo: key,
                    number,
                    author: String::new(),
                };
                known.extend(its.iter().map(|it| (it.id.clone(), Some(whose.clone()))));
            }
            Some((pull, onto)) => {
                let whose = Whose {
                    repo: key,
                    number,
                    author: pull.author,
                };
                keep(core, folder, &[tip], whose, &onto).await?;
                known = known_of(core, &its).await?;
            }
            None => {
                remember(core, its.iter().map(|it| it.known(None)).collect()).await?;
                known.extend(its.iter().map(|it| (it.id.clone(), None)));
            }
        }
        left.retain(|id| !known.contains_key(*id));
        found.extend(known);
    }
    Ok(found)
}

/// The code by others in what `rev` stands for. Without `until`, GitHub is not asked for the
/// commits that are not known yet.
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
    let mut known = known_of(core, &commits).await?;
    if let Some(until) = until {
        let unknown = not_in(&commits, &known);
        if !unknown.is_empty() {
            let found = pushed_by(core, folder, &base, &unknown, until).await?;
            let is_sure = |it: &&Option<Whose>| it.as_ref().is_none_or(|it| !it.author.is_empty());
            let sure = unknown.iter().filter_map(|it| {
                let whose = found.get(&it.id).filter(is_sure)?;
                Some(it.known(whose.clone()))
            });
            remember(core, sure.collect()).await?;
            known.extend(found);
        }
        let unknown = not_in(&commits, &known);
        if !unknown.is_empty() {
            let found = look_up_fetched(core, folder, &base, &unknown, until).await?;
            known.extend(found);
        }
    }
    let mut found = Vec::new();
    for (whose, ids) in by_whom(&commits, &known) {
        let mut authors: Vec<&str> = Vec::new();
        for id in &ids {
            if let Some(Some(whose)) = known.get(*id)
                && !whose.author.is_empty()
                && !authors.contains(&whose.author.as_str())
            {
                authors.push(&whose.author);
            }
        }
        found.push(Pull {
            repo: whose.repo.clone(),
            number: whose.number,
            author: authors.join(", "),
            head: newest(&commits, &ids).join(" "),
            files: Some(touched(folder, &ids).await?),
            changes: None,
            here: true,
            allowed: false,
        });
    }
    Ok(found)
}

fn not_in<'a>(commits: &'a [Commit], known: &HashMap<String, Option<Whose>>) -> Vec<&'a Commit> {
    let new = commits.iter().filter(|it| !known.contains_key(&it.id));
    new.collect()
}

/// The commits of others by the pull request or repository they are of.
fn by_whom<'a>(
    commits: &'a [Commit],
    known: &'a HashMap<String, Option<Whose>>,
) -> Vec<(&'a Whose, Vec<&'a str>)> {
    let mut found: Vec<(&Whose, Vec<&str>)> = Vec::new();
    for commit in commits {
        let Some(Some(whose)) = known.get(&commit.id) else {
            continue;
        };
        let its = found
            .iter_mut()
            .find(|(it, _)| (&it.repo, it.number) == (&whose.repo, whose.number));
        match its {
            Some((_, ids)) => ids.push(&commit.id),
            None => found.push((whose, vec![&commit.id])),
        }
    }
    found
}

/// The ones of these ids that no other of them stands on. The commits come newest first.
fn newest<'a>(commits: &'a [Commit], ids: &[&str]) -> Vec<&'a str> {
    let ids: HashSet<&str> = ids.iter().copied().collect();
    let mut below: HashSet<&str> = HashSet::new();
    let mut newest = Vec::new();
    for commit in commits {
        let id = commit.id.as_str();
        if ids.contains(id) && !below.contains(id) {
            newest.push(id);
        }
        if ids.contains(id) || below.contains(id) {
            below.extend(commit.parents.iter().map(String::as_str));
        }
    }
    newest
}

/// Whether Git made a commit there, and did not only move to one.
fn makes(what: &str) -> bool {
    let action = what.split(':').next().unwrap_or_default();
    let steps = [
        "(pick)",
        "(squash)",
        "(fixup)",
        "(reword)",
        "(edit)",
        "(continue)",
        "(merge)",
    ];
    let first = action.split(' ').next().unwrap_or_default();
    matches!(first, "commit" | "am" | "cherry-pick" | "revert")
        || steps.iter().any(|step| action.contains(step))
}

/// The commit with all it stands on, out of these, which come newest first.
fn down_from<'a>(commits: &'a [Commit], id: &'a str) -> Vec<&'a Commit> {
    let mut ids = HashSet::from([id]);
    let mut found = Vec::new();
    for commit in commits {
        if ids.contains(commit.id.as_str()) {
            ids.extend(commit.parents.iter().map(String::as_str));
            found.push(commit);
        }
    }
    found
}

/// Code of others that is in a session.
pub(super) struct Brought {
    pub pull: Pull,
    /// In seconds.
    pub at: i64,
    /// Its diff, when one was printed.
    pub printed: Option<Printed>,
}

/// A commit that has some of that code.
pub(super) struct Made<'a> {
    pub of: &'a Pull,
    pub commit: Known,
    /// GitHub gave no answer, so it may be the owner's after all.
    pub undecided: Option<Undecided>,
}

/// The commits made in this folder that have some of the code of others without standing on the
/// commits it came with, as after a squash or a patch, and those that are the same as one of these
/// but for what they stand on. What is made before the code came has none of it, and work on what a
/// merged pull request put on the default branch of the project in `home` is the owner's too.
pub(super) async fn made_of<'a>(
    core: &Core,
    id: &SessionId,
    home: &Path,
    folder: &Path,
    came: &'a [Brought],
    until: Instant,
) -> anyhow::Result<Vec<Made<'a>>> {
    let mut found: Vec<Made> = Vec::new();
    let first = came.iter().map(|it| it.at).min();
    let Some(first) = first.filter(|_| folder.is_dir()) else {
        return Ok(found);
    };
    if commit(folder, "HEAD").await?.is_none() {
        return Ok(found);
    }
    let mut made = logged(folder, "HEAD").await?;
    made.retain(|it| it.at >= first && makes(&it.what));
    made.truncate(MOST_NAMES);
    if made.is_empty() {
        return Ok(found);
    }
    let base: Vec<String> = base(folder).await?.into_iter().collect();
    let tips: Vec<String> = made.iter().map(|it| it.tip.clone()).collect();
    let commits = beyond(folder, &tips, &base).await?;
    let ids: Vec<String> = commits.iter().map(|it| it.id.clone()).collect();
    let claims = core
        .store
        .call(move |db| store::undecided_among(db, &ids))
        .await?;
    let mut known = known_of(core, &commits).await?;
    known.retain(|id, _| !claims.iter().any(|it| it.id == *id));
    let new: Vec<&Commit> = commits.iter().filter(|it| tips.contains(&it.id)).collect();
    if new.is_empty() {
        return Ok(found);
    }
    for Brought { pull, at, printed } in came {
        let is_open = |one: &&Commit| {
            let is_after = made.iter().any(|it| it.tip == one.id && it.at >= *at);
            let is_told = pull.head.split(' ').any(|head| head == one.id);
            let is_claimed = claims
                .iter()
                .any(|it| it.id == one.id && (&it.repo, it.number) == (&pull.repo, pull.number));
            let is_settled = found
                .iter()
                .any(|it| it.commit.id == one.id && it.undecided.is_none());
            is_after && !is_told && !is_claimed && !is_settled
        };
        let open: Vec<&Commit> = new.iter().copied().filter(is_open).collect();
        let mut heads = Vec::new();
        for head in pull.head.split(' ').filter(|head| !head.is_empty()) {
            heads.extend(commit(folder, head).await?);
        }
        let mut its = beyond(folder, &heads, &base).await?;
        let brought = known_of(core, &its).await?;
        its.retain(|it| {
            let whose = brought.get(&it.id).and_then(Option::as_ref);
            let is_its = whose.is_some_and(|it| (&it.repo, it.number) == (&pull.repo, pull.number));
            // The rest of what is in one made here is the owner's.
            is_its && !tips.contains(&it.id)
        });
        let mut whose = Whose {
            repo: pull.repo.clone(),
            number: pull.number,
            author: pull.author.clone(),
        };
        let mut patch = None;
        if let Some(printed) = printed
            && open.iter().any(|it| !known.contains_key(&it.id))
        {
            let Some(now) = super::code::printed_now(core, id, home, printed, until).await? else {
                continue;
            };
            if whose.author.is_empty() {
                whose.author.clone_from(&now.pull.author);
            }
            patch = patch_of(pull, &now, &its);
        }
        let unknown = match &patch {
            Some(Patch::Unknown { head, since }) => Some((head.clone(), *since)),
            _ => None,
        };
        if whose.author.is_empty() && unknown.is_none() {
            continue;
        }
        let mut printed = HashSet::new();
        if let Some(Patch::Known { heads, has }) = patch {
            its.extend(heads.into_iter().map(|id| Commit {
                id,
                parents: Vec::new(),
                written: String::new(),
            }));
            printed = has;
        }
        if its.is_empty() && unknown.is_none() {
            continue;
        }
        let ids: Vec<String> = its.iter().map(|it| it.id.clone()).collect();
        let look = move |db: &mut rusqlite::Connection| {
            let put_together = store::put_together(db, &ids)?;
            Ok((store::undecided_among(db, &ids)?, put_together))
        };
        let (doubtful, put_together) = core.store.call(look).await?;
        let is_here = |it: &&Commit| !it.written.is_empty();
        let ids = its.iter().filter(is_here).chain(new.iter().copied());
        let ids: Vec<&str> = ids.map(|it| it.id.as_str()).collect();
        let changes = changes(folder, &ids).await?;
        let mut merged = None;
        for one in open {
            // Rebased or picked, it is the same code, so that an OK stays.
            if let Some(whose) = known.get(&one.id) {
                if whose.is_some() && its.iter().any(|it| it.written == one.written) {
                    found.push(Made {
                        of: pull,
                        commit: one.known(whose.clone()),
                        undecided: None,
                    });
                }
                continue;
            }
            let below = down_from(&commits, &one.id);
            // What was put together here is not known by who wrote it, so an amended one is compared.
            let is_below = |it: &&Commit| {
                let is_known = !put_together.contains(&it.id);
                below
                    .iter()
                    .any(|b| b.id == it.id || (is_known && b.written == it.written))
            };
            let left = its.iter().filter(|it| !is_below(it));
            let mut shared: Vec<(String, Vec<String>)> = left
                .filter_map(|it| {
                    let of_it = match is_here(&it) {
                        true => changes.get(&it.id)?,
                        false => &printed,
                    };
                    let both = of_it.intersection(changes.get(&one.id)?);
                    Some((it.id.clone(), both.cloned().collect()))
                })
                .collect();
            shared.retain(|(_, both)| !both.is_empty());
            // GitHub is asked for a merge only once a commit here has some of the code.
            if !shared.is_empty() && merged.is_none() {
                merged = Some(merged::merges_of(core, home, pull, until).await?);
            }
            let is_told = match &merged {
                Some(Some(it)) => {
                    merged::leave_out_merged(folder, home, &one.id, it, &mut shared).await?;
                    true
                }
                Some(None) => false,
                None => true,
            };
            let mut open: Vec<String> = shared.iter().map(|(id, _)| id.clone()).collect();
            open.retain(|id| doubtful.iter().any(|it| it.id == *id));
            let is_theirs = is_told && open.len() < shared.len();
            if shared.is_empty() && unknown.is_none() {
                continue;
            }
            let undecided = (!is_theirs).then(|| Undecided {
                id: one.id.clone(),
                repo: whose.repo.clone(),
                number: whose.number,
                author: whose.author.clone(),
                head: match &unknown {
                    Some((head, _)) => head.clone(),
                    None => pull.head.clone(),
                },
                shared,
                is_unknown: unknown.is_some(),
                since: unknown.as_ref().and_then(|(_, since)| *since),
                open,
            });
            found.push(Made {
                of: pull,
                commit: one.made_of(&whose),
                undecided,
            });
        }
    }
    let settled = found.iter().filter(|it| it.undecided.is_none());
    let settled: HashSet<String> = settled.map(|it| it.commit.id.clone()).collect();
    found.retain(|it| it.undecided.is_none() || !settled.contains(&it.commit.id));
    Ok(found)
}

/// What a patch brought into a session, of commits that need not be in the repository.
enum Patch {
    Known {
        heads: Vec<String>,
        /// The paths it changes, and the ids of what it puts there.
        has: HashSet<String>,
    },
    /// GitHub did not say what it changes.
    Unknown {
        head: String,
        /// It can be of any commit from then on, in seconds.
        since: Option<i64>,
    },
}

/// Without what the commits that are here tell already.
fn patch_of(pull: &Pull, printed: &Printed, here: &[Commit]) -> Option<Patch> {
    let is_applied = |head: &&str| {
        let is_its = pull.head.is_empty() || pull.head.split(' ').any(|it| it == *head);
        is_its && !here.iter().any(|it| it.id == *head)
    };
    let heads = printed.pull.head.split(' ').filter(|it| !it.is_empty());
    let heads: Vec<String> = heads.filter(is_applied).map(str::to_owned).collect();
    if heads.is_empty() && printed.by.is_none() {
        return None;
    }
    Some(match (&printed.by, &printed.pull.changes) {
        (None, Some(its)) => Patch::Known {
            heads,
            has: its.iter().cloned().collect(),
        },
        _ => Patch::Unknown {
            head: printed.pull.head.clone(),
            since: printed.by.as_ref().map(|_| printed.since),
        },
    })
}

const EMPTY_FILE: &str = "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391";

/// What `changes` has of the files of a pull request.
pub(super) fn changes_in(files: &[Changed]) -> Vec<String> {
    let its = files.iter().flat_map(|file| {
        let there = file
            .blob
            .as_ref()
            .filter(|_| file.change != FileChange::Deleted);
        let there = there.filter(|it| *it != EMPTY_FILE);
        [Some(&file.path), file.was.as_ref(), there]
    });
    its.flatten().cloned().collect()
}

/// The paths each commit changes, and the ids of what it puts there.
pub(super) async fn changes(
    folder: &Path,
    ids: &[&str],
) -> anyhow::Result<HashMap<String, HashSet<String>>> {
    let args = [
        "diff-tree",
        "--stdin",
        "--root",
        "-r",
        "-c",
        "-z",
        "--raw",
        "--no-abbrev",
        "--no-renames",
    ];
    let list = format!("{}\n", ids.join("\n"));
    let extra = git::Extra {
        stdin: list.as_bytes(),
        ..git::Extra::default()
    };
    let said = git::output_with(folder, &args, &extra).await?;
    git::succeeded(folder, &args, said.status, &said.stderr)?;
    let said = String::from_utf8_lossy(&said.stdout);
    let mut found: HashMap<String, HashSet<String>> = HashMap::new();
    let mut id = "";
    let mut parts = said.split('\0').filter(|part| !part.is_empty());
    while let Some(part) = parts.next() {
        // The modes, the ids before and after, and how it changed; the path comes next.
        let Some(change) = part.strip_prefix(':') else {
            id = part.trim();
            continue;
        };
        let its = found.entry(id.to_owned()).or_default();
        its.extend(parts.next().map(str::to_owned));
        let there = change.split(' ').rev().nth(1);
        let there = there.filter(|it| *it != EMPTY_FILE && it.contains(|c| c != '0'));
        its.extend(there.map(str::to_owned));
    }
    Ok(found)
}

/// The files at these commits that something runs by itself, of what the project does not have.
pub(super) async fn files_at(folder: &Path, tips: &[String]) -> anyhow::Result<Vec<String>> {
    let base: Vec<String> = base(folder).await?.into_iter().collect();
    let commits = beyond(folder, tips, &base).await?;
    let ids: Vec<&str> = commits.iter().map(|it| it.id.as_str()).collect();
    match ids.is_empty() {
        true => Ok(Vec::new()),
        false => touched(folder, &ids).await,
    }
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
