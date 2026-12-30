//! A session's terminals for a phone: its commands and what they said, or its plain screen.

mod news;

use std::sync::Arc;
use std::time::Duration;

use feresa_phone_protocol::{Event, Reply, Request, TerminalPage, TerminalTab};
use feresa_protocol::{RpcError, SessionId, TerminalId, TerminalStatus, ThreadId};
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use tokio::sync::mpsc;
use tokio::time::Instant;

use super::answers::refused;
use super::live::session_of;
use crate::Core;
use crate::events::Conn;
use crate::router::{bad_request, internal, not_found};
use crate::terminals::Following;

/// What changes meanwhile is told together.
const GATHER: Duration = Duration::from_millis(100);
/// Reading takes at most one part in this many of the time, however much comes.
const REST: u32 = 3;
const MOST_TYPED: usize = 64 << 10;

/// Tells of the session's terminals and of one of them until it is dropped.
pub(super) async fn follow(
    core: Arc<Core>,
    session_id: SessionId,
    thread_id: String,
    terminal_id: Option<String>,
    tell: mpsc::Sender<Event>,
) {
    let mut changes = core.terminals.changes();
    let mut wanted = terminal_id.map(TerminalId);
    let mut tabs = None;
    let mut shown: Option<(Following, Option<TerminalPage>)> = None;
    loop {
        changes.borrow_and_update();
        let now = tabs_of(&core, &session_id);
        let ids: Vec<TerminalId> = now.iter().map(|tab| TerminalId(tab.id.clone())).collect();
        if tabs.as_ref() != Some(&now) {
            tabs = Some(now.clone());
            let event = Event::Terminals {
                thread_id: thread_id.clone(),
                terminals: now,
            };
            if tell.send(event).await.is_err() {
                return;
            }
        }
        if shown.as_ref().is_some_and(|(it, _)| !ids.contains(it.id())) {
            shown = None;
        }
        if shown.is_none() {
            let wanted = wanted.take().filter(|id| ids.contains(id));
            if let Some(id) = wanted.or_else(|| core.terminals.used_last(&ids)) {
                // It fails for one that is closed meanwhile, which `changes` tells of.
                let following = core.terminals.follow(&core, &id).await;
                shown = following.ok().map(|following| (following, None));
            }
        }
        let started = Instant::now();
        let mut rest = GATHER;
        if let Some((following, told)) = &mut shown {
            if let Ok(page) = following.page().await {
                for event in news::since(told, page, &thread_id) {
                    if tell.send(event).await.is_err() {
                        return;
                    }
                }
            }
            rest = rest.max(following.took * REST);
        }
        tokio::time::sleep_until(started + rest).await;
        let more = async {
            match &mut shown {
                Some((following, _)) => following.changed().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            // Fails only when the sender is gone, and `core` holds it.
            _ = changes.changed() => {}
            () = more => {}
        }
    }
}

fn tabs_of(core: &Core, session_id: &SessionId) -> Vec<TerminalTab> {
    let list = core.terminals.list(session_id).into_iter();
    list.map(|terminal| TerminalTab {
        ended: terminal.status == TerminalStatus::Exited && core.terminals.has_ended(&terminal.id),
        id: terminal.id.0,
        title: terminal.title,
        host: terminal.host,
    })
    .collect()
}

/// Does what the phone asks of a terminal. What it types is in line when this returns; a request
/// that is not about terminals comes back.
pub(super) fn ask(
    core: &Arc<Core>,
    _: &Conn,
    request: Request,
) -> Result<BoxFuture<'static, Reply>, Request> {
    let core = core.clone();
    let done = match request {
        Request::StartTerminal {
            thread_id,
            cols,
            rows,
        } => start(core, thread_id, cols, rows).boxed(),
        Request::TerminalInput {
            thread_id,
            terminal_id,
            data,
        } => type_in(core, thread_id, TerminalId(terminal_id), data),
        Request::EndTerminal {
            thread_id,
            terminal_id,
        } => end(core, thread_id, TerminalId(terminal_id)).boxed(),
        other => return Err(other),
    };
    Ok(async move { done.await.unwrap_or_else(refused) }.boxed())
}

async fn start(
    core: Arc<Core>,
    thread_id: String,
    cols: u16,
    rows: u16,
) -> Result<Reply, RpcError> {
    let session_id = session_of(&core, ThreadId(thread_id)).await?;
    let (session, _working) = core.work_in(&session_id).await?;
    let size = (cols.clamp(20, 400), rows.clamp(5, 200));
    let terminals = &core.terminals;
    let terminal = terminals.create(&core, &session, None, None, size).await?;
    Ok(Reply::Terminal {
        terminal_id: terminal.id.0,
    })
}

async fn end(core: Arc<Core>, thread_id: String, id: TerminalId) -> Result<Reply, RpcError> {
    let session_id = own(&core, thread_id, &id).await?;
    let (_, _working) = core.work_in(&session_id).await?;
    core.terminals.close(&core, &id).await?;
    Ok(Reply::Done {})
}

/// The chat's session, when the terminal is one of its own.
async fn own(core: &Arc<Core>, thread_id: String, id: &TerminalId) -> Result<SessionId, RpcError> {
    let session_id = session_of(core, ThreadId(thread_id)).await?;
    if core.terminals.session_of(id)? != session_id {
        return Err(not_found("That terminal does not exist."));
    }
    Ok(session_id)
}

fn type_in(
    core: Arc<Core>,
    thread_id: String,
    id: TerminalId,
    data: String,
) -> BoxFuture<'static, Result<Reply, RpcError>> {
    let (before, typed) = core.terminals.typing_turn();
    let work = tokio::spawn(async move {
        if let Some(before) = before {
            let _ = before.await;
        }
        if data.len() > MOST_TYPED {
            return Err(bad_request("That is too much to type at once."));
        }
        let session_id = own(&core, thread_id, &id).await?;
        core.session_here(&session_id).await?;
        let started = core.terminals.input(&core, &id, &data);
        drop(typed);
        started.await?;
        Ok(Reply::Done {})
    });
    async move { work.await.map_err(|err| internal(err.into()))? }.boxed()
}
