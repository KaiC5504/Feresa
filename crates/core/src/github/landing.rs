//! What merging a pull request by itself asks of GitHub.

use feresa_protocol::{GithubKind, GithubPullChecks, GithubRepo, GithubState, RpcError};

use serde_json::Value;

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

/// The newest run of each workflow for a commit.
pub(crate) struct WorkflowRuns {
    pub count: usize,
    pub going: usize,
    /// The names of those that failed. One that GitHub cannot read has no job, and so no check.
    pub failed: Vec<String>,
}

/// A job that waits for another one is among the checks only once it can start, but its run is
/// there before.
pub(crate) async fn workflow_runs(
    core: &Core,
    repo: &GithubRepo,
    commit: &str,
) -> Result<WorkflowRuns, RpcError> {
    let path = format!(
        "repos/{}/{}/actions/runs?head_sha={commit}&per_page=100",
        repo.owner, repo.repo
    );
    let said = rest(core, "GET", &path, None).await?;
    let Some(runs) = said["workflow_runs"].as_array() else {
        return Err(unreadable(anyhow::anyhow!("no list of workflow runs")));
    };
    let mut newest: Vec<&Value> = Vec::new();
    // GitHub lists the newest first.
    for run in runs {
        let same =
            |it: &&Value| it["workflow_id"] == run["workflow_id"] && it["event"] == run["event"];
        if !newest.iter().any(same) {
            newest.push(run);
        }
    }
    let has_failed = |run: &&&Value| {
        let ends = ["failure", "startup_failure", "timed_out", "action_required"];
        ends.iter().any(|end| run["conclusion"] == *end)
    };
    let name = |run: &&Value| run["name"].as_str().unwrap_or("a workflow").to_owned();
    Ok(WorkflowRuns {
        count: newest.len(),
        going: runs
            .iter()
            .filter(|run| run["status"] != "completed")
            .count(),
        failed: newest.iter().filter(has_failed).map(name).collect(),
    })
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
