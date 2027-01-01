use std::path::Path;

use feresa_protocol::{
    DeleteCheck, Empty, MadeCheck, OnProjectChanged, OnProjectRemoved, Project, ProjectAdd,
    ProjectAddParams, ProjectChats, ProjectCommands, ProjectCreate, ProjectDismiss, ProjectId,
    ProjectList, ProjectOwnWork, ProjectProposalGet, ProjectPropose, ProjectRemove,
    ProjectRemoveCheck, ProjectRemoveCheckParams, ProjectRemoveParams, ProjectRemoved,
    ProjectReorder, ProjectReorderParams, ProjectSetStartSettings, ProjectStartSettings,
    ProjectUntracked, ProjectUpdate, ProjectUpdateParams, RpcError, Session, UntrackedEntry,
    UntrackedParams,
};
use rusqlite::Connection;

use super::sessions::{agreed_to, made_check, remember};
use super::{each_once, ensure_git, images};
use crate::Core;
use crate::chats;
use crate::copied;
use crate::git;
use crate::landing;
use crate::made::{self, Found, Kind};
use crate::moves;
use crate::paths::{self, FolderError};
use crate::phone::videos;
use crate::prefs;
use crate::router::{
    Ctx, Router, bad_request, blocking, conflict, internal, no_such_project, not_found, refuse,
    unavailable,
};
use crate::session_work::on_the_move;
use crate::start_settings;
use crate::store::landings::{self, Step};
use crate::store::projects::{self as store, NewProject};
use crate::store::{made as made_store, sessions, threads};
use crate::threads::Scope;
use crate::worktrees::{self, Losses};

pub(super) fn register(router: &mut Router) {
    router.on::<ProjectList, _, _>(async |ctx, _| ctx.core.db(|db| store::list(db)).await);
    router.on::<ProjectAdd, _, _>(add);
    router.on::<ProjectChats, _, _>(async |ctx, _| chats::project(&ctx.core).await);
    router.on::<ProjectPropose, _, _>(async |ctx, params| chats::propose(&ctx.core, params).await);
    router.on::<ProjectProposalGet, _, _>(async |ctx, params| {
        chats::get(&ctx.core, params.proposal_id).await
    });
    router.on::<ProjectDismiss, _, _>(async |ctx, params| {
        chats::dismiss(&ctx.core, params.proposal_id).await
    });
    router.on::<ProjectCreate, _, _>(async |ctx, params| chats::create(&ctx.core, params).await);
    router.on::<ProjectRemove, _, _>(remove);
    router.on::<ProjectRemoveCheck, _, _>(remove_check);
    router.on::<ProjectCommands, _, _>(async |ctx, params| {
        in_project(&ctx.core, params.project_id, |db, id| {
            prefs::commands(db, id)
        })
        .await
    });
    router.on::<ProjectStartSettings, _, _>(async |ctx, params| {
        in_project(&ctx.core, params.project_id, |db, id| {
            start_settings::shown(db, id)
        })
        .await
    });
    router.on::<ProjectSetStartSettings, _, _>(async |ctx, params| {
        let id = params.project_id.clone();
        let asked = start_settings::checked(params)?;
        in_project(&ctx.core, id, move |db, id| {
            start_settings::change(db, id, asked)?;
            start_settings::shown(db, id)
        })
        .await
    });
    router.on::<ProjectUntracked, _, _>(untracked);
    router.on::<ProjectUpdate, _, _>(update);
    router.on::<ProjectReorder, _, _>(reorder);
    router.on::<ProjectOwnWork, _, _>(async |ctx, params| {
        let project = ctx.core.project(&params.project_id).await?;
        ensure_git(&project)?;
        worktrees::own_work(Path::new(&project.path))
            .await
            .map_err(internal)
    });
}

async fn add(ctx: Ctx, params: ProjectAddParams) -> Result<Project, RpcError> {
    let requested = params.path.clone();
    let (folder, is_git) = blocking(move || {
        paths::project_folder(&requested).map(|folder| {
            let is_git = git::is_repo(Path::new(&folder.path));
            (folder, is_git)
        })
    })
    .await?
    .map_err(|err| folder_error(&params.path, err))?;
    let github = if is_git {
        git::github_origin(Path::new(&folder.path)).await
    } else {
        None
    };
    let new = NewProject {
        name: folder.name,
        path: folder.path,
        path_key: folder.key,
        is_git,
        github,
    };
    ctx.core
        .change(move |db, out| {
            let project = store::insert(db, new)?;
            if let Some(project) = &project {
                out.broadcast::<OnProjectChanged>(project);
            }
            Ok(project)
        })
        .await?
        .ok_or_else(|| conflict(format!("{} is already a project.", params.path)))
}

async fn remove(ctx: Ctx, params: ProjectRemoveParams) -> Result<Empty, RpcError> {
    if ctx.core.project(&params.project_id).await?.chats {
        return Err(conflict(
            "The chats without a project cannot be removed together. Remove each one.",
        ));
    }
    let agreed = agreed_to(&ctx.core, params.agreed)?;
    for folder in in_temps(&ctx.core, &params.project_id).await? {
        if let Ok(survey) = &folder.holds
            && !agreed.covers(&survey.losses)
        {
            return Err(conflict(format!(
                "{} has work that is not saved. Remove the project again to see all it would lose.",
                folder.path.display()
            )));
        }
    }
    let id = params.project_id.clone();
    let covers = agreed.clone();
    let held = landing::hold(&ctx.core).await;
    let removed = ctx
        .core
        .change(move |db, out| {
            let handed = landings::list(db)?.into_iter();
            let mut waits = handed.filter(|kept| kept.project == id && kept.waits());
            let lost = waits.find_map(|kept| kept.pull.filter(|it| !covers.covers_merge(*it)));
            if let Some(number) = lost {
                return Err(refuse(conflict(format!(
                    "Feresa still waits to merge #{number}, and would not merge it any more. Remove the project again to see all it would lose."
                ))));
            }
            // Under the lock a session's place is written under, so none sets off meanwhile.
            let in_project = sessions::list(db, Some(&id))?;
            ensure_settled(&in_project).map_err(refuse)?;
            // A session that has never been here has no row until it is.
            if let Some(title) = moves::arriving_in(db, &id)? {
                return Err(refuse(still_moving(&title)));
            }
            let threads = threads::in_project(db, &id)?;
            let mut temps = Vec::new();
            for session in &in_project {
                let made = made_store::of(db, &session.id)?.into_iter();
                temps.extend(made.filter(|row| row.kind == Kind::Temp));
            }
            let removed = store::remove(db, &id)?;
            if removed {
                prefs::forget_commands(db, &id)?;
                start_settings::forget(db, &id)?;
                out.broadcast::<OnProjectRemoved>(&ProjectRemoved { project_id: id });
            }
            Ok(removed.then_some((in_project, threads, temps)))
        })
        .await?;
    drop(held);
    let Some((in_project, threads, temps)) = removed else {
        return Err(no_such_project());
    };
    ctx.core
        .threads
        .forget(Scope::Project(params.project_id))
        .await;
    images::delete(&ctx.core.config.data_dir, threads.clone()).await;
    videos::delete(&ctx.core, threads).await;
    for session in &in_project {
        crate::rewind::forget(&ctx.core.config.data_dir, &session.id).await;
    }
    // Their shells would otherwise run on with nothing to show them, and their logs stay.
    let mut closed = Ok(());
    for session in &in_project {
        let one = ctx.core.terminals.close_session(&ctx.core, &session.id);
        closed = closed.and(one.await);
    }
    let core = ctx.core.clone();
    tokio::spawn(async move {
        for temp in temps {
            if let Err(err) = made::drop_temp(&core, &temp.path, agreed.clone()).await {
                tracing::error!("deleting {} failed: {err:#}", temp.path.display());
            }
        }
    });
    closed?;
    Ok(Empty {})
}

async fn remove_check(ctx: Ctx, params: ProjectRemoveCheckParams) -> Result<DeleteCheck, RpcError> {
    let mut losses = Losses::default();
    let mut made: Vec<MadeCheck> = in_temps(&ctx.core, &params.project_id)
        .await?
        .into_iter()
        .map(|folder| made_check(folder, &mut losses))
        .collect();
    made.retain(|one| one.uncommitted > 0 || one.unbranched > 0 || one.stays.is_some());
    let mut handed = ctx.core.db(|db| landings::list(db)).await?;
    handed.retain(|kept| kept.project == params.project_id);
    let waits = handed.iter().filter(|kept| kept.waits());
    let merging: Vec<u32> = waits.filter_map(|kept| kept.pull).collect();
    losses.merging.clone_from(&merging);
    Ok(DeleteCheck {
        worktree: None,
        shared: false,
        id: Some(remember(&ctx.core, losses)),
        unreadable: None,
        made,
        merging,
        after_merge: handed
            .iter()
            .any(|kept| matches!(kept.step, Step::Merged { .. })),
    })
}

/// The repositories in the temp folders of the project's sessions, which go with it.
async fn in_temps(core: &Core, id: &ProjectId) -> Result<Vec<Found>, RpcError> {
    let id = id.clone();
    let in_project = core.db(move |db| sessions::list(db, Some(&id))).await?;
    let mut found = Vec::new();
    for session in in_project {
        found.extend(made::in_temp(core, &session.id).await.map_err(internal)?);
    }
    Ok(found)
}

/// A session on its way still needs its project, here or to come back to.
fn ensure_settled(in_project: &[Session]) -> Result<(), RpcError> {
    let mut sessions = in_project.iter();
    match sessions.find(|session| on_the_move(&session.place).is_some()) {
        Some(session) => Err(still_moving(&session.title)),
        None => Ok(()),
    }
}

fn still_moving(title: &str) -> RpcError {
    conflict(format!(
        "The session \"{title}\" is moving between your devices. Remove the project once it has moved."
    ))
}

async fn update(ctx: Ctx, params: ProjectUpdateParams) -> Result<Project, RpcError> {
    ctx.core
        .change(move |db, out| {
            let Some(collapsed) = params.collapsed else {
                return store::get(db, &params.project_id);
            };
            let project = store::set_collapsed(db, &params.project_id, collapsed)?;
            if let Some(project) = &project {
                out.broadcast::<OnProjectChanged>(project);
            }
            Ok(project)
        })
        .await?
        .ok_or_else(no_such_project)
}

async fn reorder(ctx: Ctx, params: ProjectReorderParams) -> Result<Empty, RpcError> {
    each_once(&params.project_ids)?;
    ctx.core
        .change(move |db, out| {
            for project in store::reorder(db, &params.project_ids)? {
                out.broadcast::<OnProjectChanged>(&project);
            }
            Ok(Empty {})
        })
        .await
}

/// What `read` finds, once the project is known to be there.
async fn in_project<T: Send + 'static>(
    core: &Core,
    id: ProjectId,
    read: impl FnOnce(&mut Connection, &ProjectId) -> anyhow::Result<T> + Send + 'static,
) -> Result<T, RpcError> {
    let found = core.db(move |db| match store::path(db, &id)? {
        Some(_) => read(db, &id).map(Some),
        None => Ok(None),
    });
    found.await?.ok_or_else(no_such_project)
}

async fn untracked(ctx: Ctx, params: UntrackedParams) -> Result<Vec<UntrackedEntry>, RpcError> {
    let folder = if params.folder.is_empty() {
        String::new()
    } else {
        start_settings::inside(&params.folder)?
    };
    let project = ctx.core.project(&params.project_id).await?;
    ensure_git(&project)?;
    let found = copied::untracked_in(Path::new(&project.path), &folder).await;
    found.map_err(|err| {
        tracing::error!("listing {} failed: {err:#}", project.path);
        unavailable(format!("Feresa cannot list this folder: {err:#}."))
    })
}

fn folder_error(path: &str, err: FolderError) -> RpcError {
    match err {
        FolderError::NotAbsolute => {
            bad_request(format!("Give the full path of the folder, not {path}."))
        }
        FolderError::NotFound => not_found(format!("There is no folder at {path}.")),
        FolderError::NotAFolder => bad_request(format!("{path} is a file, not a folder.")),
        FolderError::NotUnicode => bad_request(format!("Feresa cannot store the name of {path}.")),
        FolderError::Unreadable(err) => bad_request(format!("Feresa cannot open {path}: {err}.")),
    }
}
