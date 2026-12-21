use feresa_protocol::{
    Changes, ChangesDiffParams, ChangesDiscardParams, ChangesListParams, Empty, FileDiff, RpcError,
    Session, SessionId,
};

use crate::changes;
use crate::router::{Ctx, internal, not_found};
use crate::store::sessions;

pub(super) async fn list(ctx: Ctx, params: ChangesListParams) -> Result<Changes, RpcError> {
    changes::list(&session(&ctx, params.session_id).await?).await
}

pub(super) async fn diff(ctx: Ctx, params: ChangesDiffParams) -> Result<FileDiff, RpcError> {
    changes::diff(&session(&ctx, params.session_id).await?, &params.path).await
}

pub(super) async fn discard(ctx: Ctx, params: ChangesDiscardParams) -> Result<Empty, RpcError> {
    changes::discard(&session(&ctx, params.session_id).await?, &params.path).await?;
    Ok(Empty {})
}

async fn session(ctx: &Ctx, id: SessionId) -> Result<Session, RpcError> {
    ctx.core
        .store
        .call(move |db| sessions::get(db, &id))
        .await
        .map_err(internal)?
        .ok_or_else(|| not_found("That session does not exist."))
}
