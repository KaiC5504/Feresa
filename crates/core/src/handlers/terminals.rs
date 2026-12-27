//! Input, resize and detach take effect before their handler returns, while requests are still
//! dispatched in arrival order, so keys reach the shell in the order they were typed.

use std::future::{Future, ready};
use std::path::PathBuf;

use feresa_protocol::{
    Empty, RpcError, Terminal, TerminalAttach, TerminalAttachParams, TerminalCloseParams,
    TerminalCreateParams, TerminalDetachParams, TerminalInputParams, TerminalListParams,
    TerminalResizeParams,
};

use crate::router::{Ctx, blocking};
use crate::session_files;

pub(super) async fn list(ctx: Ctx, params: TerminalListParams) -> Result<Vec<Terminal>, RpcError> {
    Ok(ctx.core.terminals.list(&params.session_id))
}

pub(super) async fn create(ctx: Ctx, params: TerminalCreateParams) -> Result<Terminal, RpcError> {
    let (session, _working) = ctx.core.work_in(&params.session_id).await?;
    let run = match params.run {
        Some(path) => {
            let root = PathBuf::from(session.folder());
            Some(blocking(move || session_files::program(&root, &path)).await??)
        }
        None => None,
    };
    ctx.core
        .terminals
        .create(&ctx.core, &session, params.host, run)
        .await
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
    let session = ctx.core.terminals.session_of(&params.terminal_id)?;
    let (_, _working) = ctx.core.work_in(&session).await?;
    ctx.core
        .terminals
        .close(&ctx.core, &params.terminal_id)
        .await
        .map(|()| Empty {})
}
