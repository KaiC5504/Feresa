use feresa_protocol::{
    DraftCreateParams, DraftIdParams, DraftUpdateParams, GithubProjectParams, IssueDraft, RpcError,
};

use super::title;
use crate::local_issues::{self, NewIssue};
use crate::router::{Ctx, bad_request};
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
    drafts::type_and_priority(&params.labels).map_err(bad_request)?;
    let params = DraftCreateParams {
        title: title(&params.title)?,
        ..params
    };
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
    let core = ctx.core.clone();
    drafts::post(&ctx.core, params.draft_id, |project, draft| async move {
        if project.github.is_none() {
            let new = NewIssue {
                title: &draft.title,
                body: &draft.body,
                labels: &draft.labels,
                assignees: &draft.assignees,
                author: local_issues::CLAUDE,
            };
            return local_issues::create(&core, &project.id, new).await;
        }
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
