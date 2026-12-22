//! A landing's mark: a file in git's own folder for a worktree, saying which landing put its
//! work there. Undo touches nothing that does not carry it.

use std::path::{Path, PathBuf};

use anyhow::Context;

use super::{line, settled};

const MARK: &str = "feresa-landing";

pub(super) fn write(git_dir: &Path, id: &str, branch: &str) -> anyhow::Result<()> {
    std::fs::write(git_dir.join(MARK), format!("{id}\n{branch}\n"))
        .with_context(|| format!("marking {}", git_dir.display()))
}

pub(super) fn read(git_dir: &Path) -> Option<String> {
    std::fs::read_to_string(git_dir.join(MARK)).ok()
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
pub(super) fn is_on(git_dir: &Path, id: &str) -> bool {
    [MARK, "locked"].iter().any(|file| {
        std::fs::read_to_string(git_dir.join(file))
            .is_ok_and(|text| text.lines().next() == Some(id))
    })
}

/// Git's folder for the worktree this landing made.
pub(super) fn find(common_dir: &Path, id: &str) -> Option<PathBuf> {
    std::fs::read_dir(common_dir.join("worktrees"))
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|git_dir| is_on(git_dir, id))
}

/// Whether the folder is still on the branch its session landed on, under that name or renamed;
/// `None` when nothing landed there.
pub(super) async fn on_landed_branch(folder: &Path, branch: &str) -> anyhow::Result<Option<bool>> {
    let git_dir = PathBuf::from(line(folder, &["rev-parse", "--absolute-git-dir"]).await?);
    let Some(mark) = read(&git_dir) else {
        return Ok(None);
    };
    let Some(landed) = mark.lines().nth(1) else {
        return Ok(None);
    };
    let reference = format!("refs/heads/{branch}");
    let log = settled(folder, &["log", "-g", "--format=%gs", &reference, "--"]).await?;
    let log = String::from_utf8_lossy(&log);
    let mut name = format!("refs/heads/{landed}");
    // A branch keeps its log when it is renamed, so a branch of its own never shows the name.
    for entry in log.lines().rev() {
        if let Some((from, to)) = entry
            .strip_prefix("Branch: renamed ")
            .and_then(|names| names.split_once(" to "))
            && from == name
        {
            name = to.to_owned();
        }
    }
    Ok(Some(name == reference))
}
