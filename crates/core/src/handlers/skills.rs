use feresa_protocol::{
    SkillApprove, SkillFileGet, SkillGet, SkillLockGet, SkillLockSet, SkillPropose, SkillReject,
    SkillReviewAgain,
};

use crate::router::Router;
use crate::skills;

pub(super) fn register(router: &mut Router) {
    router.on::<SkillPropose, _, _>(async |ctx, params| skills::propose(&ctx.core, params).await);
    router.on::<SkillGet, _, _>(async |ctx, params| skills::get(&ctx.core, &params.skill_id).await);
    router.on::<SkillFileGet, _, _>(async |ctx, params| {
        skills::file(&ctx.core, &params.skill_id, &params.path).await
    });
    router.on::<SkillReviewAgain, _, _>(async |ctx, params| {
        skills::review_again(&ctx.core, &params.skill_id).await
    });
    router.on::<SkillApprove, _, _>(async |ctx, params| skills::approve(&ctx.core, params).await);
    router.on::<SkillLockGet, _, _>(async |ctx, _| skills::lock_state(&ctx.core).await);
    router.on::<SkillLockSet, _, _>(async |ctx, params| skills::set_lock(&ctx.core, params).await);
    router.on::<SkillReject, _, _>(async |ctx, params| {
        skills::reject(&ctx.core, &params.skill_id).await
    });
}
