//! Input, resize and detach take effect before their handler returns, while requests are still
//! dispatched in arrival order, so keys reach the shell in the order they were typed.

use std::future::ready;
use std::path::PathBuf;

use feresa_protocol::{
    AttachTerminal, Empty, TerminalClose, TerminalCreate, TerminalDetach, TerminalInput,
    TerminalList, TerminalResize,
};

use crate::router::{Router, blocking};
use crate::session_files;
use crate::terminals::START_SIZE;

pub(super) fn register(router: &mut Router) {
    router.on::<TerminalList, _, _>(async |ctx, params| {
        Ok(ctx.core.terminals.list(&params.session_id))
    });
    router.on::<TerminalCreate, _, _>(async |ctx, params| {
        let (session, _working) = ctx.core.work_in(&params.session_id).await?;
        let run = match params.run {
            Some(path) => {
                let root = PathBuf::from(session.folder());
                Some(blocking(move || session_files::program(&root, &path)).await??)
            }
            None => None,
        };
        ctx.core
            .terminals
            .create(&ctx.core, &session, params.host, run, START_SIZE)
            .await
    });
    router.on::<AttachTerminal, _, _>(async |ctx, params| {
        ctx.core
            .terminals
            .attach(&ctx.core, &params.terminal_id, ctx.conn)
            .await
    });
    router.on::<TerminalDetach, _, _>(|ctx, params| {
        ctx.core
            .terminals
            .detach(&params.terminal_id, ctx.conn.id());
        ready(Ok(Empty {}))
    });
    router.on::<TerminalInput, _, _>(|ctx, params| {
        let started = ctx
            .core
            .terminals
            .input(&ctx.core, &params.terminal_id, &params.data);
        async move { started.await.map(|()| Empty {}) }
    });
    router.on::<TerminalResize, _, _>(|ctx, params| {
        let resized = ctx
            .core
            .terminals
            .resize(&params.terminal_id, params.cols, params.rows);
        ready(resized.map(|()| Empty {}))
    });
    router.on::<TerminalClose, _, _>(async |ctx, params| {
        let session = ctx.core.terminals.session_of(&params.terminal_id)?;
        let (_, _working) = ctx.core.work_in(&session).await?;
        ctx.core
            .terminals
            .close(&ctx.core, &params.terminal_id)
            .await
            .map(|()| Empty {})
    });
}
