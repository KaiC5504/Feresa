//! A new chat that goes on from one of the agent's replies, in a tab beside the first or in a
//! session of its own.

use std::path::Path;

use anyhow::Context;
use feresa_protocol::{
    ForkCheck, ForkCheckGet, ForkParams, ItemId, OnSessionChanged, Project, RpcError, SessionId,
    Thread, ThreadFork, ThreadId,
};

use super::{ensure_git, images, sessions as make_session};
use crate::Core;
use crate::git::Hooks;
use crate::outside::code::{hooks_in, project_hooks};
use crate::rewind::points::Points;
use crate::rewind::transcript::{self, Cut};
use crate::rewind::{self, ForkPoint, store as kept};
use crate::router::{
    Ctx, Router, blocking, conflict, internal, no_such_chat, no_such_project, not_found, refuse,
    unavailable,
};
use crate::starts::Start;
use crate::store::items::{self, Row};
use crate::store::sessions::{self, Place};
use crate::store::{new_id, now_ms, outside, projects, threads};
use crate::threads::Command;
use crate::worktrees::{self, Made};

pub(super) fn register(router: &mut Router) {
    router.on::<ForkCheckGet, _, _>(async |ctx, params| {
        let point = point(&ctx, &params.thread_id, params.item_id).await?;
        let source = source(&ctx.core, &params.thread_id).await?;
        Ok(ForkCheck {
            worktree: source.project.is_git,
            files: point.files.is_some_and(|files| files.head.is_some()),
        })
    });
    router.on::<ThreadFork, _, _>(fork);
}

/// The chat, its session and its project.
struct Source {
    thread: Thread,
    session: feresa_protocol::Session,
    project: Project,
}

async fn source(core: &Core, id: &ThreadId) -> Result<Source, RpcError> {
    let id = id.clone();
    let found = core.db(move |db| {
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
    found.await?.ok_or_else(no_such_chat)
}

async fn point(ctx: &Ctx, chat: &ThreadId, item_id: ItemId) -> Result<ForkPoint, RpcError> {
    let threads = &ctx.core.threads;
    let asked = threads.ask(&ctx.core, chat, |reply| Command::ForkPoint {
        item_id,
        reply,
    });
    asked.await
}

async fn fork(ctx: Ctx, params: ForkParams) -> Result<Thread, RpcError> {
    let ForkParams {
        thread_id,
        item_id,
        new_session,
    } = params;
    let point = point(&ctx, &thread_id, item_id).await?;
    let core = &ctx.core;
    let source = source(core, &thread_id).await?;
    if !new_session {
        return make(core, &source, &point, None).await;
    }
    ensure_git(&source.project)?;
    let start = make_session::begin(core, &source.project, None);
    let start = start.with_hooks(hooks(core, &source).await);
    let made = worktree(&source, &point, &start).await;
    let made = made.map_err(internal)?;
    let kept = made.clone();
    let place = make_session::with_its_files(core, &source.project, made, &start).await?;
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
async fn worktree(source: &Source, point: &ForkPoint, start: &Start) -> anyhow::Result<Made> {
    let head = point.files.as_ref().and_then(|files| files.head.clone());
    let commit = match head {
        Some(commit) => commit,
        None => worktrees::rev(Path::new(&source.session.workdir), "HEAD").await?,
    };
    worktrees::create_at(&source.project, now_ms(), &commit, start).await
}

async fn hooks(core: &Core, source: &Source) -> Hooks {
    let workdir = Path::new(&source.session.workdir);
    match hooks_in(core, &source.session.id, workdir).await {
        Hooks::On => project_hooks(core, Path::new(&source.project.path), false).await,
        Hooks::Off => Hooks::Off,
    }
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
    let work = core.session_work.clone();
    core.change(move |db, out| {
        let session = match place {
            Some(place) => {
                let id = SessionId(new_id());
                let made = sessions::create_as(db, id, &project, Some(title.clone()), place)?;
                let made = made.ok_or_else(|| refuse(no_such_project()))?;
                for pull in outside::code_of(db, &beside)? {
                    outside::take_code(db, &made.id, &pull)?;
                }
                for printed in outside::printed(db, &beside)? {
                    outside::print_code(db, &made.id, &printed)?;
                }
                // Last, as keeping the code names that as the newest read.
                let read = outside::was_read(db, &beside)?;
                outside::has_read(db, &made.id, &read)?;
                for call in outside::calls_that_gave(db, &beside)?.iter().rev() {
                    outside::gave(db, &made.id, call, &read)?;
                }
                out.broadcast::<OnSessionChanged>(&made);
                made.id
            }
            None => beside,
        };
        let there = sessions::get(db, &session)?;
        if let Some(refused) = there.and_then(|session| work.refuses(&session)) {
            return Err(refuse(refused));
        }
        if threads::create_as(db, id.clone(), &session, agent)?.is_none() {
            return Err(refuse(not_found("That session does not exist.")));
        }
        threads::set_agent_session(db, &id, agent_session.as_deref())?;
        items::save(db, &id, 1, &meta, &rows, &[], None)?;
        kept::copy_ids(db, &from, &id)?;
        let named = threads::rename(db, &id, &title)?;
        Ok(named.map(|change| change.announce(out)))
    })
    .await?
    .ok_or_else(no_such_chat)
}
