//! The branch on `origin` that a session's branch follows. Without it a pushed branch counts as
//! never pushed where it lands, and is renamed away from its pull request.

use std::path::Path;

use anyhow::Context;
use serde::{Deserialize, Serialize};

use super::{is_object_id, trimmed};
use crate::git;
use crate::worktrees;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Upstream {
    /// Its name on `origin`.
    branch: String,
    /// Where it was when last fetched; `None` when it is gone from there.
    pub(super) tip: Option<String>,
}

/// What a landing changes for a branch to follow its upstream, and how it was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Follow {
    upstream: String,
    remote_was: Option<String>,
    merge_was: Option<String>,
    fetched: Option<Fetched>,
}

/// A move of `origin/<upstream>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Fetched {
    to: String,
    was: Option<String>,
}

/// What the branch follows, when that is on `origin`.
pub(super) async fn upstream_of(folder: &Path, branch: &str) -> anyhow::Result<Option<Upstream>> {
    let format = "--format=%(upstream:remotename)%00%(upstream:remoteref)%00%(upstream)";
    let branch = format!("refs/heads/{branch}");
    let said = trimmed(&git::run(folder, &["for-each-ref", format, &branch]).await?);
    let mut parts = said.split('\0');
    let (Some("origin"), Some(there), Some(here)) = (parts.next(), parts.next(), parts.next())
    else {
        return Ok(None);
    };
    let Some(name) = there.strip_prefix("refs/heads/") else {
        return Ok(None);
    };
    let tip = if worktrees::commit_exists(folder, here).await? {
        Some(worktrees::rev(folder, here).await?)
    } else {
        None
    };
    Ok(Some(Upstream {
        branch: name.to_owned(),
        tip,
    }))
}

/// Decides what has to change for `branch`, changing nothing. `None` where there is no `origin`
/// to follow.
pub(super) async fn plan(
    repo: &Path,
    branch: &str,
    upstream: Option<Upstream>,
) -> anyhow::Result<Option<Follow>> {
    let Some(upstream) = upstream else {
        return Ok(None);
    };
    let origin = git::output(repo, &["remote", "get-url", "origin"]).await?;
    if !origin.status.success() {
        return Ok(None);
    }
    let there = format!("refs/heads/{}", upstream.branch);
    let valid = git::output(repo, &["check-ref-format", &there]).await?;
    anyhow::ensure!(
        valid.status.success(),
        "{:?} is not a branch name",
        upstream.branch
    );
    let fetched = match upstream.tip {
        Some(tip) => fetched(repo, &upstream.branch, tip).await?,
        None => None,
    };
    Ok(Some(Follow {
        remote_was: setting(repo, branch, "remote").await?,
        merge_was: setting(repo, branch, "merge").await?,
        upstream: upstream.branch,
        fetched,
    }))
}

/// Only forward: the receiving device may have fetched more recently than the sending one.
async fn fetched(repo: &Path, name: &str, to: String) -> anyhow::Result<Option<Fetched>> {
    anyhow::ensure!(is_object_id(&to), "{to:?} is not a commit id");
    let reference = format!("refs/remotes/origin/{name}");
    let format = "--format=%(refname)";
    let known = trimmed(&git::run(repo, &["for-each-ref", format, "refs/remotes/origin"]).await?);
    if !known.lines().any(|known| known == reference) {
        // One left from a branch long gone can be in the way: `fix` beside `fix/a`, or on Windows
        // `Fix`. Its place is for the next fetch to clear.
        let wanted = format!("{}/", reference.to_lowercase());
        let blocked = known.lines().any(|known| {
            let known = format!("{}/", known.to_lowercase());
            known.starts_with(&wanted) || wanted.starts_with(&known)
        });
        return Ok((!blocked).then_some(Fetched { to, was: None }));
    }
    let was = worktrees::rev(repo, &reference).await?;
    let forward = was != to && worktrees::is_ancestor(repo, &was, &to).await?;
    Ok(forward.then_some(Fetched { to, was: Some(was) }))
}

pub(super) async fn follow(repo: &Path, branch: &str, follow: &Follow) -> anyhow::Result<()> {
    if let Some(Fetched { to, was }) = &follow.fetched {
        let reference = format!("refs/remotes/origin/{}", follow.upstream);
        // An empty old value means there must be none yet.
        let was = was.as_deref().unwrap_or_default();
        git::run(repo, &["update-ref", &reference, to, was]).await?;
    }
    set(repo, branch, "remote", Some("origin")).await?;
    set(repo, branch, "merge", Some(&follow.merge())).await
}

/// Puts back what is still as `follow` left it.
pub(super) async fn unfollow(repo: &Path, branch: &str, follow: &Follow) -> anyhow::Result<()> {
    if let Some(Fetched { to, was }) = &follow.fetched {
        let reference = format!("refs/remotes/origin/{}", follow.upstream);
        if worktrees::commit_exists(repo, &reference).await?
            && worktrees::rev(repo, &reference).await? == *to
        {
            let args = match was {
                Some(was) => vec!["update-ref", &reference, was, to],
                None => vec!["update-ref", "-d", &reference, to],
            };
            git::run(repo, &args).await?;
        }
    }
    let merge = follow.merge();
    for (key, ours, was) in [
        ("remote", "origin", &follow.remote_was),
        ("merge", merge.as_str(), &follow.merge_was),
    ] {
        if setting(repo, branch, key).await?.as_deref() == Some(ours) {
            set(repo, branch, key, was.as_deref()).await?;
        }
    }
    Ok(())
}

impl Follow {
    fn merge(&self) -> String {
        format!("refs/heads/{}", self.upstream)
    }
}

/// The repository's own setting for the branch.
async fn setting(repo: &Path, branch: &str, key: &str) -> anyhow::Result<Option<String>> {
    let key = format!("branch.{branch}.{key}");
    let args = ["config", "--local", "--get-all", &key];
    let said = git::output(repo, &args).await?;
    // Exits 1 when it is not set.
    if said.status.code() == Some(1) {
        return Ok(None);
    }
    git::succeeded(repo, &args, said.status, &said.stderr)?;
    let value = trimmed(&said.stdout);
    anyhow::ensure!(value.lines().count() == 1, "{key} is set more than once");
    Ok(Some(value))
}

async fn set(repo: &Path, branch: &str, key: &str, to: Option<&str>) -> anyhow::Result<()> {
    let key = format!("branch.{branch}.{key}");
    match to {
        Some(value) => git::run(repo, &["config", "--local", &key, value]).await,
        None => git::run(repo, &["config", "--local", "--unset", &key]).await,
    }
    .with_context(|| format!("setting {key}"))?;
    Ok(())
}
