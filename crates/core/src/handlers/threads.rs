use feresa_protocol::{
    AgentKind, Empty, RpcError, Thread, ThreadCreate, ThreadCreateParams, ThreadGet, ThreadId,
    ThreadList, ThreadMarkRead, ThreadRead, ThreadRename,
};

use rusqlite::Connection;

use super::title;
use crate::Core;
use crate::prefs;
use crate::router::{Router, no_such_chat, not_found, refuse};
use crate::store::threads::{self as store, ThreadChange};
use crate::store::{items, new_id, sessions};

pub(super) fn register(router: &mut Router) {
    router.on::<ThreadList, _, _>(async |ctx, params| {
        ctx.core
            .db(move |db| store::list(db, &params.session_id))
            .await
    });
    router.on::<ThreadGet, _, _>(async |ctx, params| ctx.core.chat(&params.thread_id).await);
    router.on::<ThreadCreate, _, _>(async |ctx, params| make(&ctx.core, params).await);
    router.on::<ThreadRename, _, _>(async |ctx, params| {
        let title = title(&params.title)?;
        ctx.core
            .change(move |db, out| {
                let change = store::rename(db, &params.thread_id, &title)?;
                Ok(change.map(|change| change.announce(out)))
            })
            .await?
            .ok_or_else(no_such_chat)
    });
    router.on::<ThreadMarkRead, _, _>(async |ctx, params| {
        let id = params.thread_id;
        read(&ctx.core, id, |db, id| store::set_unread(db, id, false)).await
    });
    router.on::<ThreadRead, _, _>(async |ctx, params| {
        let id = params.thread_id;
        read(&ctx.core, id, move |db, id| {
            store::add_read(db, id, params.read)
        })
        .await
    });
}

/// Announces what `read` changed. A chat it changes nothing of has been read already.
async fn read(
    core: &Core,
    id: ThreadId,
    read: impl FnOnce(&mut Connection, &ThreadId) -> anyhow::Result<Option<ThreadChange>>
    + Send
    + 'static,
) -> Result<Empty, RpcError> {
    let found = core.change(move |db, out| {
        if let Some(change) = read(db, &id)? {
            change.announce(out);
            return Ok(true);
        }
        Ok(store::get(db, &id)?.is_some())
    });
    found.await?.then_some(Empty {}).ok_or_else(no_such_chat)
}

pub(crate) async fn make(core: &Core, params: ThreadCreateParams) -> Result<Thread, RpcError> {
    make_as(core, ThreadId(new_id()), params).await
}

/// `make` under an id made elsewhere.
pub(crate) async fn make_as(
    core: &Core,
    id: ThreadId,
    params: ThreadCreateParams,
) -> Result<Thread, RpcError> {
    let work = core.session_work.clone();
    core.change(move |db, out| {
        let session = sessions::get(db, &params.session_id)?;
        if let Some(refused) = session.and_then(|session| work.refuses(&session)) {
            return Err(refuse(refused));
        }
        let change = store::create_as(db, id, &params.session_id, params.agent)?;
        let change = change.ok_or_else(|| refuse(not_found("That session does not exist.")))?;
        if params.agent == AgentKind::Claude {
            let meta = serde_json::to_string(&prefs::seed_meta(db)?)?;
            items::save(db, &change.thread.id, 0, &meta, &[], &[], None)?;
        }
        Ok(change.announce(out))
    })
    .await
}
