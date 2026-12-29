use feresa_protocol::{
    Empty, GithubChangeIssue, GithubChangeItem, GithubCommentAdd, GithubCountsGet,
    GithubCreateIssue, GithubCreatePr, GithubImage, GithubIssueGet, GithubList, GithubMetaGet,
    GithubPrPreview, GithubPullChecksGet, GithubPullFiles, GithubPullGet, GithubRead,
    GithubSetState, GithubStatusGet, GithubSummaryGet, GithubWriteIssue, GithubWriteIssueStop,
    OutsideAllow, OutsideAsk, WebImage,
};

use crate::local_issues::{self, NewIssue};
use crate::router::Router;
use crate::{github, issue_writer, outside};

pub(super) fn register(router: &mut Router) {
    router.on::<GithubStatusGet, _, _>(async |ctx, _| github::status(&ctx.core).await);
    router.on::<GithubCountsGet, _, _>(async |ctx, params| {
        github::counts(&ctx.core, &params.project_id).await
    });
    router.on::<GithubMetaGet, _, _>(async |ctx, params| {
        github::meta(&ctx.core, &params.project_id).await
    });
    router.on::<GithubList, _, _>(async |ctx, params| github::list(&ctx.core, &params).await);
    router.on::<GithubIssueGet, _, _>(async |ctx, params| github::issue(&ctx.core, &params).await);
    router.on::<GithubPullGet, _, _>(async |ctx, params| github::pull(&ctx.core, &params).await);
    router.on::<GithubPullChecksGet, _, _>(async |ctx, params| {
        github::pull_checks(&ctx.core, &params).await
    });
    router.on::<GithubPullFiles, _, _>(async |ctx, params| {
        github::pull_files(&ctx.core, &params).await
    });
    router.on::<GithubSummaryGet, _, _>(async |ctx, params| {
        github::summary(&ctx.core, &params.project_id, params.kind, params.number).await
    });
    router.on::<GithubCreateIssue, _, _>(async |ctx, params| {
        let project = ctx.core.project(&params.project_id).await?;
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
    });
    router.on::<GithubWriteIssue, _, _>(async |ctx, params| {
        issue_writer::write(&ctx.core, &ctx.conn, params).await
    });
    router.on::<GithubWriteIssueStop, _, _>(async |ctx, params| {
        ctx.core.issue_runs.stop(&params.project_id, &params.run);
        Ok(Empty {})
    });
    router.on::<GithubCommentAdd, _, _>(async |ctx, params| {
        github::comment(&ctx.core, &params).await
    });
    router.on::<OutsideAllow, _, _>(async |ctx, params| outside::allow(&ctx.core, params).await);
    router.on::<OutsideAsk, _, _>(async |ctx, params| outside::ask(&ctx.core, params).await);
    router.on::<GithubRead, _, _>(async |ctx, params| outside::read(&ctx.core, params).await);
    router.on::<GithubSetState, _, _>(async |ctx, params| {
        github::set_state(&ctx.core, &params).await
    });
    router
        .on::<GithubChangeItem, _, _>(async |ctx, params| github::change(&ctx.core, params).await);
    router.on::<GithubPrPreview, _, _>(async |ctx, params| {
        github::pr_preview(&ctx.core, &params.session_id).await
    });
    router.on::<GithubCreatePr, _, _>(async |ctx, params| {
        github::create_pr(&ctx.core, &params).await
    });
    router.on::<GithubImage, _, _>(async |ctx, params| {
        ctx.core.github_images.get(&params.url, params.full).await
    });
    router.on::<WebImage, _, _>(async |ctx, params| {
        ctx.core.github_images.from_web(&params.url).await
    });
    router.on::<GithubChangeIssue, _, _>(async |ctx, params| {
        github::change_issue(&ctx.core, params).await
    });
}
