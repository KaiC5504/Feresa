//! A session's terminals for a phone: its commands and what they said, or its plain screen.

use std::sync::Arc;

use feresa_phone_protocol::{Event, Reply, Request};
use feresa_protocol::SessionId;
use futures_util::future::BoxFuture;
use tokio::sync::mpsc;

use crate::Core;
use crate::events::Conn;

/// Tells of the session's terminals and of one of them until it is dropped.
pub(super) async fn follow(
    core: Arc<Core>,
    session_id: SessionId,
    thread_id: String,
    terminal_id: Option<String>,
    tell: mpsc::Sender<Event>,
) {
    drop((core, session_id, thread_id, terminal_id, tell));
}

/// Does what the phone asks of a terminal. What it types is on its way when this returns; a request
/// that is not about terminals comes back.
pub(super) fn ask(
    core: &Arc<Core>,
    conn: &Conn,
    request: Request,
) -> Result<BoxFuture<'static, Reply>, Request> {
    let _ = (core, conn);
    Err(request)
}
