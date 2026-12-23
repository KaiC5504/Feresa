use feresa_protocol::{
    Empty, ProgramStopParams, ProgramStopped, Programs, ProgramsListParams, ProgramsWatchParams,
    RpcError,
};

use crate::programs;
use crate::router::Ctx;
use crate::runs::By;

pub(super) async fn list(ctx: Ctx, params: ProgramsListParams) -> Result<Programs, RpcError> {
    programs::of_session(&ctx.core, &params.thread_id).await
}

/// The watching itself begins before this is awaited, so an off and an on that follow each other
/// are taken in that order.
pub(super) fn watch(
    ctx: Ctx,
    params: ProgramsWatchParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    ctx.core
        .programs
        .watch(&ctx.core, ctx.conn.clone(), params.thread_id);
    async move {
        ctx.core.programs.show().await;
        Ok(Empty {})
    }
}

pub(super) async fn stop(ctx: Ctx, params: ProgramStopParams) -> Result<ProgramStopped, RpcError> {
    programs::stop(&ctx.core, &params.thread_id, params.program, By::Claude).await
}
