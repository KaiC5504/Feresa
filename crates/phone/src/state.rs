//! Everything the phone knows, behind one lock that is held only for a moment. What the PC sends
//! is applied here, in the order it came; the listener and the disk are told afterwards.

mod answers;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use feresa_phone_protocol::{
    Answered, ChatPage, Event, Failure, HomeSession, LogLevel, NotifyTrouble, OtherDevice,
    PushSetup, Reply, Request, VERSION,
};
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;

use crate::all::Told;
use crate::chat::{Chat, ITEMS};
use crate::device::{Knows, Own};
use crate::drive::ADDRS;
use crate::files::Files;
use crate::link::{Link, What};
use crate::live::{Live, LiveNews};
use crate::log::Log;
use crate::messages::Outgoing;
use crate::saved::{self, Pairing, SavedAnswer, SavedHome, SavedPush, Unsaved};
use crate::{HomeView, LinkPath, LinkState, PhoneError, failed, home, lock};

/// An answer older than this no longer says what the owner wants now.
pub const KEPT_FOR_MS: i64 = 24 * 60 * 60 * 1000;
/// How long to wait when the PC says that something may work soon.
const SOON: Duration = Duration::from_secs(1);

pub type Clock = Arc<dyn Fn() -> SystemTime + Send + Sync>;
pub type Tell<T> = oneshot::Sender<Result<T, PhoneError>>;

/// Where something that must reach the PC stands on the present connection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Due {
    Now,
    After(Instant),
    Sent,
    Done,
}

impl Due {
    pub fn is_ready(self, now: Instant) -> bool {
        match self {
            Due::Now => true,
            Due::After(at) => at <= now,
            Due::Sent | Due::Done => false,
        }
    }
}

struct Kept {
    saved: SavedAnswer,
    due: Due,
    /// It may have reached the PC, so only the PC can say what came of it.
    sent: bool,
    waiters: Vec<Tell<Answered>>,
}

struct Push {
    saved: SavedPush,
    due: Due,
    /// Tells one setup from the next, so that a late reply does not confirm the wrong one.
    version: u64,
    waiters: Vec<Tell<()>>,
}

/// What the listener has not been told yet.
#[derive(Default, PartialEq)]
pub struct News {
    pub link: bool,
    pub home: bool,
    pub chats: Vec<String>,
    pub gone: Vec<String>,
    /// Answers nobody waits for any more, by chat and item, and why the PC would not take them.
    pub refused: Vec<(String, String, PhoneError)>,
    /// Messages the PC would not take, by chat, and why.
    pub unsent: Vec<(String, PhoneError)>,
    pub files: bool,
    /// Open chats of a pairing that ended.
    pub left: Vec<String>,
    /// The PC told which other devices there are.
    pub others: Option<Vec<OtherDevice>>,
    pub live: LiveNews,
}

pub struct State {
    pub pairing: Option<Pairing>,
    /// Counts pairings, so that work begun for one never touches the next.
    pub epoch: u64,
    pub link_state: LinkState,
    /// When the last connection was made.
    pub linked_ms: i64,
    pub link: Option<Arc<Link>>,
    /// The PC speaks a newer version than this phone.
    pc_is_newer: bool,
    pub news: News,
    pub unsaved: Unsaved,
    pub over: bool,
    /// The app is on screen.
    pub front: bool,
    /// Calls under way that want the connection whether or not the app is on screen.
    needs: u32,
    /// Counts the calls that should not wait for the next try to come by itself.
    pub nudges: u64,
    pub failures: u32,
    home: Vec<HomeSession>,
    /// When `home` was last true; while the PC tells it of every change that is now.
    seen_ms: Option<i64>,
    /// Sessions of `home` that are old copies, by the epoch of a newer one that was seen on another
    /// device.
    passed: HashMap<String, u64>,
    /// This connection has told Home, so `home` is how things are.
    home_told: bool,
    /// The PC could not be reached, and has not told Home since.
    pub off: bool,
    /// Since then, messages whose chat is on another device have gone there.
    placed: bool,
    chats: HashMap<String, Chat>,
    pub live: Option<Live>,
    outbox: Vec<Kept>,
    pub messages: Vec<Outgoing>,
    push: Option<Push>,
    pushes: u64,
    pub notify_trouble: Option<NotifyTrouble>,
    pub log: Log,
    pub files: Files,
    clock: Clock,
    /// The phone is paired with other devices too.
    several: Arc<AtomicBool>,
}

pub struct Shared {
    state: Mutex<State>,
    /// The saver waits on this.
    pub unsaved: Condvar,
    changed: watch::Sender<()>,
    /// As `changed`, for all devices together.
    stir: watch::Sender<()>,
    /// Held while the files change; taken before `state`.
    pub disk: Mutex<()>,
    pub dir: PathBuf,
}

impl Shared {
    pub fn new(dir: PathBuf, own: &Own) -> Self {
        Self {
            state: Mutex::new(State::new(&dir, own)),
            unsaved: Condvar::new(),
            changed: watch::Sender::new(()),
            stir: own.stir.clone(),
            disk: Mutex::new(()),
            dir,
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Changes the state and wakes whoever waits for what changed.
    pub fn with<R>(&self, change: impl FnOnce(&mut State) -> R) -> R {
        let result = change(&mut self.lock());
        self.unsaved.notify_one();
        self.changed.send_replace(());
        self.stir.send_replace(());
        result
    }

    /// What the last pairing left goes at once: the saver would do it later, and take what is sent
    /// first under this one along.
    pub fn pair(&self, pairing: Pairing) {
        let _disk = lock(&self.disk);
        saved::erase(&self.dir);
        self.with(|state| {
            state.pair(pairing);
            state.unsaved.forget = false;
        });
    }

    /// Ends the pairing begun as `epoch`. Its files go first: once the app hears of this it may
    /// open the same folder anew.
    pub fn forget(&self, epoch: u64) {
        let _disk = lock(&self.disk);
        if self.lock().epoch != epoch {
            return;
        }
        saved::erase(&self.dir);
        self.with(|state| {
            if state.epoch == epoch {
                state.forget();
                state.log.clear();
                state.unsaved = Unsaved::default();
            }
        });
    }

    /// Waits until `find` finds something in the state.
    pub async fn until<T>(&self, find: impl Fn(&mut State) -> Option<T>) -> T {
        let mut changed = self.changed.subscribe();
        loop {
            changed.mark_unchanged();
            if let Some(found) = find(&mut self.lock()) {
                return found;
            }
            if changed.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }

    /// Keeps the connection wanted until dropped, and has it tried for at once.
    pub fn need(self: &Arc<Self>) -> Need {
        self.with(|state| {
            state.needs += 1;
            state.nudges += 1;
        });
        Need(self.clone())
    }

    /// The chat's page as last seen, from memory or from disk.
    pub fn saved_chat(&self, thread_id: &str) -> Option<ChatPage> {
        let held = self
            .lock()
            .chats
            .get(thread_id)
            .map(|chat| chat.page.clone());
        held.flatten()
            .or_else(|| saved::load_chat(&self.dir, thread_id))
            .or_else(|| self.lock().page_to_start(thread_id))
    }

    /// The title and project of a chat, as far as they are known.
    pub fn chat_names(&self, thread_id: &str) -> (String, String) {
        if let Some(page) = self.saved_chat(thread_id) {
            return (page.title, page.project);
        }
        let state = self.lock();
        let session = state.home.iter().find(|one| one.thread_id == thread_id);
        session
            .map(|one| (one.title.clone(), one.project.clone()))
            .unwrap_or_default()
    }
}

pub struct Need(Arc<Shared>);

impl Drop for Need {
    fn drop(&mut self) {
        self.0.with(|state| state.needs -= 1);
    }
}

fn is_below(session: &HomeSession, newest: u64) -> bool {
    home::epoch(session).is_some_and(|epoch| epoch < newest)
}

pub fn ms(at: SystemTime) -> i64 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

impl State {
    fn new(dir: &Path, own: &Own) -> Self {
        let saved = saved::load(dir);
        let now_ms = ms((own.clock)());
        let paired = saved.pairing.is_some();
        let mut state = Self {
            linked_ms: now_ms,
            link_state: match paired {
                true => LinkState::Connecting,
                false => LinkState::Unpaired,
            },
            pairing: saved.pairing,
            epoch: 0,
            link: None,
            pc_is_newer: false,
            news: News::default(),
            unsaved: Unsaved::default(),
            over: false,
            front: false,
            needs: 0,
            nudges: 0,
            failures: 0,
            home: Vec::new(),
            seen_ms: None,
            passed: HashMap::new(),
            home_told: false,
            off: false,
            placed: false,
            chats: HashMap::new(),
            live: None,
            outbox: Vec::new(),
            messages: Vec::new(),
            push: saved.push.map(|saved| Push {
                saved,
                due: Due::Now,
                version: 0,
                waiters: Vec::new(),
            }),
            pushes: 0,
            notify_trouble: None,
            log: Log::new(&saved.log, own.app.version.clone(), own.clock.clone()),
            files: Files::default(),
            clock: own.clock.clone(),
            several: own.several.clone(),
        };
        // Without its PC, what a pairing left behind belongs to nobody.
        if paired {
            state.files = Files::new(saved.files, dir);
            state.home = saved.home.sessions;
            state.seen_ms = saved.home.seen_ms;
            state.off = saved.home.off;
            state.passed = saved.home.passed;
            home::sort(&mut state.home);
            state.outbox = saved
                .outbox
                .into_iter()
                .filter(|kept| now_ms - kept.at_ms < KEPT_FOR_MS)
                .map(|saved| Kept {
                    saved,
                    due: Due::Now,
                    sent: false,
                    waiters: Vec::new(),
                })
                .collect();
            state.messages = saved
                .messages
                .into_iter()
                .map(|(message, pictures)| Outgoing::new(message, pictures))
                .collect();
            state.match_videos();
        }
        state
    }

    pub fn now_ms(&self) -> i64 {
        ms((self.clock)())
    }

    pub fn wants(&self, epoch: u64) -> bool {
        self.epoch == epoch && self.pairing.is_some() && (self.front || self.needs > 0)
    }

    pub fn set_link_state(&mut self, link_state: LinkState) {
        if self.link_state != link_state {
            self.note(LogLevel::Info, "link", &format!("{link_state:?}"));
            self.link_state = link_state;
            if link_state == LinkState::Away && !self.off {
                self.off = true;
                self.unsaved.home = true;
            }
            self.news.link = true;
            self.news.home = true;
        }
    }

    /// Writes a line to the log. Never what a chat says, a command, a key or a token.
    pub fn note(&mut self, level: LogLevel, part: &str, text: &str) {
        self.log.add(None, level, part, text);
        self.log_to_disk();
    }

    /// Off also forgets what waits. `version` goes with every line from here on.
    pub fn keep_log(&mut self, on: bool, version: String) {
        self.log.set(on, version);
        self.log_to_disk();
    }

    /// At once: the last lines before a crash are the ones that tell of it.
    pub fn log_to_disk(&mut self) {
        self.unsaved.log = true;
        self.unsaved.urgent = true;
    }

    /// Something of the log is still to go to a PC that is near.
    pub fn log_can_go(&self) -> bool {
        !self.log.is_empty() && self.log.due() != Due::Done && self.is_near()
    }

    fn is_near(&self) -> bool {
        let link = self.link.as_ref();
        matches!(self.link_state, LinkState::Connected { .. })
            && link
                .and_then(|link| link.path())
                .is_some_and(|(path, _)| path == LinkPath::SameNetwork)
    }

    /// All but whether the chat is on disk.
    pub fn knows(&self, thread_id: &str) -> Knows {
        if self.is_open(thread_id)
            || !self.waiting_messages(thread_id).is_empty()
            || self.links_to(thread_id).next().is_some()
        {
            Knows::Holds
        } else if self.lists(thread_id).is_some() {
            Knows::Listed
        } else {
            Knows::Nothing
        }
    }

    /// The session on Home that says it has the chat.
    fn lists(&self, thread_id: &str) -> Option<&HomeSession> {
        self.home.iter().find(|one| {
            one.thread_id == thread_id || one.asks.iter().any(|ask| ask.thread_id == thread_id)
        })
    }

    /// The pages held that link to this chat, which are of chats beside it in its session.
    fn links_to(&self, thread_id: &str) -> impl Iterator<Item = &ChatPage> {
        let pages = self.chats.values().filter_map(|chat| chat.page.as_ref());
        pages.filter(move |page| {
            let about = page.about.as_ref();
            about.is_some_and(|about| about.chats.iter().any(|it| it.thread_id == thread_id))
        })
    }

    /// The session a chat is in, as far as Home or a page held here says.
    pub fn session_of(&self, thread_id: &str) -> Option<String> {
        if let Some(session) = self.lists(thread_id) {
            return Some(session.session_id.clone());
        }
        let own = self
            .chats
            .get(thread_id)
            .and_then(|chat| chat.page.as_ref());
        let page = own.or_else(|| self.links_to(thread_id).next())?;
        Some(page.session_id.clone())
    }

    pub fn told(&self) -> Told {
        Told {
            current: self.is_current(),
            seen_ms: self.seen(),
        }
    }

    /// The key of the device; empty without a pairing.
    pub fn device_id(&self) -> String {
        let pairing = self.pairing.as_ref();
        pairing.map(|it| it.pc.clone()).unwrap_or_default()
    }

    pub fn is_open(&self, thread_id: &str) -> bool {
        self.chats.get(thread_id).is_some_and(|chat| chat.open)
    }

    /// Another device, by its key `from`, told of this one.
    pub fn hear_of(&mut self, told: &OtherDevice, from: &str) {
        let is_away = !matches!(self.link_state, LinkState::Connected { .. });
        let Some(pairing) = &mut self.pairing else {
            return;
        };
        let before = pairing.clone();
        if let Some(via) = &mut pairing.via
            && !via.iter().any(|it| it == from)
        {
            via.push(from.to_owned());
        }
        // One that is connected says these things itself, and its address in use leads.
        if is_away {
            pairing.name.clone_from(&told.name);
            pairing.laptop = told.laptop;
            pairing.relay = told.relay.clone().or(pairing.relay.take());
            for addr in told.addrs.iter().rev() {
                if !pairing.addrs.contains(addr) {
                    let at = pairing.addrs.len().min(1);
                    pairing.addrs.insert(at, addr.clone());
                }
            }
            pairing.addrs.truncate(ADDRS);
        }
        if *pairing != before {
            self.unsaved.pairing = true;
            self.news.home = true;
        }
    }

    /// Forgets those that told of this device but the ones to `keep`; `false` when that leaves
    /// none, and its code was not read here.
    pub fn keep_tellers(&mut self, keep: impl Fn(&String) -> bool) -> bool {
        let Some(via) = self.pairing.as_mut().and_then(|it| it.via.as_mut()) else {
            return true;
        };
        let before = via.len();
        via.retain(keep);
        self.unsaved.pairing |= via.len() != before;
        !via.is_empty()
    }

    pub fn home_view(&self) -> HomeView {
        HomeView {
            sessions: self.counting().cloned().collect(),
            link: self.link_state,
            pc_name: self
                .pairing
                .as_ref()
                .map(|pairing| pairing.name.clone())
                .unwrap_or_default(),
            seen_ms: self.seen(),
            current: self.is_current(),
            waiting: self.all_waiting(),
            ..HomeView::default()
        }
    }

    pub fn is_current(&self) -> bool {
        self.home_told && matches!(self.link_state, LinkState::Connected { .. })
    }

    /// With several devices, a message waits until it is known which one its chat is on: this one
    /// would refuse it if that is another.
    pub fn seeks_places(&self) -> bool {
        !self.placed && self.several.load(Ordering::Relaxed)
    }

    /// Home is told, but the messages are not placed by it.
    pub fn is_to_place(&self) -> bool {
        self.home_told && !self.placed
    }

    pub fn placed(&mut self) {
        self.placed = true;
        self.send_due();
    }

    pub fn seen(&self) -> Option<i64> {
        match self.is_current() {
            true => Some(self.now_ms()),
            false => self.seen_ms,
        }
    }

    pub fn home(&self) -> &[HomeSession] {
        &self.home
    }

    /// The sessions of Home but for old copies.
    pub fn counting(&self) -> impl Iterator<Item = &HomeSession> {
        let sessions = self.home.iter();
        sessions.filter(|session| !self.passed.contains_key(&session.session_id))
    }

    /// Passes over the copies older than `newest` says; `true` when that is news. Not one the PC
    /// says now that it has: a move that failed ends so.
    pub fn pass_copies_below(&mut self, newest: &HashMap<String, u64>) -> bool {
        let current = self.is_current();
        let mut more = false;
        for session in &self.home {
            let Some(newest) = newest.get(&session.session_id) else {
                continue;
            };
            if is_below(session, *newest) && !(current && session.moved_to.is_none()) {
                let before = self.passed.insert(session.session_id.clone(), *newest);
                more |= before != Some(*newest);
            }
        }
        self.unsaved.home |= more;
        more
    }

    pub fn count_all_copies(&mut self) {
        self.unsaved.home |= !self.passed.is_empty();
        self.passed.clear();
    }

    /// The page of a chat the listener follows.
    pub fn open_page(&self, thread_id: &str) -> Option<ChatPage> {
        let chat = self.chats.get(thread_id).filter(|chat| chat.open)?;
        chat.page.clone()
    }

    /// Another PC, or the same one again: nothing of the old pairing stays but the push setup,
    /// which is the phone's own.
    pub fn pair(&mut self, pairing: Pairing) {
        let push = self.push.take();
        // What was logged while there was no PC tells how the pairing went.
        if self.pairing.is_some() {
            self.log.clear();
        }
        self.forget();
        self.log.write_anew();
        self.unsaved.log = true;
        self.push = push.map(|mut push| {
            push.saved.confirmed = false;
            push.due = Due::Now;
            push
        });
        self.pairing = Some(pairing);
        self.unsaved.pairing = true;
        self.unsaved.push = true;
        self.failures = 0;
        self.set_link_state(LinkState::Connecting);
    }

    pub fn forget(&mut self) {
        self.epoch += 1;
        self.pairing = None;
        self.link = None;
        self.home.clear();
        self.seen_ms = None;
        self.passed.clear();
        self.home_told = false;
        self.off = false;
        self.notify_trouble = None;
        for kept in self.outbox.drain(..) {
            tell(kept.waiters, &Err(PhoneError::NotPaired));
        }
        self.messages.clear();
        self.files.clear();
        self.news.files = true;
        for (thread_id, chat) in self.chats.drain() {
            if chat.open {
                self.news.left.push(thread_id);
            }
            tell(chat.waiters, &Err(PhoneError::NotPaired));
        }
        if let Some(push) = self.push.take() {
            tell(push.waiters, &Err(PhoneError::NotPaired));
        }
        self.live = None;
        self.unsaved = Unsaved {
            forget: true,
            urgent: true,
            ..Unsaved::default()
        };
        self.news.home = true;
        self.set_link_state(LinkState::Unpaired);
    }

    /// A new connection, whose `Hello` is on its way: everything the PC must have or tell again.
    pub fn link_up(&mut self, link: Arc<Link>) {
        let now_ms = self.now_ms();
        for kept in &mut self.outbox {
            kept.due = Due::Now;
        }
        if let Some(push) = self.push.as_mut().filter(|push| !push.saved.confirmed) {
            push.due = Due::Now;
        }
        for chat in self.chats.values_mut().filter(|chat| chat.open) {
            chat.due = Due::Now;
        }
        if let Some(live) = &mut self.live {
            live.due = Due::Now;
        }
        self.link = Some(link);
        self.pc_is_newer = false;
        self.log.link_up();
        self.home_told = false;
        self.placed = false;
        self.drop_old_answers(now_ms);
        self.start_messages(now_ms);
        self.send_due();
        self.ask(Request::WatchHome {}, What::Home);
        self.ask(Request::WatchFiles {}, What::Offered);
        self.ask(Request::WatchDevices {}, What::Devices);
        self.ask(Request::WatchNotify {}, What::Notify);
    }

    /// `last_ms` is when the PC was surely still there.
    pub fn link_down(&mut self, last_ms: i64) {
        self.link = None;
        self.files_unlinked();
        if matches!(self.link_state, LinkState::Connected { .. }) {
            if std::mem::take(&mut self.home_told) {
                self.seen_ms = self.seen_ms.max(Some(last_ms));
            }
            self.unsaved.home = true;
            self.set_link_state(LinkState::Connecting);
        }
    }

    pub fn ask(&self, request: Request, what: What) {
        if let Some(link) = &self.link {
            link.ask(request, what);
        }
    }

    /// When the next thing that had to wait is due.
    pub fn next_due(&self) -> Option<Instant> {
        self.link.as_ref()?;
        let kept = self.outbox.iter().map(|kept| kept.due);
        let push = self.push.iter().map(|push| push.due);
        let chats = self.chats.values().map(|chat| chat.due);
        let live = self.live.iter().map(|live| live.due);
        kept.chain(push)
            .chain(chats)
            .chain(live)
            .chain(self.messages_due())
            .chain([self.log.due()])
            .filter_map(|due| match due {
                Due::After(at) => Some(at),
                _ => None,
            })
            .min()
    }

    /// Answers go first: an agent waits for them.
    pub fn send_due(&mut self) {
        let Some(link) = self.link.clone() else {
            return;
        };
        let now = Instant::now();
        let ready = |due: Due| due.is_ready(now);
        for kept in &mut self.outbox {
            if ready(kept.due) {
                kept.due = Due::Sent;
                kept.sent = true;
                let SavedAnswer {
                    answer_id,
                    thread_id,
                    item_id,
                    answer,
                    ..
                } = kept.saved.clone();
                let what = What::Answer(answer_id.clone());
                let request = Request::Answer {
                    answer_id,
                    thread_id,
                    item_id,
                    answer,
                };
                link.ask(request, what);
            }
        }
        if let Some(push) = self.push.as_mut().filter(|push| ready(push.due)) {
            push.due = Due::Sent;
            let request = Request::SetPush {
                push: push.saved.setup.clone(),
            };
            link.ask(request, What::Push(push.version));
        }
        let to_start: Vec<String> = self
            .chats
            .keys()
            .filter(|thread_id| self.is_to_start(thread_id))
            .cloned()
            .collect();
        for (thread_id, chat) in &mut self.chats {
            if to_start.contains(thread_id) {
                continue;
            }
            // The PC counts a chat it sends as read, and with the app away nobody reads it.
            let looked_at = self.front || chat.waiters.iter().any(|waiter| !waiter.is_closed());
            if looked_at && ready(chat.due) {
                chat.due = Due::Sent;
                let request = Request::OpenChat {
                    thread_id: thread_id.clone(),
                    items: chat.items(),
                };
                link.ask(request, What::Chat(thread_id.clone()));
            }
        }
        if let Some(live) = self
            .live
            .as_mut()
            .filter(|live| self.front && ready(live.due))
        {
            live.due = Due::Sent;
            let at = Some(live.look.clone());
            link.ask(Request::Look { at }, What::Look(live.look.clone()));
        }
        self.send_messages(&link);
        if ready(self.log.due()) {
            if self.is_near() {
                let lines = self.log.batch();
                link.ask(Request::Log { lines }, What::Log);
            } else {
                self.log.wait();
            }
        }
    }

    // Push

    pub fn set_push(&mut self, setup: PushSetup) -> oneshot::Receiver<Result<(), PhoneError>> {
        let (tx, rx) = oneshot::channel();
        self.pushes += 1;
        let mut waiters = self.push.take().map_or_else(Vec::new, |push| push.waiters);
        waiters.push(tx);
        self.push = Some(Push {
            saved: SavedPush {
                setup,
                confirmed: false,
            },
            due: Due::Now,
            version: self.pushes,
            waiters,
        });
        self.unsaved.push = true;
        self.unsaved.urgent = true;
        self.send_due();
        rx
    }

    // Chats

    /// `saved` is used only when nothing newer is held.
    pub fn open_chat(
        &mut self,
        thread_id: &str,
        saved: Option<ChatPage>,
    ) -> oneshot::Receiver<Result<(), PhoneError>> {
        let (tx, rx) = oneshot::channel();
        let chat = self
            .chats
            .entry(thread_id.to_owned())
            .or_insert_with(|| Chat::new(saved));
        chat.open = true;
        chat.waiters.push(tx);
        if chat.due != Due::Sent {
            chat.due = Due::Now;
        }
        let held = chat.page.as_ref().map(|page| page.rows.len());
        let text = format!("open {thread_id}, rows held: {held:?}");
        self.note(LogLevel::Info, "chat", &text);
        self.send_due();
        rx
    }

    /// The app left the front: its open chats are asked for again once it is back.
    pub fn leave_chats(&mut self) {
        let mut left = Vec::new();
        for (thread_id, chat) in self.chats.iter_mut().filter(|(_, chat)| chat.open) {
            chat.due = Due::Now;
            chat.leave();
            left.push(thread_id.clone());
        }
        for thread_id in left {
            self.ask(Request::CloseChat { thread_id }, What::Nothing);
        }
    }

    pub fn close_chat(&mut self, thread_id: &str) {
        let Some(chat) = self.chats.get_mut(thread_id).filter(|chat| chat.open) else {
            return;
        };
        chat.close();
        self.drop_shown_messages(thread_id);
        self.note(LogLevel::Info, "chat", &format!("close {thread_id}"));
        add_chat(&mut self.unsaved.chats, thread_id);
        self.unsaved.urgent = true;
        let request = Request::CloseChat {
            thread_id: thread_id.to_owned(),
        };
        self.ask(request, What::Nothing);
    }

    pub fn follow(&mut self, thread_id: &str, at_end: bool) {
        if let Some(chat) = self.chats.get_mut(thread_id) {
            chat.follows = at_end;
        }
    }

    pub fn wrote_back(&mut self, thread_id: &str) {
        if let Some(chat) = self.chats.get_mut(thread_id) {
            chat.read_all();
        }
    }

    /// Asks for earlier rows; `None` when there are none.
    pub fn older(
        &mut self,
        thread_id: &str,
    ) -> Result<Option<oneshot::Receiver<Result<(), PhoneError>>>, PhoneError> {
        let chat = self.chats.get(thread_id).filter(|chat| chat.open);
        let chat = chat.ok_or(PhoneError::NotFound)?;
        let link = self.link.as_ref().ok_or_else(|| self.out_of_reach())?;
        let before = match chat.first_item() {
            None => return Err(self.out_of_reach()),
            Some(0) => return Ok(None),
            Some(before) => before,
        };
        let (tx, rx) = oneshot::channel();
        let request = Request::OlderRows {
            thread_id: thread_id.to_owned(),
            before,
            items: ITEMS,
        };
        link.ask(
            request,
            What::Older {
                thread_id: thread_id.to_owned(),
                before,
                tell: tx,
            },
        );
        Ok(Some(rx))
    }

    fn chat_gone(&mut self, thread_id: &str) {
        if let Some(chat) = self.chats.remove(thread_id) {
            tell(chat.waiters, &Err(PhoneError::NotFound));
        }
        self.note(LogLevel::Info, "chat", &format!("gone {thread_id}"));
        add_chat(&mut self.unsaved.chats, thread_id);
        self.news.gone.push(thread_id.to_owned());
    }

    /// Changes an open chat; one whose page does not fit the change is asked for again.
    fn change_chat(&mut self, thread_id: &str, change: impl FnOnce(&mut Chat) -> bool) {
        let Some(chat) = self.chats.get_mut(thread_id).filter(|chat| chat.open) else {
            return;
        };
        if change(chat) {
            add_chat(&mut self.news.chats, thread_id);
            add_chat(&mut self.unsaved.chats, thread_id);
        } else if chat.due == Due::Done {
            chat.due = Due::Now;
            let text = format!("out of step, asked again {thread_id}");
            self.note(LogLevel::Warn, "chat", &text);
            self.send_due();
        }
    }

    // What the PC says

    pub fn take_event(&mut self, event: Event) {
        match event {
            Event::Home { changed, removed } => {
                self.home.retain(|have| {
                    !removed.contains(&have.session_id)
                        && changed.iter().all(|new| new.session_id != have.session_id)
                });
                self.home.extend(changed);
                self.home_changed();
            }
            Event::Rows {
                thread_id,
                after,
                rows,
            } => {
                let front = self.front;
                self.change_chat(&thread_id, |chat| {
                    let watched = front && chat.follows;
                    chat.take_rows(after.as_deref(), rows, watched)
                });
                self.drop_shown_messages(&thread_id);
                self.drop_settled_answers();
            }
            Event::Append {
                thread_id,
                row_id,
                text,
            } => self.change_chat(&thread_id, |chat| chat.append(&row_id, &text)),
            Event::Worked {
                thread_id,
                row_id,
                worked,
            } => self.change_chat(&thread_id, |chat| chat.set_worked(&row_id, worked)),
            Event::ChatMark {
                thread_id,
                title,
                mark,
            } => self.change_chat(&thread_id, |chat| {
                if let Some(page) = &mut chat.page {
                    page.title = title;
                    page.mark = mark;
                }
                true
            }),
            Event::ChatGone { thread_id } => self.chat_gone(&thread_id),
            Event::ChatAbout { thread_id, about } => self.change_chat(&thread_id, |chat| {
                if let Some(page) = &mut chat.page {
                    page.about = Some(about);
                }
                true
            }),
            Event::Offered { files } => self.take_offer(files),
            Event::Devices { devices } => self.news.others = Some(devices),
            Event::Notify { trouble } => self.take_trouble(trouble),
            live => self.take_live(live),
        }
    }

    fn take_trouble(&mut self, trouble: Option<NotifyTrouble>) {
        if self.notify_trouble != trouble {
            self.notify_trouble = trouble;
            self.news.home = true;
            let (level, text) = match trouble {
                Some(why) => (LogLevel::Warn, format!("the PC cannot notify: {why:?}")),
                None => (LogLevel::Info, "the PC can notify".to_owned()),
            };
            self.note(level, "push", &text);
        }
    }

    fn home_changed(&mut self) {
        // One that left the PC stays on its Home as it was.
        let home = &self.home;
        self.passed.retain(|id, newest| {
            let said = home.iter().find(|session| session.session_id == *id);
            said.is_some_and(|it| it.moved_to.is_some() && is_below(it, *newest))
        });
        home::sort(&mut self.home);
        self.news.home = true;
        self.unsaved.home = true;
        self.drop_settled_answers();
    }

    /// `false` when the connection is of no use after this reply.
    #[must_use]
    pub fn take_reply(&mut self, what: What, reply: Reply, path: LinkPath) -> bool {
        let failed = match &reply {
            Reply::Failed { code, message } => Some((*code, self.failure(*code, message))),
            _ => None,
        };
        let soon = match failed {
            Some((Failure::Unavailable, _)) => Some(Due::After(Instant::now() + SOON)),
            _ => None,
        };
        if let Some((code, error)) = &failed
            && !matches!(what, What::Log)
        {
            let text = format!("{} failed: {code:?}, {}", what.name(), error.name());
            self.note(LogLevel::Warn, "link", &text);
        }
        let failed = failed.map(|(_, error)| error);
        match (what, reply) {
            (
                What::Hello,
                Reply::Welcome {
                    version,
                    pc_name,
                    laptop,
                    ..
                },
            ) => {
                self.pc_is_newer = version > VERSION;
                if let Some(pairing) = &mut self.pairing
                    && (&pairing.name, pairing.laptop) != (&pc_name, laptop)
                {
                    pairing.name = pc_name;
                    pairing.laptop = laptop;
                    self.unsaved.pairing = true;
                    self.news.home = true;
                }
                self.set_link_state(LinkState::Connected { path });
                self.log.hurry();
                self.send_due();
            }
            (What::Home, Reply::Home { sessions }) => {
                self.note(
                    LogLevel::Info,
                    "home",
                    &format!("told, sessions: {}", sessions.len()),
                );
                self.home = sessions;
                self.home_told = true;
                self.off = false;
                self.home_changed();
            }
            (What::Hello | What::Home, _) => return false,
            (What::Chat(thread_id), Reply::Chat { page }) => {
                let (rows, first) = (page.rows.len(), page.first_item);
                let text = format!("page {thread_id}, rows: {rows}, first item: {first}");
                let level = match rows {
                    0 => LogLevel::Warn,
                    _ => LogLevel::Info,
                };
                self.note(level, "chat", &text);
                if let Some(chat) = self.chats.get_mut(&thread_id) {
                    chat.take_page(ChatPage {
                        thread_id: thread_id.clone(),
                        ..page
                    });
                    if chat.due == Due::Sent {
                        chat.due = Due::Done;
                    }
                    tell(std::mem::take(&mut chat.waiters), &Ok(()));
                    add_chat(&mut self.news.chats, &thread_id);
                    add_chat(&mut self.unsaved.chats, &thread_id);
                    self.drop_taken_messages(&thread_id);
                    self.drop_settled_answers();
                }
            }
            (What::Chat(thread_id), _) => {
                let error = failed.unwrap_or_else(|| self.odd());
                if error == PhoneError::NotFound {
                    self.chat_gone(&thread_id);
                } else if let Some(chat) = self.chats.get_mut(&thread_id).filter(|chat| chat.open) {
                    chat.due = soon.unwrap_or(Due::Done);
                    if soon.is_none() {
                        tell(std::mem::take(&mut chat.waiters), &Err(error));
                    }
                }
            }
            (
                What::Older {
                    thread_id,
                    before,
                    tell,
                },
                reply,
            ) => {
                let result = match reply {
                    Reply::Chat { page } => {
                        self.change_chat(&thread_id, |chat| {
                            chat.take_older(before, page);
                            true
                        });
                        Ok(())
                    }
                    _ => Err(failed.unwrap_or_else(|| self.odd())),
                };
                let _ = tell.send(result);
            }
            (What::Answer(answer_id), Reply::Answered(answered)) => {
                self.settle(&answer_id, Ok(answered));
            }
            (What::Answer(answer_id), _) => match soon {
                Some(due) => {
                    let of_it = |kept: &&mut Kept| kept.saved.answer_id == answer_id;
                    if let Some(kept) = self.outbox.iter_mut().find(of_it) {
                        kept.due = due;
                    }
                }
                None => self.settle(&answer_id, Err(failed.unwrap_or_else(|| self.odd()))),
            },
            (What::Message(send_id), reply) => {
                self.message_replied(&send_id, &reply, soon, failed);
            }
            (What::Call(tell), reply) => {
                let _ = tell.send(failed.map_or(Ok(reply), Err));
            }
            (What::Push(version), reply) => {
                let error = failed.unwrap_or_else(|| self.odd());
                let same = |push: &&mut Push| push.version == version;
                if let Some(push) = self.push.as_mut().filter(same) {
                    match (reply, soon) {
                        (_, Some(due)) => push.due = due,
                        (Reply::Done {}, _) => {
                            push.due = Due::Done;
                            push.saved.confirmed = true;
                            self.unsaved.push = true;
                            tell(std::mem::take(&mut push.waiters), &Ok(()));
                        }
                        _ => tell(std::mem::take(&mut push.waiters), &Err(error)),
                    }
                }
            }
            (What::Log, Reply::Done {}) => {
                self.log.confirmed();
                self.unsaved.log = true;
                self.send_due();
            }
            (What::Log, _) => self.log.not_taken(soon.is_some()),
            (What::Unpair(tell), reply) => {
                let _ = tell.send(matches!(reply, Reply::Done {}));
            }
            (What::Offered, Reply::Offered { files }) => self.take_offer(files),
            (What::Devices, Reply::Devices { devices }) => self.news.others = Some(devices),
            (What::Notify, Reply::Notify { trouble }) => self.take_trouble(trouble),
            // One too old to say.
            (What::Notify, _) => self.take_trouble(None),
            (What::File(tell), reply) => {
                let _ = tell.send(reply);
            }
            (What::Dropped(id), _) => self.dropped(&id),
            (What::Look(look), Reply::Done {}) => self.look_replied(&look, None, None),
            (What::Look(look), _) => {
                let error = failed.unwrap_or_else(|| self.odd());
                self.look_replied(&look, soon, Some(error));
            }
            (What::Offered | What::Devices | What::Nothing, _) => {}
        }
        true
    }

    /// What the owner calls the device, once there are several to tell apart.
    pub fn called(&self) -> Option<String> {
        let pairing = self.pairing.as_ref()?;
        let several = self.several.load(Ordering::Relaxed);
        several.then(|| pairing.name.clone())
    }

    pub fn out_of_reach(&self) -> PhoneError {
        let device = self.called();
        PhoneError::OutOfReach { device }
    }

    pub fn too_old(&self) -> PhoneError {
        let device = self.called();
        PhoneError::UpdatePc { device }
    }

    /// A reply that does not fit what was asked.
    pub fn odd(&self) -> PhoneError {
        let device = self.called();
        let device = device.as_deref().unwrap_or("Your PC");
        failed(format!("{device} answered something else than was asked."))
    }

    fn failure(&self, code: Failure, message: &str) -> PhoneError {
        match code {
            Failure::NotFound => PhoneError::NotFound,
            Failure::Unsupported if self.pc_is_newer => PhoneError::UpdatePhone,
            Failure::Unsupported => self.too_old(),
            Failure::Unavailable | Failure::Other => failed(message),
        }
    }

    // What the saver writes

    pub fn home_to_save(&self) -> SavedHome {
        SavedHome {
            sessions: self.home.clone(),
            seen_ms: self.seen(),
            off: self.off,
            passed: self.passed.clone(),
        }
    }

    pub fn outbox_to_save(&self) -> Vec<SavedAnswer> {
        self.outbox.iter().map(|kept| kept.saved.clone()).collect()
    }

    pub fn push_to_save(&self) -> Option<SavedPush> {
        self.push.as_ref().map(|push| push.saved.clone())
    }

    /// `None` when the chat is gone from the PC.
    pub fn chat_to_save(&self, thread_id: &str) -> Option<ChatPage> {
        self.chats.get(thread_id)?.to_save()
    }

    /// Closed chats that are on disk need no memory.
    pub fn drop_closed_chats(&mut self) {
        let unsaved = &self.unsaved.chats;
        self.chats
            .retain(|thread_id, chat| chat.open || unsaved.contains(thread_id));
    }
}

impl News {
    pub fn any(&self) -> bool {
        *self != Self::default()
    }
}

/// Adds a chat to those there is news of, or that are to be saved, once.
pub fn add_chat(chats: &mut Vec<String>, thread_id: &str) {
    if !chats.iter().any(|id| id == thread_id) {
        chats.push(thread_id.to_owned());
    }
}

pub fn tell<T: Clone>(waiters: Vec<Tell<T>>, result: &Result<T, PhoneError>) {
    for waiter in waiters {
        let _ = waiter.send(result.clone());
    }
}
