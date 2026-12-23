use feresa_protocol::{
    Empty, ProgramStopParams, ProgramStopped, Programs, ProgramsListParams, ProgramsWatchParams,
    RpcError,
};

use crate::programs;
use crate::router::Ctx;

pub(super) async fn list(ctx: Ctx, params: ProgramsListParams) -> Result<Programs, RpcError> {
    programs::of_session(&ctx.core, &params.thread_id).await
}

pub(super) async fn watch(ctx: Ctx, params: ProgramsWatchParams) -> Result<Empty, RpcError> {
    let core = &ctx.core;
    core.programs.watch(core, ctx.conn, params.thread_id);
    core.programs.show().await;
    Ok(Empty {})
}

pub(super) async fn stop(ctx: Ctx, params: ProgramStopParams) -> Result<ProgramStopped, RpcError> {
    programs::stop(&ctx.core, &params.thread_id, params.program).await
}
