//! A new chat that goes on from one of the agent's replies, in a tab beside the first or in a
//! session of its own.

use std::path::Path;

use anyhow::Context;
use feresa_protocol::{
    ForkCheck, ForkParams, OnSessionChanged, Project, RpcError, SessionId, Thread, ThreadId,
    ThreadPointParams,
};

use super::{images, sessions as make_session};
use crate::Core;
use crate::rewind::points::Points;
use crate::rewind::transcript::{self, Cut};
use crate::rewind::{self, ForkPoint, store as kept};
use crate::router::{Ctx, bad_request, blocking, conflict, internal, not_found, unavailable};
use crate::session_work::not_here;
use crate::store::items::{self, Row};
use crate::store::sessions::{self, Place};
use crate::store::{new_id, now_ms, projects, threads};
use crate::threads::Command;
use crate::worktrees::{self, Made};

/// The chat, its session and its project.
struct Source {
    thread: Thread,
    session: feresa_protocol::Session,
    project: Project,
}

async fn source(core: &Core, id: &ThreadId) -> Result<Source, RpcError> {
    let id = id.clone();
    let found = core.store.call(move |db| {
        let Some(thread) = threads::get(db, &id)? else {
            return Ok(None);
        };
        let session = sessions::get(db, &thread.session_id)?.context("a chat without a session")?;
        let project = projects::get(db, &session.project_id)?.context("a session without one")?;
        Ok(Some(Source {
            thread,
            session,
            project,
        }))
    });
    let found = found.await.map_err(internal)?;
    found.ok_or_else(|| not_found("That chat does not exist."))
}

async fn point(ctx: &Ctx, params: &ThreadPointParams) -> Result<ForkPoint, RpcError> {
    let item_id = params.item_id.clone();
    ctx.core
        .threads
        .ask(&ctx.core, &params.thread_id, move |reply| {
            Command::ForkPoint {
                item_id: item_id.clone(),
                reply,
            }
        })
        .await
}

pub(super) async fn check(ctx: Ctx, params: ThreadPointParams) -> Result<ForkCheck, RpcError> {
    let point = point(&ctx, &params).await?;
    let source = source(&ctx.core, &params.thread_id).await?;
    Ok(ForkCheck {
        worktree: source.project.is_git,
        files: point.files.is_some_and(|files| files.head.is_some()),
    })
}

pub(super) async fn fork(ctx: Ctx, params: ForkParams) -> Result<Thread, RpcError> {
    let ForkParams {
        thread_id,
        item_id,
        new_session,
    } = params;
    let asked = ThreadPointParams { thread_id, item_id };
    let point = point(&ctx, &asked).await?;
    let core = &ctx.core;
    let source = source(core, &asked.thread_id).await?;
    if !new_session {
        return make(core, &source, &point, None).await;
    }
    if !source.project.is_git {
        return Err(bad_request("This project folder is not a git repository."));
    }
    let made = worktree(&source, &point).await.map_err(internal)?;
    let kept = Made {
        path: made.path.clone(),
        branch: made.branch.clone(),
        base: made.base.clone(),
        made_branch: made.made_branch,
    };
    let place = make_session::with_its_files(core, &source.project, made).await?;
    let done = async {
        put_files(core, &source, &point, &kept.path)
            .await
            .map_err(|err| {
                tracing::error!("giving a forked session its files failed: {err:#}");
                unavailable("The files as they were at that reply could not be copied.")
            })?;
        make(core, &source, &point, Some((place, &kept.path))).await
    };
    let done = done.await;
    if done.is_err() {
        worktrees::discard(&source.project, &kept, &core.config.session_temps).await;
    }
    done
}

/// At the commit the first session was at with that reply, or else where it is now.
async fn worktree(source: &Source, point: &ForkPoint) -> anyhow::Result<Made> {
    let head = point.files.as_ref().and_then(|files| files.head.clone());
    let commit = match head {
        Some(commit) => commit,
        None => worktrees::rev(Path::new(&source.session.workdir), "HEAD").await?,
    };
    worktrees::create_at(&source.project, now_ms(), Some(&commit)).await
}

async fn put_files(
    core: &Core,
    source: &Source,
    point: &ForkPoint,
    into: &Path,
) -> anyhow::Result<()> {
    let Some(files) = &point.files else {
        return Ok(());
    };
    let Some(head) = &files.head else {
        return Ok(());
    };
    let folder = rewind::folder(&core.config.data_dir, &source.session.id);
    let points = Points::new(folder, into);
    let changes = points.changes(head, &files.tree).await?;
    points.put(&changes).await
}

/// Makes the chat, and its session when it gets a `place` of its own.
async fn make(
    core: &Core,
    source: &Source,
    point: &ForkPoint,
    place: Option<(Place, &Path)>,
) -> Result<Thread, RpcError> {
    let agent_session = match &point.agent_session_id {
        Some(id) => {
            let home = core.config.claude_home.status().await.map_err(internal)?;
            let (id, next) = (id.clone(), point.next.clone());
            let cwd = place.as_ref().map(|(_, folder)| folder.to_path_buf());
            let cut = blocking(move || {
                transcript::cut(&home.projects_dir, &id, next.as_ref(), cwd.as_deref())
            });
            match cut.await?.map_err(internal)? {
                Cut::Made(id) => Some(id),
                Cut::Empty => None,
                Cut::NotFound => {
                    return Err(conflict(
                        "Claude's own copy of this conversation no longer has this reply, so no chat can go on from it.",
                    ));
                }
            }
        }
        None => None,
    };
    let id = ThreadId(new_id());
    images::copy(&core.config.data_dir, &source.thread.id, &id).await;
    let rows = point.items.iter().enumerate().map(|(pos, item)| {
        Ok(Row {
            item_id: item.id.0.clone(),
            pos: pos as u32,
            json: serde_json::to_string(item)?,
        })
    });
    let rows: Vec<Row> = rows.collect::<anyhow::Result<_>>().map_err(internal)?;
    let meta = serde_json::to_string(&point.meta).map_err(|err| internal(err.into()))?;
    let title = match source.thread.title.strip_prefix("Fork: ") {
        Some(_) => source.thread.title.clone(),
        None => format!("Fork: {}", source.thread.title),
    };
    let (from, agent) = (source.thread.id.clone(), source.thread.agent);
    let (beside, project) = (source.session.id.clone(), source.project.id.clone());
    let place = place.map(|(place, _)| place);
    core.commit(move |db, out| {
        let session = match place {
            Some(place) => {
                let id = SessionId(new_id());
                let made = sessions::create_as(db, id, &project, Some(title.clone()), place)?;
                let Some(made) = made else {
                    return Ok(Err(not_found("That project is not in Feresa.")));
                };
                out.broadcast::<OnSessionChanged>(&made);
                made.id
            }
            None => beside,
        };
        let there = sessions::get(db, &session)?;
        if let Some(refused) = there.and_then(|session| not_here(&session.place)) {
            return Ok(Err(refused));
        }
        if threads::create_as(db, id.clone(), &session, agent)?.is_none() {
            return Ok(Err(not_found("That session does not exist.")));
        }
        threads::set_agent_session(db, &id, agent_session.as_deref())?;
        items::save(db, &id, 1, &meta, &rows, &[], None)?;
        kept::copy_ids(db, &from, &id)?;
        let named = threads::rename(db, &id, &title)?;
        Ok(named
            .map(|change| change.announce(out))
            .ok_or_else(|| not_found("That chat does not exist.")))
    })
    .await
    .map_err(internal)?
}
