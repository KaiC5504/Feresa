use feresa_protocol::{
    DraftCreate, DraftCreateParams, DraftDiscard, DraftGet, DraftIdParams, DraftList, DraftPost,
    DraftPostFound, DraftUpdate, DraftUpdateParams, IssueDraft, RpcError,
};

use super::title;
use crate::issue_rules::follows;
use crate::router::{Ctx, Router, bad_request, conflict};
use crate::{drafts, github};

pub(super) fn register(router: &mut Router) {
    router.on::<DraftList, _, _>(async |ctx, params| {
        drafts::list(&ctx.core, params.project_id).await
    });
    router.on::<DraftGet, _, _>(async |ctx, params| drafts::get(&ctx.core, params.draft_id).await);
    router.on::<DraftCreate, _, _>(async |ctx, params| {
        let params = DraftCreateParams {
            title: title(&params.title)?,
            ..params
        };
        follows(Some(&params.title), Some(&params.labels)).map_err(bad_request)?;
        drafts::create(&ctx.core, params).await
    });
    router.on::<DraftUpdate, _, _>(async |ctx, params| {
        let params = DraftUpdateParams {
            title: params.title.as_deref().map(title).transpose()?,
            ..params
        };
        drafts::update(&ctx.core, params).await
    });
    router.on::<DraftDiscard, _, _>(async |ctx, params| {
        drafts::discard(&ctx.core, params.draft_id).await
    });
    router.on::<DraftPost, _, _>(post);
    // An issue in somebody else's repository cannot be taken back, so those wait for the owner's
    // Post.
    router.on::<DraftPostFound, _, _>(async |ctx, params| {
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
    });
}

async fn post(ctx: Ctx, params: DraftIdParams) -> Result<IssueDraft, RpcError> {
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
