use feresa_protocol::{
    RpcError, SkillApproveParams, SkillFileParams, SkillFileShown, SkillIdParams, SkillProposal,
    SkillProposeParams,
};

use crate::router::Ctx;
use crate::skills;

pub(super) async fn propose(
    ctx: Ctx,
    params: SkillProposeParams,
) -> Result<SkillProposal, RpcError> {
    skills::propose(&ctx.core, params).await
}

pub(super) async fn get(ctx: Ctx, params: SkillIdParams) -> Result<SkillProposal, RpcError> {
    skills::get(&ctx.core, &params.skill_id).await
}

pub(super) async fn file(ctx: Ctx, params: SkillFileParams) -> Result<SkillFileShown, RpcError> {
    skills::file(&ctx.core, &params.skill_id, &params.path).await
}

pub(super) async fn review_again(
    ctx: Ctx,
    params: SkillIdParams,
) -> Result<SkillProposal, RpcError> {
    skills::review_again(&ctx.core, &params.skill_id).await
}

pub(super) async fn approve(
    ctx: Ctx,
    params: SkillApproveParams,
) -> Result<SkillProposal, RpcError> {
    skills::approve(&ctx.core, params).await
}

pub(super) async fn reject(ctx: Ctx, params: SkillIdParams) -> Result<SkillProposal, RpcError> {
    skills::reject(&ctx.core, &params.skill_id).await
}
