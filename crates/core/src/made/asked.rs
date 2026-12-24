//! Folders a session's Claude may not delete, as they are not known to be the session's, and
//! which the owner can have deleted from a card.

use std::path::{Path, PathBuf};

use feresa_protocol::{
    FolderCheck, FoldersAsked, OnProjectRemoved, Project, ProjectRemoved, RpcError, Session,
};

use super::remove::{contents, holds, inside, is_link, read};
use super::{Listed, entry, git_dir, list, present, size};
use crate::router::{conflict, internal, not_found};
use crate::store::{made, projects, refused, sessions};
use crate::worktrees::{self, Agreed, Losses, Survey, path_key};
use crate::{Core, leftovers, moves, prefs};

struct Folder {
    /// What it is, for the owner to read.
    whose: String,
    /// The project it is the folder of.
    project: Option<Project>,
    /// A worktree's repository.
    of: Option<PathBuf>,
    /// What a project holds that git ignores, which is in no repository.
    ignored: Vec<String>,
    holds: Result<Survey, Stays>,
}

enum Stays {
    /// It is known to be someone's: a session's, or that of a project in use.
    Someones(String),
    /// Nobody is known to use it, but deleting it could break or lose something.
    Unsafe(String),
}

impl Stays {
    fn why(&self) -> &str {
        match self {
            Stays::Someones(why) | Stays::Unsafe(why) => why,
        }
    }
}

/// `None` when there is no such folder.
async fn look(core: &Core, session: &Session, path: &Path) -> anyhow::Result<Option<Folder>> {
    if !path.is_dir() {
        return Ok(None);
    }
    let mut folder = Folder {
        whose: String::new(),
        project: None,
        of: None,
        ignored: Vec::new(),
        holds: Err(Stays::Someones(
            "it is neither a worktree nor a project".into(),
        )),
    };
    if !path.is_absolute() || is_link(path) {
        return Ok(Some(folder));
    }
    let own: Vec<String> = present(core, &session.id)
        .await?
        .iter()
        .map(|row| path_key(&row.path))
        .collect();
    let id = session.id.clone();
    let (sessions, projects, made) = core
        .store
        .call(move |db| {
            Ok((
                sessions::list(db, None)?,
                projects::list(db)?,
                made::of_others(db, &id)?,
            ))
        })
        .await?;
    let key = path_key(path);
    let meets = |other: &str| holds(&key, other) || holds(other, &key);
    let someones = |why: String| Err(Stays::Someones(why));

    // A session in a project's own folder is met with the project.
    let mut in_worktrees = sessions.iter().filter(|one| one.worktree.is_some());
    let user = in_worktrees.find(|one| meets(&path_key(Path::new(&one.workdir))));
    if let Some(user) = user {
        folder.holds = someones(if user.id == session.id {
            "this session works in it".into()
        } else {
            format!("another session works in it: \"{}\"", user.title)
        });
        return Ok(Some(folder));
    }
    if own.iter().any(|own| meets(own)) {
        folder.holds = someones("this session made it, and finish_session removes it".into());
        return Ok(Some(folder));
    }
    if made.iter().any(|made| meets(&path_key(made))) {
        folder.holds = someones("another session made it".into());
        return Ok(Some(folder));
    }
    let around = projects.iter().find(|project| {
        let project = path_key(Path::new(&project.path));
        project != key && holds(&key, &project)
    });
    if let Some(project) = around {
        folder.holds = someones(format!("the project {} is in it", project.name));
        return Ok(Some(folder));
    }

    let its_entry = git_dir(path).and_then(|git| entry(&git));
    let its_entry = its_entry.filter(|entry| entry.key == key);
    let project = projects
        .into_iter()
        .find(|project| path_key(Path::new(&project.path)) == key);
    if let Some(project) = project {
        folder.whose = format!("The project {}, which leaves Feresa too", project.name);
        if project.id == session.project_id {
            folder.holds = someones("this session belongs to that project".into());
            return Ok(Some(folder));
        }
        if sessions.iter().any(|one| one.project_id == project.id) {
            folder.holds = someones(format!("the project {} has sessions", project.name));
            return Ok(Some(folder));
        }
        folder.project = Some(project);
    } else if let Some(entry) = &its_entry {
        folder.whose = format!("A worktree of {}", repo_name(entry));
    } else {
        return Ok(Some(folder));
    }
    folder.holds = survey(path, its_entry.is_some()).await;
    if folder.project.is_some()
        && let Ok(survey) = &mut folder.holds
    {
        folder.ignored = worktrees::ignored_in(path).await?;
        survey.losses.add_files(path, &folder.ignored);
    }
    if its_entry.is_some() {
        folder.of = worktrees::main_repo(path).await.ok();
    }
    Ok(Some(folder))
}

fn repo_name(worktree: &Listed) -> String {
    // `<repository>/.git/worktrees/<name>`
    let git = worktree.entry.ancestors().nth(2);
    let repo = git.filter(|git| git.ends_with(".git"));
    let repo = repo.and_then(Path::parent).or(git);
    let name = repo.and_then(Path::file_name).unwrap_or_default();
    name.to_string_lossy().into_owned()
}

async fn survey(path: &Path, worktree: bool) -> Result<Survey, Stays> {
    let stays = |why: &str| Err(Stays::Unsafe(why.into()));
    if !worktree && !path.join(".git").is_dir() {
        return stays("it is not in git, so Feresa cannot tell what would be lost");
    }
    let Some(listed) = list(path).await else {
        return stays("git cannot tell what it holds");
    };
    if !worktree && listed.iter().any(|one| one.path.exists()) {
        return stays("it has worktrees, which would stop working");
    }
    if inside(path, &listed).next().is_some() {
        return stays("another worktree is inside it");
    }
    let survey = if worktree {
        worktrees::survey_folder(path).await
    } else {
        worktrees::survey_repo(path).await
    };
    let mut survey = read(path, survey).map_err(|why| {
        Stays::Unsafe(
            why.stays()
                .unwrap_or("Feresa cannot tell whose it is")
                .into(),
        )
    })?;
    // `git status` tells of no repository in a folder git ignores.
    let Ok(within) = contents(path).await else {
        return stays("Feresa cannot look through it");
    };
    for repo in within.repos {
        if path_key(&repo) == path_key(path) {
            continue;
        }
        let Ok(inner) = worktrees::survey_repo(&repo).await else {
            let name = repo.display();
            return stays(&format!("Feresa cannot tell what {name} in it holds"));
        };
        survey.add(inner);
    }
    Ok(survey)
}

/// The folders Claude was stopped from deleting that are still there and are nobody's.
pub(crate) async fn still_here(core: &Core, session: &Session) -> anyhow::Result<Vec<String>> {
    let id = session.id.clone();
    let mut here = Vec::new();
    for path in core.store.call(move |db| refused::of(db, &id)).await? {
        match look(core, session, &path).await? {
            None
            | Some(Folder {
                holds: Err(Stays::Someones(_)),
                ..
            }) => {}
            Some(_) => here.push(path.to_string_lossy().into_owned()),
        }
    }
    Ok(here)
}

/// Which of the folders Claude names the owner can be shown. When none could be deleted, there is
/// nothing to show.
pub(crate) async fn ask(
    core: &Core,
    session: &Session,
    named: Vec<String>,
) -> anyhow::Result<FoldersAsked> {
    let (mut there, mut stay, mut wanted) = (Vec::new(), Vec::new(), Vec::new());
    for name in named {
        let given = Path::new(name.trim());
        if !given.is_absolute() {
            stay.push(format!(
                r"{name}: give its full path, such as D:\Repos\name"
            ));
            continue;
        }
        let Ok(path) = dunce::canonicalize(given) else {
            stay.push(format!("{name}: there is no such folder"));
            continue;
        };
        let shown = path.to_string_lossy().into_owned();
        if there.contains(&shown) {
            continue;
        }
        match look(core, session, &path).await? {
            None => stay.push(format!("{name}: it is not a folder")),
            Some(folder) => {
                match folder.holds {
                    Ok(_) => wanted.push(path),
                    Err(stays) => stay.push(format!("{shown}: {}", stays.why())),
                }
                there.push(shown);
            }
        }
    }
    if wanted.is_empty() {
        there.clear();
    }
    let id = session.id.clone();
    core.store
        .call(move |db| {
            for path in &wanted {
                refused::add(db, &id, path)?;
            }
            Ok(())
        })
        .await?;
    Ok(FoldersAsked { shown: there, stay })
}

/// What each folder is, and what deleting any of them would lose.
pub(crate) async fn check(
    core: &Core,
    session: &Session,
    folders: Vec<String>,
) -> anyhow::Result<(Vec<FolderCheck>, Losses)> {
    let mut checks = Vec::new();
    let mut losses = Losses::default();
    for path in folders {
        let folder = look(core, session, Path::new(&path)).await?;
        let mut check = FolderCheck {
            path,
            whose: String::new(),
            gone: folder.is_none(),
            uncommitted: 0,
            unbranched: 0,
            ignored: Vec::new(),
            stays: None,
        };
        if let Some(folder) = folder {
            check.whose = folder.whose;
            match folder.holds {
                Ok(survey) => {
                    check.uncommitted = survey.check.uncommitted;
                    check.unbranched = survey.check.unbranched;
                    check.ignored = folder.ignored;
                    losses.add(survey.losses);
                    if !is_asked(core, session, Path::new(&check.path)).await? {
                        check.stays = Some("Claude has to ask about it again".into());
                    }
                }
                Err(stays) => check.stays = Some(stays.why().into()),
            }
        }
        checks.push(check);
    }
    Ok((checks, losses))
}

pub(crate) async fn folder_size(core: &Core, folder: &Path) -> Option<u64> {
    size(folder, core.config.size_timeout).await
}

async fn is_asked(core: &Core, session: &Session, path: &Path) -> anyhow::Result<bool> {
    let (id, path) = (session.id.clone(), path.to_path_buf());
    core.store
        .call(move |db| refused::has(db, &id, &path))
        .await
}

/// Deletes the folder on the owner's word. A project goes from Feresa with its folder.
pub(crate) async fn delete(
    core: &Core,
    session: &Session,
    path: &Path,
    agreed: &Agreed,
) -> Result<(), RpcError> {
    let _removing = core.worktree_removals.lock().await;
    let shown = path.display();
    if !is_asked(core, session, path).await.map_err(internal)? {
        return Err(not_found(format!("Claude has not asked about {shown}.")));
    }
    let Some(folder) = look(core, session, path).await.map_err(internal)? else {
        return Ok(());
    };
    let survey = folder
        .holds
        .map_err(|stays| conflict(format!("{shown} stays: {}.", stays.why())))?;
    if !agreed.covers(&survey.losses) {
        return Err(conflict(format!(
            "{shown} holds unsaved work that was not shown. Look at it again before you delete it."
        )));
    }
    // Windows renames no folder a program works in.
    let Some(aside) = worktrees::move_aside(path).await else {
        return Err(conflict(format!(
            "A program works in {shown}. Close it, then delete the folder again."
        )));
    };
    let (gone, left) = (path.to_path_buf(), aside.to_string_lossy().into_owned());
    let project = folder.project.map(|project| project.id);
    let let_go = core
        .commit(move |db, out| {
            if let Some(id) = project {
                // One could have started since it was looked at.
                if !sessions::list(db, Some(&id))?.is_empty()
                    || moves::arriving_in(db, &id)?.is_some()
                {
                    return Ok(false);
                }
                if projects::remove(db, &id)? {
                    prefs::forget_commands(db, &id)?;
                    out.broadcast::<OnProjectRemoved>(&ProjectRemoved { project_id: id });
                }
            }
            refused::forget(db, &gone)?;
            leftovers::add(db, left)?;
            Ok(true)
        })
        .await;
    if !matches!(let_go, Ok(true)) {
        std::fs::rename(&aside, path).map_err(|err| internal(err.into()))?;
        let_go.map_err(internal)?;
        return Err(conflict(format!(
            "{shown} stays: its project has sessions."
        )));
    }
    tracing::info!(session = %session.id.0, path = %shown, "deleted a folder on the owner's click");
    core.leftover_added.notify_one();
    if let Some(repo) = folder.of {
        worktrees::forget_worktree(&repo, path).await;
    }
    Ok(())
}
