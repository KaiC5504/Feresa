use feresa_protocol::{
    DraftCreateParams, DraftIdParams, DraftUpdateParams, GithubProjectParams, IssueDraft, RpcError,
};

use super::title;
use crate::issue_rules::{has_category, type_and_priority};
use crate::router::{Ctx, bad_request, conflict};
use crate::{drafts, github};

pub(super) async fn list(
    ctx: Ctx,
    params: GithubProjectParams,
) -> Result<Vec<IssueDraft>, RpcError> {
    drafts::list(&ctx.core, params.project_id).await
}

pub(super) async fn get(ctx: Ctx, params: DraftIdParams) -> Result<IssueDraft, RpcError> {
    drafts::get(&ctx.core, params.draft_id).await
}

pub(super) async fn create(ctx: Ctx, params: DraftCreateParams) -> Result<IssueDraft, RpcError> {
    let params = DraftCreateParams {
        title: title(&params.title)?,
        ..params
    };
    has_category(&params.title).map_err(bad_request)?;
    type_and_priority(&params.labels).map_err(bad_request)?;
    drafts::create(&ctx.core, params).await
}

pub(super) async fn update(ctx: Ctx, params: DraftUpdateParams) -> Result<IssueDraft, RpcError> {
    let params = DraftUpdateParams {
        title: params.title.as_deref().map(title).transpose()?,
        ..params
    };
    drafts::update(&ctx.core, params).await
}

pub(super) async fn discard(ctx: Ctx, params: DraftIdParams) -> Result<IssueDraft, RpcError> {
    drafts::discard(&ctx.core, params.draft_id).await
}

pub(super) async fn post(ctx: Ctx, params: DraftIdParams) -> Result<IssueDraft, RpcError> {
    if let Some(posted) = drafts::post_here(&ctx.core, params.draft_id.clone()).await? {
        return Ok(posted);
    }
    let core = ctx.core.clone();
    drafts::post(&ctx.core, params.draft_id, |project, draft| async move {
        github::create_issue(
            &core,
            &project,
            &draft.title,
            &draft.body,
            &draft.labels,
            &draft.assignees,
        )
        .await
    })
    .await
}

/// An issue in somebody else's repository cannot be taken back, so those wait for the owner's Post.
pub(super) async fn post_found(ctx: Ctx, params: DraftIdParams) -> Result<IssueDraft, RpcError> {
    let project = drafts::project_of(&ctx.core, params.draft_id.clone()).await?;
    if let Some(repo) = &project.github
        && !github::can_write(&ctx.core, repo).await?
    {
        return Err(conflict(format!(
            "{}/{} is not the owner's repository, so only they post there.",
            repo.owner, repo.repo
        )));
    }
    post(ctx, params).await
}
