//! What runs inside the iPhone app: the link to the PC, what is kept while it is away, and
//! the answers that have not reached it yet. It also builds and tests on Windows.

mod all;
mod asks;
mod chat;
mod compacting;
mod demo;
mod device;
mod door;
mod drive;
mod files;
mod home;
mod link;
mod live;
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
use std::time::{Duration, Instant, SystemTime};

use feresa_phone_protocol::{
    AppInfo, ChangedFile, ChatPage, Diff, LogLevel, Look, OpenIssue, PageAct, PcFolders, PushSetup,
    Reply, Request,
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
use state::{Clock, State};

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

    /// A notification said which device a chat is on, which may not be on Home yet. `at_ms` is
    /// when it came, without one now.
    pub fn is_on(&self, thread_id: String, device: String, at_ms: Option<i64>) {
        safely(|| self.all.said(thread_id, device, at_ms));
    }

    pub fn home(&self) -> HomeView {
        safely(|| self.all.home()).unwrap_or_default()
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
        safely(|| self.all.with_page(&thread_id).shared.saved_chat(&thread_id)).flatten()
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
        self.each(Device::to_front);
    }

    /// The app left the front: each connection goes once no answer is on its way, nor the log to
    /// a device that is near.
    pub fn rest(&self) {
        self.each(Device::rest);
    }

    /// Writes a line to the log that goes to every device. Ids, sizes, times and states, never
    /// what a chat says, a command, a key or a token. `at_ms` is for something that happened
    /// earlier.
    pub fn log(&self, level: LogLevel, part: String, text: String, at_ms: Option<i64>) {
        self.change_all(|state| {
            state.log.add(at_ms, level, &part, &text);
            state.log_to_disk();
        });
    }

    /// Off also forgets what waits. `version` goes with every line from here on.
    pub fn keep_log(&self, on: bool, version: String) {
        self.change_all(|state| state.keep_log(on, version.clone()));
    }

    /// Returns when nothing of the log can go to a device any more, within 2 seconds.
    pub async fn finish_log(&self) {
        let every = self.all.every();
        join_all(every.iter().map(|device| device.finish_log())).await;
    }

    pub fn close_chat(&self, thread_id: String) {
        self.change_all(|state| state.close_chat(&thread_id));
    }

    /// Answers no device has confirmed, the ones on their way included.
    pub fn unsent(&self) -> Vec<UnsentAnswer> {
        self.of_every(|state| state.unsent())
    }

    /// Connects to every device a message waits for, and returns once none does; `false` when one
    /// still waits after `within_ms`.
    pub async fn deliver(&self, within_ms: u64) -> bool {
        let end = Instant::now() + Duration::from_millis(within_ms);
        let every = self.all.every();
        loop {
            let left = end.saturating_duration_since(Instant::now()).as_millis() as u64;
            let gone = join_all(every.iter().map(|device| device.deliver(left))).await;
            if !gone.into_iter().all(|gone| gone) {
                return false;
            }
            // One can have gone to a device that was done before.
            if !every.iter().any(|it| it.shared.lock().anything_waits()) {
                return true;
            }
        }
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
        self.of_every(|state| state.waiting_messages(&thread_id))
    }

    /// Takes a message that `can_change` out of the chat, to be written anew.
    pub fn take_back(&self, send_id: String) -> Option<TakenBack> {
        let back = |device: Arc<Device>| {
            // Held so that the saver does not take the videos for left ones.
            let _disk = lock(&device.shared.disk);
            let mut back = device.shared.with(|state| state.take_back(&send_id))?;
            files::hand_back(&device.shared.dir, &send_id, &mut back.videos);
            Some(back)
        };
        safely(|| self.all.every().into_iter().find_map(back)).flatten()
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

    /// Has a held command read again after that failed.
    pub async fn check_held(&self, thread_id: String, item_id: String) -> Result<(), PhoneError> {
        let device = self.all.with_page(&thread_id);
        device.act(Request::CheckHeld { thread_id, item_id }).await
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

    /// Turns to a terminal or a web page, in place of what was looked at before, or away from it
    /// all. It is asked for again on each connection, and only told while the app is on screen.
    pub fn look(&self, at: Option<Look>) {
        safely(|| {
            let there = at.as_ref().map(|at| self.all.with_page(at.thread_id()));
            for device in self.all.every() {
                let here = there.as_ref().is_some_and(|it| Arc::ptr_eq(it, &device));
                let at = at.clone().filter(|_| here);
                device.shared.with(|state| state.look(at));
            }
        });
    }

    /// Opens a terminal in the chat's session; answers its id.
    pub async fn start_terminal(
        &self,
        thread_id: String,
        cols: u16,
        rows: u16,
    ) -> Result<String, PhoneError> {
        let device = self.all.with_page(&thread_id);
        let request = Request::StartTerminal {
            thread_id,
            cols,
            rows,
        };
        match device.call(request).await? {
            Reply::Terminal { terminal_id } => Ok(terminal_id),
            _ => Err(broken()),
        }
    }

    /// Deletes a session that is safe to remove; answers what of it stays, in words for the
    /// owner. `OutOfReach` may come after it was deleted.
    pub async fn delete_session(&self, session_id: String) -> Result<Option<String>, PhoneError> {
        if self.all.paired().is_empty() {
            return Err(PhoneError::NotPaired);
        }
        let Some(device) = self.all.with_session(&session_id) else {
            return Ok(None);
        };
        let of = session_id.clone();
        match device.call(Request::DeleteSession { session_id }).await? {
            Reply::Deleted { note } => {
                let left = self.all.leftovers(&of, &device).into_iter();
                let left = left.map(|name| {
                    format!(
                        "Its files from before it moved are still on {name}. Delete them there."
                    )
                });
                let notes: Vec<String> = note.into_iter().chain(left).collect();
                Ok((!notes.is_empty()).then(|| notes.join("\n")))
            }
            _ => Err(broken()),
        }
    }

    /// Types into a terminal, keys as a terminal sends them. Calls that follow each other without
    /// waiting may arrive in another order.
    pub async fn type_in_terminal(
        &self,
        thread_id: String,
        terminal_id: String,
        data: String,
    ) -> Result<(), PhoneError> {
        let device = self.all.with_page(&thread_id);
        let request = Request::TerminalInput {
            thread_id,
            terminal_id,
            data,
        };
        device.act(request).await
    }

    pub async fn end_terminal(
        &self,
        thread_id: String,
        terminal_id: String,
    ) -> Result<(), PhoneError> {
        let device = self.all.with_page(&thread_id);
        let request = Request::EndTerminal {
            thread_id,
            terminal_id,
        };
        device.act(request).await
    }

    /// Opens a page in the chat's session; answers its id.
    pub async fn open_page(&self, thread_id: String, url: String) -> Result<String, PhoneError> {
        let device = self.all.with_page(&thread_id);
        match device.call(Request::OpenPage { thread_id, url }).await? {
            Reply::Page { page_id } => Ok(page_id),
            _ => Err(broken()),
        }
    }

    /// Calls that follow each other without waiting may arrive in another order.
    pub async fn use_page(
        &self,
        thread_id: String,
        page_id: String,
        act: PageAct,
    ) -> Result<(), PhoneError> {
        let device = self.all.with_page(&thread_id);
        let request = Request::UsePage {
            thread_id,
            page_id,
            act: Box::new(act),
        };
        device.act(request).await
    }

    /// Has the page's device keep a copy of this file, for `PageReply::Files`; answers its id. The
    /// page asked for it on this connection, so one that breaks off is not gone on with.
    ///
    /// The files of a folder go one by one under one id of the caller's own, a UUID in small
    /// letters, each with the folders it lies in, from the given one on.
    pub async fn give_page_file(
        &self,
        thread_id: String,
        path: String,
        name: String,
        folder: Option<String>,
        folders: Vec<String>,
    ) -> Result<String, PhoneError> {
        let device = self.all.with_page(&thread_id);
        files::give_to_page(&device, path.into(), &name, folder, &folders).await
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
        self.change_all(|state| state.files.into = Some(PathBuf::from(&folder)));
    }

    /// Calls it off if it is not over, and takes it off the list. What has come stays.
    pub fn drop_transfer(&self, id: String) {
        self.change_all(|state| state.drop_transfer(&id));
    }

    /// Takes all that went well off the list. The files stay where they are.
    pub fn clear_transfers(&self) {
        self.change_all(State::clear_done);
    }

    /// The app has done with what came all it wanted to.
    pub fn took_in(&self, id: String) {
        self.change_all(|state| state.took_in(&id));
    }

    /// While on, files go on moving with the app off the screen.
    pub fn keep_moving(&self, on: bool) {
        self.each(|device| device.keep_moving(on));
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
        let key: [u8; 32] = key
            .try_into()
            .map_err(|_| failed("The phone's key is not 32 bytes."))?;
        if push_key.len() != 32 {
            return Err(failed("The push key is not 32 bytes."));
        }
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("feresa-phone")
            .enable_all()
            .build()
            .map_err(failed)?;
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
        let all = All::new(PathBuf::from(dir), own).map_err(failed)?;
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

    fn of_every<T>(&self, list: impl Fn(&State) -> Vec<T>) -> Vec<T> {
        let of_one = |device: Arc<Device>| list(&device.shared.lock());
        safely(|| self.all.every().into_iter().flat_map(of_one).collect()).unwrap_or_default()
    }

    fn each(&self, change: impl Fn(&Device)) {
        safely(|| self.all.each(change));
    }

    fn change_all(&self, change: impl Fn(&mut State)) {
        self.each(|device| device.shared.with(&change));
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

fn failed(why: impl ToString) -> PhoneError {
    PhoneError::Failed {
        message: why.to_string(),
    }
}

fn broken() -> PhoneError {
    failed("Something went wrong in Feresa. Try again.")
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
        all.pass_old_copies();
        all.place_messages();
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
        for (device, news) in &told {
            let live = &news.live;
            let state = device.shared.lock();
            let held = state.live.as_ref();
            let terminals = held.filter(|_| live.view).and_then(|it| it.terminals());
            let pages = held.filter(|_| live.view).and_then(|it| it.pages());
            let picture = held.filter(|_| live.picture).map(|it| it.picture());
            drop(state);
            if let Some(terminals) = terminals {
                safely(|| listener.terminals_changed(terminals));
            }
            if let Some(pages) = pages {
                safely(|| listener.pages_changed(pages));
            }
            if let Some(picture) = picture {
                safely(|| listener.picture_changed(picture));
            }
        }
        sleep(BETWEEN_NEWS).await;
    }
}
