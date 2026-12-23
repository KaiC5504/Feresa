//! What runs inside the iPhone app: the link to the PC, what is kept while it is away, and
//! the answers that have not reached it yet. It also builds and tests on Windows.

mod chat;
mod demo;
mod drive;
mod home;
mod link;
mod log;
mod saved;
mod state;
mod view;

use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

use feresa_phone_protocol::{
    Answer, Answered, AppInfo, ChatPage, LogLevel, PushSetup, Request,
    card::{self, Card},
};
use futures_util::FutureExt;
use iroh::SecretKey;
use tokio::runtime::Runtime;
use tokio::sync::oneshot;
use tokio::time::{sleep, timeout};

use drive::Driver;
use link::What;
use state::{Clock, Shared};

pub use demo::{Demo, demo};
pub use view::*;

uniffi::setup_scaffolding!();

/// How long a call waits for the PC when the caller does not say.
const PATIENCE: Duration = Duration::from_secs(10);
const GOODBYE: Duration = Duration::from_secs(3);
/// How long the connection may outlast the app's leaving the front, for the rest of its log.
const LAST_LOG: Duration = Duration::from_secs(2);
/// The listener is told at most this often; what changes in between is told as one.
const BETWEEN_NEWS: Duration = Duration::from_millis(33);

/// 32 random bytes, for the phone's own key or its push key.
#[uniffi::export]
pub fn new_key() -> Vec<u8> {
    SecretKey::generate().to_bytes().to_vec()
}

#[derive(uniffi::Object)]
pub struct Phone {
    shared: Arc<Shared>,
    driver: Arc<Driver>,
    /// Only empty while the phone is being dropped, like the saver.
    runtime: Option<Runtime>,
    saver: Option<JoinHandle<()>>,
}

/// How tests stand in for the world around the phone.
#[doc(hidden)]
pub struct Surroundings {
    /// Without relays and lookups, by the addresses in the code alone.
    pub local: bool,
    pub clock: Clock,
    /// While set, a PC next to the phone counts as reached over the internet.
    pub far: Arc<AtomicBool>,
}

#[uniffi::export]
impl Phone {
    /// Reads what is saved in `dir`; touches no network until `connect`, `pair`, an answer or
    /// `set_push`.
    #[uniffi::constructor]
    pub fn new(
        dir: String,
        key: Vec<u8>,
        push_key: Vec<u8>,
        app: AppInfo,
        listener: Arc<dyn Listener>,
    ) -> Result<Arc<Self>, PhoneError> {
        let surroundings = Surroundings {
            local: false,
            clock: Arc::new(SystemTime::now),
            far: Arc::default(),
        };
        let phone = || Self::within(surroundings, dir, key, push_key, app, listener);
        safely(phone).unwrap_or_else(|| Err(broken()))
    }

    pub fn is_paired(&self) -> bool {
        safely(|| self.shared.lock().pairing.is_some()).unwrap_or_default()
    }

    pub fn home(&self) -> HomeView {
        safely(|| self.shared.lock().home_view(self.shared.now_ms())).unwrap_or(HomeView {
            sessions: Vec::new(),
            link: LinkState::Connecting,
            pc_name: String::new(),
            seen_ms: None,
            current: false,
        })
    }

    /// What the Live card shows for the Home held now.
    pub fn card(&self) -> Option<Card> {
        safely(|| card::content(self.shared.lock().home())).flatten()
    }

    /// The chat as last seen, for the time until the PC has sent it.
    pub fn saved_chat(&self, thread_id: String) -> Option<ChatPage> {
        safely(|| self.shared.saved_chat(&thread_id)).flatten()
    }

    /// Pairs with the PC whose code was read; answers its name.
    pub async fn pair(&self, code: String, name: String) -> Result<String, PhoneError> {
        let driver = self.driver.clone();
        self.run(async move { driver.pair(&code, name).await })
            .await
            .unwrap_or_else(|| Err(broken()))
    }

    /// The app came to the front: connect, and keep trying until `rest`. Returns at once.
    pub async fn connect(&self) {
        safely(|| {
            self.shared.with(|state| {
                state.front = true;
                state.failures = 0;
                state.nudges += 1;
                if state.link_state == LinkState::Away {
                    state.set_link_state(LinkState::Connecting);
                }
                state.send_due();
            });
        });
    }

    /// The app left the front: the connection goes once no answer is on its way, nor the log to
    /// a PC that is near.
    pub fn rest(&self) {
        safely(|| {
            if self.shared.lock().log_can_go()
                && let Some(runtime) = &self.runtime
            {
                let (shared, need) = (self.shared.clone(), self.shared.need());
                runtime.spawn(async move {
                    log_gone(&shared).await;
                    drop(need);
                });
            }
            self.shared.with(|state| {
                state.log.hurry();
                state.send_due();
                state.front = false;
                state.leave_chats();
                state.unsaved.home |= state.pairing.is_some();
                state.unsaved.urgent = true;
            });
        });
    }

    /// Writes a line to the log that goes to the PC. Ids, sizes, times and states, never what a
    /// chat says, a command, a key or a token. `at_ms` is for something that happened earlier.
    pub fn log(&self, level: LogLevel, part: String, text: String, at_ms: Option<i64>) {
        safely(|| {
            self.shared.with(|state| {
                state.log.add(at_ms, level, &part, &text);
                state.unsaved.log = true;
                state.unsaved.urgent |= level == LogLevel::Error;
            });
        });
    }

    /// Off also forgets what waits. `version` goes with every line from here on.
    pub fn keep_log(&self, on: bool, version: String) {
        safely(|| {
            self.shared.with(|state| {
                state.log.set(on, version);
                state.unsaved.log = true;
                state.unsaved.urgent = true;
            });
        });
    }

    /// Returns when nothing of the log can go to the PC any more, within 2 seconds.
    pub async fn finish_log(&self) {
        let shared = self.shared.clone();
        self.run(async move { log_gone(&shared).await }).await;
    }

    /// The chat's last rows; it then stays up to date through `chat_changed` until `close_chat`,
    /// also when this fails because the PC is out of reach.
    pub async fn open_chat(&self, thread_id: String) -> Result<ChatPage, PhoneError> {
        let shared = self.shared.clone();
        self.run(async move {
            let _need = shared.need();
            let saved = shared.saved_chat(&thread_id);
            let page = shared.with(|state| state.open_chat(&thread_id, saved));
            within(PATIENCE, page).await?;
            let page = shared.lock().open_page(&thread_id);
            page.ok_or(PhoneError::NotFound)
        })
        .await
        .unwrap_or_else(|| Err(broken()))
    }

    /// The whole page of an open chat, with earlier rows added in front.
    pub async fn older(&self, thread_id: String) -> Result<ChatPage, PhoneError> {
        let shared = self.shared.clone();
        self.run(async move {
            if let Some(rows) = shared.with(|state| state.older(&thread_id))? {
                within(PATIENCE, rows).await?;
            }
            let page = shared.lock().open_page(&thread_id);
            page.ok_or(PhoneError::NotFound)
        })
        .await
        .unwrap_or_else(|| Err(broken()))
    }

    pub fn close_chat(&self, thread_id: String) {
        safely(|| self.shared.with(|state| state.close_chat(&thread_id)));
    }

    /// Connects if need be. `OutOfReach` after `within_ms`: the answer is then kept, and goes
    /// again by itself on the next connection.
    pub async fn answer(
        &self,
        thread_id: String,
        item_id: String,
        answer: Answer,
        within_ms: u64,
    ) -> Result<Answered, PhoneError> {
        let shared = self.shared.clone();
        self.run(async move {
            let _need = shared.need();
            let now_ms = shared.now_ms();
            let answered = shared.with(|state| {
                if state.pairing.is_none() {
                    return Err(PhoneError::NotPaired);
                }
                Ok(state.keep_answer(thread_id, item_id, answer, now_ms))
            })?;
            within(Duration::from_millis(within_ms), answered).await
        })
        .await
        .unwrap_or_else(|| Err(broken()))
    }

    /// Answers the PC has not confirmed, the ones on their way included.
    pub fn unsent(&self) -> Vec<UnsentAnswer> {
        safely(|| self.shared.lock().unsent()).unwrap_or_default()
    }

    /// Connects if need be. Kept, and sent again on each connection until the PC has it; also
    /// when there is no PC yet.
    pub async fn set_push(&self, push: PushSetup) -> Result<(), PhoneError> {
        let shared = self.shared.clone();
        self.run(async move {
            let _need = shared.need();
            let done = shared.with(|state| {
                let done = state.set_push(push);
                state.pairing.is_some().then_some(done)
            });
            within(PATIENCE, done.ok_or(PhoneError::NotPaired)?).await
        })
        .await
        .unwrap_or_else(|| Err(broken()))
    }

    /// Tells the PC if it can be reached within 3 seconds, then forgets everything. `false` when
    /// the PC does not know, and so keeps this phone on its list.
    pub async fn unpair(&self) -> bool {
        let shared = self.shared.clone();
        self.run(async move {
            let mut told = true;
            let (epoch, paired) = {
                let state = shared.lock();
                (state.epoch, state.pairing.is_some())
            };
            if paired {
                let _need = shared.need();
                let goodbye = async {
                    let link = shared.until(|state| state.link.clone()).await;
                    let (tx, rx) = oneshot::channel();
                    link.ask(Request::Unpair {}, What::Unpair(tx));
                    match rx.await {
                        Ok(told) => told,
                        // Cut off before the reply; the next connection shows how it went.
                        Err(_) => std::future::pending().await,
                    }
                };
                // A PC that has removed this phone says so when it connects.
                let gone = shared.until(|state| (state.epoch != epoch).then_some(true));
                let either = async {
                    tokio::select! {
                        gone = gone => gone,
                        told = goodbye => told,
                    }
                };
                told = timeout(GOODBYE, either).await.unwrap_or(false);
            }
            shared.forget(epoch);
            told
        })
        .await
        .unwrap_or(false)
    }
}

impl Phone {
    #[doc(hidden)]
    pub fn within(
        surroundings: Surroundings,
        dir: String,
        key: Vec<u8>,
        push_key: Vec<u8>,
        app: AppInfo,
        listener: Arc<dyn Listener>,
    ) -> Result<Arc<Self>, PhoneError> {
        let failed = |message: String| PhoneError::Failed { message };
        let key: [u8; 32] = key
            .try_into()
            .map_err(|_| failed("The phone's key is not 32 bytes.".into()))?;
        if push_key.len() != 32 {
            return Err(failed("The push key is not 32 bytes.".into()));
        }
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).map_err(|err| failed(err.to_string()))?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("feresa-phone")
            .enable_all()
            .build()
            .map_err(|err| failed(err.to_string()))?;

        let shared = Arc::new(Shared::new(
            dir.clone(),
            surroundings.clock,
            app.version.clone(),
        ));
        let saving = shared.clone();
        let saver = std::thread::Builder::new()
            .name("feresa-save".into())
            .spawn(move || saved::keep_saving(saving, dir))
            .map_err(|err| failed(err.to_string()))?;
        let driver = Arc::new(Driver {
            shared: shared.clone(),
            key: SecretKey::from_bytes(&key),
            push_key,
            app,
            local: surroundings.local,
            far: surroundings.far,
            endpoint: Default::default(),
        });
        runtime.spawn(for_ever({
            let driver = driver.clone();
            move || {
                let driver = driver.clone();
                async move { driver.run().await }
            }
        }));
        runtime.spawn(for_ever({
            let shared = shared.clone();
            move || tell_news(shared.clone(), listener.clone())
        }));
        Ok(Arc::new(Self {
            shared,
            driver,
            runtime: Some(runtime),
            saver: Some(saver),
        }))
    }

    /// Runs on the phone's own threads, whichever thread asks. `None` if it panicked.
    async fn run<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
    ) -> Option<T> {
        self.runtime.as_ref()?.spawn(work).await.ok()
    }
}

/// Once this returns, everything is on disk.
impl Drop for Phone {
    fn drop(&mut self) {
        self.shared.with(|state| state.over = true);
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
        if let Some(saver) = self.saver.take() {
            let _ = saver.join();
        }
    }
}

/// A panic that reaches Swift ends the app.
fn safely<T>(work: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(work)).ok()
}

fn broken() -> PhoneError {
    PhoneError::Failed {
        message: "Something went wrong in Feresa. Try again.".into(),
    }
}

async fn for_ever<F: Future<Output = ()>>(work: impl Fn() -> F) {
    loop {
        let _ = AssertUnwindSafe(work()).catch_unwind().await;
        sleep(Duration::from_secs(1)).await;
    }
}

async fn log_gone(shared: &Shared) {
    let gone = shared.until(|state| (!state.log_can_go()).then_some(()));
    let _ = timeout(LAST_LOG, gone).await;
}

async fn within<T>(
    limit: Duration,
    answer: oneshot::Receiver<Result<T, PhoneError>>,
) -> Result<T, PhoneError> {
    match timeout(limit, answer).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) | Err(_) => Err(PhoneError::OutOfReach),
    }
}

/// One call at a time and with nothing locked, so the listener may call back into the phone.
async fn tell_news(shared: Arc<Shared>, listener: Arc<dyn Listener>) {
    loop {
        let news = shared
            .until(|state| state.news.any().then(|| std::mem::take(&mut state.news)))
            .await;
        for thread_id in news.gone {
            safely(|| listener.chat_gone(thread_id));
        }
        if news.link {
            let link = shared.lock().link_state;
            safely(|| listener.link_changed(link));
        }
        for (thread_id, item_id, error) in news.refused {
            safely(|| listener.answer_refused(thread_id, item_id, error));
        }
        if news.home {
            let home = shared.lock().home_view(shared.now_ms());
            safely(|| listener.home_changed(home));
        }
        for thread_id in news.chats {
            let page = shared.lock().open_page(&thread_id);
            if let Some(page) = page {
                safely(|| listener.chat_changed(page));
            }
        }
        sleep(BETWEEN_NEWS).await;
    }
}
