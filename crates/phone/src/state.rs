//! Everything the phone knows, behind one lock that is held only for a moment. What the PC sends
//! is applied here, in the order it came; the listener and the disk are told afterwards.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use feresa_phone_protocol::{
    Answer, Answered, AskState, ChatPage, Event, Failure, Group, HomeSession, LogLevel, Mark,
    PushSetup, Reply, Request, VERSION,
};
use tokio::sync::{oneshot, watch};
use tokio::time::Instant;
use uuid::Uuid;

use crate::chat::{Chat, ITEMS};
use crate::link::{Link, What};
use crate::log::{Log, Unwritten};
use crate::saved::{self, Pairing, Saved, SavedAnswer, SavedHome, SavedPush, Unsaved};
use crate::{HomeView, LinkPath, LinkState, PhoneError, UnsentAnswer, home};

/// An answer older than this no longer says what the owner wants now.
const KEPT_FOR_MS: i64 = 24 * 60 * 60 * 1000;
/// How long to wait when the PC says that something may work soon.
const SOON: Duration = Duration::from_secs(1);

pub type Clock = Arc<dyn Fn() -> SystemTime + Send + Sync>;
type Tell<T> = oneshot::Sender<Result<T, PhoneError>>;

/// Where something that must reach the PC stands on the present connection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Due {
    Now,
    After(Instant),
    Sent,
    Done,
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
#[derive(Default)]
pub struct News {
    pub link: bool,
    pub home: bool,
    pub chats: Vec<String>,
    pub gone: Vec<String>,
    /// Answers nobody waits for any more, by chat and item, and why the PC would not take them.
    pub refused: Vec<(String, String, PhoneError)>,
}

pub struct State {
    pub pairing: Option<Pairing>,
    /// Counts pairings, so that work begun for one never touches the next.
    pub epoch: u64,
    pub link_state: LinkState,
    pub link: Option<Arc<Link>>,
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
    /// This connection has told Home, so `home` is how things are.
    home_told: bool,
    chats: HashMap<String, Chat>,
    outbox: Vec<Kept>,
    push: Option<Push>,
    pushes: u64,
    pub log: Log,
}

pub struct Shared {
    state: Mutex<State>,
    /// The saver waits on this.
    pub unsaved: Condvar,
    changed: watch::Sender<()>,
    /// Held while the files change; taken before `state`.
    pub disk: Mutex<()>,
    pub clock: Clock,
    pub dir: PathBuf,
}

impl Shared {
    pub fn new(dir: PathBuf, clock: Clock, version: String) -> Self {
        let saved = saved::load(&dir);
        let log = Log::new(&saved.log, version, clock.clone());
        let state = State::new(saved, log, ms(clock()));
        Self {
            state: Mutex::new(state),
            unsaved: Condvar::new(),
            changed: watch::Sender::new(()),
            disk: Mutex::new(()),
            clock,
            dir,
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the state and wakes whoever waits for what changed.
    pub fn with<R>(&self, change: impl FnOnce(&mut State) -> R) -> R {
        let result = change(&mut self.lock());
        self.unsaved.notify_one();
        self.changed.send_replace(());
        result
    }

    /// Ends the pairing begun as `epoch`. Its files go first: once the app hears of this it may
    /// open the same folder anew.
    pub fn forget(&self, epoch: u64) {
        let _disk = self.disk.lock().unwrap_or_else(PoisonError::into_inner);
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

    pub fn now_ms(&self) -> i64 {
        ms((self.clock)())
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
    }
}

pub struct Need(Arc<Shared>);

impl Drop for Need {
    fn drop(&mut self) {
        self.0.with(|state| state.needs -= 1);
    }
}

pub fn ms(at: SystemTime) -> i64 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

impl State {
    fn new(saved: Saved, log: Log, now_ms: i64) -> Self {
        let paired = saved.pairing.is_some();
        let mut state = Self {
            link_state: match paired {
                true => LinkState::Connecting,
                false => LinkState::Unpaired,
            },
            pairing: saved.pairing,
            epoch: 0,
            link: None,
            news: News::default(),
            unsaved: Unsaved::default(),
            over: false,
            front: false,
            needs: 0,
            nudges: 0,
            failures: 0,
            home: Vec::new(),
            seen_ms: None,
            home_told: false,
            chats: HashMap::new(),
            outbox: Vec::new(),
            push: saved.push.map(|saved| Push {
                saved,
                due: Due::Now,
                version: 0,
                waiters: Vec::new(),
            }),
            pushes: 0,
            log,
        };
        // Without its PC, what a pairing left behind belongs to nobody.
        if paired {
            state.home = saved.home.sessions;
            state.seen_ms = saved.home.seen_ms;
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
        }
        state
    }

    pub fn wants(&self, epoch: u64) -> bool {
        self.epoch == epoch && self.pairing.is_some() && (self.front || self.needs > 0)
    }

    pub fn set_link_state(&mut self, link_state: LinkState) {
        if self.link_state != link_state {
            self.note(LogLevel::Info, "link", &format!("{link_state:?}"));
            self.link_state = link_state;
            self.news.link = true;
            self.news.home = true;
        }
    }

    /// Writes a line to the log. Never what a chat says, a command, a key or a token.
    pub fn note(&mut self, level: LogLevel, part: &str, text: &str) {
        self.log.add(None, level, part, text);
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

    pub fn home_view(&self, now_ms: i64) -> HomeView {
        HomeView {
            sessions: self.home.clone(),
            link: self.link_state,
            pc_name: self
                .pairing
                .as_ref()
                .map(|pairing| pairing.name.clone())
                .unwrap_or_default(),
            seen_ms: self.seen(now_ms),
            current: self.is_current(),
        }
    }

    fn is_current(&self) -> bool {
        self.home_told && matches!(self.link_state, LinkState::Connected { .. })
    }

    fn seen(&self, now_ms: i64) -> Option<i64> {
        match self.is_current() {
            true => Some(now_ms),
            false => self.seen_ms,
        }
    }

    pub fn home(&self) -> &[HomeSession] {
        &self.home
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
        self.home_told = false;
        for kept in self.outbox.drain(..) {
            tell(kept.waiters, &Err(PhoneError::NotPaired));
        }
        for (_, chat) in self.chats.drain() {
            tell(chat.waiters, &Err(PhoneError::NotPaired));
        }
        if let Some(push) = self.push.take() {
            tell(push.waiters, &Err(PhoneError::NotPaired));
        }
        self.unsaved = Unsaved {
            forget: true,
            urgent: true,
            ..Unsaved::default()
        };
        self.news.home = true;
        self.set_link_state(LinkState::Unpaired);
    }

    /// A new connection, whose `Hello` is on its way: everything the PC must have or tell again.
    pub fn link_up(&mut self, link: Arc<Link>, now_ms: i64) {
        for kept in &mut self.outbox {
            kept.due = Due::Now;
        }
        if let Some(push) = self.push.as_mut().filter(|push| !push.saved.confirmed) {
            push.due = Due::Now;
        }
        for chat in self.chats.values_mut().filter(|chat| chat.open) {
            chat.due = Due::Now;
        }
        self.link = Some(link);
        self.log.link_up();
        self.home_told = false;
        self.drop_old_answers(now_ms);
        self.send_due();
        self.ask(Request::WatchHome {}, What::Home);
    }

    /// `last_ms` is when the PC was surely still there.
    pub fn link_down(&mut self, last_ms: i64) {
        self.link = None;
        if matches!(self.link_state, LinkState::Connected { .. }) {
            if std::mem::take(&mut self.home_told) {
                self.seen_ms = self.seen_ms.max(Some(last_ms));
            }
            self.unsaved.home = true;
            self.set_link_state(LinkState::Connecting);
        }
    }

    fn ask(&self, request: Request, what: What) {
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
        kept.chain(push)
            .chain(chats)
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
        let ready = |due: Due| match due {
            Due::Now => true,
            Due::After(at) => at <= now,
            Due::Sent | Due::Done => false,
        };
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
        for (thread_id, chat) in &mut self.chats {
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
        if ready(self.log.due()) {
            if self.is_near() {
                let lines = self.log.batch();
                link.ask(Request::Log { lines }, What::Log);
            } else {
                self.log.wait();
            }
        }
    }

    // Answers

    /// Keeps the answer until the PC confirms it. The same answer to the same item again waits
    /// for the first; another one takes its place.
    pub fn keep_answer(
        &mut self,
        thread_id: String,
        item_id: String,
        answer: Answer,
        now_ms: i64,
    ) -> oneshot::Receiver<Result<Answered, PhoneError>> {
        let (tx, rx) = oneshot::channel();
        let of_item = item_id.clone();
        let same_item = |kept: &Kept| kept.saved.item_id == item_id;
        match self.outbox.iter().position(same_item) {
            Some(at) if self.outbox[at].saved.answer == answer => {
                self.outbox[at].waiters.push(tx);
                if let Due::After(_) = self.outbox[at].due {
                    self.outbox[at].due = Due::Now;
                }
            }
            place => {
                if let Some(at) = place {
                    let replaced = Err(PhoneError::Failed {
                        message: "You gave another answer after this one.".into(),
                    });
                    tell(self.outbox.remove(at).waiters, &replaced);
                }
                self.outbox.push(Kept {
                    saved: SavedAnswer {
                        answer_id: Uuid::now_v7().to_string(),
                        thread_id,
                        item_id,
                        answer,
                        at_ms: now_ms,
                    },
                    due: Due::Now,
                    sent: false,
                    waiters: vec![tx],
                });
                self.unsaved.outbox = true;
                self.unsaved.urgent = true;
                self.note(LogLevel::Info, "answer", &format!("kept for {of_item}"));
            }
        }
        self.drop_settled_answers();
        self.send_due();
        rx
    }

    pub fn unsent(&self) -> Vec<UnsentAnswer> {
        self.outbox
            .iter()
            .map(|kept| UnsentAnswer {
                thread_id: kept.saved.thread_id.clone(),
                item_id: kept.saved.item_id.clone(),
                answer: kept.saved.answer.clone(),
            })
            .collect()
    }

    fn settle(&mut self, answer_id: &str, result: Result<Answered, PhoneError>) {
        let of_it = |kept: &Kept| kept.saved.answer_id == answer_id;
        let Some(at) = self.outbox.iter().position(of_it) else {
            return;
        };
        let kept = self.outbox.remove(at);
        self.unsaved.outbox = true;
        self.unsaved.urgent = true;
        let item = &kept.saved.item_id;
        match &result {
            Ok(Answered { state, yours }) => {
                let text = format!("settled {item}: {state:?}, ours: {yours}");
                self.note(LogLevel::Info, "answer", &text);
            }
            Err(error) => {
                let text = format!("refused {item}: {}", error.name());
                self.note(LogLevel::Warn, "answer", &text);
            }
        }
        if let Ok(answered) = &result {
            self.set_ask_state(&kept.saved.item_id, answered.state);
        }
        if let Err(error) = &result
            && kept.waiters.iter().all(oneshot::Sender::is_closed)
        {
            let SavedAnswer {
                thread_id, item_id, ..
            } = kept.saved;
            self.news.refused.push((thread_id, item_id, error.clone()));
        }
        tell(kept.waiters, &result);
    }

    fn drop_old_answers(&mut self, now_ms: i64) {
        let old =
            |kept: &mut Kept| kept.waiters.is_empty() && now_ms - kept.saved.at_ms >= KEPT_FOR_MS;
        if self.outbox.extract_if(.., old).count() > 0 {
            self.unsaved.outbox = true;
        }
    }

    /// Answers that never went out, to items that somebody else has answered since.
    fn drop_settled_answers(&mut self) {
        let settled: Vec<(String, AskState)> = self
            .outbox
            .iter()
            .filter(|kept| !kept.sent)
            .filter_map(|kept| {
                let state = self.ask_state(&kept.saved.item_id)?;
                (state != AskState::Pending).then(|| (kept.saved.answer_id.clone(), state))
            })
            .collect();
        for (answer_id, state) in settled {
            let answered = Answered {
                state,
                yours: false,
            };
            self.settle(&answer_id, Ok(answered));
        }
    }

    fn ask_state(&self, item_id: &str) -> Option<AskState> {
        let on_home = self
            .home
            .iter()
            .flat_map(|session| &session.asks)
            .find(|ask| ask.item_id == item_id)
            .map(|ask| ask.state);
        let in_chats = || self.chats.values().find_map(|chat| chat.ask_state(item_id));
        on_home
            .filter(|state| *state != AskState::Pending)
            .or_else(in_chats)
            .or(on_home)
    }

    /// The PC's own event says the same a moment later, but a card is drawn from this before.
    fn set_ask_state(&mut self, item_id: &str, state: AskState) {
        if state == AskState::Pending {
            return;
        }
        for session in &mut self.home {
            let Some(ask) = session.asks.iter_mut().find(|ask| ask.item_id == item_id) else {
                continue;
            };
            ask.state = state;
            if state != AskState::Expired && session.waiting().next().is_none() {
                session.group = Group::Working;
                session.mark = Mark::Running;
            }
            self.news.home = true;
            self.unsaved.home = true;
        }
        home::sort(&mut self.home);
        for (thread_id, chat) in &mut self.chats {
            if chat.set_ask_state(item_id, state) {
                self.news.chat(thread_id);
                self.unsaved.chat(thread_id);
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
        self.note(LogLevel::Info, "chat", &format!("close {thread_id}"));
        self.unsaved.chat(thread_id);
        self.unsaved.urgent = true;
        let request = Request::CloseChat {
            thread_id: thread_id.to_owned(),
        };
        self.ask(request, What::Nothing);
    }

    /// Asks for earlier rows; `None` when there are none.
    pub fn older(
        &mut self,
        thread_id: &str,
    ) -> Result<Option<oneshot::Receiver<Result<(), PhoneError>>>, PhoneError> {
        let chat = self.chats.get(thread_id).filter(|chat| chat.open);
        let chat = chat.ok_or(PhoneError::NotFound)?;
        let link = self.link.as_ref().ok_or(PhoneError::OutOfReach)?;
        let before = match chat.first_item() {
            None => return Err(PhoneError::OutOfReach),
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
        self.unsaved.chat(thread_id);
        self.news.gone.push(thread_id.to_owned());
    }

    /// Changes an open chat; one whose page does not fit the change is asked for again.
    fn change_chat(&mut self, thread_id: &str, change: impl FnOnce(&mut Chat) -> bool) {
        let Some(chat) = self.chats.get_mut(thread_id).filter(|chat| chat.open) else {
            return;
        };
        if change(chat) {
            self.news.chat(thread_id);
            self.unsaved.chat(thread_id);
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
                self.change_chat(&thread_id, |chat| chat.take_rows(after.as_deref(), rows));
                self.drop_settled_answers();
            }
            Event::Append {
                thread_id,
                row_id,
                text,
            } => self.change_chat(&thread_id, |chat| chat.append(&row_id, &text)),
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
        }
    }

    fn home_changed(&mut self) {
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
        let other = || PhoneError::Failed {
            message: "The PC answered something else than was asked.".into(),
        };
        match (what, reply) {
            (
                What::Hello,
                Reply::Welcome {
                    version, pc_name, ..
                },
            ) => {
                if let Some(link) = &self.link {
                    link.set_version(version);
                }
                if let Some(pairing) = &mut self.pairing
                    && pairing.name != pc_name
                {
                    pairing.name = pc_name;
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
                    self.news.chat(&thread_id);
                    self.unsaved.chat(&thread_id);
                    self.drop_settled_answers();
                }
            }
            (What::Chat(thread_id), _) => {
                let error = failed.unwrap_or_else(other);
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
                    _ => Err(failed.unwrap_or_else(other)),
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
                None => self.settle(&answer_id, Err(failed.unwrap_or_else(other))),
            },
            (What::Push(version), reply) => {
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
                        _ => {
                            let error = failed.unwrap_or_else(other);
                            tell(std::mem::take(&mut push.waiters), &Err(error));
                        }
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
            (What::Nothing, _) => {}
        }
        true
    }

    fn failure(&self, code: Failure, message: &str) -> PhoneError {
        match code {
            Failure::NotFound => PhoneError::NotFound,
            Failure::Unsupported => {
                match self
                    .link
                    .as_ref()
                    .is_some_and(|link| link.version() > VERSION)
                {
                    true => PhoneError::UpdatePhone,
                    false => PhoneError::UpdatePc,
                }
            }
            Failure::Unavailable | Failure::Other => PhoneError::Failed {
                message: message.to_owned(),
            },
        }
    }

    // What the saver writes

    pub fn home_to_save(&self, now_ms: i64) -> SavedHome {
        SavedHome {
            sessions: self.home.clone(),
            seen_ms: self.seen(now_ms),
        }
    }

    pub fn outbox_to_save(&self) -> Vec<SavedAnswer> {
        self.outbox.iter().map(|kept| kept.saved.clone()).collect()
    }

    pub fn push_to_save(&self) -> Option<SavedPush> {
        self.push.as_ref().map(|push| push.saved.clone())
    }

    pub fn log_unwritten(&mut self) -> Unwritten {
        self.log.unwritten()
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
        self.link
            || self.home
            || !self.chats.is_empty()
            || !self.gone.is_empty()
            || !self.refused.is_empty()
    }

    fn chat(&mut self, thread_id: &str) {
        if !self.chats.iter().any(|id| id == thread_id) {
            self.chats.push(thread_id.to_owned());
        }
    }
}

fn tell<T: Clone>(waiters: Vec<Tell<T>>, result: &Result<T, PhoneError>) {
    for waiter in waiters {
        let _ = waiter.send(result.clone());
    }
}
