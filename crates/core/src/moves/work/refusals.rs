//! What a move cannot carry, told before anything is stopped.

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::path::Path;

use anyhow::Context;

use super::packing::Bench;
use super::refs::{has_commit, head_of};
use super::settings::{Settings, is_partial};
use super::upstream::{Tips, tips_of};
use super::{
    Entry, HEADS, LONG, entries, git_dir_of, objects, on_disk, paths, run, settled, shared_by,
};
use crate::git;
use crate::moves::{is_sign_in_file, never_sent};
use crate::worktrees;

/// Why this folder's work cannot be moved, as a sentence for the owner.
pub async fn refuse_reason(folder: &Path) -> anyhow::Result<Option<String>> {
    let looked = git::with_limit(LONG, look(folder)).await?;
    Ok(looked.err())
}

/// Why a project's commits cannot be sent whole, as a sentence for the owner.
pub async fn refuse_whole(folder: &Path) -> anyhow::Result<Option<String>> {
    git::with_limit(LONG, async {
        let refused = |why: &str| Ok(Some(why.to_owned()));
        if !git::is_repo(folder) {
            return refused("Git does not track this project, so it cannot be sent.");
        }
        let git_dir = git_dir_of(folder)?;
        let common = shared_by(&git_dir)?;
        let on = head_of(&git_dir).await;
        let on = on.with_context(|| format!("git cannot say what {} is on", folder.display()))?;
        // Only branches go along, and commits made there may be on none.
        if !on.starts_with(HEADS) {
            return refused(
                "This project is not on a branch (git calls it a detached HEAD). Switch to a branch, then send it.",
            );
        }
        if !has_commit(folder, "HEAD").await? {
            return refused("This project has no commits yet. Make the first one, then send it.");
        }
        if is_shallow(&common)? {
            return refused(
                "This project is a shallow clone, without its whole history. Run `git fetch --unshallow`, then send it.",
            );
        }
        if is_partial(folder).await? {
            return refused(
                "This project is a partial clone, without all of its files' history, so it cannot be sent.",
            );
        }
        let tracked = entries(&settled(folder, &["ls-files", "-v", "-s", "-z"]).await?);
        if let Some(entry) = tracked.iter().find(|entry| entry.mode == "160000") {
            return Ok(Some(format!(
                "This project has a submodule at {}, and projects with submodules cannot be sent.",
                entry.path
            )));
        }
        if uses_lfs(folder, &common, &tracked, &[]).await? {
            return refused("This project uses Git LFS, and projects with Git LFS cannot be sent.");
        }
        Ok(None)
    })
    .await
}

/// A folder whose work can be moved, with all that finding this out has told of it.
pub(super) struct Looked<'a> {
    /// Holds a copy of the index, which `tracked` lists.
    pub(super) bench: Bench<'a>,
    pub(super) tracked: Vec<Entry>,
    pub(super) branch: String,
    pub(super) head: String,
    pub(super) tips: Tips,
    pub(super) settings: Settings,
}

/// The folder, or why its work cannot be moved, as a sentence for the owner.
pub(super) async fn look(folder: &Path) -> anyhow::Result<Result<Looked<'_>, String>> {
    let refused = |why: &str| Ok(Err(why.to_owned()));
    if !git::is_repo(folder) {
        return refused("This session's folder is not a git repository, so it cannot be moved.");
    }
    let git_dir = git_dir_of(folder)?;
    let common = shared_by(&git_dir)?;
    if let Some(what) = unfinished(&git_dir) {
        return Ok(Err(format!(
            "A {what} is not finished in this folder. Finish it or abort it, then move."
        )));
    }
    let on = head_of(&git_dir).await;
    let on = on.with_context(|| format!("git cannot say what {} is on", folder.display()))?;
    let Some(branch) = on.strip_prefix(HEADS).map(str::to_owned) else {
        return refused(
            "This folder is not on a branch (git calls it a detached HEAD). Switch to a branch, then move.",
        );
    };
    let mut tips = tips_of(folder, &common, &branch).await?;
    let head = match tips.head.take() {
        Some(head) => head,
        // Listed under another spelling, such as `topic` when the folder is on `TOPIC`.
        None if has_commit(folder, "HEAD").await? => worktrees::rev(folder, "HEAD").await?,
        None => {
            return refused("This project has no commits yet. Make the first one, then move.");
        }
    };
    if is_shallow(&common)? {
        return refused(
            "This project is a shallow clone, without its whole history. Run `git fetch --unshallow`, then move.",
        );
    }
    let (settings, partial) = Settings::read_with_partial(folder).await?;
    if partial {
        return refused(
            "This project is a partial clone, without all of its files' history, so it cannot be moved.",
        );
    }
    let bench = Bench::new(folder, git_dir, &head)?;
    bench.copy_index()?;
    let listed = ["ls-files", "-v", "-s", "-z"];
    let tracked = entries(&bench.raw(Bench::COPY, &listed, &[]).await?);
    if let Some(entry) = tracked.iter().find(|entry| entry.stage != "0") {
        return Ok(Err(format!(
            "Some files still have conflicts, such as {}. Resolve them, then move.",
            entry.path
        )));
    }
    if let Some(entry) = tracked.iter().find(|entry| entry.mode == "160000") {
        return Ok(Err(format!(
            "This project has a submodule at {}, and projects with submodules cannot be moved.",
            entry.path
        )));
    }
    let untracked = paths(&settled(folder, &["ls-files", "-o", "--exclude-standard", "-z"]).await?);
    let mut all: Vec<String> = tracked.iter().map(|entry| entry.path.clone()).collect();
    let look = {
        let (folder, tracked) = (folder.to_path_buf(), all.clone());
        let untracked = untracked.clone();
        move || trouble_on_disk(&folder, &tracked, &untracked)
    };
    if let Some(reason) = tokio::task::spawn_blocking(look).await? {
        return Ok(Err(reason));
    }
    if uses_lfs(folder, &common, &tracked, &untracked).await? {
        return refused("This project uses Git LFS, and projects with Git LFS cannot be moved.");
    }
    all.extend(untracked);
    if let Some(reason) = unsent_key(folder, &tracked, &all).await? {
        return Ok(Err(reason));
    }
    Ok(Ok(Looked {
        bench,
        tracked,
        branch,
        head,
        tips,
        settings,
    }))
}

/// A signing key or a sign-in file that would travel with the work in progress: one git does not
/// ignore, and that is not as the last commit has it.
async fn unsent_key(
    folder: &Path,
    tracked: &[Entry],
    files: &[String],
) -> anyhow::Result<Option<String>> {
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
    let staged = tracked
        .iter()
        .find(|entry| keys.contains(&entry.path) && !same(&entry.path, &entry.id));
    let mut changed = staged.map(|entry| entry.path.clone());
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

/// Git lists the commits a shallow clone ends at in a file, and deletes it with the last one.
pub(super) fn is_shallow(common: &Path) -> anyhow::Result<bool> {
    Ok(common.join("shallow").try_exists()?)
}

/// What `git add` would fail on, or would silently take or leave behind.
pub(super) fn trouble_on_disk(
    folder: &Path,
    tracked: &[String],
    untracked: &[String],
) -> Option<String> {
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

pub(super) async fn uses_lfs(
    folder: &Path,
    common: &Path,
    tracked: &[Entry],
    untracked: &[String],
) -> anyhow::Result<bool> {
    let read = |file: &Path| match std::fs::read(file) {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        text => text
            .map(Some)
            .with_context(|| format!("reading {}", file.display())),
    };
    let mut rules = Vec::new();
    rules.extend(read(&common.join("info/attributes"))?);
    let is_rules = |path: &str| path == ".gitattributes" || path.ends_with("/.gitattributes");
    let mut absent = Vec::new();
    for entry in tracked.iter().filter(|entry| is_rules(&entry.path)) {
        match read(&folder.join(&entry.path))? {
            Some(text) => rules.push(text),
            None => absent.push(entry.id.as_str()),
        }
    }
    for text in objects(folder, &absent).await? {
        let (_, text) = text.context("git lacks a .gitattributes that is not in the folder")?;
        rules.push(text);
    }
    for path in untracked.iter().filter(|path| is_rules(path)) {
        rules.extend(read(&folder.join(path))?);
    }
    Ok(rules.iter().any(|text| {
        String::from_utf8_lossy(text).lines().any(|line| {
            !line.trim_start().starts_with('#')
                && line.split_whitespace().any(|word| word == "filter=lfs")
        })
    }))
}
