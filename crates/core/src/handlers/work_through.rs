use feresa_protocol::{
    Empty, GithubSummary, RpcError, WorkThrough, WorkThroughParams, WorkThroughStartParams,
};

use crate::router::Ctx;
use crate::{github, work_through};

pub(super) async fn issues(
    ctx: Ctx,
    params: WorkThroughParams,
) -> Result<Vec<GithubSummary>, RpcError> {
    github::candidates(&ctx.core, &params.project_id).await
}

pub(super) async fn list(ctx: Ctx, _params: Empty) -> Result<Vec<WorkThrough>, RpcError> {
    work_through::list(&ctx.core).await
}

pub(super) async fn start(
    ctx: Ctx,
    params: WorkThroughStartParams,
) -> Result<WorkThrough, RpcError> {
    work_through::start(&ctx.core, params).await
}

pub(super) async fn stop(ctx: Ctx, params: WorkThroughParams) -> Result<Empty, RpcError> {
    work_through::stop(&ctx.core, params.project_id).await
}

pub(super) async fn clear(ctx: Ctx, params: WorkThroughParams) -> Result<Empty, RpcError> {
    work_through::clear(&ctx.core, params.project_id).await
}
