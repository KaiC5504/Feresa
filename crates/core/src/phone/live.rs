//! The one thing a phone looks at live, a terminal or a web page, told for as long as it looks.

use std::sync::Arc;

use feresa_phone_protocol::{Event, Look};
use feresa_protocol::{RpcError, SessionId, ThreadId};
use tokio::sync::{mpsc, watch};
use tokio::task::AbortHandle;

use super::{terminals, web};
use crate::Core;
use crate::router::{internal, not_found};
use crate::store::threads;

/// Ends when dropped, and what follows the thing with it.
pub(super) struct Looking {
    events: mpsc::Receiver<Event>,
    seen: watch::Sender<u64>,
    following: AbortHandle,
}

impl Looking {
    pub(super) fn begin(core: &Arc<Core>, session_id: SessionId, look: Look) -> Looking {
        // Each event waits until the one before is on its way, so what changes meanwhile is told as one.
        let (tell, events) = mpsc::channel(1);
        let (seen, pictures) = watch::channel(0);
        let core = core.clone();
        let following = tokio::spawn(async move {
            match look {
                Look::Terminal {
                    thread_id,
                    terminal_id,
                } => terminals::follow(core, session_id, thread_id, terminal_id, tell).await,
                Look::Page { .. } => web::follow(core, session_id, look, tell, pictures).await,
            }
        });
        Looking {
            events,
            seen,
            following: following.abort_handle(),
        }
    }

    /// Waits for good once there is nothing more to tell.
    pub(super) async fn next(&mut self) -> Event {
        match self.events.recv().await {
            Some(event) => event,
            None => std::future::pending().await,
        }
    }

    /// The phone has the picture with this number.
    pub(super) fn seen(&self, number: u64) {
        self.seen.send_replace(number);
    }
}

impl Drop for Looking {
    fn drop(&mut self) {
        self.following.abort();
    }
}

/// The session a chat is of.
pub(super) async fn session_of(
    core: &Arc<Core>,
    thread_id: ThreadId,
) -> Result<SessionId, RpcError> {
    let thread = core
        .store
        .call(move |db| threads::get(db, &thread_id))
        .await;
    let thread = thread.map_err(internal)?;
    let thread = thread.ok_or_else(|| not_found("That chat is gone."))?;
    Ok(thread.session_id)
}
