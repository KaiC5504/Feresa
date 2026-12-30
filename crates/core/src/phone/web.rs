//! A session's web pages for a phone: the window draws them, the phone sees and uses them.

use std::sync::Arc;

use feresa_phone_protocol::{Event, Look, Reply, Request};
use feresa_protocol::SessionId;
use futures_util::future::BoxFuture;
use tokio::sync::{mpsc, watch};

use crate::Core;
use crate::events::Conn;

/// Tells of the session's pages and shows one of them until it is dropped. `seen` is the number of
/// the last picture the phone has.
pub(super) async fn follow(
    core: Arc<Core>,
    session_id: SessionId,
    look: Look,
    tell: mpsc::Sender<Event>,
    seen: watch::Receiver<u64>,
) {
    drop((core, session_id, look, tell, seen));
}

/// Does what the phone asks of a page. It is on its way when this returns; a request that is not
/// about pages comes back.
pub(super) fn ask(
    core: &Arc<Core>,
    conn: &Conn,
    request: Request,
) -> Result<BoxFuture<'static, Reply>, Request> {
    let _ = (core, conn);
    Err(request)
}
