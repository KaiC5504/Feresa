//! Taking a chat back to one of the owner's messages, and going on from a reply in another chat,
//! as the window does.

use std::sync::Arc;

use feresa_phone_protocol as phone;
use feresa_phone_protocol::{Failure, Reply, Request};
use feresa_protocol::{
    ForkCheckGet, ForkParams, ItemBody, ItemId, RewindCheckGet, RewindFiles, RewindParams,
    RewindUndoParams, ThreadFork, ThreadId, ThreadPointParams, ThreadRewind, ThreadRewindUndo,
};
use futures_util::FutureExt;
use futures_util::future::{BoxFuture, ready};

use super::acts::{pass, replied};
use crate::Core;
use crate::events::Conn;
use crate::router::{bad_request, internal, not_found};
use crate::store::items;

/// More of them say nothing to the owner, and would not fit one frame.
const MOST_FILES: usize = 5_000;

/// As much as a phone can send again.
const MOST_TEXT: usize = 1 << 20;

/// On its way when this returns.
pub(super) fn ask(core: &Arc<Core>, conn: &Conn, request: Request) -> BoxFuture<'static, Reply> {
    match request {
        Request::RewindCheck { thread_id, item_id } => {
            let asked = point(thread_id, item_id);
            let ThreadPointParams { thread_id, item_id } = asked.clone();
            let check = core.phones.call::<RewindCheckGet>(core, conn, asked);
            let core = core.clone();
            replied(async move {
                let check = check.await?;
                let message = core
                    .store
                    .call(move |db| items::get(db, &thread_id, &item_id));
                let Some(ItemBody::UserMessage { text, .. }) =
                    message.await.map_err(internal)?.map(|item| item.body)
                else {
                    return Err(not_found("That message is not in the chat any more."));
                };
                let here = core.phones.sender(&core);
                if text.len() > MOST_TEXT {
                    return Err(bad_request(format!(
                        "The message is too long to go back into the box here. Rewind on {}.",
                        here.called()
                    )));
                }
                let (files, stay) = match check.files {
                    RewindFiles::Stay { reason } => (Vec::new(), Some(reason)),
                    RewindFiles::Ready { changes } if changes.len() > MOST_FILES => {
                        let why = format!(
                            "Too many files changed to show them here. Rewind on {} to take them back too.",
                            here.called()
                        );
                        (Vec::new(), Some(why))
                    }
                    RewindFiles::Ready { changes } => (changes, None),
                };
                let files = files.into_iter().map(|file| phone::RewindFile {
                    path: file.path,
                    removed: file.removed,
                    own: file.own,
                });
                Ok(Reply::RewindCheck(phone::RewindCheck {
                    messages: check.messages,
                    text,
                    files: files.collect(),
                    stay,
                }))
            })
        }
        Request::Rewind {
            thread_id,
            item_id,
            files,
            losing,
        } => {
            let params = RewindParams {
                thread_id: ThreadId(thread_id),
                item_id: ItemId(item_id),
                files,
                losing,
            };
            pass::<ThreadRewind>(core, conn, params)
        }
        Request::RewindUndo { thread_id } => {
            let thread_id = ThreadId(thread_id);
            pass::<ThreadRewindUndo>(core, conn, RewindUndoParams { thread_id })
        }
        Request::ForkCheck { thread_id, item_id } => {
            let asked = point(thread_id, item_id);
            let check = core.phones.call::<ForkCheckGet>(core, conn, asked);
            replied(async move {
                let files = check.await?.files;
                Ok(Reply::ForkCheck { files })
            })
        }
        Request::Fork {
            thread_id,
            item_id,
            new_session,
        } => {
            let params = ForkParams {
                thread_id: ThreadId(thread_id),
                item_id: ItemId(item_id),
                new_session,
            };
            let made = core.phones.call::<ThreadFork>(core, conn, params);
            replied(async move {
                let thread_id = made.await?.id.0;
                Ok(Reply::Forked { thread_id })
            })
        }
        _ => {
            let (code, message) = (Failure::Unsupported, "Update Feresa on your PC.".into());
            ready(Reply::Failed { code, message }).boxed()
        }
    }
}

fn point(thread_id: String, item_id: String) -> ThreadPointParams {
    ThreadPointParams {
        thread_id: ThreadId(thread_id),
        item_id: ItemId(item_id),
    }
}
