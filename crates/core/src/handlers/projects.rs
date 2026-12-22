use std::path::Path;

use feresa_protocol::{
    Empty, OnProjectChanged, OnProjectRemoved, Project, ProjectAddParams, ProjectCommandsParams,
    ProjectListParams, ProjectRemoveParams, ProjectRemoved, ProjectReorderParams,
    ProjectUpdateParams, RpcError, Session, SlashCommand,
};

use super::{each_once, images};
use crate::git;
use crate::moves;
use crate::paths::{self, FolderError};
use crate::prefs;
use crate::router::{Ctx, bad_request, blocking, conflict, internal, not_found};
use crate::session_work::on_the_move;
use crate::store::projects::{self as store, NewProject};
use crate::store::{sessions, threads};
use crate::threads::Scope;

pub(super) async fn list(ctx: Ctx, _: ProjectListParams) -> Result<Vec<Project>, RpcError> {
    ctx.core
        .store
        .call(|db| store::list(db))
        .await
        .map_err(internal)
}

pub(super) async fn add(ctx: Ctx, params: ProjectAddParams) -> Result<Project, RpcError> {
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
        .commit(move |db, out| {
            let project = store::insert(db, new)?;
            if let Some(project) = &project {
                out.broadcast::<OnProjectChanged>(project);
            }
            Ok(project)
        })
        .await
        .map_err(internal)?
        .ok_or_else(|| conflict(format!("{} is already a project.", params.path)))
}

pub(super) async fn remove(ctx: Ctx, params: ProjectRemoveParams) -> Result<Empty, RpcError> {
    let id = params.project_id.clone();
    let removed = ctx
        .core
        .commit(move |db, out| {
            // Under the lock a session's place is written under, so none sets off meanwhile.
            let in_project = sessions::list(db, Some(&id))?;
            if let Err(refused) = ensure_settled(&in_project) {
                return Ok(Err(refused));
            }
            // A session that has never been here has no row until it is.
            if let Some(title) = moves::arriving_in(db, &id)? {
                return Ok(Err(still_moving(&title)));
            }
            let threads = threads::in_project(db, &id)?;
            let removed = store::remove(db, &id)?;
            if removed {
                prefs::forget_commands(db, &id)?;
                out.broadcast::<OnProjectRemoved>(&ProjectRemoved { project_id: id });
            }
            Ok(Ok(removed.then_some((in_project, threads))))
        })
        .await
        .map_err(internal)??;
    let Some((in_project, threads)) = removed else {
        return Err(not_found("That project is not in Feresa."));
    };
    ctx.core
        .threads
        .forget(Scope::Project(params.project_id))
        .await;
    images::delete(&ctx.core.config.data_dir, threads).await;
    // Their shells would otherwise run on with nothing to show them, and their logs stay.
    let mut closed = Ok(());
    for session in &in_project {
        let one = ctx.core.terminals.close_session(&ctx.core, &session.id);
        closed = closed.and(one.await);
    }
    closed?;
    Ok(Empty {})
}

/// A session on its way still needs its project, here or to come back to.
fn ensure_settled(in_project: &[Session]) -> Result<(), RpcError> {
    match in_project
        .iter()
        .find(|session| on_the_move(&session.place).is_some())
    {
        Some(session) => Err(still_moving(&session.title)),
        None => Ok(()),
    }
}

fn still_moving(title: &str) -> RpcError {
    conflict(format!(
        "The session \"{title}\" is moving between your devices. Remove the project once it has moved."
    ))
}

pub(super) async fn update(ctx: Ctx, params: ProjectUpdateParams) -> Result<Project, RpcError> {
    ctx.core
        .commit(move |db, out| {
            let Some(collapsed) = params.collapsed else {
                return store::get(db, &params.project_id);
            };
            let project = store::set_collapsed(db, &params.project_id, collapsed)?;
            if let Some(project) = &project {
                out.broadcast::<OnProjectChanged>(project);
            }
            Ok(project)
        })
        .await
        .map_err(internal)?
        .ok_or_else(|| not_found("That project is not in Feresa."))
}

pub(super) async fn reorder(ctx: Ctx, params: ProjectReorderParams) -> Result<Empty, RpcError> {
    each_once(&params.project_ids)?;
    ctx.core
        .commit(move |db, out| {
            for project in store::reorder(db, &params.project_ids)? {
                out.broadcast::<OnProjectChanged>(&project);
            }
            Ok(Empty {})
        })
        .await
        .map_err(internal)
}

pub(super) async fn commands(
    ctx: Ctx,
    params: ProjectCommandsParams,
) -> Result<Vec<SlashCommand>, RpcError> {
    ctx.core
        .store
        .call(move |db| {
            if store::path(db, &params.project_id)?.is_none() {
                return Ok(None);
            }
            prefs::commands(db, &params.project_id).map(Some)
        })
        .await
        .map_err(internal)?
        .ok_or_else(|| not_found("That project is not in Feresa."))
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
