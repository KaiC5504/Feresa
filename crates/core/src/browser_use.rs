//! Claude's use of the window's web pages, of its iOS simulator, of another device's screen and of
//! the apps in its tabs: each task goes to the window that has them, and its answer back to the chat's MCP server that waits for it.
//! A phone's look at the pages goes the same way.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use feresa_protocol::{
    AppAsked, AppPrograms, AppTask, AppUseParams, BrowserAsked, BrowserLookedParams,
    BrowserPictureParams, BrowserUseParams, EventKind, FileAsked, MacClosed, MacCommands,
    MacProgram, OnAppAsked, OnAppPrograms, OnBrowserAsked, OnFileAsked, OnMacCommands,
    OnOwnerAsked, OnPageLook, OnPageLookOver, OnPageSeen, OnScreenAsked, OnSimulatorAsked,
    OwnerAsked, OwnerDeed, PageAnswer, PageLook, PageLookOver, PageSeen, PageTask, RpcError,
    ScreenAsked, ScreenUseParams, SessionId, SimulatorAsked, SimulatorUseParams, ThreadId,
};
use tokio::sync::{Notify, mpsc, oneshot};

use crate::events::{Conn, ConnId};
use crate::router::{conflict, unavailable};
use crate::{Core, lock, outside};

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
    /// Ends once what the owner's phone asked for last has gone to the window.
    last_sent: Mutex<Option<oneshot::Receiver<()>>>,
}

#[derive(Default)]
struct State {
    windows: Vec<Conn>,
    next_id: u64,
    waiting: HashMap<u64, (ConnId, oneshot::Sender<PageAnswer>)>,
    looks: HashMap<u64, (PageLook, mpsc::UnboundedSender<Looked>)>,
    mac: MacCommands,
    apps: AppPrograms,
    /// What was closed on the Mac under a chat's command, until its Claude is told.
    closed: HashMap<ThreadId, Vec<MacProgram>>,
}

/// What a look at the pages hears.
pub(crate) enum Looked {
    /// Whether there is a window now, which from here on tells anew.
    Window(bool),
    Pages(BrowserLookedParams),
    Picture(BrowserPictureParams),
}

/// A look at a session's pages, over when dropped.
pub(crate) struct PagesLook<'a> {
    browser: &'a BrowserUse,
    id: u64,
    told: mpsc::UnboundedReceiver<Looked>,
}

impl PagesLook<'_> {
    pub(crate) async fn next(&mut self) -> Option<Looked> {
        self.told.recv().await
    }

    /// The phone has the last picture of this page.
    pub(crate) fn seen(&self, page: String) {
        if let Some(window) = self.browser.state().windows.last() {
            window.send::<OnPageSeen>(&PageSeen { id: self.id, page });
        }
    }
}

impl Drop for PagesLook<'_> {
    fn drop(&mut self) {
        let mut state = self.browser.state();
        state.looks.remove(&self.id);
        if let Some(window) = state.windows.last() {
            window.send::<OnPageLookOver>(&PageLookOver { id: self.id });
        }
    }
}

impl State {
    /// Has the window that is asked now tell every look anew, or says that there is none.
    fn look_anew(&self) {
        let window = self.windows.last();
        for (look, told) in self.looks.values() {
            let _ = told.send(Looked::Window(window.is_some()));
            if let Some(window) = window {
                window.send::<OnPageLook>(look);
            }
        }
    }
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
        let before = state.windows.last().map(Conn::id);
        state.windows.retain(|known| known.id() != window.id());
        // Also when there are none: it may know of some that ended while it was away.
        window.send::<OnMacCommands>(&state.mac);
        window.send::<OnAppPrograms>(&state.apps);
        if let Some(old) = state.windows.last()
            && before == Some(old.id())
        {
            for id in state.looks.keys() {
                old.send::<OnPageLookOver>(&PageLookOver { id: *id });
            }
        }
        state.windows.push(window);
        state.look_anew();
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
        let was_asked = state.windows.last().map(Conn::id) == Some(conn);
        state.windows.retain(|window| window.id() != conn);
        if was_asked {
            state.look_anew();
        }
        state.waiting.retain(|_, (window, _)| *window != conn);
    }

    /// `look` without its id, which it gets here.
    pub(crate) fn look(&self, look: PageLook) -> PagesLook<'_> {
        let mut state = self.state();
        state.next_id += 1;
        let id = state.next_id;
        let (tell, told) = mpsc::unbounded_channel();
        let look = PageLook { id, ..look };
        let window = state.windows.last();
        let _ = tell.send(Looked::Window(window.is_some()));
        if let Some(window) = window {
            window.send::<OnPageLook>(&look);
        }
        state.looks.insert(id, (look, tell));
        PagesLook {
            browser: self,
            id,
            told,
        }
    }

    /// Only from the window that is asked now.
    pub(crate) fn looked(&self, conn: ConnId, id: u64, news: Looked) {
        let state = self.state();
        if state.windows.last().map(Conn::id) == Some(conn)
            && let Some((_, told)) = state.looks.get(&id)
        {
            let _ = told.send(news);
        }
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
    let session = core.chat(&thread_id).await?.session_id;
    if let PageTask::Open { url, .. } = &task
        && let Some(why) = outside::page_held(core, &session, url, None).await
    {
        return Err(conflict(why));
    }
    let words = ["browser", "Read the page", "page"];
    let asked = |id, thread_id, session_id| BrowserAsked {
        id,
        thread_id,
        session_id,
        task,
    };
    let answer = ask::<OnBrowserAsked>(core, thread_id, words, asked).await?;
    // It can get there by a click, a script or a page the owner opened.
    if let Some(url) = page_address(&answer.text)
        && let Some(why) = outside::page_held(core, &session, url, None).await
    {
        return Err(conflict(why));
    }
    Ok(answer)
}

/// The address of the page an answer is about, which stands in it before anything the page says.
fn page_address(answer: &str) -> Option<&str> {
    let line = answer.lines().find(|line| line.starts_with("Page "))?;
    line.split_once(": ").map(|(_, address)| address)
}

pub(crate) async fn run_simulator(
    core: &Core,
    params: SimulatorUseParams,
) -> Result<PageAnswer, RpcError> {
    let SimulatorUseParams { thread_id, task } = params;
    let words = ["simulator tab", "Look at the simulator", "simulator"];
    let asked = |id, thread_id, session_id| SimulatorAsked {
        id,
        thread_id,
        session_id,
        task,
    };
    ask::<OnSimulatorAsked>(core, thread_id, words, asked).await
}

pub(crate) async fn run_screen(
    core: &Core,
    params: ScreenUseParams,
) -> Result<PageAnswer, RpcError> {
    let ScreenUseParams { thread_id, task } = params;
    let words = ["screen tab", "Look at the screen", "screen"];
    let asked = |id, thread_id, session_id| ScreenAsked {
        id,
        thread_id,
        session_id,
        task,
    };
    ask::<OnScreenAsked>(core, thread_id, words, asked).await
}

pub(crate) async fn run_app(core: &Core, params: AppUseParams) -> Result<PageAnswer, RpcError> {
    let AppUseParams { thread_id, task } = params;
    if matches!(task, AppTask::Open { .. }) {
        let session = core.chat(&thread_id).await?.session_id;
        if let Some(why) = outside::code::app_held(core, &session).await {
            return Err(conflict(why));
        }
    }
    let words = ["app tab", "Look at the app", "app"];
    let asked = |id, thread_id, session_id| AppAsked {
        id,
        thread_id,
        session_id,
        task,
    };
    ask::<OnAppAsked>(core, thread_id, words, asked).await
}

/// Has the owner's phone do something in the pages of the chat's session. It takes its turn at the
/// call, behind those before it whose chats are still looked up.
pub(crate) fn run_owners(
    core: Arc<Core>,
    thread_id: ThreadId,
    page: Option<String>,
    deed: OwnerDeed,
) -> impl Future<Output = Result<String, RpcError>> + Send + 'static {
    let (sent, is_sent) = oneshot::channel::<()>();
    let before = lock(&core.browser.last_sent).replace(is_sent);
    async move {
        if let Some(before) = before {
            let _ = before.await;
        }
        owners(&core, thread_id, page, deed, || drop(sent)).await
    }
}

async fn owners(
    core: &Core,
    thread_id: ThreadId,
    page: Option<String>,
    deed: OwnerDeed,
    sent: impl FnOnce(),
) -> Result<String, RpcError> {
    let words = ["browser", "Look at the page", "page"];
    let asked = |id, _, session_id| OwnerAsked {
        id,
        session_id,
        page,
        deed,
    };
    let answer = ask_then::<OnOwnerAsked>(core, thread_id, words, asked, sent).await?;
    if answer.failed {
        return Err(conflict(answer.text));
    }
    Ok(answer.text)
}

async fn ask<E: EventKind>(
    core: &Core,
    thread_id: ThreadId,
    words: [&str; 3],
    asked: impl FnOnce(u64, ThreadId, SessionId) -> E::Data,
) -> Result<PageAnswer, RpcError> {
    ask_then::<E>(core, thread_id, words, asked, || ()).await
}

/// The words say what closes with the window, what to do once it did, and what is late.
async fn ask_then<E: EventKind>(
    core: &Core,
    thread_id: ThreadId,
    [tab, look, late]: [&str; 3],
    asked: impl FnOnce(u64, ThreadId, SessionId) -> E::Data,
    sent: impl FnOnce(),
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
        window.send::<E>(&asked(id, thread_id, thread.session_id));
        (id, answered)
    };
    sent();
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
