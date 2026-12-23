use feresa_protocol::{Empty, RpcError, TakenBack};

use crate::router::Ctx;

/// Replies first: the stop waits for running requests, so this answer goes out before the
/// connections close.
pub(super) async fn shutdown(ctx: Ctx, _: Empty) -> Result<Empty, RpcError> {
    // A stored permit, so the stop happens even if nothing is waiting for it yet.
    ctx.core.shutdown.notify_one();
    Ok(Empty {})
}

/// Refuses every request after it before it answers, so nothing reaches a chat once the chats
/// begin to save.
pub(super) async fn handover(ctx: Ctx, _: Empty) -> Result<Empty, RpcError> {
    ctx.core.begin_handover();
    Ok(Empty {})
}

pub(super) async fn taken_back(ctx: Ctx, _: Empty) -> Result<TakenBack, RpcError> {
    Ok(TakenBack {
        all: ctx.core.all_taken_back().await,
    })
}
