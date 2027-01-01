use feresa_protocol::{
    AfterMergeDecide, AfterMergeGet, AfterMergePropose, LandingAsk, LandingCancel, LandingList,
    LandingOutput, LandingStop,
};

use crate::landing::{self, after};
use crate::router::Router;

pub(super) fn register(router: &mut Router) {
    router.on::<LandingAsk, _, _>(async |ctx, params| landing::ask(&ctx.core, params).await);
    router.on::<LandingList, _, _>(async |ctx, _| landing::list(&ctx.core).await);
    router.on::<LandingCancel, _, _>(async |ctx, params| landing::cancel(&ctx.core, params).await);
    router.on::<LandingStop, _, _>(async |ctx, params| {
        after::stop(&ctx.core, params.session_id).await
    });
    router.on::<LandingOutput, _, _>(async |ctx, params| {
        Ok(after::output(&ctx.core, &params.session_id))
    });
    router
        .on::<AfterMergePropose, _, _>(async |ctx, params| after::propose(&ctx.core, params).await);
    router.on::<AfterMergeGet, _, _>(async |ctx, params| after::get(&ctx.core, params.id).await);
    router.on::<AfterMergeDecide, _, _>(async |ctx, params| after::decide(&ctx.core, params).await);
}
