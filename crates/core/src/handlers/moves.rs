use feresa_protocol::{
    MoveList, SessionMove, SessionMoveCancel, SessionMoveCheck, SessionMoveCheckParams, SessionTake,
};

use crate::moves;
use crate::router::{Router, internal};

pub(super) fn register(router: &mut Router) {
    router.on::<SessionMoveCheck, _, _>(async |ctx, params| {
        let SessionMoveCheckParams {
            session_id,
            device_id,
            thread_id,
        } = params;
        moves::check(&ctx.core, &session_id, &device_id, thread_id.as_ref()).await
    });
    router.on::<SessionMove, _, _>(async |ctx, params| moves::start(&ctx.core, params).await);
    router.on::<SessionMoveCancel, _, _>(async |ctx, params| {
        moves::cancel(&ctx.core, &params.session_id).await
    });
    router.on::<SessionTake, _, _>(async |ctx, params| {
        moves::take(&ctx.core, &params.session_id).await
    });
    router.on::<MoveList, _, _>(async |ctx, _| moves::list(&ctx.core).await.map_err(internal));
}
