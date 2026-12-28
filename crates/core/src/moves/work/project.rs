//! Making a project the receiving device does not have.

use std::collections::HashSet;
use std::path::Path;

use anyhow::Context;
use uuid::Uuid;

use super::folders::{Git, delete, files_in};
use super::packing::Bench;
use super::refs::{git_dirs, head_of};
use super::{FETCH, LONG, files_of, settled, text, tree_of, trimmed};
use crate::git;
use crate::moves::exchange::patiently;
use crate::worktrees;

/// Makes a project from a bundle packed with `whole`, as a clone would: `origin` with this
/// address, its default branch (such as `main`) checked out, or else `branch`, or the likeliest one.
/// The folder must be new or empty.
pub async fn set_up_project(
    bundle: &Path,
    folder: &Path,
    origin: Option<&str>,
    origin_head: Option<&str>,
    branch: Option<&str>,
) -> anyhow::Result<()> {
    git::with_limit(LONG, set_up(bundle, folder, origin, origin_head, branch)).await
}

async fn set_up(
    bundle: &Path,
    folder: &Path,
    origin: Option<&str>,
    origin_head: Option<&str>,
    branch: Option<&str>,
) -> anyhow::Result<()> {
    // Another device named them, and git would take these for options.
    anyhow::ensure!(
        !origin.is_some_and(|url| url.starts_with('-')),
        "the address of origin is an option"
    );
    anyhow::ensure!(
        origin_head.is_none_or(git::is_ref_name),
        "the default branch has no name of a branch"
    );
    let existed = folder.exists();
    if existed {
        anyhow::ensure!(
            std::fs::read_dir(folder)?.next().is_none(),
            "{} is already there and is not empty",
            folder.display()
        );
    }
    std::fs::create_dir_all(folder)?;
    let mut refs = String::new();
    let made = fill_project(bundle, folder, origin, origin_head, branch, &mut refs).await;
    let Err(err) = made else {
        return Ok(());
    };
    Err(match take_back(folder, existed, &refs).await {
        Ok(()) => err,
        Err(left) => err.context(format!("{left:#}")),
    })
}

/// Deletes a project that `set_up_project` has just made, unless something has been put in it since.
/// The folder stays when it `existed` before.
pub async fn take_back_project(folder: &Path, existed: bool) -> anyhow::Result<()> {
    let refs = refs_of(folder).await?;
    git::with_limit(LONG, take_back(folder, existed, &refs)).await
}

/// Deletes a project half made, unless something else has been put in it.
async fn take_back(folder: &Path, existed: bool, refs: &str) -> anyhow::Result<()> {
    let aside = folder.with_file_name(format!(".feresa-undo-{}", Uuid::now_v7()));
    patiently(|| Ok(()), || std::fs::rename(folder, &aside))
        .await
        .with_context(|| format!("deleting {}", folder.display()))?;
    let files = only_the_project(&aside, refs).await.unwrap_or(None);
    let gone = match files {
        Some(files) => delete(&aside, &files, Git::Folder).await?,
        None => false,
    };
    if !gone {
        let free = || {
            anyhow::ensure!(!folder.exists(), "{} is there again", folder.display());
            Ok(())
        };
        let back = patiently(free, || std::fs::rename(&aside, folder)).await;
        let left = if back.is_ok() { folder } else { &aside };
        anyhow::bail!(
            "the project was not made, and {} may hold something else too",
            left.display()
        );
    }
    if existed {
        std::fs::create_dir(folder)?;
    }
    Ok(())
}

/// Every ref with where it is, the stash included, and what `HEAD` is on.
async fn refs_of(folder: &Path) -> anyhow::Result<String> {
    let args = [
        "for-each-ref",
        "--format=%(refname) %(objectname) %(symref)",
    ];
    let refs = trimmed(&git::run(folder, &args).await?);
    let head = head_of(&folder.join(".git"))
        .await
        .with_context(|| format!("git cannot say what {} is on", folder.display()))?;
    Ok(format!("{refs}\n{head}"))
}

/// The project's files, when nothing has been put into it, or into its repository, besides what
/// making it did.
async fn only_the_project(folder: &Path, refs: &str) -> anyhow::Result<Option<Vec<String>>> {
    let files = files_in(folder, Git::Folder)?;
    let git_dir = folder.join(".git");
    if files.is_empty() && !git_dir.exists() {
        return Ok(Some(files));
    }
    // A worktree added from it has its repository here.
    if git_dirs(folder)?.len() > 1 {
        return Ok(None);
    }
    // A commit taken back since is only in a log.
    let logged = ["log", "--format=%H", "--reflog", "--not", "--all"];
    if refs_of(folder).await? != refs
        || git_dir.join("index.lock").exists()
        || !settled(folder, &logged).await?.is_empty()
    {
        return Ok(None);
    }
    let has_index = git_dir.join("index").exists();
    if files.is_empty() && !has_index {
        return Ok(Some(files));
    }
    let head = tree_of(folder, "HEAD").await?;
    let bench = Bench::new(folder, git_dir, &head)?;
    if has_index && bench.staged().await? != head {
        return Ok(None);
    }
    if files.is_empty() {
        return Ok(Some(files));
    }
    let made: HashSet<_> = files_of(folder, &head).await?.into_iter().collect();
    bench.read_tree("made", &head).await?;
    let changed = bench.changed_in(folder, "made").await?;
    let all = files
        .iter()
        .all(|path| made.contains(path) && !changed.contains(path));
    Ok(all.then_some(files))
}

async fn fill_project(
    bundle: &Path,
    folder: &Path,
    origin: Option<&str>,
    origin_head: Option<&str>,
    branch: Option<&str>,
    refs: &mut String,
) -> anyhow::Result<()> {
    let bundle = std::path::absolute(bundle)?;
    git::run(folder, &["init", "-q"]).await?;
    *refs = refs_of(folder).await?;
    if cfg!(windows) {
        git::run(folder, &["config", "core.longpaths", "true"]).await?;
    }
    let mut args = FETCH.to_vec();
    args.extend([
        "--atomic",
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
    *refs = refs_of(folder).await?;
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
                *refs = refs_of(folder).await?;
            }
            if known && !branches.iter().any(|branch| branch == name) {
                let branch = format!("refs/heads/{name}");
                git::run(folder, &["update-ref", &branch, &remote, ""]).await?;
                *refs = refs_of(folder).await?;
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
            let usual = [origin_head.or(branch).unwrap_or("main"), "main", "master"];
            let named = |name: &&str| branches.iter().any(|branch| branch == name);
            usual.into_iter().find(named).map(str::to_owned)
        })
        .or_else(|| branches.first().cloned())
        .context("the bundle holds no branch")?;
    let branch = format!("refs/heads/{checked_out}");
    git::run(folder, &["symbolic-ref", "HEAD", &branch]).await?;
    *refs = refs_of(folder).await?;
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
        let made = fill_project(&bundle, &folder, None, None, None, &mut String::new()).await;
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
            let refs = refs_of(&folder).await.unwrap();
            assert_eq!(take_back(&folder, false, &refs).await.is_err(), stays);
            assert_eq!(folder.exists(), stays);
            if stays {
                assert_eq!(std::fs::read_to_string(folder.join(path)).unwrap(), text);
            }
        }
    }

    #[tokio::test]
    async fn a_project_half_made_goes_unless_its_repository_holds_something_else() {
        let who = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
        let commit = &["commit", "-q", "--allow-empty", "-m", "the owner's"][..];
        for (theirs, stays) in [
            (&[][..], false),
            (&[commit][..], true),
            (&[commit, &["reset", "-q", "--soft", "HEAD~"]], true),
            (&[&["branch", "theirs"]], true),
            (&[&["switch", "-q", "--detach"]], true),
            (&[&["stash", "push", "-q", "-u"]], true),
            (&[&["rm", "-q", "--cached", "a.txt"]], true),
            (&[&["worktree", "add", "-q", "--detach", "../theirs"]], true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let folder = dir.path().join("app");
            project(&folder).await;
            let refs = refs_of(&folder).await.unwrap();
            for args in theirs {
                if args[0] == "stash" {
                    std::fs::write(folder.join("b.txt"), "the owner's\n").unwrap();
                }
                git::run(&folder, &[&who, *args].concat()).await.unwrap();
            }
            let taken = take_back(&folder, false, &refs).await;
            assert_eq!(
                (taken.is_err(), folder.exists()),
                (stays, stays),
                "{theirs:?}"
            );
        }
    }
}
