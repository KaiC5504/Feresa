//! Moving refs so that each move can be told from everybody else's: git writes the landing's id
//! into the ref's log together with the new value.

use std::path::{Path, PathBuf};

use super::{HEADS, common_dir, settled, trimmed};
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

/// By its exact name: where files go by any spelling, git finds `Topic` for `topic` too.
pub(super) async fn value_of(repo: &Path, reference: &str) -> anyhow::Result<Option<String>> {
    let args = [
        "for-each-ref",
        "--format=%(objectname) %(refname)",
        reference,
    ];
    let listed = git::run(repo, &args).await?;
    Ok(String::from_utf8_lossy(&listed)
        .lines()
        .filter_map(|line| line.split_once(' '))
        .find(|(_, name)| *name == reference)
        .map(|(id, _)| id.to_owned()))
}

/// Whether the repository has this commit. Git failing is not a no.
pub(super) async fn has_commit(repo: &Path, name: &str) -> anyhow::Result<bool> {
    let commit = format!("{name}^{{commit}}");
    let args = ["rev-parse", "--verify", "--quiet", &commit];
    let said = git::output(repo, &args).await?;
    if said.status.code() == Some(1) {
        return Ok(false);
    }
    git::succeeded(repo, &args, said.status, &said.stderr)?;
    Ok(true)
}

/// The branch a folder is on; `None` when it is on none. Git failing is neither.
pub(super) async fn on_branch(folder: &Path) -> anyhow::Result<Option<String>> {
    match git::head(folder).await {
        git::Head::Branch(branch) => Ok(Some(branch)),
        git::Head::Detached => Ok(None),
        git::Head::Unknown => anyhow::bail!("git cannot say what {} is on", folder.display()),
    }
}

/// Fails when there is another branch called `to`.
pub(super) async fn rename(repo: &Path, from: &str, to: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        value_of(repo, &format!("{HEADS}{to}")).await?.is_none(),
        "there is a branch {to} already"
    );
    // A new spelling of the same name is the one case where git finds the branch itself there.
    let respelled = from.to_lowercase() == to.to_lowercase();
    let how = if respelled { "-M" } else { "-m" };
    git::run(repo, &["branch", how, from, to]).await?;
    Ok(())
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
    let same = worktrees::spelling(repo).await?;
    let short = branch.trim_start_matches(HEADS);
    for dir in git_dirs(repo).await? {
        if Some(worktrees::path_key(&dir)) == besides {
            continue;
        }
        match head_of(&dir).await {
            Some(head) if same(&head, branch) => return Ok(true),
            None if dir.join("HEAD").exists() => {
                anyhow::bail!("git cannot say what {} is on", dir.display())
            }
            _ => {}
        }
        let held = [
            "rebase-merge/head-name",
            "rebase-merge/update-refs",
            "rebase-apply/head-name",
            "BISECT_START",
        ]
        .iter()
        .filter_map(|file| std::fs::read_to_string(dir.join(file)).ok())
        .any(|text| {
            text.lines()
                .any(|line| same(line, branch) || same(line, short))
        });
        if held {
            return Ok(true);
        }
    }
    Ok(false)
}
