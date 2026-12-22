//! What a move cannot carry, told before anything is stopped.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::{entries, line, paths, settled};
use crate::git;
use crate::moves::is_signing_key;
use crate::worktrees;

/// Why this folder's work cannot be moved, as a sentence for the owner.
pub async fn refuse_reason(folder: &Path) -> anyhow::Result<Option<String>> {
    if !git::is_repo(folder) {
        return Ok(Some(
            "This session's folder is not a git repository, so it cannot be moved.".into(),
        ));
    }
    let git_dir = PathBuf::from(line(folder, &["rev-parse", "--absolute-git-dir"]).await?);
    if let Some(what) = unfinished(&git_dir) {
        return Ok(Some(format!(
            "A {what} is not finished in this folder. Finish it or abort it, then move."
        )));
    }
    if !worktrees::commit_exists(folder, "HEAD").await? {
        return Ok(Some(
            "This project has no commits yet. Make the first one, then move.".into(),
        ));
    }
    match git::head(folder).await {
        git::Head::Branch(_) => {}
        git::Head::Detached => {
            return Ok(Some(
                "This folder is not on a branch (git calls it a detached HEAD). Switch to a branch, then move."
                    .into(),
            ));
        }
        git::Head::Unknown => anyhow::bail!("git cannot say what {} is on", folder.display()),
    }
    if is_shallow(folder).await? {
        return Ok(Some(
            "This project is a shallow clone, without its whole history. Run `git fetch --unshallow`, then move."
                .into(),
        ));
    }
    if is_partial(folder).await? {
        return Ok(Some(
            "This project is a partial clone, without all of its files' history, so it cannot be moved."
                .into(),
        ));
    }
    let listed = settled(folder, &["ls-files", "-v", "-s", "-z"]).await?;
    let tracked = entries(&listed);
    if let Some(entry) = tracked.iter().find(|entry| entry.stage != "0") {
        return Ok(Some(format!(
            "Some files still have conflicts, such as {}. Resolve them, then move.",
            entry.path
        )));
    }
    if let Some(entry) = tracked.iter().find(|entry| entry.mode == "160000") {
        return Ok(Some(format!(
            "This project has a submodule at {}, and projects with submodules cannot be moved.",
            entry.path
        )));
    }
    let untracked = paths(&settled(folder, &["ls-files", "-o", "--exclude-standard", "-z"]).await?);
    let mut all: Vec<String> = tracked.into_iter().map(|entry| entry.path).collect();
    let look = {
        let (folder, tracked) = (folder.to_path_buf(), all.clone());
        let untracked = untracked.clone();
        move || trouble_on_disk(&folder, &tracked, &untracked)
    };
    if let Some(reason) = tokio::task::spawn_blocking(look).await? {
        return Ok(Some(reason));
    }
    all.extend(untracked);
    if uses_lfs(folder, &all).await? {
        return Ok(Some(
            "This project uses Git LFS, and projects with Git LFS cannot be moved.".into(),
        ));
    }
    let keys: Vec<_> = all
        .into_iter()
        .filter(|path| is_signing_key(Path::new(path)))
        .collect();
    if !keys.is_empty() {
        let args = ["ls-tree", "-r", "--name-only", "-z", "HEAD"];
        let committed: HashSet<_> = paths(&settled(folder, &args).await?).into_iter().collect();
        if let Some(key) = keys.iter().find(|key| !committed.contains(*key)) {
            return Ok(Some(format!(
                "{key} looks like a signing key, which Feresa never sends, and git does not ignore it. Add it to .gitignore, then move."
            )));
        }
    }
    Ok(None)
}

fn unfinished(git_dir: &Path) -> Option<&'static str> {
    [
        ("MERGE_HEAD", "merge"),
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
        ("sequencer", "cherry-pick or revert"),
        ("BISECT_LOG", "bisect"),
    ]
    .into_iter()
    .find(|(file, _)| git_dir.join(file).exists())
    .map(|(_, what)| what)
}

pub(super) async fn is_shallow(repo: &Path) -> anyhow::Result<bool> {
    Ok(line(repo, &["rev-parse", "--is-shallow-repository"]).await? == "true")
}

pub(super) async fn is_partial(repo: &Path) -> anyhow::Result<bool> {
    let keys = r"^(extensions\.partialclone|remote\..*\.(promisor|partialclonefilter))$";
    let found = git::output(repo, &["config", "--get-regexp", keys]).await?;
    Ok(found.status.success())
}

/// What `git add` would fail on, or would silently take or leave behind.
fn trouble_on_disk(folder: &Path, tracked: &[String], untracked: &[String]) -> Option<String> {
    let nested = |path: &str| {
        format!(
            "There is another repository inside this one, at {path}. Move it out or add it to .gitignore, then move."
        )
    };
    for path in untracked {
        if let Some(path) = path.strip_suffix('/') {
            return Some(nested(path));
        }
        // Not found means it went away since git listed it, as an agent's temporary files do.
        if let Err(err) = folder.join(path).symlink_metadata()
            && err.kind() != ErrorKind::NotFound
        {
            return Some(format!(
                "Git cannot read {path}, so the folder cannot be packed. Delete it or add it to .gitignore, then move."
            ));
        }
    }
    let mut seen = HashSet::new();
    for path in tracked.iter().chain(untracked) {
        let mut path = path.as_str();
        while let Some((parent, _)) = path.rsplit_once('/') {
            if !seen.insert(parent) {
                break;
            }
            path = parent;
        }
    }
    let mut folders: Vec<_> = seen.into_iter().collect();
    folders.sort_unstable();
    for path in folders {
        let inner = folder.join(path);
        // Git walks through a Windows junction as if the files behind it were the project's.
        if inner.symlink_metadata().is_ok_and(|it| it.is_symlink()) {
            return Some(format!(
                "{path} is a link to a folder elsewhere, and links are never sent. Add it to .gitignore, then move."
            ));
        }
        if inner.join(".git").symlink_metadata().is_ok() {
            return Some(nested(path));
        }
    }
    None
}

async fn uses_lfs(folder: &Path, files: &[String]) -> anyhow::Result<bool> {
    let mut rules = Vec::new();
    let info = [
        "rev-parse",
        "--path-format=absolute",
        "--git-path",
        "info/attributes",
    ];
    rules.extend(std::fs::read(line(folder, &info).await?).ok());
    for path in files {
        if path != ".gitattributes" && !path.ends_with("/.gitattributes") {
            continue;
        }
        rules.push(match std::fs::read(folder.join(path)) {
            Ok(text) => text,
            Err(_) => settled(folder, &["cat-file", "blob", &format!(":{path}")])
                .await
                .unwrap_or_default(),
        });
    }
    Ok(rules.iter().any(|text| {
        String::from_utf8_lossy(text).lines().any(|line| {
            !line.trim_start().starts_with('#')
                && line.split_whitespace().any(|word| word == "filter=lfs")
        })
    }))
}
