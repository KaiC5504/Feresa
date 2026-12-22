//! A landing's mark: a file in git's own folder for a worktree, saying which landing put its
//! work there and how far it came. Undo touches nothing that does not carry it.

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::Context;

use super::refs::linked;
use crate::moves::exchange::patiently;

const MARK: &str = "feresa-landing";
const LOCKED: &str = "locked";

/// Written just before what it names, for things that cannot say themselves who changed them.
#[derive(Clone, Copy)]
pub(super) enum Step {
    LongPaths,
    /// The place gets on another branch, or its branch another name.
    Head,
    Settings,
    Index,
    /// Everything is in place.
    Landed,
    /// An undo that found everything in order has begun to change files.
    Undoing,
    /// Nothing is left of a new worktree but git's own folder for it.
    Removing,
}

impl Step {
    fn name(self) -> &'static str {
        match self {
            Step::LongPaths => "long paths",
            Step::Head => "head",
            Step::Settings => "settings",
            Step::Index => "index",
            Step::Landed => "landed",
            Step::Undoing => "undoing",
            Step::Removing => "removing",
        }
    }
}

pub(super) fn write(git_dir: &Path, id: &str) -> anyhow::Result<()> {
    std::fs::write(git_dir.join(MARK), format!("{id}\n"))
        .with_context(|| format!("marking {}", git_dir.display()))
}

/// `None` when there is no mark. One that cannot be read is an error, as it can be any landing's.
pub(super) fn read(git_dir: &Path) -> anyhow::Result<Option<String>> {
    text_of(&git_dir.join(MARK))
}

fn text_of(file: &Path) -> anyhow::Result<Option<String>> {
    match std::fs::read(file) {
        Ok(text) => Ok(Some(String::from_utf8_lossy(&text).into_owned())),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("reading {}", file.display())),
    }
}

pub(super) fn step(git_dir: &Path, id: &str, step: Step) -> anyhow::Result<()> {
    if read(git_dir)?.is_none() {
        write(git_dir, id)?;
    }
    std::fs::File::options()
        .append(true)
        .open(git_dir.join(MARK))
        .and_then(|mut mark| writeln!(mark, "{}", step.name()))
        .with_context(|| format!("marking {}", git_dir.display()))
}

pub(super) fn has(git_dir: &Path, id: &str, step: Step) -> anyhow::Result<bool> {
    Ok(read(git_dir)?.is_some_and(|mark| {
        let mut lines = mark.lines();
        lines.next() == Some(id) && lines.any(|line| line == step.name())
    }))
}

/// Takes the mark off, or puts back the one that was there before.
pub(super) fn put_back(git_dir: &Path, was: Option<&str>) -> anyhow::Result<()> {
    let mark = git_dir.join(MARK);
    match was {
        Some(was) => std::fs::write(mark, was),
        None => std::fs::remove_file(mark),
    }
    .with_context(|| format!("unmarking {}", git_dir.display()))
}

/// Git's lock on a worktree it is making carries the id before there is a mark.
pub(super) fn is_on(git_dir: &Path, id: &str) -> anyhow::Result<bool> {
    for file in [MARK, LOCKED] {
        let text = text_of(&git_dir.join(file))?;
        if text.is_some_and(|text| text.lines().next() == Some(id)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether anybody else than this landing told git to keep the worktree.
pub(super) fn locked_by_others(git_dir: &Path, id: &str) -> anyhow::Result<bool> {
    let reason = text_of(&git_dir.join(LOCKED))?;
    Ok(reason.is_some_and(|reason| reason.lines().next() != Some(id)))
}

/// Takes git's lock off a worktree, as `git worktree unlock` does.
pub(super) async fn unlock(git_dir: &Path) -> anyhow::Result<()> {
    let lock = git_dir.join(LOCKED);
    patiently(|| Ok(()), || std::fs::remove_file(&lock))
        .await
        .with_context(|| format!("deleting {}", lock.display()))
}

/// Git's folder for the worktree this landing made.
pub(super) fn find(common_dir: &Path, id: &str) -> anyhow::Result<Option<PathBuf>> {
    let mut unread = None;
    for git_dir in linked(common_dir)? {
        match is_on(&git_dir, id) {
            Ok(true) => return Ok(Some(git_dir)),
            Ok(false) => {}
            Err(err) => unread = Some(err),
        }
    }
    unread.map_or(Ok(None), Err)
}

/// Deletes git's folder for a worktree that is gone, the mark last so that this can be done
/// again.
pub(super) fn remove_with(git_dir: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(git_dir)? {
        let entry = entry?;
        if entry.file_name() == MARK {
            continue;
        }
        if entry.file_type()?.is_dir() {
            std::fs::remove_dir_all(entry.path())?;
        } else {
            std::fs::remove_file(entry.path())?;
        }
    }
    std::fs::remove_file(git_dir.join(MARK))?;
    std::fs::remove_dir(git_dir)?;
    // Git has no `worktrees` folder either once the last one is gone.
    if let Some(all) = git_dir.parent() {
        let _ = std::fs::remove_dir(all);
    }
    Ok(())
}
