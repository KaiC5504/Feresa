//! Removes what a session made and nothing else. A record alone is not enough: each folder is
//! checked again right before it goes, and one that cannot be told apart stays.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use feresa_protocol::{SessionId, WorktreeCheck};
use rusqlite::Connection;
use tokio::sync::MutexGuard;

use super::{Kind, SIZE_TIMEOUT, git_dir, list, present, size, temp_dir};
use crate::store::{made as store, projects, sessions};
pub use crate::worktrees::Agreed;
use crate::worktrees::{self, path_key};
use crate::{Core, leftovers};

/// Claude Code's own files in a session's temp folder.
const CLAUDES_OWN: &str = "claude";

pub enum Scope {
    /// The session stays, with its Claude still running: only what nobody can miss goes.
    Finish,
    /// The session goes, and with it what the owner agreed to lose.
    Delete(Agreed),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub path: PathBuf,
    pub kind: Kind,
    pub freed: u64,
    /// Why it is still there.
    pub kept: Option<Why>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Why {
    Unsaved(WorktreeCheck),
    /// A program works in it, or its worktree is locked.
    InUse,
    /// Another session has it, or something in it.
    Shared,
    NotOurs,
    /// Git cannot tell what it holds.
    Unreadable,
}

/// The folders that belong to someone, each as `path_key` spells it.
#[derive(Default)]
struct Belongings {
    projects: Vec<String>,
    sessions: Vec<Workdir>,
    /// What the other sessions made.
    made: Vec<String>,
}

struct Workdir {
    key: String,
    own: bool,
    worktree: bool,
}

impl Belongings {
    fn read(db: &Connection, id: &SessionId) -> anyhow::Result<Belongings> {
        let key = |folder: &str| path_key(Path::new(folder));
        let sessions = sessions::list(db, None)?;
        Ok(Belongings {
            projects: projects::list(db)?.iter().map(|p| key(&p.path)).collect(),
            sessions: sessions
                .iter()
                .map(|session| Workdir {
                    key: key(&session.workdir),
                    own: session.id == *id,
                    worktree: session.worktree.is_some(),
                })
                .collect(),
            made: store::of_others(db, id)?
                .iter()
                .map(|path| path_key(path))
                .collect(),
        })
    }

    /// Why the folder is not the session's to remove.
    fn objection(&self, kind: Kind, path: &Path, temp: &Path) -> Option<Why> {
        let key = path_key(path);
        if path.parent().is_none() || path.parent() == Some(Path::new("")) || !path.is_absolute() {
            return Some(Why::NotOurs);
        }
        if kind == Kind::Temp && path != temp {
            return Some(Why::NotOurs);
        }
        let holds = |outer: &str, inner: &str| {
            inner
                .strip_prefix(outer)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        if self.projects.iter().any(|project| holds(&key, project)) {
            return Some(Why::NotOurs);
        }
        let in_a_session = self.sessions.iter().any(|session| {
            // A session in the project's own folder has every folder of the project around it.
            holds(&key, &session.key)
                || session.worktree && !session.own && holds(&session.key, &key)
        });
        let in_anothers = |other: &String| holds(&key, other) || holds(other, &key);
        (in_a_session || self.made.iter().any(in_anothers)).then_some(Why::Shared)
    }
}

pub async fn remove(core: &Core, id: &SessionId, scope: Scope) -> anyhow::Result<Vec<Outcome>> {
    let removing = core.worktree_removals.lock().await;
    remove_alone(core, id, &scope, &removing).await
}

/// `remove` for a caller that holds `worktree_removals` already.
pub(crate) async fn remove_alone(
    core: &Core,
    id: &SessionId,
    scope: &Scope,
    _removing: &MutexGuard<'_, ()>,
) -> anyhow::Result<Vec<Outcome>> {
    let mut rows = present(core, id).await?;
    // One inside another goes before it.
    rows.sort_by_key(|row| std::cmp::Reverse(row.path.as_os_str().len()));
    let mut outcomes = Vec::new();
    for store::Row { path, kind, .. } in rows {
        let removed = remove_one(core, id, scope, kind, &path).await?;
        let (freed, kept) = match removed {
            Ok(freed) => (freed, None),
            Err(why) => (0, Some(why)),
        };
        match &kept {
            None => {
                tracing::info!(session = %id.0, path = %path.display(), freed, "removed what the session made")
            }
            Some(why) => {
                tracing::info!(session = %id.0, path = %path.display(), ?why, "what the session made stays")
            }
        }
        outcomes.push(Outcome {
            path,
            kind,
            freed,
            kept,
        });
    }
    Ok(outcomes)
}

/// How many bytes went, or why it stays.
async fn remove_one(
    core: &Core,
    id: &SessionId,
    scope: &Scope,
    kind: Kind,
    path: &Path,
) -> anyhow::Result<Result<u64, Why>> {
    let own = id.clone();
    let belongings = core
        .store
        .call(move |db| Belongings::read(db, &own))
        .await?;
    if let Some(why) = belongings.objection(kind, path, &temp_dir(core, id)) {
        return Ok(Err(why));
    }
    if is_link(path) {
        return Ok(Err(Why::NotOurs));
    }
    match kind {
        Kind::Temp => remove_temp(core, scope, path).await.map(Ok),
        Kind::Worktree => remove_worktree(core, id, scope, path).await,
    }
}

/// Whether the folder is reached through a link, so that it is really another one. Links above
/// the folder of a session's temp folder are the PC's own.
fn is_link(path: &Path) -> bool {
    let linked = |path: &Path| std::fs::symlink_metadata(path).map(|m| m.is_symlink());
    linked(path).unwrap_or(true) || path.parent().is_none_or(|p| linked(p).unwrap_or(true))
}

async fn remove_temp(core: &Core, scope: &Scope, path: &Path) -> anyhow::Result<u64> {
    let before = size(path, SIZE_TIMEOUT).await.unwrap_or(0);
    if matches!(scope, Scope::Finish) {
        empty(path, Some(CLAUDES_OWN)).await?;
        let left = size(path, SIZE_TIMEOUT).await.unwrap_or(before);
        return Ok(before.saturating_sub(left));
    }
    let left = match worktrees::move_aside(path).await {
        Some(aside) => aside,
        // Swept once nothing holds it and the session is gone.
        None => path.to_path_buf(),
    };
    leave(core, left).await?;
    Ok(before)
}

async fn remove_worktree(
    core: &Core,
    id: &SessionId,
    scope: &Scope,
    path: &Path,
) -> anyhow::Result<Result<u64, Why>> {
    if git_dir(path).is_none_or(|dir| dir.join("locked").exists()) {
        return Ok(Err(Why::InUse));
    }
    let Some(listed) = list(path).await else {
        return Ok(Err(Why::Unreadable));
    };
    let own = id.clone();
    let own: Vec<String> = core
        .store
        .call(move |db| store::of(db, &own))
        .await?
        .iter()
        .map(|row| path_key(&row.path))
        .collect();
    let inside = format!("{}/", path_key(path));
    if listed
        .iter()
        .any(|other| other.key.starts_with(&inside) && !own.contains(&other.key))
    {
        return Ok(Err(Why::NotOurs));
    }
    let agreed = match scope {
        Scope::Finish => &Agreed::Nothing,
        Scope::Delete(agreed) => agreed,
    };
    match worktrees::survey_folder(path).await {
        Ok(survey) if agreed.covers(&survey.losses) => {}
        Ok(survey) => return Ok(Err(Why::Unsaved(survey.check))),
        Err(err) => {
            tracing::warn!("checking {} failed: {err:#}", path.display());
            if !matches!(agreed, Agreed::Anything) {
                return Ok(Err(Why::Unreadable));
            }
        }
    }
    let bytes = size(path, SIZE_TIMEOUT).await.unwrap_or(0);
    let repo = worktrees::main_repo(path).await;
    // Windows renames no folder a program works in, so this also finds out whether one does.
    let Some(aside) = worktrees::move_aside(path).await else {
        return Ok(Err(Why::InUse));
    };
    leave(core, aside).await?;
    match repo {
        Ok(repo) => {
            worktrees::forget_worktree(&repo, path).await;
        }
        Err(err) => tracing::warn!("git still lists {}: {err:#}", path.display()),
    }
    let (own, gone) = (id.clone(), path.to_path_buf());
    core.store
        .call(move |db| store::remove(db, &own, &gone))
        .await?;
    Ok(Ok(bytes))
}

/// Has the folder's files deleted in the background.
async fn leave(core: &Core, folder: PathBuf) -> anyhow::Result<()> {
    let folder = folder.to_string_lossy().into_owned();
    core.store
        .call(move |db| leftovers::add(db, folder))
        .await?;
    core.leftover_added.notify_one();
    Ok(())
}

/// Deletes what is in the folder, apart from `keep` and what a program holds.
async fn empty(folder: &Path, keep: Option<&'static str>) -> anyhow::Result<()> {
    let folder = folder.to_path_buf();
    let (done, emptied) = tokio::sync::oneshot::channel();
    // Not `spawn_blocking`: the runtime waits for those before the core can exit.
    std::thread::Builder::new()
        .name("empty-temp".into())
        .spawn(move || {
            for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
                if keep.is_some_and(|keep| entry.file_name() == OsStr::new(keep)) {
                    continue;
                }
                let path = entry.path();
                // Neither follows a link.
                if entry.file_type().is_ok_and(|kind| kind.is_file()) {
                    let _ = std::fs::remove_file(path);
                } else if std::fs::remove_dir_all(&path).is_err() {
                    let _ = std::fs::remove_dir(&path);
                }
            }
            let _ = done.send(());
        })?;
    Ok(emptied.await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decides only, and so may name real folders.
    #[test]
    fn a_folder_that_is_someone_elses_is_objected_to() {
        let key = |path: &str| path_key(Path::new(path));
        let workdir = |path: &str, own: bool, worktree: bool| Workdir {
            key: key(path),
            own,
            worktree,
        };
        let belongings = Belongings {
            projects: vec![key(r"Q:\Repos\app"), key(r"Q:\Repos\w\nested\project")],
            sessions: vec![
                workdir(r"Q:\Repos\app", false, false),
                workdir(r"Q:\Repos\w\own", true, true),
                workdir(r"Q:\Repos\w\other", false, true),
            ],
            made: vec![key(r"Q:\Repos\w\other-core"), key(r"T:\temps\bbb")],
        };
        let temp = Path::new(r"T:\temps\aaa");
        let why = |kind, path: &str| belongings.objection(kind, Path::new(path), temp);

        for (path, expected) in [
            (r"Q:\Repos\w\own-core", None),
            (r"Q:\Repos\w\other-", None),
            (r"Q:\Repos\app\.worktrees\x", None),
            (r"Q:\Repos\w\own\inner", None),
            (r"Q:\", Some(Why::NotOurs)),
            (r"Q:", Some(Why::NotOurs)),
            (r"\\server\share\", Some(Why::NotOurs)),
            (r"", Some(Why::NotOurs)),
            (r"x", Some(Why::NotOurs)),
            (r"Q:\Repos", Some(Why::NotOurs)),
            (r"q:/repos/APP/", Some(Why::NotOurs)),
            (r"Q:\Repos\w\nested", Some(Why::NotOurs)),
            (r"Q:\Repos\w\nested\project", Some(Why::NotOurs)),
            (r"Q:\Repos\w\own", Some(Why::Shared)),
            (r"Q:\Repos\w\other", Some(Why::Shared)),
            (r"Q:\Repos\w\other\inner", Some(Why::Shared)),
            (r"Q:\Repos\w\other-core", Some(Why::Shared)),
            (r"Q:\Repos\w\other-core\inner", Some(Why::Shared)),
            (r"T:\temps", Some(Why::Shared)),
            (r"T:\temps\bbb", Some(Why::Shared)),
        ] {
            assert_eq!(why(Kind::Worktree, path), expected, "{path}");
            if path != r"T:\temps\aaa" {
                assert!(why(Kind::Temp, path).is_some(), "{path}");
            }
        }
        assert_eq!(why(Kind::Temp, r"T:\temps\aaa"), None);
    }
}
