use feresa_protocol::{AtWork, CoreHandoverParams, Empty, RpcError, TakenBack};

use crate::next::Process;
use crate::router::{Ctx, bad_request, conflict, internal};
use crate::updates;

/// Replies first: the stop waits for running requests, so this answer goes out before the
/// connections close.
pub(super) async fn shutdown(ctx: Ctx, _: Empty) -> Result<Empty, RpcError> {
    // A stored permit, so the stop happens even if nothing is waiting for it yet.
    ctx.core.shutdown.notify_one();
    Ok(Empty {})
}

/// Refuses every request after it before it answers, so nothing reaches a chat once the chats
/// begin to save.
pub(super) async fn handover(ctx: Ctx, params: CoreHandoverParams) -> Result<Empty, RpcError> {
    let Some(pid) = params.next else {
        ctx.core.begin_handover();
        return Ok(Empty {});
    };
    let next = Process::of_core(pid)
        .map_err(|err| bad_request(format!("No core waits for its turn as {pid}: {err}.")))?;
    match ctx.core.hand_over_to(next).await {
        true => Ok(Empty {}),
        false => Err(conflict("Something is being asked of Feresa right now.")),
    }
}

pub(super) async fn taken_back(ctx: Ctx, _: Empty) -> Result<TakenBack, RpcError> {
    Ok(TakenBack {
        all: ctx.core.all_taken_back().await,
    })
}

pub(super) async fn at_work(ctx: Ctx, _: Empty) -> Result<AtWork, RpcError> {
    updates::at_work(&ctx.core).await.map_err(internal)
}
