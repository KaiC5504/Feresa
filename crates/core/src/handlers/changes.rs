use feresa_protocol::{ChangesDiff, ChangesDiscard, ChangesList, Empty};

use crate::changes;
use crate::router::Router;

pub(super) fn register(router: &mut Router) {
    router.on::<ChangesList, _, _>(async |ctx, params| {
        changes::list(&ctx.core.session(&params.session_id).await?).await
    });
    router.on::<ChangesDiff, _, _>(async |ctx, params| {
        changes::diff(&ctx.core.session(&params.session_id).await?, &params.path).await
    });
    router.on::<ChangesDiscard, _, _>(async |ctx, params| {
        let (session, _working) = ctx.core.work_in(&params.session_id).await?;
        changes::discard(&session, &params.path).await?;
        Ok(Empty {})
    });
}
