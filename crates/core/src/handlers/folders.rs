use std::path::Path;

use feresa_protocol::{
    Empty, FolderAsk, FolderChecks, FolderChecksGet, FolderDelete, FolderSizes, MadeSize, RpcError,
};
use futures_util::future::join_all;

use super::sessions::{agreed_to, remember};
use crate::made::{self, asked};
use crate::router::{Router, bad_request, internal};

/// The most folders on one card.
const FOLDERS: usize = 50;

pub(super) fn register(router: &mut Router) {
    router.on::<FolderAsk, _, _>(async |ctx, params| {
        ensure_some(&params.folders)?;
        let id = ctx.core.chat(&params.thread_id).await?.session_id;
        let (session, _working) = ctx.core.work_in(&id).await?;
        asked::ask(&ctx.core, &session, params.folders)
            .await
            .map_err(internal)
    });
    router.on::<FolderChecksGet, _, _>(async |ctx, params| {
        ensure_some(&params.folders)?;
        let id = ctx.core.chat(&params.thread_id).await?.session_id;
        let session = ctx.core.session(&id).await?;
        let (folders, losses) = asked::check(&ctx.core, &session, params.folders)
            .await
            .map_err(internal)?;
        Ok(FolderChecks {
            id: remember(&ctx.core, losses),
            folders,
        })
    });
    router.on::<FolderSizes, _, _>(async |ctx, params| {
        ensure_some(&params.folders)?;
        let core = &ctx.core;
        let sizes = params.folders.into_iter().map(|path| async move {
            let bytes = made::size(Path::new(&path), core.config.size_timeout).await;
            MadeSize { path, bytes }
        });
        Ok(join_all(sizes).await)
    });
    router.on::<FolderDelete, _, _>(async |ctx, params| {
        let agreed = agreed_to(&ctx.core, params.agreed)?;
        let id = ctx.core.chat(&params.thread_id).await?.session_id;
        let (session, _working) = ctx.core.work_in(&id).await?;
        asked::delete(&ctx.core, &session, Path::new(&params.folder), &agreed).await?;
        Ok(Empty {})
    });
}

fn ensure_some(folders: &[String]) -> Result<(), RpcError> {
    if folders.is_empty() || folders.len() > FOLDERS {
        return Err(bad_request(format!("Name 1 to {FOLDERS} folders.")));
    }
    Ok(())
}
