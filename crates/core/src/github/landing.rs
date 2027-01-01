//! What merging a pull request by itself asks of GitHub.

use feresa_protocol::{GithubKind, GithubPullChecks, GithubRepo, GithubState, RpcError};

use super::{gql, item_vars, missing_item, parse, queries, rest, run, unreadable};
use crate::Core;

pub(crate) struct PullNow {
    pub state: GithubState,
    /// Its newest commit.
    pub head: String,
    /// Whether it comes from a fork.
    pub cross_repo: bool,
    pub checks: GithubPullChecks,
}

pub(crate) async fn pull_now(
    core: &Core,
    repo: &GithubRepo,
    number: u32,
) -> Result<PullNow, RpcError> {
    let data = gql(core, queries::LANDING, item_vars(repo, number)).await?;
    parse::pull_now(data)
        .map_err(unreadable)?
        .ok_or_else(|| missing_item(GithubKind::Pull, number))
}

/// How many workflow runs GitHub has of a commit, and how many of them have not ended. A job that
/// waits for another one is among the checks only once it can start, but its run is there before.
pub(crate) async fn workflow_runs(
    core: &Core,
    repo: &GithubRepo,
    commit: &str,
) -> Result<(usize, usize), RpcError> {
    let path = format!(
        "repos/{}/{}/actions/runs?head_sha={commit}&per_page=100",
        repo.owner, repo.repo
    );
    let said = rest(core, "GET", &path, None).await?;
    let Some(runs) = said["workflow_runs"].as_array() else {
        return Err(unreadable(anyhow::anyhow!("no list of workflow runs")));
    };
    let going = runs.iter().filter(|run| run["status"] != "completed");
    Ok((runs.len(), going.count()))
}

/// Merges it with a merge commit, as git can then tell that the session's work is in. GitHub
/// refuses when `head` is not its newest commit any more.
pub(crate) async fn merge(
    core: &Core,
    repo: &GithubRepo,
    number: u32,
    head: &str,
    (subject, body): (&str, &str),
) -> Result<(), RpcError> {
    let args = vec![
        "pr".into(),
        "merge".into(),
        number.to_string(),
        "-R".into(),
        format!("{}/{}", repo.owner, repo.repo),
        "--merge".into(),
        format!("--match-head-commit={head}"),
        format!("--subject={subject}"),
        format!("--body={body}"),
    ];
    run(core, args, None).await.map(drop)
}
