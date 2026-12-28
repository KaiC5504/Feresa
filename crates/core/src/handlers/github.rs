use feresa_protocol::{
    Empty, FileDiff, GithubChangeIssueParams, GithubChangeParams, GithubChangedIssue,
    GithubComment, GithubCommentParams, GithubCounts, GithubCreateIssueParams,
    GithubCreatePrParams, GithubImageParams, GithubIssue, GithubItemParams, GithubLink,
    GithubListParams, GithubMeta, GithubPage, GithubPrPreviewParams, GithubProjectParams,
    GithubPull, GithubPullChecks, GithubSetStateParams, GithubStatus, GithubSummary,
    GithubSummaryParams, GithubWriteIssueParams, GithubWriteIssueStopParams, ImageInput, PrPreview,
    RpcError, WebImageParams, WrittenIssue,
};

use crate::local_issues::{self, NewIssue};
use crate::router::Ctx;
use crate::{github, issue_writer};

pub(super) async fn status(ctx: Ctx, _params: Empty) -> Result<GithubStatus, RpcError> {
    github::status(&ctx.core).await
}

pub(super) async fn counts(
    ctx: Ctx,
    params: GithubProjectParams,
) -> Result<GithubCounts, RpcError> {
    github::counts(&ctx.core, &params.project_id).await
}

pub(super) async fn meta(ctx: Ctx, params: GithubProjectParams) -> Result<GithubMeta, RpcError> {
    github::meta(&ctx.core, &params.project_id).await
}

pub(super) async fn list(ctx: Ctx, params: GithubListParams) -> Result<GithubPage, RpcError> {
    github::list(&ctx.core, &params).await
}

pub(super) async fn issue(ctx: Ctx, params: GithubItemParams) -> Result<GithubIssue, RpcError> {
    github::issue(&ctx.core, &params).await
}

pub(super) async fn pull(ctx: Ctx, params: GithubItemParams) -> Result<GithubPull, RpcError> {
    github::pull(&ctx.core, &params).await
}

pub(super) async fn pull_checks(
    ctx: Ctx,
    params: GithubItemParams,
) -> Result<GithubPullChecks, RpcError> {
    github::pull_checks(&ctx.core, &params).await
}

pub(super) async fn pull_files(
    ctx: Ctx,
    params: GithubItemParams,
) -> Result<Vec<FileDiff>, RpcError> {
    github::pull_files(&ctx.core, &params).await
}

pub(super) async fn summary(
    ctx: Ctx,
    params: GithubSummaryParams,
) -> Result<GithubSummary, RpcError> {
    github::summary(&ctx.core, &params.project_id, params.kind, params.number).await
}

pub(super) async fn create_issue(
    ctx: Ctx,
    params: GithubCreateIssueParams,
) -> Result<GithubLink, RpcError> {
    let project = github::project_of(&ctx.core, &params.project_id).await?;
    if project.github.is_none() {
        let new = NewIssue {
            title: params.title,
            body: params.body,
            labels: params.labels,
            assignees: params.assignees,
            author: local_issues::OWNER,
        };
        return local_issues::create(&ctx.core, &project.id, new).await;
    }
    github::create_issue(
        &ctx.core,
        &project,
        &params.title,
        &params.body,
        &params.labels,
        &params.assignees,
    )
    .await
}

pub(super) async fn write_issue(
    ctx: Ctx,
    params: GithubWriteIssueParams,
) -> Result<WrittenIssue, RpcError> {
    issue_writer::write(&ctx.core, &ctx.conn, params).await
}

pub(super) async fn write_issue_stop(
    ctx: Ctx,
    params: GithubWriteIssueStopParams,
) -> Result<Empty, RpcError> {
    ctx.core.issue_runs.stop(&params.project_id, &params.run);
    Ok(Empty {})
}

pub(super) async fn comment(
    ctx: Ctx,
    params: GithubCommentParams,
) -> Result<GithubComment, RpcError> {
    github::comment(&ctx.core, &params).await
}

pub(super) async fn set_state(
    ctx: Ctx,
    params: GithubSetStateParams,
) -> Result<GithubSummary, RpcError> {
    github::set_state(&ctx.core, &params).await
}

pub(super) async fn change(ctx: Ctx, params: GithubChangeParams) -> Result<Empty, RpcError> {
    github::change(&ctx.core, params).await
}

pub(super) async fn pr_preview(
    ctx: Ctx,
    params: GithubPrPreviewParams,
) -> Result<PrPreview, RpcError> {
    github::pr_preview(&ctx.core, &params.session_id).await
}

pub(super) async fn create_pr(
    ctx: Ctx,
    params: GithubCreatePrParams,
) -> Result<GithubLink, RpcError> {
    github::create_pr(&ctx.core, &params).await
}

pub(super) async fn image(ctx: Ctx, params: GithubImageParams) -> Result<ImageInput, RpcError> {
    ctx.core.github_images.get(&params.url, params.full).await
}

pub(super) async fn web_image(ctx: Ctx, params: WebImageParams) -> Result<ImageInput, RpcError> {
    ctx.core.github_images.from_web(&params.url).await
}

pub(super) async fn change_issue(
    ctx: Ctx,
    params: GithubChangeIssueParams,
) -> Result<GithubChangedIssue, RpcError> {
    github::change_issue(&ctx.core, params).await
}
