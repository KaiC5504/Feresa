use feresa_protocol::{
    Empty, Move, MoveCheck, RpcError, Session, SessionMoveCancelParams, SessionMoveCheckParams,
    SessionMoveParams, SessionTakeParams,
};

use crate::moves;
use crate::router::{Ctx, internal};

pub(super) async fn check(ctx: Ctx, params: SessionMoveCheckParams) -> Result<MoveCheck, RpcError> {
    let SessionMoveCheckParams {
        session_id,
        device_id,
        thread_id,
    } = params;
    moves::check(&ctx.core, &session_id, &device_id, thread_id.as_ref()).await
}

pub(super) async fn start(ctx: Ctx, params: SessionMoveParams) -> Result<Move, RpcError> {
    moves::start(&ctx.core, params).await
}

pub(super) async fn cancel(ctx: Ctx, params: SessionMoveCancelParams) -> Result<Empty, RpcError> {
    moves::cancel(&ctx.core, &params.session_id).await
}

pub(super) async fn take(ctx: Ctx, params: SessionTakeParams) -> Result<Session, RpcError> {
    moves::take(&ctx.core, &params.session_id).await
}

pub(super) async fn list(ctx: Ctx, _: Empty) -> Result<Vec<Move>, RpcError> {
    moves::list(&ctx.core).await.map_err(internal)
}
