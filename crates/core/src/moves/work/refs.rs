//! Moving refs so that each move can be told from everybody else's: git writes the landing's id
//! into the ref's log together with the new value.

use std::path::{Path, PathBuf};

use super::{common_dir, settled, trimmed};
use crate::git;
use crate::worktrees;

fn message(id: &str) -> String {
    format!("feresa: move {id}")
}

/// Fails when the ref is not at `was` any more, or is there although `was` is `None`.
pub(super) async fn move_ref(
    repo: &Path,
    reference: &str,
    to: &str,
    was: Option<&str>,
    id: &str,
) -> anyhow::Result<()> {
    let (message, was) = (message(id), was.unwrap_or_default());
    let args = [
        "update-ref",
        "--create-reflog",
        "-m",
        &message,
        reference,
        to,
        was,
    ];
    git::run(repo, &args).await?;
    Ok(())
}

/// Whether this landing was the last to move the ref.
pub(super) async fn moved_by(repo: &Path, reference: &str, id: &str) -> bool {
    let args = ["log", "-g", "-1", "--format=%gs", reference, "--"];
    settled(repo, &args)
        .await
        .is_ok_and(|said| trimmed(&said) == message(id))
}

pub(super) async fn move_back(
    repo: &Path,
    reference: &str,
    to: Option<&str>,
    from: &str,
) -> anyhow::Result<()> {
    let args = match to {
        Some(to) => vec![
            "update-ref",
            "-m",
            "feresa: move undone",
            reference,
            to,
            from,
        ],
        None => vec!["update-ref", "-d", reference, from],
    };
    git::run(repo, &args).await?;
    Ok(())
}

pub(super) async fn value_of(repo: &Path, reference: &str) -> anyhow::Result<Option<String>> {
    if !worktrees::commit_exists(repo, reference).await? {
        return Ok(None);
    }
    Ok(Some(worktrees::rev(repo, reference).await?))
}

/// What `HEAD` holds in a worktree's own git folder: `refs/heads/…`, or a commit.
pub(super) async fn head_of(git_dir: &Path) -> Option<String> {
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let Some(reference) = head.trim().strip_prefix("ref: ") else {
        return Some(head.trim().to_owned());
    };
    if reference != "refs/heads/.invalid" {
        return Some(reference.to_owned());
    }
    // A repository that keeps its refs in tables has only a stand-in in the file.
    let at = format!("--git-dir={}", git_dir.to_str()?);
    for args in [
        [at.as_str(), "symbolic-ref", "-q", "HEAD"],
        [at.as_str(), "rev-parse", "--verify", "HEAD"],
    ] {
        let said = git::output(git_dir, &args).await.ok()?;
        if said.status.success() {
            return Some(trimmed(&said.stdout));
        }
    }
    None
}

/// The git folders of the project folder and of every worktree.
pub(super) async fn git_dirs(repo: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let common = common_dir(repo).await?;
    let mut dirs = vec![common.clone()];
    if let Ok(linked) = std::fs::read_dir(common.join("worktrees")) {
        dirs.extend(linked.flatten().map(|entry| entry.path()));
    }
    Ok(dirs)
}

/// Whether a worktree besides this one is on the branch, or rebases or bisects it, which takes
/// `HEAD` off it for a while.
pub(super) async fn used_elsewhere(
    repo: &Path,
    branch: &str,
    besides: Option<&Path>,
) -> anyhow::Result<bool> {
    let besides = besides.map(worktrees::path_key);
    for dir in git_dirs(repo).await? {
        if Some(worktrees::path_key(&dir)) == besides {
            continue;
        }
        if head_of(&dir).await.as_deref() == Some(branch) {
            return Ok(true);
        }
        let short = branch.trim_start_matches("refs/heads/");
        let held = [
            "rebase-merge/head-name",
            "rebase-merge/update-refs",
            "rebase-apply/head-name",
            "BISECT_START",
        ]
        .iter()
        .filter_map(|file| std::fs::read_to_string(dir.join(file)).ok())
        .any(|text| text.lines().any(|line| line == branch || line == short));
        if held {
            return Ok(true);
        }
    }
    Ok(false)
}
