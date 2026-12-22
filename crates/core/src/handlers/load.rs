use feresa_protocol::{Load, LoadWatchParams, RpcError};

use crate::router::Ctx;

pub(super) async fn watch(ctx: Ctx, params: LoadWatchParams) -> Result<Option<Load>, RpcError> {
    Ok(ctx.core.load.watch(ctx.conn, params.on))
}
