use feresa_protocol::{
    Changes, ChangesDiffParams, ChangesDiscardParams, ChangesListParams, Empty, FileDiff, RpcError,
};

use crate::changes;
use crate::router::Ctx;

pub(super) async fn list(ctx: Ctx, params: ChangesListParams) -> Result<Changes, RpcError> {
    changes::list(&ctx.core.session(&params.session_id).await?).await
}

pub(super) async fn diff(ctx: Ctx, params: ChangesDiffParams) -> Result<FileDiff, RpcError> {
    changes::diff(&ctx.core.session(&params.session_id).await?, &params.path).await
}

pub(super) async fn discard(ctx: Ctx, params: ChangesDiscardParams) -> Result<Empty, RpcError> {
    let (session, _working) = ctx.core.work_in(&params.session_id).await?;
    changes::discard(&session, &params.path).await?;
    Ok(Empty {})
}
