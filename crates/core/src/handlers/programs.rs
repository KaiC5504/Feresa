use feresa_protocol::{Empty, ProgramStop, ProgramsList, ProgramsWatch};

use crate::programs;
use crate::router::Router;
use crate::runs::By;

pub(super) fn register(router: &mut Router) {
    router.on::<ProgramsList, _, _>(async |ctx, params| {
        programs::of_session(&ctx.core, &params.thread_id).await
    });
    // The watching itself begins before this is awaited, so an off and an on that follow each
    // other are taken in that order.
    router.on::<ProgramsWatch, _, _>(|ctx, params| {
        ctx.core
            .programs
            .watch(&ctx.core, ctx.conn.clone(), params.thread_id);
        async move {
            ctx.core.programs.show().await;
            Ok(Empty {})
        }
    });
    router.on::<ProgramStop, _, _>(async |ctx, params| {
        programs::stop(&ctx.core, &params.thread_id, params.program, By::Claude).await
    });
}
