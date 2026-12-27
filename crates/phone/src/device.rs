//! One of the owner's devices: the pairing with it, what is kept of it, and its connection.

use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_phone_protocol::{
    Answer, Answered, AppInfo, ChatPage, LogLevel, MOST_PICTURE_BYTES, MOST_PICTURES, NewSession,
    OtherDevice, PushSetup, Reply, Request, SentPicture, StartOptions,
    card::{self, Card},
};
use tokio::runtime::Handle;
use tokio::sync::{oneshot, watch};
use tokio::task::{self, AbortHandle};
use tokio::time::timeout;
use uuid::Uuid;

use crate::door::Door;
use crate::drive::Driver;
use crate::link::What;
use crate::messages::{NEW_SESSION, SavedMessage};
use crate::saved::{self, Pairing};
use crate::state::{Clock, Need, Shared};
use crate::{
    HomeView, LinkState, NewPicture, PairedDevice, PhoneError, SessionPicks, TakenBack,
    UnsentAnswer, WaitingMessage, broken, files, for_ever,
};

/// A longer one would not fit one frame.
const MOST_TEXT: usize = 1 << 20;
/// How long a call waits for the device when the caller does not say.
const PATIENCE: Duration = Duration::from_secs(10);
/// A changed file can take git a while to compare.
const LONG_PATIENCE: Duration = Duration::from_secs(30);
/// A session of its own gets a copy of the whole repository.
const FORK_PATIENCE: Duration = Duration::from_secs(5 * 60);
/// How long the connection may outlast the app's leaving the front, for the rest of its log.
const LAST_LOG: Duration = Duration::from_secs(2);

/// What every device needs of the phone.
#[derive(Clone)]
pub struct Own {
    pub push_key: Vec<u8>,
    pub app: AppInfo,
    pub clock: Clock,
    /// Makes a device next to this phone count as far, for tests.
    pub far: watch::Receiver<bool>,
    /// How long unpairing tries to tell the device.
    pub goodbye: Duration,
    pub door: Arc<Door>,
    pub runtime: Handle,
    /// Told of every change to any device.
    pub stir: watch::Sender<()>,
    /// The phone is paired with more than one device.
    pub several: Arc<AtomicBool>,
}

pub struct Device {
    pub shared: Arc<Shared>,
    driver: Arc<Driver>,
    runtime: Handle,
    tasks: Vec<AbortHandle>,
    driving: Mutex<Option<task::JoinHandle<()>>>,
    saver: Mutex<Option<JoinHandle<()>>>,
    /// Held while files are to go on moving with the app off the screen.
    moving: Mutex<Option<Need>>,
    goodbye: Duration,
}

/// How sure it is that a chat is on a device; the greatest wins.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Knows {
    Nothing,
    /// The session went to another device.
    Moved,
    /// Seen there once.
    Saw,
    /// It is open, a message for it waits, or an open chat links to it.
    Holds,
    /// Its session is on Home.
    Lists,
}

impl Device {
    /// Reads what is saved in `dir`.
    pub fn new(dir: PathBuf, own: &Own) -> std::io::Result<Arc<Self>> {
        std::fs::create_dir_all(&dir)?;
        let shared = Arc::new(Shared::new(
            dir.clone(),
            own.clock.clone(),
            own.app.version.clone(),
            own.stir.clone(),
            own.several.clone(),
        ));
        let saving = shared.clone();
        let saver = std::thread::Builder::new()
            .name("feresa-save".into())
            .spawn(move || saved::keep_saving(saving, dir))?;
        let driver = Arc::new(Driver {
            shared: shared.clone(),
            push_key: own.push_key.clone(),
            app: own.app.clone(),
            far: own.far.clone(),
            door: own.door.clone(),
            place: own.door.place(),
        });
        let driving = own.runtime.spawn(for_ever({
            let driver = driver.clone();
            move || {
                let driver = driver.clone();
                async move { driver.run().await }
            }
        }));
        let mut tasks = Vec::new();
        for incoming in [false, true] {
            let shared = shared.clone();
            tasks.push(own.runtime.spawn(for_ever(move || {
                files::keep_moving(shared.clone(), incoming)
            })));
        }
        Ok(Arc::new(Self {
            shared,
            driver,
            runtime: own.runtime.clone(),
            tasks: tasks.iter().map(|task| task.abort_handle()).collect(),
            driving: Mutex::new(Some(driving)),
            saver: Mutex::new(Some(saver)),
            moving: Mutex::default(),
            goodbye: own.goodbye,
        }))
    }

    /// Once this returns, everything is on disk.
    pub fn finish(&self) {
        self.shared.with(|state| state.over = true);
        for task in &self.tasks {
            task.abort();
        }
        let driving = self.driving.lock();
        let driving = driving.unwrap_or_else(PoisonError::into_inner).take();
        if let Some(driving) = driving {
            driving.abort();
            let driver = self.driver.clone();
            // Only once it has stopped, or it could come in again.
            self.runtime.spawn(async move {
                let _ = driving.await;
                driver.door.leave(driver.place).await;
            });
        }
        let mut saver = self.saver.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(saver) = saver.take() {
            let _ = saver.join();
        }
    }

    /// Its public key.
    pub fn id(&self) -> Option<String> {
        let state = self.shared.lock();
        state.pairing.as_ref().map(|pairing| pairing.pc.clone())
    }

    pub fn is(&self, id: &str) -> bool {
        let state = self.shared.lock();
        state.pairing.as_ref().is_some_and(|it| it.pc == id)
    }

    pub fn view(&self) -> Option<PairedDevice> {
        let now_ms = self.shared.now_ms();
        let state = self.shared.lock();
        let pairing = state.pairing.as_ref()?;
        Some(PairedDevice {
            id: pairing.pc.clone(),
            name: pairing.name.clone(),
            laptop: pairing.laptop,
            link: state.link_state,
            current: state.is_current(),
            seen_ms: state.seen(now_ms),
        })
    }

    pub fn knows(&self, thread_id: &str) -> Knows {
        let known = self.shared.lock().knows(thread_id);
        let on_disk = || saved::load_chat(&self.shared.dir, thread_id).is_some();
        match known {
            Knows::Nothing | Knows::Moved if on_disk() => Knows::Saw,
            known => known,
        }
    }

    pub fn has_open(&self, thread_id: &str) -> bool {
        self.shared.lock().is_open(thread_id)
    }

    /// Another device told how it is reached now.
    pub fn hear_of(&self, told: &OtherDevice, from: &str) {
        self.shared.with(|state| state.hear_of(told, from));
    }

    /// `false` when no device that is left tells of it, and its code was not read here.
    pub fn is_still_told_of(&self, gone_from: &str) -> bool {
        self.shared.with(|state| state.told_no_more(gone_from))
    }

    /// Whether anything still says that this device takes the phone, of those that are `paired`.
    pub fn has_teller(&self, paired: &[String]) -> bool {
        self.shared.with(|state| state.keep_tellers(paired))
    }

    /// Ends the pairing without a word to the device, and deletes what is kept of it.
    pub fn forget(&self) {
        let epoch = self.shared.lock().epoch;
        self.shared.forget(epoch);
    }

    pub fn pair_as(&self, pairing: Pairing) {
        self.shared.pair(pairing);
    }

    pub fn push_setup(&self) -> Option<PushSetup> {
        self.shared.lock().push_to_save().map(|push| push.setup)
    }

    pub fn saved_chat(&self, thread_id: &str) -> Option<ChatPage> {
        self.shared.saved_chat(thread_id)
    }

    pub fn keep_moving(&self, on: bool) {
        let need = on.then(|| self.shared.need());
        let mut moving = self.moving.lock().unwrap_or_else(PoisonError::into_inner);
        let before = std::mem::replace(&mut *moving, need);
        drop(moving);
        drop(before);
    }

    pub fn home(&self) -> HomeView {
        self.shared.lock().home_view(self.shared.now_ms())
    }

    /// What the Live card shows for the Home held now; `name` is the device's, when there are several.
    pub fn card(&self, name: Option<&str>) -> Option<Card> {
        card::content(self.shared.lock().home(), name)
    }

    /// Pairs with the PC whose code was read; answers its name.
    pub async fn pair(&self, code: String, name: String) -> Result<String, PhoneError> {
        let driver = self.driver.clone();
        self.run(async move { driver.pair(&code, name).await })
            .await
            .unwrap_or_else(|| Err(broken()))
    }

    /// The app came to the front: connect, and keep trying until `rest`. Returns at once.
    pub fn to_front(&self) {
        self.shared.with(|state| {
            state.front = true;
            state.failures = 0;
            state.nudges += 1;
            if state.link_state == LinkState::Away {
                state.set_link_state(LinkState::Connecting);
            }
            state.send_due();
        });
    }

    /// The app left the front: the connection goes once no answer is on its way, nor the log to
    /// a PC that is near.
    pub fn rest(&self) {
        if self.shared.lock().log_can_go() {
            let (shared, need) = (self.shared.clone(), self.shared.need());
            self.runtime.spawn(async move {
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
    }

    /// Writes a line to the log that goes to the PC. Ids, sizes, times and states, never what a
    /// chat says, a command, a key or a token. `at_ms` is for something that happened earlier.
    pub fn log(&self, level: LogLevel, part: &str, text: &str, at_ms: Option<i64>) {
        self.shared.with(|state| {
            state.log.add(at_ms, level, part, text);
            state.log_to_disk();
        });
    }

    /// Off also forgets what waits. `version` goes with every line from here on.
    pub fn keep_log(&self, on: bool, version: String) {
        self.shared.with(|state| {
            state.log.set(on, version);
            state.unsaved.log = true;
            state.unsaved.urgent = true;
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
            within(&shared, PATIENCE, page).await?;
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
                within(&shared, PATIENCE, rows).await?;
            }
            let page = shared.lock().open_page(&thread_id);
            page.ok_or(PhoneError::NotFound)
        })
        .await
        .unwrap_or_else(|| Err(broken()))
    }

    pub fn close_chat(&self, thread_id: &str) {
        self.shared.with(|state| state.close_chat(thread_id));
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
            within(&shared, Duration::from_millis(within_ms), answered).await
        })
        .await
        .unwrap_or_else(|| Err(broken()))
    }

    /// Answers the PC has not confirmed, the ones on their way included.
    pub fn unsent(&self) -> Vec<UnsentAnswer> {
        self.shared.lock().unsent()
    }

    /// Returns once the PC has the message, or with `OutOfReach` after `within_ms`: it then goes
    /// again by itself on every connection until the PC has it, once.
    pub async fn send(
        &self,
        thread_id: String,
        text: String,
        pictures: Vec<NewPicture>,
        within_ms: u64,
    ) -> Result<(), PhoneError> {
        let shared = self.shared.clone();
        self.run(async move {
            fits(&text, &pictures)?;
            let _need = shared.need();
            let sent = keep_message(&shared, To::Chat(thread_id), text, pictures)?;
            within(&shared, Duration::from_millis(within_ms), sent).await
        })
        .await
        .unwrap_or_else(|| Err(broken()))
    }

    /// Keeps a new session with its first message, and returns its chat at once. The PC makes the
    /// session on the connection there is or the next one, once.
    pub async fn start(
        &self,
        picks: SessionPicks,
        text: String,
        pictures: Vec<NewPicture>,
    ) -> Result<String, PhoneError> {
        let shared = self.shared.clone();
        self.run(async move {
            fits(&text, &pictures)?;
            let thread_id = Uuid::now_v7().to_string();
            let to = To::New(thread_id.clone(), Box::new(picks));
            // It is told of like any message nobody waits for.
            drop(keep_message(&shared, to, text, pictures)?);
            Ok(thread_id)
        })
        .await
        .unwrap_or_else(|| Err(broken()))
    }

    /// Connects if a message waits, and returns once none does; `false` when one still waits
    /// after `within_ms`.
    pub async fn deliver(&self, within_ms: u64) -> bool {
        let shared = self.shared.clone();
        self.run(async move {
            if !shared.lock().anything_waits() {
                return true;
            }
            let _need = shared.need();
            let gone = shared.until(|state| (!state.anything_waits()).then_some(()));
            timeout(Duration::from_millis(within_ms), gone)
                .await
                .is_ok()
        })
        .await
        .unwrap_or_default()
    }

    /// What a new session can start with, as the PC last said.
    pub fn saved_start_options(&self) -> Option<StartOptions> {
        saved::load_start(&self.shared.dir)
    }

    pub async fn start_options(&self) -> Result<StartOptions, PhoneError> {
        let Reply::StartOptions(options) = self.call(Request::StartOptions {}).await? else {
            return Err(broken());
        };
        let _disk = self
            .shared
            .disk
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // Not into the folder of a pairing that ended meanwhile.
        if self.shared.lock().pairing.is_some() {
            saved::put_start(&self.shared.dir, &options);
        }
        Ok(options)
    }

    /// The chat's messages its page does not show yet, oldest first.
    pub fn waiting_messages(&self, thread_id: &str) -> Vec<WaitingMessage> {
        self.shared.lock().waiting_messages(thread_id)
    }

    /// Takes a message that `can_change` out of the chat, to be written anew.
    pub fn take_back(&self, send_id: &str) -> Option<TakenBack> {
        self.shared.with(|state| state.take_back(send_id))
    }

    /// A picture in a chat, kept on the phone once it has come.
    pub async fn picture(
        &self,
        thread_id: String,
        picture_id: String,
    ) -> Result<Vec<u8>, PhoneError> {
        let shared = self.shared.clone();
        self.run(async move {
            if let Some(kept) = saved::load_picture(&shared.dir, &picture_id) {
                return Ok(kept);
            }
            let mut picture = Vec::new();
            loop {
                let request = Request::Picture {
                    thread_id: thread_id.clone(),
                    picture_id: picture_id.clone(),
                    at: picture.len() as u64,
                };
                let Reply::Picture { size, data } = call(&shared, request).await? else {
                    return Err(broken());
                };
                let part = BASE64.decode(data).map_err(|_| broken())?;
                let ends = part.is_empty();
                picture.extend(part);
                if picture.len() as u64 >= size {
                    break;
                }
                if ends {
                    return Err(broken());
                }
            }
            let _disk = shared.disk.lock().unwrap_or_else(PoisonError::into_inner);
            // Not into the folder of a pairing that ended meanwhile.
            if shared.lock().pairing.is_some() {
                saved::put_picture(&shared.dir, &picture_id, &picture);
            }
            Ok(picture)
        })
        .await
        .unwrap_or_else(|| Err(broken()))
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
            within(&shared, PATIENCE, done.ok_or(PhoneError::NotPaired)?).await
        })
        .await
        .unwrap_or_else(|| Err(broken()))
    }

    /// Tells the PC if it can be reached within 3 seconds, then forgets everything. `false` when
    /// the PC does not know, and so keeps this phone on its list.
    pub async fn unpair(&self) -> bool {
        let (shared, goodbye_within) = (self.shared.clone(), self.goodbye);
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
                told = timeout(goodbye_within, either).await.unwrap_or(false);
            }
            shared.forget(epoch);
            told
        })
        .await
        .unwrap_or(false)
    }

    pub async fn call(&self, request: Request) -> Result<Reply, PhoneError> {
        let shared = self.shared.clone();
        self.run(async move { call(&shared, request).await })
            .await
            .unwrap_or_else(|| Err(broken()))
    }

    pub async fn act(&self, request: Request) -> Result<(), PhoneError> {
        self.call(request).await.map(|_| ())
    }

    /// Runs on the phone's own threads, whichever thread asks. `None` if it panicked.
    pub async fn run<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
    ) -> Option<T> {
        self.runtime.spawn(work).await.ok()
    }
}

/// Whether one message can carry it all.
fn fits(text: &str, pictures: &[NewPicture]) -> Result<(), PhoneError> {
    let size: usize = pictures.iter().map(|picture| picture.data.len()).sum();
    let message = if pictures.len() > MOST_PICTURES || size > MOST_PICTURE_BYTES {
        "Those pictures are too big to send at once."
    } else if text.len() > MOST_TEXT {
        "That message is too long to send."
    } else {
        return Ok(());
    };
    Err(PhoneError::Failed {
        message: message.into(),
    })
}

enum To {
    Chat(String),
    /// A chat of a session that is not there yet.
    New(String, Box<SessionPicks>),
}

/// Keeps the message, on disk first, and starts it on its way.
fn keep_message(
    shared: &Shared,
    to: To,
    text: String,
    pictures: Vec<NewPicture>,
) -> Result<oneshot::Receiver<Result<(), PhoneError>>, PhoneError> {
    let (thread_id, title, project, start) = match to {
        To::Chat(thread_id) => {
            let (title, project) = shared.chat_names(&thread_id);
            (thread_id, title, project, None)
        }
        To::New(thread_id, picks) => {
            let session = NewSession {
                session_id: Uuid::now_v7().to_string(),
                thread_id: thread_id.clone(),
                project_id: picks.project_id,
                worktree: picks.worktree,
                issue: picks.issue,
                model: picks.model,
                effort: picks.effort,
                mode: picks.mode,
            };
            (thread_id, NEW_SESSION.into(), picks.project, Some(session))
        }
    };
    // Held throughout, so that the saver does not take the pictures for left ones.
    let _disk = shared.disk.lock().unwrap_or_else(PoisonError::into_inner);
    if shared.lock().pairing.is_none() {
        return Err(PhoneError::NotPaired);
    }
    let mut sent = Vec::new();
    let mut bytes = Vec::new();
    for picture in pictures {
        let picture_id = Uuid::now_v7().to_string();
        saved::put_outgoing(&shared.dir, &picture_id, &picture.data).map_err(|err| {
            PhoneError::Failed {
                message: format!("The picture could not be kept: {err}"),
            }
        })?;
        sent.push(SentPicture {
            picture_id,
            media_type: picture.media_type,
            size: picture.data.len() as u64,
        });
        bytes.push(picture.data);
    }
    let message = SavedMessage {
        send_id: Uuid::now_v7().to_string(),
        thread_id,
        text,
        pictures: sent,
        at_ms: shared.now_ms(),
        title,
        project,
        tried_ms: None,
        start,
        refused: None,
    };
    Ok(shared.with(|state| state.keep_message(message, bytes)))
}

/// Asks the PC once, on the connection there is or the next one.
async fn call(shared: &Arc<Shared>, request: Request) -> Result<Reply, PhoneError> {
    let patience = match &request {
        Request::Fork { .. } => FORK_PATIENCE,
        _ => LONG_PATIENCE,
    };
    if shared.lock().pairing.is_none() {
        return Err(PhoneError::NotPaired);
    }
    let _need = shared.need();
    let link = timeout(PATIENCE, shared.until(|state| state.link.clone()));
    let link = link.await.map_err(|_| shared.lock().out_of_reach())?;
    let (tx, rx) = oneshot::channel();
    link.ask(request, What::Call(tx));
    within(shared, patience, rx).await
}

async fn log_gone(shared: &Shared) {
    let gone = shared.until(|state| (!state.log_can_go()).then_some(()));
    let _ = timeout(LAST_LOG, gone).await;
}

async fn within<T>(
    shared: &Shared,
    limit: Duration,
    answer: oneshot::Receiver<Result<T, PhoneError>>,
) -> Result<T, PhoneError> {
    match timeout(limit, answer).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) | Err(_) => Err(shared.lock().out_of_reach()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_device_that_goes_leaves_the_door() {
        let dir = tempfile::tempdir().unwrap();
        let door = Arc::new(Door::new(iroh::SecretKey::generate(), true));
        let own = Own {
            push_key: vec![0; 32],
            app: serde_json::from_value(serde_json::json!({
                "bundle_id": "app", "team_id": "team", "apple": "test", "version": "1",
            }))
            .unwrap(),
            clock: Arc::new(std::time::SystemTime::now),
            far: watch::channel(false).1,
            goodbye: Duration::ZERO,
            door: door.clone(),
            runtime: Handle::current(),
            stir: watch::Sender::new(()),
            several: Arc::default(),
        };
        let device = Device::new(dir.path().into(), &own).unwrap();
        let place = device.driver.place;
        door.open(place).await.unwrap();
        door.connected(place, true).await;
        assert!(door.is_open().await);
        device.finish();
        while door.is_open().await {
            task::yield_now().await;
        }
        door.open(place + 1).await.unwrap();
        door.suspect().await;
        assert!(!door.is_open().await, "one that went counts as connected");
    }
}
