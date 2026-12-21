use feresa_protocol::{HelloParams, HelloResult, PROTOCOL_VERSION, RpcError};

use crate::router::{Ctx, bad_request};

pub(super) async fn hello(ctx: Ctx, params: HelloParams) -> Result<HelloResult, RpcError> {
    if params.protocol_version != PROTOCOL_VERSION {
        return Err(bad_request(format!(
            "This Feresa core speaks protocol {PROTOCOL_VERSION} and {} speaks protocol {}. Update the older one.",
            params.client, params.protocol_version
        )));
    }
    tracing::info!(conn = ctx.conn.id().0, client = %params.client, "client said hello");
    Ok(HelloResult {
        protocol_version: PROTOCOL_VERSION,
        core_version: env!("CARGO_PKG_VERSION").to_owned(),
        dev: ctx.core.config.dev,
        restored_from_ms: ctx.core.restored_from_ms,
    })
}
