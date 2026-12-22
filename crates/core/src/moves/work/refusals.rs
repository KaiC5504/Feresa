//! What a move cannot carry, told before anything is stopped.

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::Context;

use super::refs::{has_commit, on_branch};
use super::settings::get;
use super::{LONG, entries, line, on_disk, paths, run, settled};
use crate::git;
use crate::moves::{is_sign_in_file, never_sent};

/// Why this folder's work cannot be moved, as a sentence for the owner.
pub async fn refuse_reason(folder: &Path) -> anyhow::Result<Option<String>> {
    git::with_limit(LONG, reason_against(folder)).await
}

async fn reason_against(folder: &Path) -> anyhow::Result<Option<String>> {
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
    if !has_commit(folder, "HEAD").await? {
        return Ok(Some(
            "This project has no commits yet. Make the first one, then move.".into(),
        ));
    }
    if on_branch(folder).await?.is_none() {
        return Ok(Some(
            "This folder is not on a branch (git calls it a detached HEAD). Switch to a branch, then move."
                .into(),
        ));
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
    if uses_lfs(folder, &all, &untracked).await? {
        return Ok(Some(
            "This project uses Git LFS, and projects with Git LFS cannot be moved.".into(),
        ));
    }
    all.extend(untracked);
    unsent_key(folder, &all).await
}

/// A signing key or a sign-in file that would travel with the work in progress: one git does not
/// ignore, and that is not as the last commit has it.
async fn unsent_key(folder: &Path, files: &[String]) -> anyhow::Result<Option<String>> {
    let mut keys: Vec<_> = files.to_vec();
    keys.retain(|path| never_sent(&folder.join(path)).is_some());
    if keys.is_empty() {
        return Ok(None);
    }
    let kind = |key: &str| {
        if is_sign_in_file(&folder.join(key)) {
            "sign-in file"
        } else {
            "signing key"
        }
    };
    let committed = settled(folder, &["ls-tree", "-r", "-z", "HEAD"]).await?;
    let committed: HashMap<_, _> = paths(&committed)
        .into_iter()
        .filter_map(|entry| {
            let (about, path) = entry.split_once('\t')?;
            Some((path.to_owned(), about.rsplit(' ').next()?.to_owned()))
        })
        .collect();
    if let Some(key) = keys.iter().find(|key| !committed.contains_key(*key)) {
        return Ok(Some(format!(
            "{key} looks like a {}, which Feresa never sends, and git does not ignore it. Add it to .gitignore, then move.",
            kind(key)
        )));
    }
    let same = |path: &String, id: &str| committed.get(path).is_some_and(|it| it == id);
    let listed = settled(folder, &["ls-files", "-v", "-s", "-z"]).await?;
    let staged = entries(&listed)
        .into_iter()
        .find(|entry| keys.contains(&entry.path) && !same(&entry.path, &entry.id));
    let mut changed = staged.map(|entry| entry.path);
    keys.retain(|key| on_disk(folder, key));
    if changed.is_none() && !keys.is_empty() {
        // Hashed from the files, since git's own comparison trusts times and sizes.
        let list: String = keys.iter().map(|key| format!("{key}\n")).collect();
        let args = ["hash-object", "--stdin-paths"];
        let ids = run(folder, &args, list.as_bytes(), &[]).await?;
        let ids = String::from_utf8_lossy(&ids).into_owned();
        changed = keys
            .iter()
            .zip(ids.lines())
            .find(|(key, id)| !same(key, id))
            .map(|(key, _)| key.clone());
    }
    Ok(changed.map(|key| {
        format!(
            "{key} looks like a {}, which Feresa never sends, and it has changes that are not committed. Take them back or commit them, then move.",
            kind(&key)
        )
    }))
}

pub(super) fn unfinished(git_dir: &Path) -> Option<&'static str> {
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
    // One that cannot be told may be there.
    .find(|(file, _)| git_dir.join(file).try_exists().unwrap_or(true))
    .map(|(_, what)| what)
}

pub(super) async fn is_shallow(repo: &Path) -> anyhow::Result<bool> {
    Ok(line(repo, &["rev-parse", "--is-shallow-repository"]).await? == "true")
}

pub(super) async fn is_partial(repo: &Path) -> anyhow::Result<bool> {
    let keys = r"^(extensions\.partialclone|remote\..*\.(promisor|partialclonefilter))$";
    Ok(get(repo, &["--get-regexp", keys]).await?.is_some())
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

async fn uses_lfs(folder: &Path, tracked: &[String], untracked: &[String]) -> anyhow::Result<bool> {
    let read = |file: &Path| match std::fs::read(file) {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        text => text
            .map(Some)
            .with_context(|| format!("reading {}", file.display())),
    };
    let mut rules = Vec::new();
    let info = [
        "rev-parse",
        "--path-format=absolute",
        "--git-path",
        "info/attributes",
    ];
    rules.extend(read(Path::new(&line(folder, &info).await?))?);
    let is_rules = |path: &&String| *path == ".gitattributes" || path.ends_with("/.gitattributes");
    for path in tracked.iter().filter(is_rules) {
        rules.push(match read(&folder.join(path))? {
            Some(text) => text,
            None => settled(folder, &["cat-file", "blob", &format!(":{path}")]).await?,
        });
    }
    for path in untracked.iter().filter(is_rules) {
        rules.extend(read(&folder.join(path))?);
    }
    Ok(rules.iter().any(|text| {
        String::from_utf8_lossy(text).lines().any(|line| {
            !line.trim_start().starts_with('#')
                && line.split_whitespace().any(|word| word == "filter=lfs")
        })
    }))
}
