use feresa_protocol::{
    AgentKind, Empty, RpcError, Thread, ThreadCreateParams, ThreadGetParams, ThreadId,
    ThreadListParams, ThreadMarkReadParams, ThreadReadParams, ThreadRenameParams,
};

use super::title;
use crate::Core;
use crate::prefs;
use crate::router::{Ctx, internal, not_found};
use crate::session_work::not_here;
use crate::store::threads as store;
use crate::store::{items, new_id, sessions};

pub(super) async fn list(ctx: Ctx, params: ThreadListParams) -> Result<Vec<Thread>, RpcError> {
    ctx.core
        .store
        .call(move |db| store::list(db, &params.session_id))
        .await
        .map_err(internal)
}

pub(super) async fn get(ctx: Ctx, params: ThreadGetParams) -> Result<Thread, RpcError> {
    ctx.core
        .store
        .call(move |db| store::get(db, &params.thread_id))
        .await
        .map_err(internal)?
        .ok_or_else(|| not_found("That chat does not exist."))
}

pub(super) async fn create(ctx: Ctx, params: ThreadCreateParams) -> Result<Thread, RpcError> {
    make(&ctx.core, params).await
}

pub(crate) async fn make(core: &Core, params: ThreadCreateParams) -> Result<Thread, RpcError> {
    make_as(core, ThreadId(new_id()), params).await
}

/// `make` under an id made elsewhere.
pub(crate) async fn make_as(
    core: &Core,
    id: ThreadId,
    params: ThreadCreateParams,
) -> Result<Thread, RpcError> {
    core.commit(move |db, out| {
        let session = sessions::get(db, &params.session_id)?;
        if let Some(refused) = session.and_then(|session| not_here(&session.place)) {
            return Ok(Err(refused));
        }
        let Some(change) = store::create_as(db, id, &params.session_id, params.agent)? else {
            return Ok(Err(not_found("That session does not exist.")));
        };
        if params.agent == AgentKind::Claude {
            let meta = serde_json::to_string(&prefs::seed_meta(db)?)?;
            items::save(db, &change.thread.id, 0, &meta, &[], &[], None)?;
        }
        Ok(Ok(change.announce(out)))
    })
    .await
    .map_err(internal)?
}

pub(super) async fn rename(ctx: Ctx, params: ThreadRenameParams) -> Result<Thread, RpcError> {
    let title = title(&params.title)?;
    ctx.core
        .commit(move |db, out| {
            let change = store::rename(db, &params.thread_id, &title)?;
            Ok(change.map(|change| change.announce(out)))
        })
        .await
        .map_err(internal)?
        .ok_or_else(|| not_found("That chat does not exist."))
}

pub(super) async fn read(ctx: Ctx, params: ThreadReadParams) -> Result<Empty, RpcError> {
    let ThreadReadParams { thread_id, read } = params;
    let found = ctx
        .core
        .commit(move |db, out| {
            if let Some(change) = store::add_read(db, &thread_id, read)? {
                change.announce(out);
                return Ok(true);
            }
            Ok(store::get(db, &thread_id)?.is_some())
        })
        .await
        .map_err(internal)?;
    found
        .then_some(Empty {})
        .ok_or_else(|| not_found("That chat does not exist."))
}

pub(super) async fn mark_read(ctx: Ctx, params: ThreadMarkReadParams) -> Result<Empty, RpcError> {
    let id = params.thread_id;
    let found = ctx
        .core
        .commit(move |db, out| {
            if let Some(change) = store::set_unread(db, &id, false)? {
                change.announce(out);
                return Ok(true);
            }
            Ok(store::get(db, &id)?.is_some())
        })
        .await
        .map_err(internal)?;
    found
        .then_some(Empty {})
        .ok_or_else(|| not_found("That chat does not exist."))
}
