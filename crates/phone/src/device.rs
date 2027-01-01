//! One of the owner's devices: the pairing with it, what is kept of it, and its connection.

use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use feresa_phone_protocol::{
    AppInfo, PushSetup, Reply, Request,
    card::{self, Card},
};
use tokio::runtime::Handle;
use tokio::sync::{oneshot, watch};
use tokio::task::{self, AbortHandle};
use tokio::time::timeout;

use crate::door::Door;
use crate::drive::Driver;
use crate::link::What;
use crate::messages::SavedMessage;
use crate::saved;
use crate::state::{Clock, Need, Shared};
use crate::{LinkState, PairedDevice, PhoneError, broken, files, for_ever, lock};

/// How long a call waits for the device when the caller does not say.
pub const PATIENCE: Duration = Duration::from_secs(10);
/// A changed file can take git a while to compare.
const LONG_PATIENCE: Duration = Duration::from_secs(30);
/// A session of its own gets a copy of the whole repository, which goes again with it.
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
    /// Its session is on Home, but counts where it is now.
    Listed,
    /// Seen there once.
    Saw,
    /// It is open, a message for it waits, or an open chat links to it.
    Holds,
}

impl Device {
    /// Reads what is saved in `dir`.
    pub fn new(dir: PathBuf, own: &Own) -> std::io::Result<Arc<Self>> {
        std::fs::create_dir_all(&dir)?;
        let shared = Arc::new(Shared::new(dir, own));
        let saving = shared.clone();
        let saver = std::thread::Builder::new()
            .name("feresa-save".into())
            .spawn(move || saved::keep_saving(&saving))?;
        let driver = Arc::new(Driver {
            shared: shared.clone(),
            own: own.clone(),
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
        let driving = lock(&self.driving).take();
        if let Some(driving) = driving {
            driving.abort();
            let driver = self.driver.clone();
            // Only once it has stopped, or it could come in again.
            self.runtime.spawn(async move {
                let _ = driving.await;
                driver.own.door.leave(driver.place).await;
            });
        }
        let mut saver = lock(&self.saver);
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
        let state = self.shared.lock();
        let pairing = state.pairing.as_ref()?;
        Some(PairedDevice {
            id: pairing.pc.clone(),
            name: pairing.name.clone(),
            laptop: pairing.laptop,
            link: state.link_state,
            current: state.is_current(),
            seen_ms: state.seen(),
            off: state.off,
            notify_trouble: state.notify_trouble,
        })
    }

    pub fn knows(&self, thread_id: &str) -> Knows {
        let known = self.shared.lock().knows(thread_id);
        let on_disk = || saved::load_chat(&self.shared.dir, thread_id).is_some();
        match known {
            Knows::Nothing | Knows::Listed if on_disk() => Knows::Saw,
            known => known,
        }
    }

    /// Forgets those that told of this device but the ones to `keep`; `false` when that leaves
    /// none, and its code was not read here.
    pub fn keep_tellers(&self, keep: impl Fn(&String) -> bool) -> bool {
        self.shared.with(|state| state.keep_tellers(keep))
    }

    /// Ends the pairing without a word to the device, and deletes what is kept of it.
    pub fn forget(&self) {
        let epoch = self.shared.lock().epoch;
        self.shared.forget(epoch);
    }

    /// What the app told every device holds for one that comes later too.
    pub fn take_after(&self, first: &Device) {
        let state = first.shared.lock();
        let (front, on) = (state.front, state.log.on);
        let (version, into) = (state.log.version.clone(), state.files.into.clone());
        drop(state);
        self.shared.with(|state| {
            state.keep_log(on, version);
            state.files.into = into;
        });
        let moves = lock(&first.moving).is_some();
        self.keep_moving(moves);
        if front {
            self.to_front();
        }
    }

    pub fn keep_moving(&self, on: bool) {
        let need = on.then(|| self.shared.need());
        let before = std::mem::replace(&mut *lock(&self.moving), need);
        drop(before);
    }

    /// Has `to` send a message that this device cannot have yet. It is on disk there before it goes
    /// here; `false` when it could not be kept there.
    pub fn hand_over(&self, to: &Device, mut message: SavedMessage) -> bool {
        let (from, to) = (&self.shared, &to.shared);
        // Both, so that no saver drops what is copied, or saves that it is gone here too early.
        let _disks = (lock(&from.disk), lock(&to.disk));
        if from.lock().over || to.lock().over || to.lock().pairing.is_none() {
            return false;
        }
        message.handed_over += 1;
        let (pictures, videos) = {
            let state = from.lock();
            let send_id = &message.send_id;
            (state.pictures_of(send_id), state.videos_anew(send_id))
        };
        for (picture, bytes) in message.pictures.iter().zip(&pictures) {
            if saved::put_outgoing(&to.dir, &picture.picture_id, bytes).is_err() {
                return false;
            }
        }
        let (mut files, mut messages) = {
            let state = to.lock();
            (state.files.to_save(), state.messages_to_save())
        };
        if let Some(videos) = &videos {
            files.kept.push(videos.clone());
            if files::copy_videos(&from.dir, &to.dir, videos).is_err()
                || !saved::put_files(&to.dir, &files)
            {
                return false;
            }
        }
        messages.push(message.clone());
        messages.sort_by_key(|message| message.at_ms);
        if !saved::put_messages(&to.dir, &messages) {
            return false;
        }
        from.with(|from| {
            to.with(|to| match from.give_away(&message.send_id) {
                Some(outgoing) => {
                    if let Some(videos) = videos {
                        to.take_over_videos(videos);
                    }
                    to.take_over(outgoing, message);
                }
                // What was just written there is to go again.
                None => {
                    to.unsaved.messages = true;
                    to.unsaved.files = true;
                    to.unsaved.urgent = true;
                }
            });
        });
        true
    }

    /// What the Live card shows for the Home held now; `name` is the device's, when there are several.
    pub fn card(&self, name: Option<&str>) -> Option<Card> {
        card::content(self.shared.lock().home(), name)
    }

    /// Pairs with the PC whose code was read; answers its name.
    pub async fn pair(&self, code: String, name: String) -> Result<String, PhoneError> {
        let driver = self.driver.clone();
        self.attempt(|_| async move { driver.pair(&code, name).await })
            .await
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
            state.look_away();
            state.unsaved.home |= state.pairing.is_some();
            state.unsaved.urgent = true;
        });
    }

    /// Returns when nothing of the log can go to the PC any more, within 2 seconds.
    pub async fn finish_log(&self) {
        let shared = self.shared.clone();
        self.run(async move { log_gone(&shared).await }).await;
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

    /// Connects if need be. Kept, and sent again on each connection until the PC has it; also
    /// when there is no PC yet.
    pub async fn set_push(&self, push: PushSetup) -> Result<(), PhoneError> {
        self.attempt(|shared| async move {
            let _need = shared.need();
            let done = shared.with(|state| {
                let done = state.set_push(push);
                state.pairing.is_some().then_some(done)
            });
            within(&shared, PATIENCE, done.ok_or(PhoneError::NotPaired)?).await
        })
        .await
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
        self.attempt(|shared| async move { call(&shared, request).await })
            .await
    }

    pub async fn act(&self, request: Request) -> Result<(), PhoneError> {
        self.call(request).await.map(|_| ())
    }

    /// As `run`, for work that can fail by itself too.
    pub async fn attempt<T, F>(&self, work: impl FnOnce(Arc<Shared>) -> F) -> Result<T, PhoneError>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, PhoneError>> + Send + 'static,
    {
        let done = self.run(work(self.shared.clone())).await;
        done.unwrap_or_else(|| Err(broken()))
    }

    /// Runs on the phone's own threads, whichever thread asks. `None` if it panicked.
    pub async fn run<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
    ) -> Option<T> {
        self.runtime.spawn(work).await.ok()
    }
}

/// Asks the PC once, on the connection there is or the next one.
pub async fn call(shared: &Arc<Shared>, request: Request) -> Result<Reply, PhoneError> {
    let patience = match &request {
        Request::Fork { .. } | Request::DeleteSession { .. } => FORK_PATIENCE,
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

pub async fn within<T>(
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
    use feresa_phone_protocol::Look;

    use super::*;
    use crate::state::Due;

    fn own(door: &Arc<Door>) -> Own {
        Own {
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
        }
    }

    #[tokio::test]
    async fn an_answer_from_before_the_app_was_left_does_not_settle_what_is_looked_at() {
        let dir = tempfile::tempdir().unwrap();
        let door = Arc::new(Door::new(iroh::SecretKey::generate(), true));
        let shared = Shared::new(dir.path().into(), &own(&door));
        let look = Look::Terminal {
            thread_id: "chat".into(),
            terminal_id: None,
        };
        let mut state = shared.lock();
        state.look(Some(look.clone()));
        state.live.as_mut().unwrap().due = Due::Sent;
        state.look_away();
        state.look_replied(&look, None, None);
        assert_eq!(state.live.as_ref().unwrap().due, Due::Now);

        state.live.as_mut().unwrap().due = Due::Sent;
        state.look_replied(&look, None, None);
        assert_eq!(state.live.as_ref().unwrap().due, Due::Done);
    }

    #[tokio::test]
    async fn a_device_that_goes_leaves_the_door() {
        let dir = tempfile::tempdir().unwrap();
        let door = Arc::new(Door::new(iroh::SecretKey::generate(), true));
        let own = own(&door);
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
