//! Input, resize and detach take effect before their handler returns, while requests are still
//! dispatched in arrival order, so keys reach the shell in the order they were typed.

use std::future::{Future, ready};

use feresa_protocol::{
    Empty, RpcError, Terminal, TerminalAttach, TerminalAttachParams, TerminalCloseParams,
    TerminalCreateParams, TerminalDetachParams, TerminalInputParams, TerminalListParams,
    TerminalResizeParams,
};

use crate::router::{Ctx, internal, not_found};
use crate::store::sessions;

pub(super) async fn list(ctx: Ctx, params: TerminalListParams) -> Result<Vec<Terminal>, RpcError> {
    Ok(ctx.core.terminals.list(&params.session_id))
}

pub(super) async fn create(ctx: Ctx, params: TerminalCreateParams) -> Result<Terminal, RpcError> {
    let id = params.session_id;
    let session = ctx
        .core
        .store
        .call(move |db| sessions::get(db, &id))
        .await
        .map_err(internal)?
        .ok_or_else(|| not_found("That session does not exist."))?;
    ctx.core.terminals.create(&ctx.core, &session).await
}

pub(super) async fn attach(
    ctx: Ctx,
    params: TerminalAttachParams,
) -> Result<TerminalAttach, RpcError> {
    ctx.core
        .terminals
        .attach(&ctx.core, &params.terminal_id, ctx.conn)
        .await
}

pub(super) fn detach(
    ctx: Ctx,
    params: TerminalDetachParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    ctx.core
        .terminals
        .detach(&params.terminal_id, ctx.conn.id());
    ready(Ok(Empty {}))
}

pub(super) fn input(
    ctx: Ctx,
    params: TerminalInputParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    let started = ctx
        .core
        .terminals
        .input(&ctx.core, &params.terminal_id, &params.data);
    async move { started.await.map(|()| Empty {}) }
}

pub(super) fn resize(
    ctx: Ctx,
    params: TerminalResizeParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    let resized = ctx
        .core
        .terminals
        .resize(&params.terminal_id, params.cols, params.rows);
    ready(resized.map(|()| Empty {}))
}

pub(super) async fn close(ctx: Ctx, params: TerminalCloseParams) -> Result<Empty, RpcError> {
    ctx.core
        .terminals
        .close(&ctx.core, &params.terminal_id)
        .await
        .map(|()| Empty {})
}
