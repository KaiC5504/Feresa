use std::path::Path;

use feresa_protocol::{
    Empty, FolderChecks, FolderDeleteParams, FoldersAsked, FoldersParams, MadeSize, RpcError,
    SessionId, ThreadId,
};
use futures_util::future::join_all;

use super::sessions::{agreed_to, remember};
use crate::Core;
use crate::made::asked;
use crate::router::{Ctx, bad_request, internal, not_found};
use crate::store::threads;

/// The most folders on one card.
const FOLDERS: usize = 50;

pub(super) async fn session_of(core: &Core, chat: ThreadId) -> Result<SessionId, RpcError> {
    let thread = core.store.call(move |db| threads::get(db, &chat)).await;
    let thread = thread.map_err(internal)?;
    Ok(thread
        .ok_or_else(|| not_found("That chat does not exist."))?
        .session_id)
}

fn ensure_some(folders: &[String]) -> Result<(), RpcError> {
    if folders.is_empty() || folders.len() > FOLDERS {
        return Err(bad_request(format!("Name 1 to {FOLDERS} folders.")));
    }
    Ok(())
}

pub(super) async fn ask(ctx: Ctx, params: FoldersParams) -> Result<FoldersAsked, RpcError> {
    ensure_some(&params.folders)?;
    let id = session_of(&ctx.core, params.thread_id).await?;
    let (session, _working) = ctx.core.work_in(&id).await?;
    asked::ask(&ctx.core, &session, params.folders)
        .await
        .map_err(internal)
}

pub(super) async fn check(ctx: Ctx, params: FoldersParams) -> Result<FolderChecks, RpcError> {
    ensure_some(&params.folders)?;
    let id = session_of(&ctx.core, params.thread_id).await?;
    let session = ctx.core.session(&id).await?;
    let (folders, losses) = asked::check(&ctx.core, &session, params.folders)
        .await
        .map_err(internal)?;
    Ok(FolderChecks {
        id: remember(&ctx.core, losses),
        folders,
    })
}

pub(super) async fn sizes(ctx: Ctx, params: FoldersParams) -> Result<Vec<MadeSize>, RpcError> {
    ensure_some(&params.folders)?;
    let core = &ctx.core;
    let sizes = params.folders.into_iter().map(|path| async move {
        let bytes = asked::folder_size(core, Path::new(&path)).await;
        MadeSize { path, bytes }
    });
    Ok(join_all(sizes).await)
}

pub(super) async fn delete(ctx: Ctx, params: FolderDeleteParams) -> Result<Empty, RpcError> {
    let agreed = agreed_to(&ctx.core, params.agreed)?;
    let id = session_of(&ctx.core, params.thread_id).await?;
    let (session, _working) = ctx.core.work_in(&id).await?;
    asked::delete(&ctx.core, &session, Path::new(&params.folder), &agreed).await?;
    Ok(Empty {})
}
