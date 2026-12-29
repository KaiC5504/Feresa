use feresa_protocol::{
    LocalIssueChange, LocalIssueComment, LocalIssueFollow, LocalIssueGet, LocalIssuePost,
    LocalIssueSetState, LocalIssueSummary, LocalIssueUpdate, LocalIssuesCounts, LocalIssuesList,
    LocalIssuesMeta, LocalIssuesRead,
};

use crate::local_issues;
use crate::router::Router;

pub(super) fn register(router: &mut Router) {
    router.on::<LocalIssuesCounts, _, _>(async |ctx, params| {
        local_issues::look_for_remote(&ctx.core, &params.project_id).await?;
        local_issues::counts(&ctx.core, &params.project_id).await
    });
    router.on::<LocalIssuesMeta, _, _>(async |ctx, params| {
        local_issues::meta(&ctx.core, &params.project_id).await
    });
    router.on::<LocalIssuesList, _, _>(async |ctx, params| {
        local_issues::list(&ctx.core, &params).await
    });
    router.on::<LocalIssueGet, _, _>(async |ctx, params| {
        local_issues::issue(&ctx.core, &params).await
    });
    router.on::<LocalIssueSummary, _, _>(async |ctx, params| {
        local_issues::summary(&ctx.core, &params.project_id, params.kind, params.number).await
    });
    router.on::<LocalIssueFollow, _, _>(async |ctx, params| {
        local_issues::follow(&ctx.core, params).await
    });
    router.on::<LocalIssueComment, _, _>(async |ctx, params| {
        local_issues::comment(&ctx.core, params).await
    });
    router.on::<LocalIssueSetState, _, _>(async |ctx, params| {
        local_issues::set_state(&ctx.core, &params).await
    });
    router.on::<LocalIssueChange, _, _>(async |ctx, params| {
        local_issues::change_item(&ctx.core, params).await
    });
    router.on::<LocalIssuePost, _, _>(async |ctx, params| {
        local_issues::post(&ctx.core, &params).await
    });
    router.on::<LocalIssuesRead, _, _>(async |ctx, params| {
        local_issues::read(&ctx.core, params).await
    });
    router.on::<LocalIssueUpdate, _, _>(async |ctx, params| {
        local_issues::update(&ctx.core, params).await
    });
}
