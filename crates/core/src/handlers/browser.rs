use feresa_protocol::{
    Bookmark, BrowserForgetParams, BrowserHistoryParams, BrowserSetBookmarkParams,
    BrowserSuggestParams, BrowserVisitParams, DownloadRecord, Empty, PageSuggestion, PageVisit,
    RpcError,
};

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
