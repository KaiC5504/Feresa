use feresa_protocol::{
    WorkThroughClear, WorkThroughIssues, WorkThroughList, WorkThroughPick, WorkThroughStart,
    WorkThroughStartPicked, WorkThroughStop,
};

use crate::router::Router;
use crate::{github, work_through};

pub(super) fn register(router: &mut Router) {
    router.on::<WorkThroughIssues, _, _>(async |ctx, params| {
        github::candidates(&ctx.core, &params.project_id).await
    });
    router.on::<WorkThroughList, _, _>(async |ctx, _| work_through::list(&ctx.core).await);
    router.on::<WorkThroughStart, _, _>(async |ctx, params| {
        work_through::start(&ctx.core, params).await
    });
    router.on::<WorkThroughPick, _, _>(async |ctx, params| {
        work_through::pick(&ctx.core, params).await
    });
    router.on::<WorkThroughStartPicked, _, _>(async |ctx, params| {
        work_through::start_picked(&ctx.core, params).await
    });
    router.on::<WorkThroughStop, _, _>(async |ctx, params| {
        work_through::stop(&ctx.core, params.project_id).await
    });
    router.on::<WorkThroughClear, _, _>(async |ctx, params| {
        work_through::clear(&ctx.core, params.project_id).await
    });
}
