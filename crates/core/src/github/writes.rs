//! Changes on GitHub, each one only on the owner's word, apart from the issues Claude found itself: through `gh api` REST with the body
//! as JSON on stdin. A session's branch is pushed with git, never gh.

use std::path::Path;
use std::time::Duration;

use feresa_protocol::{
    ErrorCode, GithubChangeIssueParams, GithubChangedIssue, GithubClosedAs, GithubComment,
    GithubCommentParams, GithubCommit, GithubCreatePrParams, GithubKind, GithubLink, GithubRepo,
    GithubSetStateParams, GithubState, GithubSummary, MAYBE_DONE, OnSessionChanged, PRIORITIES,
    PrPreview, Project, RpcError, SessionId,
};
use serde_json::json;

use super::changes::{close_as_duplicate, one_at_a_time, retitled, title_and_labels};
use super::{
    GH_LIMIT, GhError, NO_REMOTE, gql, item_vars, missing_item, parse, queries, repo_of, rest,
    unreadable,
};
use crate::git::{self, Hooks};
use crate::issue_rules::{follows, is_priority, matching, untitled, with_priority};
use crate::local_issues::{self, is_local};
use crate::outside::code::{LOOK_AROUND, hooks_in};
use crate::router::{bad_request, conflict, github_unavailable, internal, unavailable};
use crate::store::sessions;
use crate::worktrees::PullHead;
use crate::{Core, copied};

const PUSH_TIMEOUT: Duration = Duration::from_secs(60);
/// About the longest `create_pr` can take: the push, the post, and before them the look at whose code it
/// is and four git reads.
pub(crate) const CREATE_PR_MAX: Duration = PUSH_TIMEOUT
    .saturating_add(LOOK_AROUND)
    .saturating_add(GH_LIMIT)
    .saturating_add(git::GIT_TIMEOUT.saturating_mul(4));
/// More than the form shows; the count of the rest is in `ahead`.
const MAX_LISTED: &str = "--max-count=100";

/// Whether the owner may push to the repository.
pub(crate) async fn can_write(core: &Core, repo: &GithubRepo) -> Result<bool, RpcError> {
    let path = format!("repos/{}/{}", repo.owner, repo.repo);
    let found = rest(core, "GET", &path, None).await?;
    Ok(found["permissions"]["push"] == true)
}

/// Creates an issue in the project's repository.
pub async fn create_issue(
    core: &Core,
    project: &Project,
    title: &str,
    body: &str,
    labels: &[String],
    assignees: &[String],
) -> Result<GithubLink, RpcError> {
    let title = title.trim();
    if title.is_empty() {
        return Err(bad_request("A title cannot be empty."));
    }
    let repo = project
        .github
        .as_ref()
        .ok_or_else(|| github_unavailable(NO_REMOTE))?;
    let created = rest(
        core,
        "POST",
        &format!("repos/{}/{}/issues", repo.owner, repo.repo),
        Some(json!({
            "title": title,
            "body": body,
            "labels": matching(title, labels.to_vec()),
            "assignees": assignees,
        })),
    )
    .await
    .map_err(maybe_made)?;
    parse::rest_link(GithubKind::Issue, created).map_err(|err| maybe_made(unreadable(err)))
}

/// GitHub may have made the issue when its answer never came or cannot be read, and an error that
/// only says so would have it posted twice.
fn maybe_made(err: RpcError) -> RpcError {
    if err.code == ErrorCode::Internal || err.message == GhError::TimedOut.to_string() {
        unavailable(MAYBE_DONE)
    } else {
        err
    }
}

/// Gives a posted issue another title or priority. What it is labelled is read first, so that the
/// category's label changes with the title, `rare` with the priority, and every other label stays.
pub(crate) async fn change_issue(
    core: &Core,
    params: GithubChangeIssueParams,
) -> Result<GithubChangedIssue, RpcError> {
    let number = params.issue;
    if params.title.is_none() && params.priority.is_none() {
        return Err(bad_request("Give a title or a priority."));
    }
    if params
        .priority
        .as_deref()
        .is_some_and(|it| !is_priority(it))
    {
        return Err(bad_request(format!("A priority is one of {PRIORITIES:?}.")));
    }
    follows(params.title.as_deref(), None).map_err(bad_request)?;
    let (_, project) = local_issues::home(core, params.thread_id).await?;
    let repo = project
        .github
        .ok_or_else(|| github_unavailable(NO_REMOTE))?;
    let path = format!("repos/{}/{}/issues/{number}", repo.owner, repo.repo);
    let _turn = one_at_a_time().await;
    let now = rest(core, "GET", &path, None).await?;
    if now["pull_request"].is_object() {
        return Err(bad_request(format!(
            "#{number} is a pull request. Change it with gh pr edit."
        )));
    }
    let (title, labels) = title_and_labels(&now)?;
    let title = params.title.unwrap_or(title).trim().to_owned();
    let mut labels = matching(&title, labels);
    if let Some(priority) = &params.priority {
        labels = with_priority(priority, params.rare, labels);
    }
    let change = json!({ "title": title, "labels": labels });
    rest(core, "PATCH", &path, Some(change)).await?;
    retitled(core, &project.id, GithubKind::Issue, number, &title).await?;
    Ok(GithubChangedIssue { title, labels })
}

/// Issues and pull requests share their comments on GitHub.
pub async fn comment(core: &Core, params: &GithubCommentParams) -> Result<GithubComment, RpcError> {
    if params.body.trim().is_empty() {
        return Err(bad_request("A comment cannot be empty."));
    }
    let Some(repo) = core.project(&params.project_id).await?.github else {
        return local_issues::comment(core, params.clone()).await;
    };
    let created = rest(
        core,
        "POST",
        &format!(
            "repos/{}/{}/issues/{}/comments",
            repo.owner, repo.repo, params.number
        ),
        Some(json!({ "body": params.body })),
    )
    .await?;
    parse::rest_comment(created).map_err(unreadable)
}

pub(crate) fn no_original() -> RpcError {
    bad_request("Say which issue it repeats.")
}

/// Closes or reopens, then reads the item again for its full row.
pub async fn set_state(
    core: &Core,
    params: &GithubSetStateParams,
) -> Result<GithubSummary, RpcError> {
    let Some(repo) = core.project(&params.project_id).await?.github else {
        return local_issues::set_state(core, params).await;
    };
    let collection = match params.kind {
        GithubKind::Issue => "issues",
        GithubKind::Pull => "pulls",
    };
    let path = format!(
        "repos/{}/{}/{collection}/{}",
        repo.owner, repo.repo, params.number
    );
    let closed_as = params.closed_as.filter(|_| {
        // Only an issue is closed for a reason.
        !params.open && params.kind == GithubKind::Issue
    });
    let change = match closed_as {
        Some(GithubClosedAs::Duplicate) => {
            let of = params.duplicate_of.ok_or_else(no_original)?;
            close_as_duplicate(core, repo, params.number, of).await?;
            return super::summary(core, &params.project_id, params.kind, params.number).await;
        }
        Some(GithubClosedAs::NotPlanned) => {
            json!({ "state": "closed", "state_reason": "not_planned" })
        }
        Some(GithubClosedAs::Completed) => {
            json!({ "state": "closed", "state_reason": "completed" })
        }
        None => json!({ "state": if params.open { "open" } else { "closed" } }),
    };
    rest(core, "PATCH", &path, Some(change)).await?;
    super::summary(core, &params.project_id, params.kind, params.number).await
}

/// Where a pull request's head lives, for a session started from it.
pub(crate) async fn pull_head(
    core: &Core,
    repo: &GithubRepo,
    number: u32,
) -> Result<PullHead, RpcError> {
    let data = gql(core, queries::HEAD, item_vars(repo, number)).await?;
    parse::head(data)
        .map_err(unreadable)?
        .ok_or_else(|| missing_item(GithubKind::Pull, number))
}

/// The branch checked out in the session's folder, read now: the agent may have switched it.
async fn branch_of(folder: &Path) -> Result<String, RpcError> {
    let output = git::output(folder, &["symbolic-ref", "--short", "-q", "HEAD"])
        .await
        .map_err(internal)?;
    let branch = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !output.status.success() || branch.is_empty() {
        return Err(conflict("This session's folder is not on a branch."));
    }
    Ok(branch)
}

/// Commits on the branch that `origin` has on none of its branches.
async fn unpushed(folder: &Path) -> Result<Vec<GithubCommit>, RpcError> {
    let out = git::run(
        folder,
        &[
            "log",
            MAX_LISTED,
            "--format=%H%x1f%s%x1f%an%x1f%ct",
            "HEAD",
            "--not",
            "--remotes=origin",
        ],
    )
    .await
    .map_err(internal)?;
    Ok(String::from_utf8_lossy(&out)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\u{1f}');
            let sha = fields.next()?.to_owned();
            let headline = fields.next()?.to_owned();
            let author = fields.next()?.to_owned();
            let seconds: i64 = fields.next()?.parse().ok()?;
            Some(GithubCommit {
                sha,
                headline,
                author,
                committed_ms: seconds * 1000,
            })
        })
        .collect())
}

/// Commits on the branch that `base` lacks, against `origin`'s copy of it when there is one;
/// `None` when neither is known here.
async fn ahead(folder: &Path, base: &str) -> Result<Option<u32>, RpcError> {
    for candidate in [format!("origin/{base}"), base.to_owned()] {
        let commit = format!("{candidate}^{{commit}}");
        let known = git::output(folder, &["rev-parse", "--verify", "--quiet", &commit])
            .await
            .map_err(internal)?
            .status
            .success();
        if !known {
            continue;
        }
        let range = format!("{candidate}..HEAD");
        let count = git::run(folder, &["rev-list", "--count", &range])
            .await
            .map_err(internal)?;
        return Ok(String::from_utf8_lossy(&count).trim().parse().ok());
    }
    Ok(None)
}

pub(crate) async fn uncommitted(folder: &Path) -> Result<u32, RpcError> {
    let args = ["status", "--porcelain", "-z", "--no-renames"];
    let status = git::run(folder, &[&args[..], &["--untracked-files=all"]].concat())
        .await
        .map_err(internal)?;
    let status = String::from_utf8_lossy(&status);
    let untracked = status
        .split('\0')
        .filter_map(|line| line.strip_prefix("?? "));
    let copies = copied::untouched(folder, untracked.map(str::to_owned).collect()).await;
    let changed = status.split('\0').filter(|line| !line.is_empty()).count();
    Ok(u32::try_from(changed - copies.len()).unwrap_or(u32::MAX))
}

pub async fn pr_preview(core: &Core, session_id: &SessionId) -> Result<PrPreview, RpcError> {
    let session = core.session_here(session_id).await?;
    let repo = repo_of(core, &session.project_id).await?;
    let folder = Path::new(session.folder());
    let branch = branch_of(folder).await?;
    let vars = json!({ "owner": repo.owner, "name": repo.repo, "branch": branch });
    let found = parse::preview(gql(core, queries::PREVIEW, vars).await?).map_err(unreadable)?;
    let to_push = unpushed(folder).await?;
    let ahead = match ahead(folder, &found.base).await? {
        Some(ahead) => ahead,
        None => u32::try_from(to_push.len()).unwrap_or(u32::MAX),
    };
    // For one of Feresa's own, GitHub would close whatever has that number there.
    let held = session.issue.iter().chain(&session.more_issues);
    let there: Vec<&GithubLink> = held.filter(|issue| !is_local(issue)).collect();
    let (title, body) = match there[..] {
        [issue] => (
            format!("Fix #{}: {}", issue.number, untitled(&issue.title)),
            format!("Fixes #{}.", issue.number),
        ),
        // GitHub closes only the issue right after a keyword, so each one gets its own.
        [_, ..] => (
            session.title.clone(),
            there
                .iter()
                .map(|issue| format!("Fixes #{}.", issue.number))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        [] => (session.title.clone(), String::new()),
    };
    Ok(PrPreview {
        branch,
        base: found.base,
        to_push,
        ahead,
        uncommitted: uncommitted(folder).await?,
        existing: found.existing,
        title,
        body,
    })
}

/// Pushes the session's branch with its upstream, opens the pull request and links it to the
/// session.
pub async fn create_pr(core: &Core, params: &GithubCreatePrParams) -> Result<GithubLink, RpcError> {
    let title = params.title.trim();
    if title.is_empty() {
        return Err(bad_request("A title cannot be empty."));
    }
    let (session, _working) = core.work_in(&params.session_id).await?;
    let repo = repo_of(core, &session.project_id).await?;
    let folder = Path::new(session.folder());
    let branch = branch_of(folder).await?;
    if ahead(folder, &params.base).await? == Some(0) {
        return Err(conflict(format!(
            "This branch has nothing that {} does not.",
            params.base
        )));
    }
    let hooks = hooks_in(core, &session.id, folder).await;
    if hooks == Hooks::Off {
        tracing::info!(session = %session.id.0, "no hook runs as its branch is pushed");
    }
    let push = ["push", "-u", "origin", &branch];
    let push = git::with_hooks(hooks, git::output_within(folder, &push, PUSH_TIMEOUT))
        .await
        .map_err(|err| unavailable(format!("git push failed: {err:#}")))?;
    if !push.status.success() {
        let stderr = String::from_utf8_lossy(&push.stderr);
        let said = stderr
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("git gave no reason.");
        return Err(unavailable(format!("git push failed: {}", said.trim())));
    }
    let created = rest(
        core,
        "POST",
        &format!("repos/{}/{}/pulls", repo.owner, repo.repo),
        Some(json!({
            "title": title,
            "body": params.body,
            "head": branch,
            "base": params.base,
            "draft": params.draft,
        })),
    )
    .await?;
    let link = GithubLink {
        state: Some(GithubState::Open),
        head: Some(branch),
        ..parse::rest_link(GithubKind::Pull, created).map_err(unreadable)?
    };
    let id = params.session_id.clone();
    let pull = link.clone();
    core.change(move |db, out| {
        let Some(current) = sessions::get(db, &id)? else {
            return Ok(());
        };
        if let Some(session) = sessions::set_links(db, &id, current.issue.as_ref(), Some(&pull))? {
            out.broadcast::<OnSessionChanged>(&session);
        }
        Ok(())
    })
    .await?;
    Ok(link)
}
