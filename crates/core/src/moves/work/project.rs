//! Making a project the receiving device does not have.

use std::collections::HashSet;
use std::path::Path;

use anyhow::Context;
use uuid::Uuid;

use super::packing::Bench;
use super::swap::{Git, files_in};
use super::{FETCH, files_of, settled, text};
use crate::git;
use crate::moves::exchange::patiently;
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
    let Err(err) = fill_project(bundle, folder, origin, origin_head).await else {
        return Ok(());
    };
    Err(match take_back(folder, existed).await {
        Ok(()) => err,
        Err(left) => err.context(format!("{left:#}")),
    })
}

/// Deletes a project half made, unless something else has been put in it.
async fn take_back(folder: &Path, existed: bool) -> anyhow::Result<()> {
    let aside = folder.with_file_name(format!(".feresa-undo-{}", Uuid::now_v7()));
    patiently(|| Ok(()), || std::fs::rename(folder, &aside))
        .await
        .with_context(|| format!("deleting {}", folder.display()))?;
    if !only_the_project(&aside).await.unwrap_or(false) {
        let back = std::fs::rename(&aside, folder);
        let left = if back.is_ok() { folder } else { &aside };
        anyhow::bail!(
            "the project was not made, and {} holds other files too",
            left.display()
        );
    }
    patiently(|| Ok(()), || std::fs::remove_dir_all(&aside))
        .await
        .with_context(|| format!("deleting {}", aside.display()))?;
    if existed {
        std::fs::create_dir(folder)?;
    }
    Ok(())
}

async fn only_the_project(folder: &Path) -> anyhow::Result<bool> {
    let files = files_in(folder, Git::Folder)?;
    if files.is_empty() {
        return Ok(true);
    }
    let bench = Bench::new(folder).await?;
    let made: HashSet<_> = files_of(folder, "HEAD").await?.into_iter().collect();
    bench
        .own_in(folder, "made", &["read-tree", "HEAD"], &[])
        .await?;
    let changed = bench.changed_in(folder, "made").await?;
    Ok(files
        .iter()
        .all(|path| made.contains(path) && !changed.contains(path)))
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
            // The address can hold a password, so it is not repeated in the error.
            let set = git::output(folder, &["config", key, value]).await?;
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
    settled(folder, &["read-tree", "HEAD"]).await?;
    // Unlike a reset, it writes over nothing that has appeared here.
    settled(folder, &["checkout-index", "-a", "-u"]).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_file_that_appears_while_a_project_is_made_stays() {
        let dir = tempfile::tempdir().unwrap();
        let (from, folder) = (dir.path().join("from"), dir.path().join("app"));
        project(&from).await;
        let bundle = dir.path().join("it.bundle");
        let args = [
            "bundle",
            "create",
            "-q",
            text(&bundle).unwrap(),
            "--branches",
        ];
        git::run(&from, &args).await.unwrap();
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("a.txt"), "the owner's\n").unwrap();
        let made = fill_project(&bundle, &folder, None, None).await;
        assert!(made.is_err());
        let text = std::fs::read_to_string(folder.join("a.txt")).unwrap();
        assert_eq!(text, "the owner's\n");
    }

    async fn project(folder: &Path) {
        std::fs::create_dir(folder).unwrap();
        std::fs::write(folder.join("a.txt"), "ours\n").unwrap();
        for args in [
            &["init", "-q"][..],
            &["config", "core.autocrlf", "false"],
            &["add", "a.txt"],
            &["commit", "-q", "-m", "first"],
        ] {
            let who = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
            git::run(folder, &[&who, args].concat()).await.unwrap();
        }
    }

    #[tokio::test]
    async fn a_project_half_made_goes_unless_it_holds_something_else() {
        for (path, text, stays) in [
            ("a.txt", "ours\n", false),
            ("a.txt", "the owner's\n", true),
            ("b.txt", "the owner's\n", true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let folder = dir.path().join("app");
            project(&folder).await;
            std::fs::write(folder.join(path), text).unwrap();
            assert_eq!(take_back(&folder, false).await.is_err(), stays);
            assert_eq!(folder.exists(), stays);
            if stays {
                assert_eq!(std::fs::read_to_string(folder.join(path)).unwrap(), text);
            }
        }
    }
}
