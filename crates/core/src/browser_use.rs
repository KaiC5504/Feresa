//! Claude's use of the window's web pages, of its iOS simulator, of another device's screen and of
//! the apps in its tabs: each task goes to the window that has them, and its answer back to the chat's MCP server that waits for it.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use feresa_protocol::{
    AppAsked, AppPrograms, AppUseParams, BrowserAsked, BrowserUseParams, FileAsked, MacClosed,
    MacCommands, MacProgram, OnAppAsked, OnAppPrograms, OnBrowserAsked, OnFileAsked, OnMacCommands,
    OnScreenAsked, OnSimulatorAsked, PageAnswer, RpcError, ScreenAsked, ScreenUseParams, SessionId,
    SimulatorAsked, SimulatorUseParams, ThreadId,
};
use tokio::sync::{Notify, oneshot};

use crate::events::{Conn, ConnId};
use crate::router::unavailable;
use crate::{Core, lock};

const CLOSED_SIMULATOR: &str = "Feresa closed Simulator.app on the Mac, where nothing may show on the screen. A command of this chat may have opened it: if one did, take that step out of its script. The simulator runs without it: use simulator_open, then simulator_look and simulator_act.";
const CLOSED_EMULATOR: &str = "Feresa closed an Android emulator on the Mac, where they never run. A command of this chat may have started it: if one did, take that step out of its script, and use an emulator on this PC.";
/// An update puts the next interface or window in place within this time.
pub(crate) const COMES_BACK_WITHIN: Duration = Duration::from_secs(10);
/// The window gives up earlier than this.
const WINDOW_ANSWERS_WITHIN: Duration = Duration::from_secs(50);

#[derive(Default)]
pub(crate) struct BrowserUse {
    state: Mutex<State>,
    served: Notify,
}

#[derive(Default)]
struct State {
    windows: Vec<Conn>,
    next_id: u64,
    waiting: HashMap<u64, (ConnId, oneshot::Sender<PageAnswer>)>,
    mac: MacCommands,
    apps: AppPrograms,
    /// What was closed on the Mac under a chat's command, until its Claude is told.
    closed: HashMap<ThreadId, Vec<MacProgram>>,
}

impl BrowserUse {
    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    pub(crate) fn has_window(&self) -> bool {
        !self.state().windows.is_empty()
    }

    pub(crate) fn serve(&self, window: Conn) {
        let mut state = self.state();
        state.windows.retain(|known| known.id() != window.id());
        // Also when there are none: it may know of some that ended while it was away.
        window.send::<OnMacCommands>(&state.mac);
        window.send::<OnAppPrograms>(&state.apps);
        state.windows.push(window);
        drop(state);
        self.served.notify_waiters();
    }

    /// Until a window serves, for as long as an update may keep it.
    async fn comes_back(&self) {
        let comes = async {
            loop {
                // Before the look, or one that comes in between would not be heard of.
                let served = self.served.notified();
                if self.has_window() {
                    return;
                }
                served.await;
            }
        };
        let _ = tokio::time::timeout(COMES_BACK_WITHIN, comes).await;
    }

    pub(crate) fn tell_mac(&self, now: MacCommands) {
        let mut state = self.state();
        if state.mac == now {
            return;
        }
        if let Some(window) = state.windows.last() {
            window.send::<OnMacCommands>(&now);
        }
        state.mac = now;
    }

    pub(crate) fn tell_apps(&self, now: AppPrograms) {
        let mut state = self.state();
        if state.apps == now {
            return;
        }
        if let Some(window) = state.windows.last() {
            window.send::<OnAppPrograms>(&now);
        }
        state.apps = now;
    }

    /// Whether there is a window to open it.
    pub(crate) fn open_file(&self, asked: &FileAsked) -> bool {
        let state = self.state();
        let window = state.windows.last();
        window
            .inspect(|window| window.send::<OnFileAsked>(asked))
            .is_some()
    }

    pub(crate) fn closed(&self, MacClosed { thread_id, what }: MacClosed) {
        let mut state = self.state();
        let closed = state.closed.entry(thread_id).or_default();
        if !closed.contains(&what) {
            closed.push(what);
        }
    }

    /// What the chat's Claude is to be told, once.
    pub(crate) fn take_closed(&self, thread: &ThreadId) -> Option<String> {
        let closed = self.state().closed.remove(thread)?;
        let texts = closed.iter().map(|what| match what {
            MacProgram::Simulator => CLOSED_SIMULATOR,
            MacProgram::Emulator => CLOSED_EMULATOR,
        });
        Some(texts.collect::<Vec<_>>().join("\n"))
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
    let words = ["browser", "Read the page", "page"];
    let send = |window: &Conn, id, thread_id, session_id| {
        window.send::<OnBrowserAsked>(&BrowserAsked {
            id,
            thread_id,
            session_id,
            task,
        });
    };
    ask(core, thread_id, words, send).await
}

pub(crate) async fn run_simulator(
    core: &Core,
    params: SimulatorUseParams,
) -> Result<PageAnswer, RpcError> {
    let SimulatorUseParams { thread_id, task } = params;
    let words = ["simulator tab", "Look at the simulator", "simulator"];
    let send = |window: &Conn, id, thread_id, session_id| {
        window.send::<OnSimulatorAsked>(&SimulatorAsked {
            id,
            thread_id,
            session_id,
            task,
        });
    };
    ask(core, thread_id, words, send).await
}

pub(crate) async fn run_screen(
    core: &Core,
    params: ScreenUseParams,
) -> Result<PageAnswer, RpcError> {
    let ScreenUseParams { thread_id, task } = params;
    let words = ["screen tab", "Look at the screen", "screen"];
    let send = |window: &Conn, id, thread_id, session_id| {
        window.send::<OnScreenAsked>(&ScreenAsked {
            id,
            thread_id,
            session_id,
            task,
        });
    };
    ask(core, thread_id, words, send).await
}

pub(crate) async fn run_app(core: &Core, params: AppUseParams) -> Result<PageAnswer, RpcError> {
    let AppUseParams { thread_id, task } = params;
    let words = ["app tab", "Look at the app", "app"];
    let send = |window: &Conn, id, thread_id, session_id| {
        window.send::<OnAppAsked>(&AppAsked {
            id,
            thread_id,
            session_id,
            task,
        });
    };
    ask(core, thread_id, words, send).await
}

/// The words say what closes with the window, what to do once it did, and what is late.
async fn ask(
    core: &Core,
    thread_id: ThreadId,
    [tab, look, late]: [&str; 3],
    send: impl FnOnce(&Conn, u64, ThreadId, SessionId),
) -> Result<PageAnswer, RpcError> {
    let thread = core.chat(&thread_id).await?;
    core.browser.comes_back().await;
    let (id, answered) = {
        let mut state = core.browser.state();
        let Some(window) = state.windows.last().cloned() else {
            return Err(unavailable(format!(
                "Feresa's window is closed, and its {tab} with it."
            )));
        };
        state.next_id += 1;
        let id = state.next_id;
        let (waits, answered) = oneshot::channel();
        state.waiting.insert(id, (window.id(), waits));
        send(&window, id, thread_id, thread.session_id);
        (id, answered)
    };
    match tokio::time::timeout(WINDOW_ANSWERS_WITHIN, answered).await {
        Ok(Ok(answer)) => Ok(answer),
        Ok(Err(_)) => Err(unavailable(format!(
            "Feresa's window closed before it answered. {look} before going on."
        ))),
        Err(_) => {
            core.browser.state().waiting.remove(&id);
            Err(unavailable(format!("The {late} did not answer in time.")))
        }
    }
}
