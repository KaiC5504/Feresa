//! Claude's use of the window's web pages: each task goes to the window that has the browser, and its
//! answer back to the chat's MCP server that waits for it.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use feresa_protocol::{BrowserAsked, BrowserUseParams, OnBrowserAsked, PageAnswer, RpcError};
use tokio::sync::oneshot;

use crate::Core;
use crate::events::{Conn, ConnId};
use crate::router::{internal, not_found, unavailable};
use crate::store::threads;

const NO_WINDOW: &str = "Feresa's window is closed, and its browser with it.";
const WINDOW_LEFT: &str =
    "Feresa's window closed before it answered. Read the page before going on.";
/// The window gives up on a page earlier than this.
const WINDOW_ANSWERS_WITHIN: Duration = Duration::from_secs(50);

#[derive(Default)]
pub(crate) struct BrowserUse {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    windows: Vec<Conn>,
    next_id: u64,
    waiting: HashMap<u64, (ConnId, oneshot::Sender<PageAnswer>)>,
}

impl BrowserUse {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn has_window(&self) -> bool {
        !self.state().windows.is_empty()
    }

    pub(crate) fn serve(&self, window: Conn) {
        let mut state = self.state();
        state.windows.retain(|known| known.id() != window.id());
        state.windows.push(window);
    }

    /// Whoever waits for this connection hears that it is gone.
    pub(crate) fn left(&self, conn: ConnId) {
        let mut state = self.state();
        state.windows.retain(|window| window.id() != conn);
        state.waiting.retain(|_, (window, _)| *window != conn);
    }

    /// Only from the connection that was asked.
    pub(crate) fn answer(&self, conn: ConnId, id: u64, answer: PageAnswer) {
        let mut state = self.state();
        if state.waiting.get(&id).is_some_and(|(of, _)| *of == conn)
            && let Some((_, waits)) = state.waiting.remove(&id)
        {
            let _ = waits.send(answer);
        }
    }
}

pub(crate) async fn run(core: &Core, params: BrowserUseParams) -> Result<PageAnswer, RpcError> {
    let BrowserUseParams { thread_id, task } = params;
    let of = thread_id.clone();
    let thread = core
        .store
        .call(move |db| threads::get(db, &of))
        .await
        .map_err(internal)?
        .ok_or_else(|| not_found("That chat does not exist."))?;
    let (id, answered) = {
        let mut state = core.browser.state();
        let Some(window) = state.windows.last().cloned() else {
            return Err(unavailable(NO_WINDOW));
        };
        state.next_id += 1;
        let id = state.next_id;
        let (waits, answered) = oneshot::channel();
        state.waiting.insert(id, (window.id(), waits));
        window.send::<OnBrowserAsked>(&BrowserAsked {
            id,
            thread_id,
            session_id: thread.session_id,
            task,
        });
        (id, answered)
    };
    match tokio::time::timeout(WINDOW_ANSWERS_WITHIN, answered).await {
        Ok(Ok(answer)) => Ok(answer),
        Ok(Err(_)) => Err(unavailable(WINDOW_LEFT)),
        Err(_) => {
            core.browser.state().waiting.remove(&id);
            Err(unavailable("The page did not answer in time."))
        }
    }
}
