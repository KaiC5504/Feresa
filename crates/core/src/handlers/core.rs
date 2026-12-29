use std::future::ready;

use feresa_protocol::{
    CoreAtWork, CoreHandover, CoreShutdown, CoreTakenBack, Empty, LoadWatch, TakenBack,
};

use crate::next::Process;
use crate::router::{Router, bad_request, conflict, internal};
use crate::updates;

pub(super) fn register(router: &mut Router) {
    // Replies first: the stop waits for running requests, so this answer goes out before the
    // connections close.
    router.on::<CoreShutdown, _, _>(async |ctx, _| {
        // A stored permit, so the stop happens even if nothing is waiting for it yet.
        ctx.core.shutdown.notify_one();
        Ok(Empty {})
    });
    // Refuses every request after it before it answers, so nothing reaches a chat once the chats
    // begin to save.
    router.on::<CoreHandover, _, _>(async |ctx, params| {
        let Some(pid) = params.next else {
            ctx.core.begin_handover();
            return Ok(Empty {});
        };
        let next = Process::of_core(pid)
            .map_err(|err| bad_request(format!("No core waits for its turn as {pid}: {err}.")))?;
        match ctx.core.hand_over_to(next).await {
            true => Ok(Empty {}),
            false => Err(conflict("Something is being asked of Feresa right now.")),
        }
    });
    router.on::<CoreTakenBack, _, _>(async |ctx, _| {
        Ok(TakenBack {
            all: ctx.core.all_taken_back().await,
        })
    });
    router
        .on::<CoreAtWork, _, _>(async |ctx, _| updates::at_work(&ctx.core).await.map_err(internal));
    // Not async, so an off and an on that follow each other are taken in that order.
    router.on::<LoadWatch, _, _>(|ctx, params| ready(Ok(ctx.core.load.watch(ctx.conn, params.on))));
}
