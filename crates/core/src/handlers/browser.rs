use std::future::ready;

use feresa_protocol::{
    AppUse, BrowserAddDownload, BrowserAnswer, BrowserAnswerParams, BrowserBookmarks,
    BrowserDownloads, BrowserForget, BrowserHistory, BrowserLooked, BrowserPicture, BrowserServe,
    BrowserSetBookmark, BrowserSuggest, BrowserUse, BrowserVisit, Empty, MacClosedTell, ScreenUse,
    SimulatorUse,
};

use crate::browser_use::{self, Looked};
use crate::router::Router;
use crate::store::browser as store;

pub(super) fn register(router: &mut Router) {
    router.on::<BrowserVisit, _, _>(async |ctx, params| {
        let keep = if params.retitles {
            store::retitle
        } else {
            store::visit
        };
        ctx.core
            .db(move |db| keep(db, &params.url, &params.title))
            .await?;
        Ok(Empty {})
    });
    router.on::<BrowserHistory, _, _>(async |ctx, params| {
        ctx.core
            .db(move |db| {
                let query = params.query.as_deref().unwrap_or_default();
                store::history(db, query, params.before_ms, params.limit)
            })
            .await
    });
    router.on::<BrowserSuggest, _, _>(async |ctx, params| {
        ctx.core
            .db(move |db| store::suggest(db, &params.query, params.limit))
            .await
    });
    router.on::<BrowserForget, _, _>(async |ctx, params| {
        ctx.core
            .db(move |db| store::forget(db, params.url.as_deref()))
            .await?;
        Ok(Empty {})
    });
    router
        .on::<BrowserBookmarks, _, _>(async |ctx, _| ctx.core.db(|db| store::bookmarks(db)).await);
    router.on::<BrowserSetBookmark, _, _>(async |ctx, params| {
        ctx.core
            .db(move |db| {
                if params.on {
                    store::add_bookmark(db, &params.url, &params.title)?;
                } else {
                    store::remove_bookmark(db, &params.url)?;
                }
                store::bookmarks(db)
            })
            .await
    });
    router
        .on::<BrowserDownloads, _, _>(async |ctx, _| ctx.core.db(|db| store::downloads(db)).await);
    router.on::<BrowserAddDownload, _, _>(async |ctx, download| {
        ctx.core
            .db(move |db| store::add_download(db, &download))
            .await?;
        Ok(Empty {})
    });
    router.on::<BrowserServe, _, _>(async |ctx, _| {
        ctx.core.browser.serve(ctx.conn);
        Ok(Empty {})
    });
    router.on::<BrowserUse, _, _>(async |ctx, params| browser_use::run(&ctx.core, params).await);
    router.on::<BrowserAnswer, _, _>(async |ctx, params| {
        let BrowserAnswerParams { id, answer } = params;
        ctx.core.browser.answer(ctx.conn.id(), id, answer);
        Ok(Empty {})
    });
    // Both are taken in the order they came, which holds only for what is done before the future.
    router.on::<BrowserLooked, _, _>(|ctx, looked| {
        let (browser, conn, id) = (&ctx.core.browser, ctx.conn.id(), looked.id);
        browser.looked(conn, id, Looked::Pages(looked));
        ready(Ok(Empty {}))
    });
    router.on::<BrowserPicture, _, _>(|ctx, picture| {
        let (browser, conn, id) = (&ctx.core.browser, ctx.conn.id(), picture.id);
        browser.looked(conn, id, Looked::Picture(picture));
        ready(Ok(Empty {}))
    });
    router.on::<SimulatorUse, _, _>(async |ctx, params| {
        browser_use::run_simulator(&ctx.core, params).await
    });
    router.on::<ScreenUse, _, _>(async |ctx, params| {
        browser_use::run_screen(&ctx.core, params).await
    });
    router.on::<AppUse, _, _>(async |ctx, params| browser_use::run_app(&ctx.core, params).await);
    router.on::<MacClosedTell, _, _>(async |ctx, closed| {
        tracing::info!(thread = %closed.thread_id.0, what = ?closed.what, "closed on the Mac");
        ctx.core.browser.closed(closed);
        Ok(Empty {})
    });
}
