//! Making a project the receiving device does not have.

use std::path::Path;

use anyhow::Context;

use super::{FETCH, settled, text};
use crate::git;
use crate::worktrees;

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
