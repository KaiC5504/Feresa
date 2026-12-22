use std::future::{Future, ready};

use feresa_protocol::{Load, LoadWatchParams, RpcError};

use crate::router::Ctx;

/// Not async, so an off and an on that follow each other are taken in that order.
pub(super) fn watch(
    ctx: Ctx,
    params: LoadWatchParams,
) -> impl Future<Output = Result<Option<Load>, RpcError>> + Send {
    ready(Ok(ctx.core.load.watch(ctx.conn, params.on)))
}
