//! Taking a landing out of a repository again. It removes only what the landing can be shown to
//! have made and still holds exactly what landed; anything in doubt stays, and is named.

use std::path::{Path, PathBuf};

use super::landing::{WorkUndo, any_too_long, own_long_paths};
use super::lineage;
use super::mark::{self, Step};
use super::refs::{move_back, moved_by, used_elsewhere, value_of};
use super::settings::Settings;
use super::undo_place::undo_place;
use super::undo_worktree::undo_worktree;
use super::upstream::{followed, still_fetched, unfetch};
use super::{HEADS, LONG, paths, settings, settled};
use crate::git;
use crate::worktrees;

/// What an undo did not put back, for the owner to know.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Undone {
    /// What stays, changed or made since the landing: a folder, a file, a branch or a setting.
    pub left: Vec<String>,
    /// Refs that hold what an old place had before the landing and has not got back.
    pub kept: Vec<String>,
}

/// Puts the repository back as it was before the landing. Doing it again, or after a landing
/// that never began, changes nothing. The landing itself must have ended.
pub async fn undo(undo: &WorkUndo) -> anyhow::Result<Undone> {
    git::with_limit(LONG, take_out(undo)).await
}

async fn take_out(undo: &WorkUndo) -> anyhow::Result<Undone> {
    let mut undone = Undone::default();
    match &undo.place {
        None => undo_worktree(undo, &mut undone).await?,
        Some(place) => undo_place(undo, place, &mut undone).await?,
    }
    if !undone.left.is_empty() {
        tracing::warn!("undoing a landing left {}", undone.left.join(", "));
    }
    if !undone.kept.is_empty() {
        tracing::warn!("undoing a landing kept {}", undone.kept.join(", "));
    }
    Ok(undone)
}

pub(super) fn the_folder(folder: &Path) -> String {
    format!("the folder {}", folder.display())
}

/// Whether the landing came as far as this step. Where git's folder for the place is gone, and the
/// mark with it, only what is there now can tell, so this says yes.
fn stepped(undo: &WorkUndo, git_dir: Option<&Path>, step: Step) -> anyhow::Result<bool> {
    git_dir.map_or(Ok(true), |git_dir| mark::has(git_dir, &undo.id, step))
}

/// Names a folder that stays, and all that stays with it.
pub(super) async fn stays(
    undo: &WorkUndo,
    git_dir: Option<&Path>,
    undone: &mut Undone,
) -> anyhow::Result<()> {
    if undo.folder.exists() {
        undone.left.push(the_folder(&undo.folder));
    }
    branch_stays(undo, git_dir, undone).await?;
    if undo.long_paths.is_some()
        && stepped(undo, git_dir, Step::LongPaths)?
        && own_long_paths(&undo.repo).await?.as_deref() == Some("true")
    {
        undone.left.push("the setting core.longpaths".into());
    }
    Ok(())
}

/// Names the branch if it is not where it was or called as it was, and what the landing gave it.
pub(super) async fn branch_stays(
    undo: &WorkUndo,
    git_dir: Option<&Path>,
    undone: &mut Undone,
) -> anyhow::Result<()> {
    let (repo, branch) = (undo.repo.as_path(), &undo.branch);
    let now = value_of(repo, &undo.reference()).await?;
    let old_name = undo.place.as_ref().filter(|place| place.renamed);
    if let Some(place) = old_name
        && now.is_some()
        && stepped(undo, git_dir, Step::Head)?
    {
        let old = &place.was.branch;
        undone
            .left
            .push(format!("the branch {branch}, which was {old}"));
    } else if now.is_some() && now != undo.branch_was {
        undone.left.push(format!("the branch {branch}"));
    }
    if stepped(undo, git_dir, Step::Settings)? {
        let now = Settings::read(repo).await?;
        let (its_line, upstream): (Vec<_>, Vec<_>) = undo
            .settings
            .iter()
            .cloned()
            .partition(|setting| lineage::is_key(&setting.key));
        if let Some(followed) = followed(&upstream)
            && now.any_ours(branch, &upstream)?
        {
            undone
                .left
                .push(format!("{followed} as the upstream of {branch}"));
        }
        if now.any_ours(branch, &its_line)? {
            undone
                .left
                .push(format!("the settings Feresa keeps for {branch}"));
        }
    }
    if let Some(fetched) = &undo.fetched
        && let Some(name) = still_fetched(repo, fetched, &undo.id).await?
    {
        undone.left.push(format!("the remote branch {name}"));
    }
    Ok(())
}

/// With its settings, and only if this landing was the last to move it and no worktree but
/// `own` is on it. Otherwise it is named, and the answer is `false`.
pub(super) async fn put_branch_back(
    undo: &WorkUndo,
    git_dir: &Path,
    own: Option<&Path>,
    undone: &mut Undone,
) -> anyhow::Result<bool> {
    let (repo, branch) = (undo.repo.as_path(), undo.reference());
    let now = value_of(repo, &branch).await?;
    if now != undo.branch_was {
        let ours = now.as_ref() == Some(&undo.head)
            && moved_by(repo, &branch, &undo.id).await
            && !used_elsewhere(repo, &branch, own).await?;
        if !ours {
            branch_stays(undo, Some(git_dir), undone).await?;
            return Ok(false);
        }
    }
    // Before the branch, which tells an undo cut off here that this is still to do.
    if mark::has(git_dir, &undo.id, Step::Settings)? {
        settings::put_back(repo, &undo.branch, &undo.settings).await?;
    }
    if let Some(fetched) = &undo.fetched {
        unfetch(repo, fetched, &undo.id).await?;
    }
    if now != undo.branch_was {
        move_back(repo, &branch, undo.branch_was.as_deref(), &undo.head).await?;
    }
    Ok(true)
}

pub(super) async fn put_long_paths_back(
    undo: &WorkUndo,
    git_dir: &Path,
    undone: &mut Undone,
) -> anyhow::Result<()> {
    let Some(setting) = &undo.long_paths else {
        return Ok(());
    };
    if !mark::has(git_dir, &undo.id, Step::LongPaths)?
        || own_long_paths(&undo.repo).await?.as_deref() != Some("true")
    {
        return Ok(());
    }
    if long_paths_elsewhere(undo).await? {
        undone
            .left
            .push("the setting core.longpaths, which another folder needs".into());
        return Ok(());
    }
    let args = match &setting.was {
        Some(was) => vec!["config", "--local", "core.longpaths", was],
        None => vec!["config", "--local", "--unset", "core.longpaths"],
    };
    git::run(&undo.repo, &args).await?;
    Ok(())
}

async fn long_paths_elsewhere(undo: &WorkUndo) -> anyhow::Result<bool> {
    let list = git::run(&undo.repo, &["worktree", "list", "--porcelain"]).await?;
    let emptied = undo
        .place
        .is_none()
        .then(|| worktrees::path_key(&undo.folder));
    for folder in String::from_utf8_lossy(&list)
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .map(PathBuf::from)
    {
        if emptied.as_ref() == Some(&worktrees::path_key(&folder)) || !folder.exists() {
            continue;
        }
        let args = ["ls-files", "-c", "-o", "--exclude-standard", "-z"];
        // A folder that cannot be read may need it.
        let Ok(files) = settled(&folder, &args).await else {
            return Ok(true);
        };
        if any_too_long(&folder, &paths(&files)) {
            return Ok(true);
        }
    }
    Ok(false)
}

impl WorkUndo {
    pub(super) fn reference(&self) -> String {
        format!("{HEADS}{}", self.branch)
    }
}
