use feresa_protocol::{
    AppUseParams, Bookmark, BrowserAnswerParams, BrowserForgetParams, BrowserHistoryParams,
    BrowserSetBookmarkParams, BrowserSuggestParams, BrowserUseParams, BrowserVisitParams,
    DownloadRecord, Empty, MacClosed, PageAnswer, PageSuggestion, PageVisit, RpcError,
    ScreenUseParams, SimulatorUseParams,
};

use crate::browser_use;
use crate::router::{Ctx, internal};
use crate::store::browser as store;

pub(super) async fn visit(ctx: Ctx, params: BrowserVisitParams) -> Result<Empty, RpcError> {
    ctx.core
        .store
        .call(move |db| {
            if params.retitles {
                store::retitle(db, &params.url, &params.title)
            } else {
                store::visit(db, &params.url, &params.title)
            }
        })
        .await
        .map_err(internal)?;
    Ok(Empty {})
}

pub(super) async fn history(
    ctx: Ctx,
    params: BrowserHistoryParams,
) -> Result<Vec<PageVisit>, RpcError> {
    ctx.core
        .store
        .call(move |db| {
            let query = params.query.as_deref().unwrap_or_default();
            store::history(db, query, params.before_ms, params.limit)
        })
        .await
        .map_err(internal)
}

pub(super) async fn suggest(
    ctx: Ctx,
    params: BrowserSuggestParams,
) -> Result<Vec<PageSuggestion>, RpcError> {
    ctx.core
        .store
        .call(move |db| store::suggest(db, &params.query, params.limit))
        .await
        .map_err(internal)
}

pub(super) async fn forget(ctx: Ctx, params: BrowserForgetParams) -> Result<Empty, RpcError> {
    ctx.core
        .store
        .call(move |db| store::forget(db, params.url.as_deref()))
        .await
        .map_err(internal)?;
    Ok(Empty {})
}

pub(super) async fn bookmarks(ctx: Ctx, _: Empty) -> Result<Vec<Bookmark>, RpcError> {
    ctx.core
        .store
        .call(|db| store::bookmarks(db))
        .await
        .map_err(internal)
}

pub(super) async fn set_bookmark(
    ctx: Ctx,
    params: BrowserSetBookmarkParams,
) -> Result<Vec<Bookmark>, RpcError> {
    ctx.core
        .store
        .call(move |db| {
            if params.on {
                store::add_bookmark(db, &params.url, &params.title)?;
            } else {
                store::remove_bookmark(db, &params.url)?;
            }
            store::bookmarks(db)
        })
        .await
        .map_err(internal)
}

pub(super) async fn downloads(ctx: Ctx, _: Empty) -> Result<Vec<DownloadRecord>, RpcError> {
    ctx.core
        .store
        .call(|db| store::downloads(db))
        .await
        .map_err(internal)
}

pub(super) async fn add_download(ctx: Ctx, download: DownloadRecord) -> Result<Empty, RpcError> {
    ctx.core
        .store
        .call(move |db| store::add_download(db, &download))
        .await
        .map_err(internal)?;
    Ok(Empty {})
}

pub(super) async fn serve(ctx: Ctx, _: Empty) -> Result<Empty, RpcError> {
    ctx.core.browser.serve(ctx.conn);
    Ok(Empty {})
}

pub(super) async fn run(ctx: Ctx, params: BrowserUseParams) -> Result<PageAnswer, RpcError> {
    browser_use::run(&ctx.core, params).await
}

pub(super) async fn run_simulator(
    ctx: Ctx,
    params: SimulatorUseParams,
) -> Result<PageAnswer, RpcError> {
    browser_use::run_simulator(&ctx.core, params).await
}

pub(super) async fn run_screen(ctx: Ctx, params: ScreenUseParams) -> Result<PageAnswer, RpcError> {
    browser_use::run_screen(&ctx.core, params).await
}

pub(super) async fn run_app(ctx: Ctx, params: AppUseParams) -> Result<PageAnswer, RpcError> {
    browser_use::run_app(&ctx.core, params).await
}

pub(super) async fn mac_closed(ctx: Ctx, closed: MacClosed) -> Result<Empty, RpcError> {
    tracing::info!(thread = %closed.thread_id.0, what = ?closed.what, "closed on the Mac");
    ctx.core.browser.closed(closed);
    Ok(Empty {})
}

pub(super) async fn answer(ctx: Ctx, params: BrowserAnswerParams) -> Result<Empty, RpcError> {
    let BrowserAnswerParams { id, answer } = params;
    ctx.core.browser.answer(ctx.conn.id(), id, answer);
    Ok(Empty {})
}
