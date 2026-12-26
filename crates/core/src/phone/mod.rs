//! The iPhones paired with this PC: the link they reach it over, and what they are told.

mod about;
mod acts;
mod answers;
mod cards;
mod chat;
mod everywhere;
pub(crate) mod files;
mod home;
mod link;
mod log;
mod once;
mod out;
mod pages;
mod pairing;
mod pulls;
mod push;
mod rows;
mod secrets;
mod starts;
mod talk;
mod tell;
#[cfg(test)]
mod tests;
mod turn_back;
mod waits;

use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use anyhow::Context;
use feresa_phone_protocol::{AppInfo, CLOSE_NOT_PAIRED, PushSetup};
use feresa_protocol::{
    AlertKind, EventKind, IssueDraft, Method, OnDraftChanged, OnPhoneChanged, OnProjectChanged,
    OnProjectRemoved, OnSessionChanged, OnSessionRemoved, OnThreadAlert, OnThreadChanged,
    OnThreadEvent, PairedPhone, PhoneLink, PhoneStatus, Project, ProjectId, ProjectRemoved,
    PushKey, RpcError, ServerFrame, Session, SessionId, SessionRemoved, Thread, ThreadAlert,
    ThreadEventData, ThreadId,
};
use futures_util::future::BoxFuture;
use iroh::Endpoint;
use iroh::endpoint::{Connection, VarInt};
use tokio::sync::{mpsc, watch};
use tokio::task::{AbortHandle, JoinSet};
use tokio_tungstenite::tungstenite::Message;

use crate::Core;
use crate::awake::StayAwake;
use crate::events::Conn;
use crate::router::{Ctx, Router, internal, unavailable};
use crate::store::{now_ms, phones as store};
pub(crate) use everywhere::Told;
use home::Home;
pub(crate) use log::read as read_log;
use pairing::Code;
use push::Apple;
pub(crate) use secrets::{AppleKey, is_apple_key};
use secrets::{Key, Secrets};
pub(crate) use tell::test as push_test;
pub use waits::PhoneWaits;

/// How long changes are gathered before a phone is told, so text that streams is not sent word
/// by word.
const GATHER: Duration = Duration::from_millis(100);
/// Closes a connection the phone may open again at once.
const CLOSE_TRY_AGAIN: u32 = 2;
/// How long the core's stop waits for the phones to hear of it.
const STOP_GRACE: Duration = Duration::from_secs(1);
const BIND_RETRY: Duration = Duration::from_secs(30);
/// Another program, such as a virus scanner, may hold the keys' file for a moment.
const KEYS_RETRY: Duration = Duration::from_secs(1);
/// How often a laptop is asked whether it is plugged in.
const POWER_EVERY: Duration = Duration::from_secs(30);
/// A phone's old connection can outlive the network it was made on by a little.
const CONNECTIONS_EACH: usize = 3;
/// More than any id, token or version is long.
const LONGEST: usize = 1024;

const KEYS_UNREAD: &str = "Feresa can't read its keys for iPhones yet. It keeps trying.";
const KEYS_LOST: &str =
    "Feresa can't read its keys for your iPhone any more. Remove it here, then add it again.";

/// Where phones can reach this core from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PhoneNet {
    /// Nowhere: phones cannot be paired.
    #[default]
    Off,
    /// This PC only, with no relay and no lookup.
    Local,
    Internet,
}

pub(crate) struct Phones {
    net: PhoneNet,
    code_life: Duration,
    router: OnceLock<Arc<Router>>,
    secrets: OnceLock<Arc<Secrets>>,
    state: Mutex<State>,
    /// What runs because a phone is paired or a code shows. Held while that changes.
    running: tokio::sync::Mutex<Running>,
    /// Held while the database and the keys take in who is paired, one after the other.
    keeping: tokio::sync::Mutex<()>,
    /// `None` once the core stops.
    tasks: Mutex<Option<JoinSet<()>>>,
    awake: StayAwake,
    home: watch::Sender<Home>,
    push_to: watch::Sender<Arc<PushTo>>,
    doing: once::Doing,
    /// Read while a session is made for a phone, which leaves a worktree nobody knows of when cut off.
    making: tokio::sync::RwLock<()>,
    telling: tell::Telling,
    logs: log::Logs,
    /// Stands in for Apple's push service.
    apple_base: Option<String>,
    apple: OnceLock<Apple>,
    pulls: pulls::Pulls,
    files: files::Files,
    everywhere: everywhere::Everywhere,
}

#[derive(Default)]
struct State {
    /// Oldest first.
    phones: Vec<Known>,
    code: Option<Code>,
    /// Phones that have used a code up and are being kept.
    joining: usize,
    /// The keys are there, but have not been read yet.
    keys_unread: bool,
    link_problem: Option<String>,
    /// What Apple last said of the owner's key.
    push_problem: Option<String>,
}

struct Known {
    phone: store::Phone,
    standing: Standing,
    /// The newest last.
    conns: Vec<Connection>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Standing {
    Paired,
    /// Its key is gone, so it is a stranger that can only be removed: a database put back from
    /// a backup may also name phones that were removed since.
    NoKey,
    /// Cut off, and listed until nothing is kept of it, so that a removal that failed can be
    /// tried again.
    Removing,
}

#[derive(Default)]
struct Running {
    endpoint: Option<Endpoint>,
    home: Option<AbortHandle>,
    pulls: Option<AbortHandle>,
}

/// Everything a push needs that is not in what it says.
#[derive(Clone, Default)]
pub(crate) struct PushTo {
    pub key: Option<AppleKey>,
    pub phones: Vec<PushPhone>,
}

#[derive(Clone)]
pub(crate) struct PushPhone {
    pub id: String,
    pub app: AppInfo,
    pub setup: PushSetup,
    /// Scrambles what goes through Apple.
    pub key: Key,
}

impl Phones {
    pub(crate) fn new(net: PhoneNet, code_life: Duration, apple_base: Option<String>) -> Phones {
        Phones {
            net,
            code_life,
            router: OnceLock::new(),
            secrets: OnceLock::new(),
            state: Mutex::default(),
            running: tokio::sync::Mutex::default(),
            keeping: tokio::sync::Mutex::default(),
            tasks: Mutex::new(Some(JoinSet::new())),
            awake: StayAwake::default(),
            home: watch::Sender::new(None),
            push_to: watch::Sender::default(),
            doing: once::Doing::default(),
            making: tokio::sync::RwLock::default(),
            telling: tell::Telling::default(),
            logs: log::Logs::default(),
            apple_base,
            apple: OnceLock::new(),
            pulls: pulls::Pulls::default(),
            files: files::Files::default(),
            everywhere: everywhere::Everywhere::default(),
        }
    }

    /// Reads who is paired.
    pub(crate) async fn start(&self, core: &Arc<Core>, router: Arc<Router>) -> anyhow::Result<()> {
        let _ = self.router.set(router);
        let reading = core.clone();
        let read = core.store.call(move |db| {
            reading.phones.everywhere.load(db)?;
            store::list(db)
        });
        let phones = read.await?;
        let ids = phones.iter().map(|phone| phone.id.clone());
        files::load(core, ids.collect()).await?;
        let known = |phone| Known {
            phone,
            standing: Standing::NoKey,
            conns: Vec::new(),
        };
        self.lock().phones = phones.into_iter().map(known).collect();
        if let Err(err) = self.read_keys(core).await {
            tracing::error!("{err:#}");
        }
        Ok(())
    }

    /// Reads the keys, which says who of those listed is paired.
    async fn read_keys(&self, core: &Arc<Core>) -> anyhow::Result<()> {
        let data_dir = core.config.data_dir.clone();
        let opened = tokio::task::spawn_blocking(move || Secrets::open(&data_dir))
            .await
            .context("reading the phone keys failed")?;
        let secrets = match opened {
            Ok(secrets) => secrets,
            Err(err) => {
                self.lock().keys_unread = true;
                return Err(err);
            }
        };
        {
            let mut state = self.lock();
            state.keys_unread = false;
            for known in &mut state.phones {
                let has_key = secrets.push_key(&known.phone.id).is_some();
                if known.standing == Standing::NoKey && has_key && secrets.link().is_some() {
                    known.standing = Standing::Paired;
                }
            }
        }
        let _ = self.secrets.set(Arc::new(secrets));
        self.tell_pushes();
        Ok(())
    }

    /// Starts reaching phones, in the background. Following Home for them loads the chats at work,
    /// which starts their agents.
    pub(crate) fn open(&self, core: &Arc<Core>) {
        let late = self.lock().keys_unread;
        let opening = core.clone();
        self.spawn(async move {
            let phones = &opening.phones;
            while late && phones.read_keys(&opening).await.is_err() {
                tokio::time::sleep(KEYS_RETRY).await;
            }
            phones.settle(&opening).await;
            if late {
                phones.announce(&opening).await;
            }
            // Those met before the link was open do not know how phones reach this device.
            phones.tell_others(&opening, None);
            tell::wake(&opening).await;
        });
        if self.net != PhoneNet::Off {
            let watching = core.clone();
            self.spawn(async move {
                loop {
                    tokio::time::sleep(POWER_EVERY).await;
                    watching.phones.awake.look_again();
                }
            });
        }
        self.telling.start(core);
        self.spawn(log::clear_old(core.clone()));
    }

    /// Lets every phone go, within about three seconds, and `making` more when a session
    /// is being made for one. No request of theirs reaches a chat after it.
    pub(crate) async fn stop(&self, making: Duration) {
        self.let_go(making).await;
        self.close().await;
    }

    /// The first part of `stop`, which waits for nothing on the network.
    pub(crate) async fn let_go(&self, making: Duration) {
        let tasks = lock(&self.tasks).take();
        for conn in self
            .lock()
            .phones
            .iter_mut()
            .flat_map(|known| known.conns.drain(..))
        {
            close(&conn, CLOSE_TRY_AGAIN, "Feresa is stopping.");
        }
        tokio::join!(self.telling.stop(), async {
            if let Some(mut tasks) = tasks {
                if tokio::time::timeout(making, self.making.write())
                    .await
                    .is_err()
                {
                    tracing::warn!("a session for a phone was not made in time; cutting it off");
                }
                tasks.shutdown().await;
            }
        });
    }

    /// The last part of `stop`.
    pub(crate) async fn close(&self) {
        let endpoint = self.running.lock().await.endpoint.take();
        if let Some(endpoint) = endpoint
            && tokio::time::timeout(STOP_GRACE, endpoint.close())
                .await
                .is_err()
        {
            tracing::debug!("the phone link did not close in time");
        }
        self.awake.set(false);
    }

    /// Runs `work` until the core stops; it does not run at all once that has begun.
    fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) -> Option<AbortHandle> {
        let mut tasks = lock(&self.tasks);
        let tasks = tasks.as_mut()?;
        while tasks.try_join_next().is_some() {}
        Some(tasks.spawn(work))
    }

    /// Starts and ends what depends on whether a phone is paired or a code shows. Boxed, since
    /// what it starts settles things too.
    fn settle<'a>(&'a self, core: &'a Arc<Core>) -> BoxFuture<'a, ()> {
        Box::pin(self.settle_now(core))
    }

    async fn settle_now(&self, core: &Arc<Core>) {
        let mut running = self.running.lock().await;
        if lock(&self.tasks).is_none() {
            return;
        }
        let (paired, code, joining) = {
            let state = self.lock();
            let paired = state.phones.iter().any(Known::is_paired);
            (paired, state.code.is_some(), state.joining > 0)
        };
        let on = self.net != PhoneNet::Off;
        self.awake.set(on && paired);
        if on && paired {
            if running.home.is_none() {
                running.home = self.spawn(home::keep(core.clone(), self.home.clone()));
                running.pulls = self.spawn(pulls::keep(core.clone()));
            }
        } else if let Some(home) = running.home.take() {
            home.abort();
            if let Some(pulls) = running.pulls.take() {
                pulls.abort();
            }
            self.home.send_replace(None);
        }

        let key = self.secrets().and_then(|secrets| secrets.link());
        let Some(key) = key.filter(|_| on && (paired || code || joining)) else {
            self.lock().link_problem = None;
            if let Some(endpoint) = running.endpoint.take() {
                // Closing can take seconds, and nothing waits for it.
                self.spawn(async move { endpoint.close().await });
            }
            return;
        };
        if let Some(endpoint) = &running.endpoint {
            endpoint.set_alpns(link::alpns(code));
            return;
        }
        match link::bind(self.net, key, code).await {
            Ok(endpoint) => {
                self.lock().link_problem = None;
                self.spawn(link::accept(core.clone(), endpoint.clone()));
                if self.net == PhoneNet::Internet {
                    self.spawn(link::watch_reach(core.clone(), endpoint.clone()));
                }
                running.endpoint = Some(endpoint);
            }
            Err(err) => {
                tracing::error!("cannot open the phone link: {err:#}");
                self.lock().link_problem =
                    Some("Feresa could not open its link for iPhones. It keeps trying.".into());
                let core = core.clone();
                self.spawn(async move {
                    tokio::time::sleep(BIND_RETRY).await;
                    core.phones.settle(&core).await;
                    core.phones.announce(&core).await;
                    core.phones.tell_others(&core, None);
                });
            }
        }
    }

    pub(crate) fn status(&self) -> PhoneStatus {
        let apple = self.secrets().and_then(|secrets| secrets.apple());
        let state = self.lock();
        let lost = |known: &Known| known.standing == Standing::NoKey;
        let keys_problem = match state.keys_unread {
            true => Some(KEYS_UNREAD),
            false => state.phones.iter().any(lost).then_some(KEYS_LOST),
        };
        PhoneStatus {
            code: state.code.as_ref().and_then(Code::shown),
            phones: state
                .phones
                .iter()
                .map(|known| PairedPhone {
                    id: known.phone.id.clone(),
                    name: known.phone.name.clone(),
                    paired_ms: known.phone.paired_ms,
                    last_seen_ms: known.phone.last_seen_ms,
                    link: known.conns.last().map_or(PhoneLink::Away, link::link_of),
                    files: self.files.shown(&known.phone.id),
                })
                .collect(),
            push_key: apple.map(|key| PushKey {
                file_name: key.file_name,
                problem: state.push_problem.clone(),
            }),
            problem: keys_problem
                .map(Into::into)
                .or_else(|| state.link_problem.clone()),
        }
    }

    /// Tells every window how things stand, in the order they changed; also what it told them.
    async fn announce(&self, core: &Arc<Core>) -> PhoneStatus {
        let asked = core.clone();
        let told = core
            .commit(move |_, out| {
                let status = asked.phones.status();
                out.broadcast::<OnPhoneChanged>(&status);
                Ok(status)
            })
            .await;
        told.unwrap_or_else(|err| {
            tracing::error!("telling the window about phones failed: {err:#}");
            self.status()
        })
    }

    /// `false` when there is no such phone.
    pub(crate) async fn remove(&self, core: &Arc<Core>, id: &str) -> anyhow::Result<bool> {
        let removed = self.forget(core, id, None).await;
        self.settle(core).await;
        self.announce(core).await;
        removed
    }

    /// Makes the phone a stranger to every device of the owner's; `false` when there is no such
    /// phone. `own` is the connection it asked for this on, which is left to hear the answer.
    async fn forget(
        &self,
        core: &Arc<Core>,
        id: &str,
        own: Option<&Connection>,
    ) -> anyhow::Result<bool> {
        if !self.lock().phones.iter().any(|known| known.phone.id == id) {
            return Ok(false);
        }
        self.bury(core, id).await;
        let forgotten = self.let_go_of(core, id, own).await;
        self.tell_others(core, None);
        forgotten
    }

    /// Cuts the phone off, then lets go of all that is kept of it here; `false` when there is no
    /// such phone.
    async fn let_go_of(
        &self,
        core: &Arc<Core>,
        id: &str,
        own: Option<&Connection>,
    ) -> anyhow::Result<bool> {
        if !self.cut_off(id, own) {
            return Ok(false);
        }
        self.tell_pushes();
        let _keeping = self.keeping.lock().await;
        let gone = id.to_owned();
        let row = core.store.call(move |db| store::remove(db, &gone)).await;
        let gone = id.to_owned();
        let key = self.keep_secret(move |secrets| secrets.forget(&gone)).await;
        let log = log::forget(core, id).await;
        files::forget(core, id).await;
        // It may have paired again while this waited.
        self.cut_off(id, own);
        row?;
        key?;
        log?;
        self.lock().phones.retain(|known| known.phone.id != id);
        self.tell_pushes();
        Ok(true)
    }

    /// From here on the phone is a stranger; `false` when it is not even listed.
    fn cut_off(&self, id: &str, own: Option<&Connection>) -> bool {
        let mut state = self.lock();
        let Some(known) = state.phones.iter_mut().find(|known| known.phone.id == id) else {
            return false;
        };
        known.standing = Standing::Removing;
        let own = own.map(Connection::stable_id);
        for conn in known
            .conns
            .extract_if(.., |conn| Some(conn.stable_id()) != own)
        {
            close(&conn, CLOSE_NOT_PAIRED, "This iPhone was removed.");
        }
        true
    }

    /// Registers a connection from a paired phone; `false` when it is a stranger's.
    fn connected(&self, id: &str, conn: &Connection) -> bool {
        let mut state = self.lock();
        let Some(known) = state.paired(id) else {
            return false;
        };
        known.conns.push(conn.clone());
        if known.conns.len() > CONNECTIONS_EACH {
            close(&known.conns.remove(0), CLOSE_TRY_AGAIN, "Replaced.");
        }
        self.pulls.phones_are_here(true);
        true
    }

    async fn disconnected(&self, core: &Arc<Core>, id: &str, conn: &Connection) {
        let still_paired = match self.lock().paired(id) {
            Some(known) => {
                known
                    .conns
                    .retain(|open| open.stable_id() != conn.stable_id());
                true
            }
            None => false,
        };
        {
            let state = self.lock();
            let here = state.phones.iter().any(|known| !known.conns.is_empty());
            self.pulls.phones_are_here(here);
        }
        if !self.is_connected(id) {
            self.files.left(id);
        }
        if still_paired {
            self.change_phone(core, id, |phone| phone.last_seen_ms = Some(now_ms()))
                .await;
        } else {
            self.settle(core).await;
            self.announce(core).await;
        }
    }

    /// Changes what is kept about a phone, and tells everyone it matters to.
    async fn change_phone(
        &self,
        core: &Arc<Core>,
        id: &str,
        change: impl FnOnce(&mut store::Phone),
    ) {
        {
            let mut state = self.lock();
            let Some(known) = state.paired(id) else {
                return;
            };
            change(&mut known.phone);
        }
        self.tell_pushes();
        let (asked, id) = (core.clone(), id.to_owned());
        let saved = core
            .store
            .call(move |db| {
                // As it is by now: another change may have got to the database first, and a
                // phone removed meanwhile stays removed.
                let now = asked.phones.lock().paired(&id).map(|now| now.phone.clone());
                now.map_or(Ok(()), |phone| store::save(db, &phone))
            })
            .await;
        if let Err(err) = saved {
            tracing::error!("saving a phone failed: {err:#}");
        }
        self.announce(core).await;
    }

    pub(crate) async fn set_apple_key(
        &self,
        core: &Arc<Core>,
        key: AppleKey,
    ) -> anyhow::Result<PhoneStatus> {
        self.keep_secret(move |secrets| secrets.set_apple(key))
            .await?;
        self.lock().push_problem = None;
        self.chose_apple(core).await;
        self.tell_pushes();
        self.tell_others(core, None);
        Ok(self.announce(core).await)
    }

    fn is_connected(&self, id: &str) -> bool {
        let mut state = self.lock();
        state
            .paired(id)
            .is_some_and(|known| !known.conns.is_empty())
    }

    /// Whether there is both a key to push with and a phone to push to.
    pub(crate) fn can_push(&self) -> bool {
        let to = self.push_to.borrow();
        to.key.is_some() && !to.phones.is_empty()
    }

    /// Home, whenever it changes, with a phone connected or not.
    pub(crate) fn home(&self) -> watch::Receiver<Home> {
        self.home.subscribe()
    }

    /// The owner's Apple key and every paired phone's push setup, whenever any of it changes.
    pub(crate) fn push_to(&self) -> watch::Receiver<Arc<PushTo>> {
        self.push_to.subscribe()
    }

    /// Drops a token Apple says is gone; the phone sends a new one when it is next opened.
    pub(crate) async fn drop_token(&self, core: &Arc<Core>, phone: &str, token: &str) {
        self.change_phone(core, phone, |phone| {
            let push = &mut phone.push;
            for kept in [&mut push.device_token, &mut push.start_token] {
                kept.take_if(|kept| kept == token);
            }
            push.card.take_if(|card| card.token == token);
        })
        .await;
    }

    /// What Apple said is wrong with the owner's key, or that it now works.
    pub(crate) async fn set_push_problem(&self, core: &Arc<Core>, problem: Option<String>) {
        let changed = {
            let mut state = self.lock();
            let changed = state.push_problem != problem;
            state.push_problem = problem;
            changed
        };
        if changed {
            self.announce(core).await;
        }
    }

    fn apple(&self) -> &Apple {
        self.apple
            .get_or_init(|| Apple::new(self.apple_base.clone()))
    }

    fn tell_pushes(&self) {
        let Some(secrets) = self.secrets() else {
            return;
        };
        // Held until they are told, so an older list never replaces a newer one.
        let state = self.lock();
        let paired = state.phones.iter().filter(|known| known.is_paired());
        let phones = paired.filter_map(|known| {
            Some(PushPhone {
                id: known.phone.id.clone(),
                app: known.phone.app.clone(),
                setup: known.phone.push.clone(),
                key: secrets.push_key(&known.phone.id)?,
            })
        });
        self.push_to.send_replace(Arc::new(PushTo {
            key: secrets.apple(),
            phones: phones.collect(),
        }));
    }

    fn secrets(&self) -> Option<&Arc<Secrets>> {
        self.secrets.get()
    }

    /// Changes the kept keys off the async threads.
    async fn keep_secret(
        &self,
        change: impl FnOnce(&Secrets) -> anyhow::Result<()> + Send + 'static,
    ) -> anyhow::Result<()> {
        let secrets = self.secrets().context("the phone keys are not read yet")?;
        let secrets = secrets.clone();
        tokio::task::spawn_blocking(move || change(&secrets))
            .await
            .context("saving the phone keys failed")?
    }

    /// Asks one of the window's own handlers. The request is on its way when this returns, so
    /// requests reach a chat in the order they were made.
    fn call<M: Method>(
        &self,
        core: &Arc<Core>,
        conn: &Conn,
        params: M::Params,
    ) -> impl Future<Output = Result<M::Result, RpcError>> + Send + use<M> {
        let ctx = Ctx {
            core: core.clone(),
            conn: conn.clone(),
        };
        let started = match (serde_json::to_value(params), self.router.get()) {
            (Ok(params), Some(router)) => Ok(router.dispatch(ctx, M::NAME, params)),
            (Err(err), _) => Err(internal(err.into())),
            (_, None) => Err(unavailable("Feresa is starting.")),
        };
        async move {
            let result = started?.await?;
            serde_json::from_value(result).map_err(|err| internal(err.into()))
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }
}

impl State {
    fn paired(&mut self, id: &str) -> Option<&mut Known> {
        let mut paired = self.phones.iter_mut().filter(|known| known.is_paired());
        paired.find(|known| known.phone.id == id)
    }
}

impl Known {
    fn is_paired(&self) -> bool {
        self.standing == Standing::Paired
    }
}

fn are_short<'a>(texts: impl IntoIterator<Item = &'a String>) -> bool {
    texts.into_iter().all(|text| text.len() <= LONGEST)
}

fn is_short(app: &AppInfo) -> bool {
    are_short([&app.bundle_id, &app.team_id, &app.version])
}

fn close(conn: &Connection, code: u32, reason: &str) {
    conn.close(VarInt::from_u32(code), reason.as_bytes());
}

/// One more client of the core, gone from it when dropped.
struct Client {
    core: Arc<Core>,
    conn: Conn,
}

impl Client {
    fn open(core: &Arc<Core>, frames: mpsc::Sender<Message>) -> Client {
        Client {
            core: core.clone(),
            conn: core.events.open(frames, |_| true),
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.core.events.close(self.conn.id());
    }
}

/// What the core tells its clients that a phone may have to hear of.
enum Heard {
    Event(ThreadEventData),
    Thread(Thread),
    Session(Session),
    Project(Project),
    Draft(IssueDraft),
    SessionGone(SessionId),
    ProjectGone(ProjectId),
    /// A chat finished or failed, in a few words.
    Ended {
        thread_id: ThreadId,
        text: String,
    },
}

impl Heard {
    fn parse(message: &Message) -> Option<Heard> {
        let Message::Text(text) = message else {
            return None;
        };
        let ServerFrame::Event { event, data } = serde_json::from_str(text).ok()? else {
            return None;
        };
        let heard = match event.as_str() {
            OnThreadEvent::NAME => serde_json::from_value(data).map(Heard::Event),
            OnThreadChanged::NAME => serde_json::from_value(data).map(Heard::Thread),
            OnSessionChanged::NAME => serde_json::from_value(data).map(Heard::Session),
            OnDraftChanged::NAME => serde_json::from_value(data).map(Heard::Draft),
            OnProjectChanged::NAME => serde_json::from_value(data).map(Heard::Project),
            OnSessionRemoved::NAME => serde_json::from_value(data)
                .map(|gone: SessionRemoved| Heard::SessionGone(gone.session_id)),
            OnProjectRemoved::NAME => serde_json::from_value(data)
                .map(|gone: ProjectRemoved| Heard::ProjectGone(gone.project_id)),
            OnThreadAlert::NAME => {
                let alert: ThreadAlert = serde_json::from_value(data).ok()?;
                if !matches!(alert.kind, AlertKind::Finished | AlertKind::Failed) {
                    return None;
                }
                Ok(Heard::Ended {
                    thread_id: alert.thread_id,
                    text: alert.text,
                })
            }
            _ => return None,
        };
        heard
            .inspect_err(|err| tracing::error!("cannot read a {event} event: {err}"))
            .ok()
    }
}

/// The guarded values stay consistent even if a holder panicked.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
