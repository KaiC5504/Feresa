use feresa_protocol::{
    Empty, GithubChangeParams, GithubComment, GithubCommentParams, GithubCounts, GithubIssue,
    GithubItemParams, GithubLink, GithubListParams, GithubMeta, GithubPage, GithubProjectParams,
    GithubSetStateParams, GithubSummary, GithubSummaryParams, LocalIssueFollowParams,
    LocalIssuePostParams, LocalIssueText, LocalIssueUpdateParams, LocalIssuesReadParams, RpcError,
};

use crate::local_issues;
use crate::router::Ctx;

pub(super) async fn counts(
    ctx: Ctx,
    params: GithubProjectParams,
) -> Result<GithubCounts, RpcError> {
    local_issues::look_for_remote(&ctx.core, &params.project_id).await?;
    local_issues::counts(&ctx.core, &params.project_id).await
}

pub(super) async fn meta(ctx: Ctx, params: GithubProjectParams) -> Result<GithubMeta, RpcError> {
    local_issues::meta(&ctx.core, &params.project_id).await
}

pub(super) async fn list(ctx: Ctx, params: GithubListParams) -> Result<GithubPage, RpcError> {
    local_issues::list(&ctx.core, &params).await
}

pub(super) async fn issue(ctx: Ctx, params: GithubItemParams) -> Result<GithubIssue, RpcError> {
    local_issues::issue(&ctx.core, &params).await
}

pub(super) async fn summary(
    ctx: Ctx,
    params: GithubSummaryParams,
) -> Result<GithubSummary, RpcError> {
    local_issues::summary(&ctx.core, &params).await
}

pub(super) async fn follow(
    ctx: Ctx,
    params: LocalIssueFollowParams,
) -> Result<GithubSummary, RpcError> {
    local_issues::follow(&ctx.core, params).await
}

pub(super) async fn comment(
    ctx: Ctx,
    params: GithubCommentParams,
) -> Result<GithubComment, RpcError> {
    local_issues::comment(&ctx.core, params).await
}

pub(super) async fn set_state(
    ctx: Ctx,
    params: GithubSetStateParams,
) -> Result<GithubSummary, RpcError> {
    local_issues::set_state(&ctx.core, &params).await
}

pub(super) async fn change(ctx: Ctx, params: GithubChangeParams) -> Result<Empty, RpcError> {
    local_issues::change_item(&ctx.core, params).await
}

pub(super) async fn post(ctx: Ctx, params: LocalIssuePostParams) -> Result<GithubLink, RpcError> {
    local_issues::post(&ctx.core, &params).await
}

pub(super) async fn read(
    ctx: Ctx,
    params: LocalIssuesReadParams,
) -> Result<LocalIssueText, RpcError> {
    local_issues::read(&ctx.core, params).await
}

pub(super) async fn update(
    ctx: Ctx,
    params: LocalIssueUpdateParams,
) -> Result<LocalIssueText, RpcError> {
    local_issues::update(&ctx.core, params).await
}
