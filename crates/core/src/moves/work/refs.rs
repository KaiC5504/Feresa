//! Moving refs so that each move can be told from everybody else's: git writes the landing's id
//! into the ref's log together with the new value.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::Context;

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

/// Refs as one look at the repository found them, each with where it is.
pub(super) struct Refs(Vec<(String, String)>);

impl Refs {
    /// Those with these names, and all below them.
    pub(super) async fn read(repo: &Path, names: &[&str]) -> anyhow::Result<Self> {
        let format = "--format=%(refname) %(objectname)";
        let listed = git::run(repo, &[&["for-each-ref", format], names].concat()).await?;
        let listed = String::from_utf8_lossy(&listed);
        let refs = listed.lines().filter_map(|line| line.split_once(' '));
        Ok(Self(
            refs.map(|(name, id)| (name.to_owned(), id.to_owned()))
                .collect(),
        ))
    }

    /// By its exact name: where files go by any spelling, git finds `Topic` for `topic` too.
    pub(super) fn value_of(&self, reference: &str) -> Option<&String> {
        let found = self.0.iter().find(|(name, _)| name == reference);
        found.map(|(_, id)| id)
    }

    /// The names of those below a folder of refs, such as `refs/heads/`, without that.
    pub(super) fn below(&self, folder: &str) -> Vec<String> {
        let names = self
            .0
            .iter()
            .filter_map(|(name, _)| name.strip_prefix(folder));
        names.map(str::to_owned).collect()
    }
}

pub(super) async fn value_of(repo: &Path, reference: &str) -> anyhow::Result<Option<String>> {
    let refs = Refs::read(repo, &[reference]).await?;
    Ok(refs.value_of(reference).cloned())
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
pub(super) fn git_dirs(repo: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let common = common_dir(repo)?;
    let mut dirs = vec![common.clone()];
    dirs.extend(linked(&common)?);
    Ok(dirs)
}

/// Git's own folder for each worktree besides the project folder.
pub(super) fn linked(common_dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let all = common_dir.join("worktrees");
    let looking = || format!("looking into {}", all.display());
    let entries = match std::fs::read_dir(&all) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.with_context(looking)?,
    };
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = entry.with_context(looking)?;
        if !entry.file_type().with_context(looking)?.is_file() {
            dirs.push(entry.path());
        }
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
    let short = branch.trim_start_matches(HEADS);
    for dir in git_dirs(repo)? {
        if Some(worktrees::path_key(&dir)) == besides {
            continue;
        }
        match head_of(&dir).await {
            Some(head) if worktrees::same_name(repo, &head, branch).await? => return Ok(true),
            None if dir.join("HEAD").try_exists().unwrap_or(true) => {
                anyhow::bail!("git cannot say what {} is on", dir.display())
            }
            _ => {}
        }
        for file in [
            "rebase-merge/head-name",
            "rebase-merge/update-refs",
            "rebase-apply/head-name",
            "BISECT_START",
        ] {
            let file = dir.join(file);
            let held = match std::fs::read(&file) {
                Err(err) if err.kind() == ErrorKind::NotFound => continue,
                held => held.with_context(|| format!("reading {}", file.display()))?,
            };
            let held = String::from_utf8_lossy(&held);
            for line in held.lines() {
                if worktrees::same_name(repo, line, branch).await?
                    || worktrees::same_name(repo, line, short).await?
                {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_git_folders_are_those_git_names() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("app");
        std::fs::create_dir(&repo).unwrap();
        let who = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
        let commit = &["commit", "-q", "--allow-empty", "-m", "first"][..];
        let add = &["worktree", "add", "-q", "--detach"][..];
        let relative = &["-c", "worktree.useRelativePaths=true"][..];
        for args in [
            &["init", "-q"][..],
            &[&who, commit].concat(),
            &[add, &["../full"]].concat(),
            &[relative, add, &["../relative"]].concat(),
        ] {
            git::run(&repo, args).await.unwrap();
        }
        for name in ["app", "full", "relative"] {
            let folder = dir.path().join(name);
            let git_dir = super::super::git_dir_of(&folder).unwrap();
            for (ours, asked) in [
                (git_dir, "--git-dir"),
                (common_dir(&folder).unwrap(), "--git-common-dir"),
            ] {
                let args = ["rev-parse", "--path-format=absolute", asked];
                let said = trimmed(&git::run(&folder, &args).await.unwrap());
                let (ours, gits) = (worktrees::path_key(&ours), Path::new(&said));
                assert_eq!(ours, worktrees::path_key(gits), "{name} {asked}");
            }
        }
    }

    #[tokio::test]
    async fn worktrees_that_cannot_be_listed_are_not_none() {
        let repo = tempfile::tempdir().unwrap();
        let repo = repo.path();
        git::run(repo, &["init", "-q"]).await.unwrap();
        assert_eq!(git_dirs(repo).unwrap().len(), 1);
        std::fs::write(repo.join(".git/worktrees"), "").unwrap();
        assert!(git_dirs(repo).is_err());
        assert!(used_elsewhere(repo, "refs/heads/a", None).await.is_err());
    }
}
