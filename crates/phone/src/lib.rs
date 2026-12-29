//! What runs inside the iPhone app: the link to the PC, what is kept while it is away, and
//! the answers that have not reached it yet. It also builds and tests on Windows.

mod all;
mod chat;
mod compacting;
mod demo;
mod device;
mod door;
mod drive;
mod files;
mod home;
mod link;
mod log;
mod messages;
mod saved;
mod state;
mod turn_back;
mod turns;
mod view;

use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use feresa_phone_protocol::{
    Answer, Answered, AppInfo, ChangedFile, ChatPage, Diff, LogLevel, OpenIssue, PcFolders,
    PushSetup, Reply, Request, StartOptions,
};
use futures_util::FutureExt;
use futures_util::future::join_all;
use iroh::SecretKey;
use tokio::runtime::Runtime;
use tokio::sync::watch;
use tokio::time::sleep;

use all::All;
use device::{Device, Own};
use door::Door;
use state::Clock;

pub use compacting::*;
pub use demo::{Demo, demo};
pub use turns::*;
pub use view::*;

uniffi::setup_scaffolding!();

const GOODBYE: Duration = Duration::from_secs(3);
/// The listener is told at most this often; what changes in between is told as one.
const BETWEEN_NEWS: Duration = Duration::from_millis(33);

/// 32 random bytes, for the phone's own key or its push key.
#[uniffi::export]
pub fn new_key() -> Vec<u8> {
    SecretKey::generate().to_bytes().to_vec()
}

#[derive(uniffi::Object)]
pub struct Phone {
    all: Arc<All>,
    /// Only empty while the phone is being dropped.
    runtime: Option<Runtime>,
}

/// How tests stand in for the world around the phone.
#[doc(hidden)]
pub struct Surroundings {
    /// Without relays and lookups, by the addresses in the code alone.
    pub local: bool,
    pub clock: Clock,
    /// While set, a PC next to the phone counts as reached over the internet.
    pub far: watch::Receiver<bool>,
    /// How long unpairing tries to tell the PC.
    pub goodbye: Duration,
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
            far: watch::channel(false).1,
            goodbye: GOODBYE,
        };
        let phone = || Self::within(surroundings, dir, key, push_key, app, listener);
        safely(phone).unwrap_or_else(|| Err(broken()))
    }

    pub fn is_paired(&self) -> bool {
        safely(|| !self.all.paired().is_empty()).unwrap_or_default()
    }

    /// Those the phone is paired with, the one whose code was read first.
    pub fn devices(&self) -> Vec<PairedDevice> {
        safely(|| self.all.devices()).unwrap_or_default()
    }

    /// The device a chat is on.
    pub fn device_of(&self, thread_id: String) -> Option<PairedDevice> {
        safely(|| self.all.with_page(&thread_id).view()).flatten()
    }

    /// A notification said which device a chat is on, which may not be on Home yet.
    pub fn is_on(&self, thread_id: String, device: String) {
        safely(|| self.all.said(thread_id, device));
    }

    pub fn home(&self) -> HomeView {
        safely(|| self.all.home()).unwrap_or(HomeView {
            sessions: Vec::new(),
            on: Default::default(),
            devices: Vec::new(),
            link: LinkState::Connecting,
            pc_name: String::new(),
            seen_ms: None,
            current: false,
            waiting: Vec::new(),
        })
    }

    /// What the Live card of each device shows for the Home held now.
    pub fn cards(&self) -> Vec<DeviceCard> {
        let cards = || {
            let paired = self.all.paired();
            let several = paired.len() > 1;
            let one = |device: &Arc<Device>| {
                let PairedDevice { id, name, .. } = device.view()?;
                let card = device.card(several.then_some(name.as_str()));
                Some(DeviceCard { device: id, card })
            };
            paired.iter().filter_map(one).collect()
        };
        safely(cards).unwrap_or_default()
    }

    /// The chat as last seen, for the time until its device has sent it.
    pub fn saved_chat(&self, thread_id: String) -> Option<ChatPage> {
        safely(|| self.all.with_page(&thread_id).saved_chat(&thread_id)).flatten()
    }

    /// Pairs with the PC whose code was read; answers its name. The other devices that PC is
    /// paired with follow by themselves.
    pub async fn pair(&self, code: String, name: String) -> Result<String, PhoneError> {
        let name = self.all.first().pair(code, name).await?;
        safely(|| self.all.drop_all_but_first());
        Ok(name)
    }

    /// The app came to the front: connect, and keep trying until `rest`. Returns at once.
    pub async fn connect(&self) {
        safely(|| {
            for device in self.all.set_front(true) {
                device.to_front();
            }
        });
    }

    /// The app left the front: each connection goes once no answer is on its way, nor the log to
    /// a device that is near.
    pub fn rest(&self) {
        safely(|| {
            for device in self.all.set_front(false) {
                device.rest();
            }
        });
    }

    /// Writes a line to the log that goes to every device. Ids, sizes, times and states, never
    /// what a chat says, a command, a key or a token. `at_ms` is for something that happened
    /// earlier.
    pub fn log(&self, level: LogLevel, part: String, text: String, at_ms: Option<i64>) {
        safely(|| {
            for device in self.all.every() {
                device.log(level, &part, &text, at_ms);
            }
        });
    }

    /// Off also forgets what waits. `version` goes with every line from here on.
    pub fn keep_log(&self, on: bool, version: String) {
        safely(|| self.all.set_log(on, &version));
    }

    /// Returns when nothing of the log can go to a device any more, within 2 seconds.
    pub async fn finish_log(&self) {
        let every = self.all.every();
        join_all(every.iter().map(|device| device.finish_log())).await;
    }

    /// The chat's last rows; it then stays up to date through `chat_changed` until `close_chat`,
    /// also when this fails because its device is out of reach.
    pub async fn open_chat(&self, thread_id: String) -> Result<ChatPage, PhoneError> {
        self.all.with_chat(&thread_id).open_chat(thread_id).await
    }

    /// The whole page of an open chat, with earlier rows added in front.
    pub async fn older(&self, thread_id: String) -> Result<ChatPage, PhoneError> {
        self.all.with_page(&thread_id).older(thread_id).await
    }

    pub fn close_chat(&self, thread_id: String) {
        safely(|| {
            for device in self.all.every() {
                device.close_chat(&thread_id);
            }
        });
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
        let device = self.all.with_chat(&thread_id);
        device.answer(thread_id, item_id, answer, within_ms).await
    }

    /// Answers no device has confirmed, the ones on their way included.
    pub fn unsent(&self) -> Vec<UnsentAnswer> {
        self.of_every(|device| device.unsent())
    }

    /// Returns once the chat's device has the message, or with `OutOfReach` after `within_ms`: it
    /// then goes again by itself on every connection until the device has it, once.
    pub async fn send(
        &self,
        thread_id: String,
        text: String,
        pictures: Vec<NewPicture>,
        within_ms: u64,
    ) -> Result<(), PhoneError> {
        let device = self.all.with_chat(&thread_id);
        device.send(thread_id, text, pictures, within_ms).await
    }

    /// Keeps a new session with its first message, and returns its chat at once. The device makes
    /// the session on the connection there is or the next one, once.
    pub async fn start(
        &self,
        picks: SessionPicks,
        text: String,
        pictures: Vec<NewPicture>,
    ) -> Result<String, PhoneError> {
        let device = self.all.one(picks.device.as_deref())?;
        device.start(picks, text, pictures).await
    }

    /// Connects to every device a message waits for, and returns once none does; `false` when one
    /// still waits after `within_ms`.
    pub async fn deliver(&self, within_ms: u64) -> bool {
        let every = self.all.every();
        let gone = join_all(every.iter().map(|device| device.deliver(within_ms)));
        gone.await.into_iter().all(|gone| gone)
    }

    /// What a new session can start with, as the device last said.
    pub fn saved_start_options(&self, device: Option<String>) -> Option<StartOptions> {
        let saved = || self.all.one(device.as_deref()).ok()?.saved_start_options();
        safely(saved).flatten()
    }

    pub async fn start_options(&self, device: Option<String>) -> Result<StartOptions, PhoneError> {
        self.all.one(device.as_deref())?.start_options().await
    }

    /// The project's open issues that match.
    pub async fn issues(
        &self,
        device: Option<String>,
        project_id: String,
        query: String,
    ) -> Result<Vec<OpenIssue>, PhoneError> {
        let device = self.all.one(device.as_deref())?;
        match device.call(Request::Issues { project_id, query }).await? {
            Reply::Issues { issues } => Ok(issues),
            _ => Err(broken()),
        }
    }

    /// The chat's messages its page does not show yet, oldest first.
    pub fn waiting_messages(&self, thread_id: String) -> Vec<WaitingMessage> {
        self.of_every(|device| device.waiting_messages(&thread_id))
    }

    /// Takes a message that `can_change` out of the chat, to be written anew.
    pub fn take_back(&self, send_id: String) -> Option<TakenBack> {
        let every = || self.all.every();
        let back = || every().iter().find_map(|device| device.take_back(&send_id));
        safely(back).flatten()
    }

    /// Ends the agent's turn.
    pub async fn stop(&self, thread_id: String) -> Result<(), PhoneError> {
        let device = self.all.with_page(&thread_id);
        device.act(Request::Stop { thread_id }).await
    }

    pub async fn retry(&self, thread_id: String) -> Result<(), PhoneError> {
        let device = self.all.with_page(&thread_id);
        device.act(Request::Retry { thread_id }).await
    }

    pub async fn send_now(&self, thread_id: String, item_id: String) -> Result<(), PhoneError> {
        let device = self.all.with_page(&thread_id);
        device.act(Request::SendNow { thread_id, item_id }).await
    }

    pub async fn set_model(
        &self,
        thread_id: String,
        model: String,
        effort: Option<String>,
    ) -> Result<(), PhoneError> {
        let device = self.all.with_page(&thread_id);
        let request = Request::SetModel {
            thread_id,
            model,
            effort,
        };
        device.act(request).await
    }

    pub async fn set_mode(&self, thread_id: String, mode: String) -> Result<(), PhoneError> {
        let device = self.all.with_page(&thread_id);
        device.act(Request::SetMode { thread_id, mode }).await
    }

    /// The files the chat's session changed.
    pub async fn changes(&self, thread_id: String) -> Result<Vec<ChangedFile>, PhoneError> {
        let device = self.all.with_page(&thread_id);
        match device.call(Request::Changes { thread_id }).await? {
            Reply::Changes { files } => Ok(files),
            _ => Err(broken()),
        }
    }

    pub async fn diff(&self, thread_id: String, path: String) -> Result<Diff, PhoneError> {
        let device = self.all.with_page(&thread_id);
        match device.call(Request::Diff { thread_id, path }).await? {
            Reply::Diff { diff } => Ok(diff),
            _ => Err(broken()),
        }
    }

    /// A picture in a chat, kept on the phone once it has come.
    pub async fn picture(
        &self,
        thread_id: String,
        picture_id: String,
    ) -> Result<Vec<u8>, PhoneError> {
        let device = self.all.with_page(&thread_id);
        device.picture(thread_id, picture_id).await
    }

    /// Connects to every device if need be. Kept, and sent again on each connection until the
    /// device has it; also when there is no device yet. The card in `push` counts for none: `cards`
    /// has each device's own.
    pub async fn set_push(
        &self,
        push: PushSetup,
        cards: Vec<DeviceToken>,
    ) -> Result<(), PhoneError> {
        let every = self.all.every();
        let telling = every.iter().map(|device| {
            let own = cards.iter().find(|card| device.is(&card.device));
            let push = PushSetup {
                card: own.map(|own| own.card.clone()),
                ..push.clone()
            };
            device.set_push(push)
        });
        let told = join_all(telling).await;
        let paired = every.iter().zip(told);
        let mut told = paired.filter(|(device, _)| device.id().is_some());
        let Some((_, first)) = told.next() else {
            return Err(PhoneError::NotPaired);
        };
        told.fold(first, |so_far, (_, told)| so_far.and(told))
    }

    /// Tells every device that can be reached within 3 seconds, then forgets everything. `false`
    /// when none knows, and so they keep this phone on their lists; one that knows tells the rest.
    pub async fn unpair(&self) -> bool {
        let paired = self.all.paired();
        if paired.is_empty() {
            return self.all.first().unpair().await;
        }
        self.all.set_unpairing(true);
        let told = join_all(paired.iter().map(|device| device.unpair())).await;
        safely(|| {
            self.all.set_unpairing(false);
            self.all.clear_ended();
        });
        told.into_iter().any(|told| told)
    }

    /// Newest first.
    pub fn transfers(&self) -> Vec<Transfer> {
        safely(|| self.all.transfers()).unwrap_or_default()
    }

    /// Where files from any device go. None are fetched before this is called.
    pub fn receive_into(&self, folder: String) {
        safely(|| self.all.receive_into(&folder));
    }

    /// Takes the files in and sends them once those before them are through, into `folder` on the
    /// device or its Downloads; answers the transfer's id. It goes on by itself on every
    /// connection. With an `id`, a UUID, the same files handed over again are sent once.
    pub async fn send_files(
        &self,
        device: Option<String>,
        files: Vec<NewFile>,
        folder: Option<String>,
        id: Option<String>,
    ) -> Result<String, PhoneError> {
        let device = self.all.one(device.as_deref())?;
        device.send_files(files, folder, id).await
    }

    /// Calls it off if it is not over, and takes it off the list. What has come stays.
    pub fn drop_transfer(&self, id: String) {
        safely(|| {
            for device in self.all.every() {
                device.drop_transfer(&id);
            }
        });
    }

    /// The app has done with what came all it wanted to.
    pub fn took_in(&self, id: String) {
        safely(|| {
            for device in self.all.every() {
                device.took_in(&id);
            }
        });
    }

    /// While on, files go on moving with the app off the screen.
    pub fn keep_moving(&self, on: bool) {
        safely(|| self.all.keep_moving(on));
    }

    /// The folders in one of the device's, or in its Downloads.
    pub async fn folders(
        &self,
        device: Option<String>,
        path: Option<String>,
    ) -> Result<PcFolders, PhoneError> {
        let device = self.all.one(device.as_deref())?;
        match device.call(Request::Folders { path }).await? {
            Reply::Folders(folders) => Ok(folders),
            _ => Err(broken()),
        }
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
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("feresa-phone")
            .enable_all()
            .build()
            .map_err(|err| failed(err.to_string()))?;
        let door = Door::new(SecretKey::from_bytes(&key), surroundings.local);
        let own = Own {
            push_key,
            app,
            clock: surroundings.clock,
            far: surroundings.far,
            goodbye: surroundings.goodbye,
            door: Arc::new(door),
            runtime: runtime.handle().clone(),
            stir: watch::Sender::new(()),
            several: Arc::default(),
        };
        let stirred = own.stir.subscribe();
        let all = All::new(PathBuf::from(dir), own).map_err(|err| failed(err.to_string()))?;
        let all = Arc::new(all);
        runtime.spawn(for_ever({
            let all = all.clone();
            move || tell_news(all.clone(), stirred.clone(), listener.clone())
        }));
        Ok(Arc::new(Self {
            all,
            runtime: Some(runtime),
        }))
    }

    fn of_every<T>(&self, list: impl Fn(&Device) -> Vec<T>) -> Vec<T> {
        let every = || self.all.every();
        let all = || every().iter().flat_map(|device| list(device)).collect();
        safely(all).unwrap_or_default()
    }
}

/// Once this returns, everything is on disk.
impl Drop for Phone {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
        self.all.finish();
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

/// A panic in one call must not take every later one with it.
fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

async fn for_ever<F: Future<Output = ()>>(work: impl Fn() -> F) {
    loop {
        let _ = AssertUnwindSafe(work()).catch_unwind().await;
        sleep(Duration::from_secs(1)).await;
    }
}

/// One call at a time and with nothing locked, so the listener may call back into the phone.
async fn tell_news(all: Arc<All>, mut stirred: watch::Receiver<()>, listener: Arc<dyn Listener>) {
    loop {
        stirred.mark_unchanged();
        let (told, mut home) = all.take_news();
        if told.is_empty() && !home {
            if stirred.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
            continue;
        }
        for (device, news) in &told {
            if let Some(others) = &news.others {
                all.meet(device, others);
            }
        }
        all.clear_ended();
        let mut link = home;
        let mut files = home;
        for (_, news) in &told {
            home |= news.home;
            link |= news.link;
            files |= news.files;
        }
        let mut gone = all.take_left();
        gone.extend(told.iter().flat_map(|(_, news)| news.left.clone()));
        if all.paired().is_empty() {
            // Without any pairing the app leaves its chats by itself.
            gone.clear();
        }
        gone.extend(told.iter().flat_map(|(_, news)| news.gone.clone()));
        for thread_id in gone {
            safely(|| listener.chat_gone(thread_id));
        }
        if link {
            let link = all.link();
            safely(|| listener.link_changed(link));
        }
        for (_, news) in &told {
            for (thread_id, item_id, error) in &news.refused {
                let (thread_id, item_id) = (thread_id.clone(), item_id.clone());
                safely(|| listener.answer_refused(thread_id, item_id, error.clone()));
            }
            for (thread_id, error) in &news.unsent {
                safely(|| listener.message_refused(thread_id.clone(), error.clone()));
            }
        }
        if files {
            let transfers = all.transfers();
            safely(|| listener.transfers_changed(transfers));
        }
        if home {
            let home = all.home();
            safely(|| listener.home_changed(home));
        }
        for (device, news) in &told {
            for thread_id in &news.chats {
                let page = device.shared.lock().open_page(thread_id);
                if let Some(page) = page {
                    safely(|| listener.chat_changed(page));
                }
            }
        }
        sleep(BETWEEN_NEWS).await;
    }
}
