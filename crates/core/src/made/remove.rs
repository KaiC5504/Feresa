//! Removes what a session made and nothing else. A record alone is not enough: each folder is
//! checked again before it goes, and one that cannot be told apart stays.

use std::path::{Path, PathBuf};

use anyhow::Context;
use feresa_protocol::{SessionId, WorktreeCheck};
use rusqlite::Connection;
use tokio::sync::MutexGuard;

use super::{CLAUDES_OWN, Kind, Listed, agents, git_dir, is_marked, list, present, size, temp_dir};
use crate::build_files::programs;
use crate::store::{made as store, projects, sessions};
pub use crate::worktrees::Agreed;
use crate::worktrees::{self, Survey, path_key};
use crate::{Core, chats, git_bash, leftovers};

pub enum Scope {
    /// The session stays, with its Claude still running. Nothing with unsaved work goes but the
    /// scratch repositories its Claude gave up, and as with git's own removal, files git ignores
    /// do not count as such.
    Finish(Agreed),
    /// The session goes, and with it what the owner agreed to lose.
    Delete(Agreed),
}

impl Scope {
    fn agreed(&self) -> &Agreed {
        let (Scope::Finish(agreed) | Scope::Delete(agreed)) = self;
        agreed
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub path: PathBuf,
    pub kind: Kind,
    /// `None` when counting it took too long.
    pub freed: Option<u64>,
    /// Why it is still there.
    pub kept: Option<Why>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Why {
    Unsaved(WorktreeCheck),
    /// A program works in it, or its worktree is locked.
    InUse,
    /// A worktree inside it stays, or is not the session's.
    Around,
    /// Another session has it, or something in it.
    Shared,
    NotOurs,
    /// Git cannot tell what it holds, for this reason.
    Unreadable(String),
}

impl Why {
    /// As the owner is told it; `None` for a folder that is not the session's, which nobody asked
    /// to remove.
    pub(crate) fn stays(&self) -> Option<String> {
        Some(match self {
            Why::Unsaved(_) => "it has work that is not saved".into(),
            Why::InUse => "it is locked, or a program works in it".into(),
            Why::Around => "another worktree inside it stays".into(),
            Why::Unreadable(err) => format!("git cannot tell what it holds: {err}"),
            Why::Shared | Why::NotOurs => return None,
        })
    }
}

/// The folders that belong to someone, each as `path_key` spells it.
#[derive(Default)]
pub(super) struct Belongings {
    projects: Vec<String>,
    /// The folder that holds those of the chats without a project.
    chats: Option<String>,
    sessions: Vec<Workdir>,
    /// What the other sessions made.
    made: Vec<String>,
}

struct Workdir {
    key: String,
    own: bool,
    worktree: bool,
}

/// Whether the inner folder is the outer one or in it, both as `path_key` spells them.
pub(crate) fn holds(outer: &str, inner: &str) -> bool {
    inner
        .strip_prefix(outer)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

impl Belongings {
    pub fn read(db: &Connection, id: &SessionId) -> anyhow::Result<Belongings> {
        let key = |folder: &str| path_key(Path::new(folder));
        let (projects, sessions) = (projects::list(db)?, sessions::list(db, None)?);
        Ok(Belongings {
            projects: projects.iter().map(|p| key(&p.path)).collect(),
            chats: projects.iter().find(|p| p.chats).map(|p| key(&p.path)),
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
    pub fn objection(&self, kind: Kind, path: &Path, temp: &Path) -> Option<Why> {
        let key = path_key(path);
        if path.parent().is_none() || path.parent() == Some(Path::new("")) || !path.is_absolute() {
            return Some(Why::NotOurs);
        }
        if kind == Kind::Temp && key != path_key(temp) {
            return Some(Why::NotOurs);
        }
        if self.projects.iter().any(|project| holds(&key, project)) {
            return Some(Why::NotOurs);
        }
        if kind == Kind::Chat {
            let root = path.parent().map(path_key);
            let own = |session: &Workdir| session.own && session.key == key;
            if root != self.chats || !self.sessions.iter().any(own) {
                return Some(Why::NotOurs);
            }
        }
        let in_a_session = self.sessions.iter().any(|session| {
            if kind == Kind::Chat && session.own {
                return false;
            }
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
    for store::Row { path, kind } in rows {
        let done = match kind {
            Kind::Temp => match objection(core, id, kind, &path).await? {
                Some(why) => vec![outcome(&path, kind, Err(why))],
                None => clear_temp(core, scope, &path, &outcomes).await?,
            },
            Kind::Worktree => {
                let removed = remove_worktree(core, id, scope, &path).await?;
                vec![outcome(&path, kind, removed)]
            }
            // The chat goes on in it.
            Kind::Chat if matches!(scope, Scope::Finish(_)) => continue,
            Kind::Chat => {
                let removed = remove_chat(core, id, scope, &path).await?;
                vec![outcome(&path, kind, removed)]
            }
        };
        for Outcome {
            path, freed, kept, ..
        } in &done
        {
            let path = path.display();
            match kept {
                None => {
                    tracing::info!(session = %id.0, %path, freed, "removed what the session made")
                }
                Some(why) => {
                    tracing::info!(session = %id.0, %path, ?why, "what the session made stays")
                }
            }
        }
        outcomes.extend(done);
    }
    Ok(outcomes)
}

/// A folder that goes with the session, and what it holds or why it stays whatever is agreed to.
pub(crate) struct Found {
    pub path: PathBuf,
    pub kind: Kind,
    pub holds: Result<Survey, Why>,
}

/// The session's own folders and the repositories in its temp folder, each once. A temp folder or
/// a chat's folder without a file is left out.
pub(crate) async fn found(core: &Core, id: &SessionId) -> anyhow::Result<Vec<Found>> {
    let mut found: Vec<Found> = Vec::new();
    let (mut temps, mut worktrees) = (Vec::new(), Vec::new());
    for store::Row { path, kind } in present(core, id).await? {
        if objection(core, id, kind, &path).await?.is_some() {
            continue;
        }
        if kind == Kind::Temp {
            temps.push(path);
            continue;
        }
        if kind == Kind::Chat {
            if let Some(survey) = chats::survey(core, id, &path).await? {
                let holds = Ok(survey);
                found.push(Found { path, kind, holds });
            }
            continue;
        }
        worktrees.push(path);
    }
    let surveys = worktrees::survey_folders(&worktrees).await;
    for (path, survey) in worktrees.into_iter().zip(surveys) {
        found.push(Found {
            holds: read(&path, survey),
            path,
            kind: Kind::Worktree,
        });
    }
    keep_those_around(&mut found).await;
    // A worktree in the temp folder is told of as the session's own, above.
    for path in temps {
        let Contents {
            mut repos,
            any_file,
        } = contents(&path).await?;
        repos.retain(|repo| {
            let key = path_key(repo);
            !found.iter().any(|known| path_key(&known.path) == key)
        });
        found.extend(in_temp_folder(repos).await);
        if any_file {
            let holds = Ok(worktrees::nothing_in(&path));
            found.push(Found {
                path,
                kind: Kind::Temp,
                holds,
            });
        }
    }
    Ok(found)
}

/// Has each worktree stay that holds one that does not go.
async fn keep_those_around(found: &mut [Found]) {
    let mut inner_first: Vec<usize> = (0..found.len()).collect();
    inner_first.sort_by_key(|at| std::cmp::Reverse(found[*at].path.as_os_str().len()));
    for at in inner_first {
        if found[at].holds.is_err() {
            continue;
        }
        // One whose list cannot be read stays when it comes to it.
        let listed = list(&found[at].path).await.unwrap_or_default();
        let goes = |key: &str| {
            let mut going = found.iter().filter(|one| one.holds.is_ok());
            going.any(|one| path_key(&one.path) == key)
        };
        if !inside(&found[at].path, &listed).all(goes) {
            found[at].holds = Err(Why::Around);
        }
    }
}

/// Why the folder is not the session's to remove, as the database has it now.
async fn objection(
    core: &Core,
    id: &SessionId,
    kind: Kind,
    path: &Path,
) -> anyhow::Result<Option<Why>> {
    let own = id.clone();
    let belongings = core
        .store
        .call(move |db| Belongings::read(db, &own))
        .await?;
    let objection = belongings.objection(kind, path, &temp_dir(core, id));
    if objection.is_some() || is_link(path) {
        return Ok(objection.or(Some(Why::NotOurs)));
    }
    let shared = kind == Kind::Temp && git_bash::has_as_tmp(core, path).await;
    Ok(shared.then_some(Why::Shared))
}

/// Whether the folder is reached through a link, so that it is really another one. Links above
/// the folder of a session's temp folder are the PC's own.
pub(super) fn is_link(path: &Path) -> bool {
    let linked = |path: &Path| std::fs::symlink_metadata(path).map(|m| m.is_symlink());
    linked(path).unwrap_or(true) || path.parent().is_none_or(|p| linked(p).unwrap_or(true))
}

pub(super) fn is_locked(worktree: &Path) -> bool {
    let Some(git) = git_dir(worktree) else {
        return true;
    };
    match std::fs::read_to_string(git.join("locked")) {
        Ok(why) => agents::locked_by(&why).is_none_or(programs::is_running),
        Err(err) => err.kind() != std::io::ErrorKind::NotFound,
    }
}

/// What the folder holds, or why it stays whatever the owner agrees to.
pub(super) fn read(path: &Path, survey: anyhow::Result<Survey>) -> Result<Survey, Why> {
    if is_locked(path) {
        return Err(Why::InUse);
    }
    survey.map_err(|err| {
        tracing::warn!("checking {} failed: {err:#}", path.display());
        Why::Unreadable(format!("{err:#}"))
    })
}

/// Why a folder stays, given what it holds and what the owner agreed to lose.
pub(crate) fn kept_by(agreed: &Agreed, holds: Result<Survey, Why>) -> Option<Why> {
    match holds {
        Ok(survey) => (!agreed.covers(&survey.losses)).then_some(Why::Unsaved(survey.check)),
        Err(why) => Some(why),
    }
}

fn outcome(path: &Path, kind: Kind, went: Result<Option<u64>, Why>) -> Outcome {
    let (freed, kept) = match went {
        Ok(freed) => (freed, None),
        Err(why) => (Some(0), Some(why)),
    };
    Outcome {
        path: path.to_path_buf(),
        kind,
        freed,
        kept,
    }
}

/// Deletes a temp folder whose session is gone. What nobody agreed to lose stays in it.
pub(crate) async fn drop_temp(core: &Core, path: &Path, agreed: Agreed) -> anyhow::Result<()> {
    let _removing = core.worktree_removals.lock().await;
    let nobody = SessionId(String::new());
    let belongings = core
        .store
        .call(move |db| Belongings::read(db, &nobody))
        .await?;
    let objection = belongings.objection(Kind::Temp, path, path);
    if objection.is_some() || is_link(path) || git_bash::has_as_tmp(core, path).await {
        tracing::info!(path = %path.display(), ?objection, "a temp folder left behind stays");
        return Ok(());
    }
    for one in clear_temp(core, &Scope::Delete(agreed), path, &[]).await? {
        let path = one.path.display();
        match one.kept {
            None => tracing::info!(%path, freed = one.freed, "deleted a temp folder left behind"),
            Some(why) => tracing::warn!(%path, ?why, "a repository in a temp folder stays"),
        }
    }
    Ok(())
}

/// The repositories in the session's temp folder.
pub(crate) async fn in_temp(core: &Core, id: &SessionId) -> anyhow::Result<Vec<Found>> {
    let mut found = Vec::new();
    for store::Row { path, kind } in present(core, id).await? {
        if kind != Kind::Temp || objection(core, id, kind, &path).await?.is_some() {
            continue;
        }
        found.extend(in_temp_folder(contents(&path).await?.repos).await);
    }
    Ok(found)
}

async fn in_temp_folder(repos: Vec<PathBuf>) -> Vec<Found> {
    let surveys = worktrees::survey_repos(&repos).await;
    let found = repos.into_iter().zip(surveys).map(|(path, survey)| Found {
        holds: read(&path, survey),
        path,
        kind: Kind::Worktree,
    });
    found.collect()
}

/// Empties the temp folder, or takes it whole when the session goes, apart from the repositories
/// and worktrees in it that have to stay. `before` tells what became of the session's worktrees.
async fn clear_temp(
    core: &Core,
    scope: &Scope,
    path: &Path,
    before: &[Outcome],
) -> anyhow::Result<Vec<Outcome>> {
    let mut staying: Vec<String> = before
        .iter()
        .filter(|one| one.kept.is_some())
        .map(|one| path_key(&one.path))
        .collect();
    let mut outcomes = Vec::new();
    let repos = contents(path).await?.repos;
    let mut worktrees = Vec::new();
    for repo in repos.iter().filter(|repo| is_worktree(repo)) {
        if let Ok(main) = worktrees::main_repo(repo).await {
            worktrees.push((main, repo.clone()));
        }
    }
    // Those whose unsaved work was agreed to go.
    let mut given_up = Vec::new();
    let surveys = worktrees::survey_repos(&repos).await;
    for (repo, survey) in repos.into_iter().zip(surveys) {
        let unsaved = survey.as_ref().is_ok_and(|it| !it.losses.is_empty());
        if let Some(why) = kept_by(scope.agreed(), read(&repo, survey)) {
            let key = path_key(&repo);
            if !staying.contains(&key) {
                staying.push(key);
                outcomes.push(outcome(&repo, Kind::Temp, Err(why)));
            }
        } else if unsaved {
            given_up.push(repo);
        }
    }
    let within = path_key(path);
    staying.retain(|key| holds(&within, key));
    let finishing = matches!(scope, Scope::Finish(_));
    let aside = if finishing || !staying.is_empty() {
        let stays = |entry: &Path| {
            let key = path_key(entry);
            finishing && entry.ends_with(CLAUDES_OWN)
                || worktrees::is_set_aside(entry)
                || staying.iter().any(|kept| holds(&key, kept))
        };
        move_contents(path, stays)?
    } else {
        // One that is held is swept once nothing holds it and the session is gone.
        let aside = worktrees::move_aside(path).await;
        Some(aside.unwrap_or_else(|| path.to_path_buf()))
    };
    let mut going: Vec<PathBuf> = aside.into_iter().collect();
    // Those in Claude Code's own folder, and beside something a program holds, are still there.
    for repo in given_up.iter().filter(|_| finishing) {
        let git = repo.join(".git");
        if !git.exists() {
            continue;
        }
        let key = path_key(repo);
        let why = if staying.iter().any(|kept| holds(&key, kept)) {
            Why::Around
        } else {
            if is_apart(path, repo) {
                // The folder itself stays, as it can be the scratchpad its Claude goes on using.
                going.extend(move_contents(repo, |_| false)?);
            }
            if !git.exists() {
                continue;
            }
            Why::InUse
        };
        outcomes.push(outcome(repo, Kind::Temp, Err(why)));
    }
    let mut freed = Some(0);
    for aside in going {
        let bytes = size(&aside, core.config.size_timeout).await;
        freed = freed.zip(bytes).map(|(all, one)| all + one);
        leave(core, aside).await?;
    }
    // Git would otherwise keep their branches as in use.
    for (main, worktree) in worktrees {
        if main.exists() && !worktree.exists() {
            worktrees::forget_worktree(&main, &worktree).await;
        }
    }
    outcomes.push(outcome(path, Kind::Temp, Ok(freed)));
    Ok(outcomes)
}

/// Whether a folder in the session's temp folder can go while its Claude runs, whose own files
/// there are around the scratchpads it is given.
pub(crate) fn is_apart(temp: &Path, folder: &Path) -> bool {
    let claudes = path_key(&temp.join(CLAUDES_OWN));
    let key = path_key(folder);
    !holds(&key, &claudes)
        && key
            .strip_prefix(&format!("{claudes}/"))
            .is_none_or(|inner| inner.split('/').any(|part| part == "scratchpad"))
}

fn is_worktree(folder: &Path) -> bool {
    git_dir(folder).is_some_and(|git| git.join("gitdir").is_file())
}

pub(super) struct Contents {
    /// The repositories and worktrees somewhere in the folder, itself among them.
    pub repos: Vec<PathBuf>,
    any_file: bool,
}

/// Looks through the whole folder. Links are not followed.
pub(super) async fn contents(folder: &Path) -> anyhow::Result<Contents> {
    let mut left = vec![folder.to_path_buf()];
    let (done, found) = tokio::sync::oneshot::channel();
    // Not `spawn_blocking`: the runtime waits for those before the core can exit.
    std::thread::Builder::new()
        .name("find-repos".into())
        .spawn(move || {
            let (mut repos, mut any_file) = (Vec::new(), false);
            while let Some(folder) = left.pop() {
                for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
                    let path = entry.path();
                    let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
                    any_file |= !is_folder;
                    if entry.file_name() == ".git" {
                        repos.push(folder.clone());
                    } else if is_folder && !worktrees::is_set_aside(&path) {
                        left.push(path);
                    }
                }
            }
            let _ = done.send(Contents { repos, any_file });
        })?;
    Ok(found.await?)
}

/// Moves what is in the folder, apart from what stays or a program holds, to a new one beside it,
/// as deleting it can take minutes. `None` when nothing went.
fn move_contents(folder: &Path, stays: impl Fn(&Path) -> bool) -> anyhow::Result<Option<PathBuf>> {
    let aside = worktrees::aside_of(folder).context("the folder has no name")?;
    std::fs::create_dir(&aside)?;
    let mut moved = false;
    for entry in std::fs::read_dir(folder)?.flatten() {
        let path = entry.path();
        moved |= !stays(&path) && std::fs::rename(&path, aside.join(entry.file_name())).is_ok();
    }
    if !moved {
        let _ = std::fs::remove_dir(&aside);
    }
    Ok(moved.then_some(aside))
}

/// How many bytes went, or why it stays. What takes long comes first, so that little can change
/// between the checks and the removal.
async fn remove_worktree(
    core: &Core,
    id: &SessionId,
    scope: &Scope,
    path: &Path,
) -> anyhow::Result<Result<Option<u64>, Why>> {
    let bytes = size(path, core.config.size_timeout).await;
    let repo = worktrees::main_repo(path).await;
    if let Some(why) = objection(core, id, Kind::Worktree, path).await? {
        return Ok(Err(why));
    }
    let Some(listed) = list(path).await else {
        return Ok(Err(Why::Unreadable(
            "its list of worktrees cannot be read".into(),
        )));
    };
    // The session's own went before this one, so any still there is someone else's or has to stay.
    if inside(path, &listed).next().is_some() {
        return Ok(Err(Why::Around));
    }
    let survey = worktrees::survey_folder(path).await;
    if let Some(why) = kept_by(scope.agreed(), read(path, survey)) {
        return Ok(Err(why));
    }
    if is_locked(path) {
        return Ok(Err(Why::InUse));
    }
    if !is_marked(path, id) {
        return Ok(Err(Why::NotOurs));
    }
    // Windows renames no folder a program works in, so this also finds out whether one does.
    let Some(aside) = worktrees::move_aside(path).await else {
        return Ok(Err(Why::InUse));
    };
    if let Err(err) = leave(core, aside.clone()).await {
        std::fs::rename(&aside, path)?;
        return Err(err);
    }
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

/// `remove_worktree` for the folder of a chat without a project.
async fn remove_chat(
    core: &Core,
    id: &SessionId,
    scope: &Scope,
    path: &Path,
) -> anyhow::Result<Result<Option<u64>, Why>> {
    let bytes = size(path, core.config.size_timeout).await;
    if let Some(why) = objection(core, id, Kind::Chat, path).await? {
        return Ok(Err(why));
    }
    if let Some(survey) = chats::survey(core, id, path).await?
        && let Some(why) = kept_by(scope.agreed(), Ok(survey))
    {
        return Ok(Err(why));
    }
    // One that is held is swept once nothing holds it and the session is gone.
    let aside = worktrees::move_aside(path).await;
    leave(core, aside.unwrap_or_else(|| path.to_path_buf())).await?;
    Ok(Ok(bytes))
}

/// The keys of the worktrees inside a folder that are still there.
pub(super) fn inside<'a>(path: &Path, listed: &'a [Listed]) -> impl Iterator<Item = &'a str> {
    let inside = format!("{}/", path_key(path));
    let there = listed
        .iter()
        .filter(move |other| other.key.starts_with(&inside) && other.path.exists());
    there.map(|other| other.key.as_str())
}

/// Has the folder's files deleted in the background.
pub(super) async fn leave(core: &Core, folder: PathBuf) -> anyhow::Result<()> {
    let folder = folder.to_string_lossy().into_owned();
    core.store
        .call(move |db| leftovers::add(db, folder))
        .await?;
    core.leftover_added.notify_one();
    Ok(())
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
            projects: vec![
                key(r"Q:\Repos\app"),
                key(r"Q:\Repos\w\nested\project"),
                key(r"T:\chats"),
            ],
            chats: Some(key(r"T:\chats")),
            sessions: vec![
                workdir(r"T:\chats\own", true, false),
                workdir(r"T:\chats\other", false, false),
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
        assert_eq!(why(Kind::Chat, r"T:\chats\own"), None);
        for path in [
            r"T:\chats",
            r"T:\chats\other",
            r"T:\chats\own\inner",
            r"T:\chats\none",
            r"Q:\Repos\w\own",
            r"Q:\Repos\app",
        ] {
            assert!(why(Kind::Chat, path).is_some(), "{path}");
        }
    }
}
