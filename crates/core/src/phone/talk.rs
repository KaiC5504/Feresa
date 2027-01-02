//! One paired phone's connection: its requests answered side by side, and what it watches sent
//! as it changes.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use feresa_phone_protocol::{
    Answer, AppInfo, CLOSE_NOT_PAIRED, Event, Failure, Look, MAX_FRAME, MOST_FILES, MOST_VIDEOS,
    NotifyTrouble, OfferedFiles, OtherDevice, PcFrame, Reply, Request, VERSION, decode_request,
};
use feresa_protocol::{
    ItemId, PhoneLink, RpcError, SessionId, Thread, ThreadClose, ThreadCloseParams,
    ThreadEventData, ThreadId, ThreadMarkRead, ThreadMarkReadParams,
};
use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use futures_util::stream::FuturesUnordered;
use iroh::endpoint::{Connection, ConnectionError, RecvStream, SendStream};
use tokio::sync::{OwnedSemaphorePermit, mpsc, oneshot, watch};
use tokio::time::Instant;

use super::acts::{self, Pictures};
use super::answers::{self, failed, refused};
use super::chat::{Chat, Missed};
use super::files;
use super::home::{self, Home};
use super::link::read_frame;
use super::live::{self, Looking};
use super::log;
use super::out::{Behind, Out};
use super::pages::{self, Opened};
use super::starts::{self, Starting};
use super::turn_back;
use super::{CLOSE_TRY_AGAIN, Client, GATHER, Heard, are_short, close, is_short, link};
use super::{terminals, web};
use crate::Core;
use crate::events::OUTBOUND_QUEUE;
use crate::landing::install;
use crate::router::internal;
use crate::threads::Command;

const STREAM_WAIT: Duration = Duration::from_secs(15);
/// With more than this unsent, changes keep gathering instead of queueing.
const BUSY_BYTES: usize = 256 << 10;
/// Requests answered at once; the next is read when one is done.
const AT_ONCE: usize = 64;
const HOME_WAIT: Duration = Duration::from_secs(10);
const LAST_WORDS: Duration = Duration::from_secs(2);
const HEARD_EVERY: Duration = Duration::from_millis(250);

/// Answers a paired phone until either side goes; a stranger is turned away before a byte of
/// its is read.
pub(super) async fn serve(core: Arc<Core>, conn: Connection, unknown: OwnedSemaphorePermit) {
    let phone = conn.remote_id().to_string();
    if !core.phones.connected(&phone, &conn) {
        close(&conn, CLOSE_NOT_PAIRED, "This iPhone is not paired.");
        return;
    }
    drop(unknown);
    install::phone_is_here(&core);
    core.phones.announce(&core).await;
    let stream = tokio::time::timeout(STREAM_WAIT, conn.accept_bi()).await;
    if let Ok(Ok((tx, rx))) = stream {
        let end = Talk::run(&core, &conn, &phone, tx, rx).await;
        let (code, reason) = match &end {
            End::Gone => (CLOSE_TRY_AGAIN, ""),
            End::Behind => (CLOSE_TRY_AGAIN, "Too far behind."),
            End::Unpaired => (CLOSE_NOT_PAIRED, "Unpaired."),
        };
        close(&conn, code, reason);
    } else {
        close(&conn, CLOSE_TRY_AGAIN, "Nothing was asked.");
    }
    core.phones.disconnected(&core, &phone, &conn).await;
}

enum End {
    Gone,
    Behind,
    /// The phone asked to be forgotten.
    Unpaired,
}

impl From<Behind> for End {
    fn from(Behind: Behind) -> End {
        End::Behind
    }
}

struct Talk {
    core: Arc<Core>,
    conn: Connection,
    phone: String,
    client: Client,
    out: Out,
    said_hello: bool,
    work: FuturesUnordered<BoxFuture<'static, Done>>,
    chats: HashMap<ThreadId, Open>,
    opened: u64,
    pictures: Pictures,
    /// Home as it was last sent, once it is watched.
    home: Home,
    home_changes: watch::Receiver<Home>,
    home_changed: bool,
    due: Option<Instant>,
    /// Over once the part of a file taken last is written.
    last_part: Option<oneshot::Receiver<()>>,
    /// Files wait for the phone, or do not any more. Only of use once it watches them.
    offers_changed: watch::Receiver<()>,
    watches_files: bool,
    offered: Option<OfferedFiles>,
    others_changed: watch::Receiver<()>,
    /// What the phone looks at live, and which asking for that it is.
    looking: Option<Looking>,
    looks: u64,
    /// The other devices as they were last told, once the phone watches them.
    others: Option<Vec<OtherDevice>>,
    troubles_changed: watch::Receiver<()>,
    /// Why the phone cannot be notified as it was last told, once it watches that.
    trouble: Option<Option<NotifyTrouble>>,
}

/// A chat the phone asked for: on its way, with the events that came meanwhile, or open.
enum Open {
    Asked {
        turn: u64,
        held: Vec<ThreadEventData>,
        thread: Option<Box<Thread>>,
    },
    Ready(Box<Chat>),
}

/// What is left to do here once a piece of work is over.
type Done = Box<dyn FnOnce(&mut Talk) -> Result<(), End> + Send>;

impl Talk {
    async fn run(
        core: &Arc<Core>,
        conn: &Connection,
        phone: &str,
        tx: SendStream,
        rx: RecvStream,
    ) -> End {
        let (frames, mut queue) = mpsc::channel(OUTBOUND_QUEUE);
        let client = Client::open(core, frames);
        core.events.said_hello(&client.conn);
        let (out, writing) = Out::open(tx);
        let mut writing = Box::pin(writing);
        let (asked, mut requests) = mpsc::channel(1);
        let mut reading = Box::pin(read(rx, asked));
        let mut talk = Talk {
            core: core.clone(),
            conn: conn.clone(),
            phone: phone.to_owned(),
            client,
            out,
            said_hello: false,
            work: FuturesUnordered::new(),
            chats: HashMap::new(),
            opened: 0,
            pictures: Pictures::default(),
            home: None,
            home_changes: core.phones.home(),
            home_changed: false,
            due: None,
            last_part: None,
            offers_changed: core.phones.files.changes(),
            watches_files: false,
            offered: None,
            others_changed: core.phones.everywhere.changes(),
            looking: None,
            looks: 0,
            others: None,
            troubles_changed: core.phones.troubles.subscribe(),
            trouble: None,
        };
        let stalled = talk.client.conn.clone();
        let mut paths = conn.path_events();
        let mut link = link::link_of(conn);
        let mut read_all = false;
        loop {
            let busy = talk.out.unsent() > BUSY_BYTES;
            let went = tokio::select! {
                () = &mut reading, if !read_all => {
                    read_all = true;
                    Ok(())
                }
                () = &mut writing => return End::Behind,
                body = requests.recv(), if talk.work.len() < AT_ONCE => match body {
                    Some(body) => talk.request(&body),
                    None => return End::Gone,
                },
                Some(done) = talk.work.next(), if !talk.work.is_empty() => done(&mut talk),
                Some(message) = queue.recv() => match Heard::parse(&message) {
                    Some(heard) => talk.hear(heard),
                    None => Ok(()),
                },
                Ok(()) = talk.home_changes.changed(), if talk.home.is_some() => {
                    talk.home_changed = true;
                    talk.due = Some(Instant::now());
                    Ok(())
                }
                Ok(()) = talk.offers_changed.changed(), if talk.watches_files => {
                    talk.offer()
                }
                Ok(()) = talk.others_changed.changed() => talk.devices_changed(),
                Ok(()) = talk.troubles_changed.changed(), if talk.trouble.is_some() => {
                    talk.tell_trouble()
                }
                () = tokio::time::sleep_until(talk.due.unwrap_or_else(Instant::now)), if talk.due.is_some() => {
                    talk.tell()
                }
                event = live_news(&mut talk.looking), if !busy => {
                    talk.out.event(event).map_err(End::from)
                }
                () = tokio::time::sleep(GATHER), if busy => Ok(()),
                Some(_) = paths.next() => {
                    let now = link::link_of(conn);
                    if now != std::mem::replace(&mut link, now) {
                        core.phones.announce(core).await;
                    }
                    Ok(())
                }
                () = stalled.stalled() => return End::Behind,
                _ = conn.closed() => return End::Gone,
            };
            if let Err(end) = went {
                if let End::Unpaired = end {
                    let Talk { out, .. } = talk;
                    drop(out);
                    let _ = tokio::time::timeout(LAST_WORDS, async {
                        writing.as_mut().await;
                        conn.closed().await;
                    })
                    .await;
                }
                return end;
            }
        }
    }

    fn reply(&mut self, id: u64, reply: Reply) -> Result<(), End> {
        Ok(self.out.send(&PcFrame::Reply { id, body: reply })?)
    }

    fn fail(&mut self, id: u64, code: Failure, message: &str) -> Result<(), End> {
        self.reply(id, failed(code, message))
    }

    /// Starts on a request. What it asks of a chat is on its way when this returns, so requests
    /// about one chat are taken in the order they were sent.
    fn request(&mut self, body: &[u8]) -> Result<(), End> {
        let Ok((id, request)) = decode_request(body) else {
            return Err(End::Gone);
        };
        let Some(request) = request else {
            return self.fail(id, Failure::Unsupported, "Update Feresa on your PC.");
        };
        // The phone was removed with this request already read.
        if let Some(ConnectionError::LocallyClosed) = self.conn.close_reason() {
            return Err(End::Gone);
        }
        if self.core.handing_over() {
            return self.fail(id, Failure::Unavailable, "Feresa is updating.");
        }
        if !self.said_hello && !matches!(request, Request::Hello { .. }) {
            return self.fail(id, Failure::Other, "Say hello first.");
        }
        if !is_brief(&request) {
            return self.fail(id, Failure::Other, "That is too long.");
        }
        match request {
            Request::Hello { .. } if self.said_hello => {
                self.fail(id, Failure::Other, "You said hello already.")?;
            }
            Request::Hello { app, .. } => {
                self.said_hello = true;
                self.reply(
                    id,
                    Reply::Welcome {
                        version: VERSION,
                        pc_name: self.core.devices.own_name(),
                        core_version: env!("CARGO_PKG_VERSION").into(),
                        laptop: self.core.devices.is_laptop(),
                    },
                )?;
                self.greeted(app);
            }
            Request::WatchHome {} => {
                let mut home = self.core.phones.home();
                self.beside(async move {
                    let known = home.wait_for(Option::is_some);
                    let known = tokio::time::timeout(HOME_WAIT, known).await;
                    let home = known
                        .ok()
                        .and_then(Result::ok)
                        .and_then(|home| home.clone());
                    move |talk: &mut Talk| talk.watch_home(id, home)
                });
            }
            Request::OpenChat { thread_id, items } => self.open(id, ThreadId(thread_id), items),
            Request::OlderRows {
                thread_id,
                before,
                items,
            } => self.older(id, ThreadId(thread_id), before, items),
            Request::CloseChat { thread_id } => {
                let thread_id = ThreadId(thread_id);
                self.chats.remove(&thread_id);
                self.leave(&thread_id);
                self.reply(id, Reply::Done {})?;
            }
            Request::Answer {
                answer_id,
                thread_id,
                item_id,
                answer,
            } => {
                let (thread_id, item_id) = (ThreadId(thread_id), ItemId(item_id));
                let (core, phone) = (&self.core, &self.phone);
                let given = answers::give(core, phone, answer_id, thread_id, item_id, answer);
                self.work(id, given);
            }
            Request::SetPush { push } => {
                let (core, phone) = (self.core.clone(), self.phone.clone());
                self.see_through(id, async move {
                    let change = core
                        .phones
                        .change_phone(&core, &phone, |phone| phone.push = push);
                    change.await;
                    Reply::Done {}
                });
            }
            Request::PicturePart {
                picture_id,
                at,
                data,
            } => {
                let added = self.pictures.add(picture_id, at, &data);
                self.reply(id, added)?;
            }
            Request::Send {
                send_id,
                thread_id,
                text,
                pictures,
                videos,
            } => {
                let held = &mut self.pictures;
                let sent = acts::send(
                    &self.core, held, send_id, thread_id, text, &pictures, videos,
                );
                self.work(id, sent);
            }
            Request::Start {
                send_id,
                session,
                text,
                pictures,
                videos,
            } => match self
                .pictures
                .of_message(&send_id, &text, &pictures, &videos)
            {
                Ok(images) => {
                    let starting = Starting {
                        send_id,
                        session: *session,
                        text,
                        images,
                        videos,
                    };
                    let conn = &self.client.conn;
                    let started = starts::start(&self.core, conn, &self.phone, starting);
                    self.work(id, started);
                }
                Err(err) => self.reply(id, refused(err))?,
            },
            // Kept from passing far-away lines on, whatever the phone thinks of the way it takes.
            Request::Log { .. } if link::link_of(&self.conn) != PhoneLink::SameNetwork => {
                self.fail(id, Failure::Unavailable, "Only on this PC's own network.")?;
            }
            Request::Log { lines } => {
                let taken = log::take(self.core.clone(), self.phone.clone(), lines);
                self.see_through(id, taken);
            }
            Request::Unpair {} => {
                let (core, phone, conn) =
                    (self.core.clone(), self.phone.clone(), self.conn.clone());
                let answered = self.promise(id);
                self.core.phones.spawn(async move {
                    let forgotten = core.phones.forget(&core, &phone, Some(&conn)).await;
                    let reply = match forgotten {
                        Ok(_) => Reply::Done {},
                        Err(err) => refused(internal(err)),
                    };
                    let _ = answered.send(Box::new(move |talk| {
                        let _ = talk.reply(id, reply);
                        Err(End::Unpaired)
                    }));
                    // The last phone's going closes the link, which its answer still needs.
                    conn.closed().await;
                    core.phones.settle(&core).await;
                    core.phones.announce(&core).await;
                });
            }
            Request::WatchFiles {} => {
                self.watches_files = true;
                self.offered = self.core.phones.files.offered(&self.phone);
                let files = self.offered.clone();
                self.reply(id, Reply::Offered { files })?;
            }
            Request::WatchDevices {} => {
                let devices = self.core.phones.everywhere.others(&self.phone);
                self.others = Some(devices.clone());
                self.reply(id, Reply::Devices { devices })?;
            }
            Request::WatchNotify {} => {
                let trouble = self.core.phones.trouble(&self.phone);
                self.trouble = Some(trouble);
                self.reply(id, Reply::Notify { trouble })?;
            }
            Request::Look { at } => {
                self.looks += 1;
                self.looking = None;
                let Some(look) = at else {
                    return self.reply(id, Reply::Done {});
                };
                let (core, turn) = (self.core.clone(), self.looks);
                let thread_id = ThreadId(look.thread_id().to_owned());
                self.beside(async move {
                    let session = live::session_of(&core, thread_id).await;
                    move |talk: &mut Talk| match session {
                        Ok(session) => {
                            talk.reply(id, Reply::Done {})?;
                            if talk.looks == turn {
                                talk.looking = Some(Looking::begin(&talk.core, session, look));
                            }
                            Ok(())
                        }
                        Err(err) => talk.reply(id, refused(err)),
                    }
                });
            }
            Request::DeleteSession { session_id } => {
                let core = self.core.clone();
                self.see_through(id, async move {
                    let deleted = core.delete_finished(SessionId(session_id)).await;
                    deleted.map_or_else(refused, |it| {
                        let stays = [it.branch_stays, it.folders_stay].into_iter().flatten();
                        let note = stays.collect::<Vec<_>>().join("\n");
                        Reply::Deleted {
                            note: Some(note).filter(|note| !note.is_empty()),
                        }
                    })
                });
            }
            Request::PictureSeen { number, .. } => {
                if let Some(looking) = &self.looking {
                    looking.seen(number);
                }
                self.reply(id, Reply::Done {})?;
            }
            request => {
                let conn = &self.client.conn;
                let asked = acts::act(&self.core, conn, request).or_else(|other| {
                    files::ask(&self.core, &self.phone, other, &mut self.last_part)
                });
                let asked = asked
                    .or_else(|other| terminals::ask(&self.core, conn, other))
                    .or_else(|other| web::ask(&self.core, &self.phone, other));
                match asked {
                    Ok(done) => self.work(id, done),
                    Err(other) => {
                        let done = turn_back::ask(&self.core, conn, other);
                        self.see_through(id, done);
                    }
                }
            }
        }
        Ok(())
    }

    fn offer(&mut self) -> Result<(), End> {
        let files = self.core.phones.files.offered(&self.phone);
        if files != self.offered {
            self.offered.clone_from(&files);
            self.out.event(Event::Offered { files })?;
        }
        Ok(())
    }

    fn tell_trouble(&mut self) -> Result<(), End> {
        let trouble = self.core.phones.trouble(&self.phone);
        if self.trouble != Some(trouble) {
            self.trouble = Some(trouble);
            self.out.event(Event::Notify { trouble })?;
        }
        Ok(())
    }

    fn devices_changed(&mut self) -> Result<(), End> {
        let name = self.core.phones.own_name(&self.core);
        self.each_open(|chat| chat.name_device(&name));
        let devices = self.core.phones.everywhere.others(&self.phone);
        if self.others.as_ref().is_some_and(|told| *told != devices) {
            self.others = Some(devices.clone());
            self.out.event(Event::Devices { devices })?;
        }
        Ok(())
    }

    /// Goes on with the requests during `work`, and then does what that answers.
    fn beside<D>(&mut self, work: impl Future<Output = D> + Send + 'static)
    where
        D: FnOnce(&mut Talk) -> Result<(), End> + Send + 'static,
    {
        self.work
            .push(Box::pin(async move { Box::new(work.await) as Done }));
    }

    fn work(&mut self, id: u64, reply: impl Future<Output = Reply> + Send + 'static) {
        self.beside(async move {
            let reply = reply.await;
            move |talk: &mut Talk| talk.reply(id, reply)
        });
    }

    fn watch_home(&mut self, id: u64, home: Home) -> Result<(), End> {
        let Some(home) = home else {
            return self.fail(id, Failure::Unavailable, "Feresa is still starting.");
        };
        let sessions = home.sessions.clone();
        self.home = Some(home);
        // It may have changed since it was read.
        self.home_changed = true;
        self.due = Some(Instant::now());
        self.reply(id, Reply::Home { sessions })
    }

    fn greeted(&self, app: AppInfo) {
        let (core, phone) = (self.core.clone(), self.phone.clone());
        self.core.phones.spawn(async move {
            let now = crate::store::now_ms();
            let greeted = core.phones.change_phone(&core, &phone, |phone| {
                phone.app = app;
                phone.last_seen_ms = Some(now);
            });
            greeted.await;
        });
    }

    fn open(&mut self, id: u64, thread_id: ThreadId, asked: u32) {
        self.opened += 1;
        let turn = self.opened;
        let waiting = Open::Asked {
            turn,
            held: Vec::new(),
            thread: None,
        };
        self.chats.insert(thread_id.clone(), waiting);
        let opening = pages::open(&self.core, &self.client.conn, thread_id.clone(), asked);
        self.beside(async move {
            let opened = opening.await;
            move |talk: &mut Talk| talk.opened(id, turn, thread_id, opened)
        });
    }

    fn older(&mut self, id: u64, thread_id: ThreadId, before: u32, asked: u32) {
        let conn = &self.client.conn;
        let page = pages::older(&self.core, conn, thread_id.clone(), before, asked);
        self.beside(async move {
            let page = page.await;
            move |talk: &mut Talk| {
                if let Ok(page) = &page
                    && let Some(Open::Ready(chat)) = talk.chats.get_mut(&thread_id)
                {
                    chat.older_sent(before, page.rows.last());
                }
                let reply = page.map(|page| Reply::Chat { page });
                talk.reply(id, reply.unwrap_or_else(refused))
            }
        });
    }

    fn opened(
        &mut self,
        id: u64,
        turn: u64,
        thread_id: ThreadId,
        opened: Result<Opened, RpcError>,
    ) -> Result<(), End> {
        let mine = match self.chats.get(&thread_id) {
            Some(Open::Asked { turn: asked, .. }) => *asked == turn,
            Some(Open::Ready(_)) => false,
            None => {
                // Closed meanwhile, but looking further back may have subscribed after that.
                self.leave(&thread_id);
                false
            }
        };
        let opened = match opened {
            Ok(opened) => opened,
            Err(err) => {
                if mine {
                    self.chats.remove(&thread_id);
                }
                return self.reply(id, refused(err));
            }
        };
        let (mut chat, page) = Chat::new(opened);
        self.reply(id, Reply::Chat { page })?;
        if !mine {
            return Ok(());
        }
        if let Some(Open::Asked { held, thread, .. }) = self.chats.remove(&thread_id) {
            for data in &held {
                chat.apply(data).map_err(|Missed| End::Behind)?;
            }
            if let Some(thread) = thread.filter(|t| t.updated_ms >= chat.thread.updated_ms) {
                chat.thread = *thread;
            }
        }
        // The devices may have changed since the name was read.
        chat.name_device(&self.core.phones.own_name(&self.core));
        chat.changed = true;
        self.chats
            .insert(thread_id.clone(), Open::Ready(Box::new(chat)));
        // Also one that is not marked unread: a window may show it without the owner there.
        self.read_along(&thread_id);
        self.soon();
        Ok(())
    }

    fn hear(&mut self, heard: Heard) -> Result<(), End> {
        match heard {
            Heard::Event(data) => match self.chats.get_mut(&data.thread_id) {
                Some(Open::Asked { held, .. }) => held.push(data),
                Some(Open::Ready(chat)) => {
                    chat.apply(&data).map_err(|Missed| End::Behind)?;
                    chat.changed = true;
                    self.soon();
                }
                None => {}
            },
            Heard::Thread(now) => {
                self.each_open(|chat| chat.hear_of(&now) && chat.thread.id != now.id);
                let id = now.id.clone();
                match self.chats.get_mut(&id) {
                    Some(Open::Asked { thread, .. }) => *thread = Some(Box::new(now)),
                    Some(Open::Ready(chat)) => {
                        let unread = now.unread;
                        chat.thread = now;
                        chat.changed = true;
                        if unread {
                            self.read_along(&id);
                        }
                        self.soon();
                    }
                    None => {}
                }
            }
            Heard::Session(session) => self.each_open(|chat| {
                let place = &mut chat.place;
                let is_new = place.session_id == session.id.0
                    && (place.session_title != session.title || place.runs != session.place);
                if is_new {
                    place.session_title.clone_from(&session.title);
                    place.runs.clone_from(&session.place);
                }
                is_new
            }),
            Heard::Draft(draft) => self.each_open(|chat| chat.hear_of_draft(draft.clone())),
            Heard::Suggestion(it) => self.each_open(|chat| chat.hear_of_suggestion(it.clone())),
            Heard::SessionGone(gone) => {
                self.gone(|chat| chat.place.session_id == gone.session_id.0)?;
            }
            Heard::ProjectGone(gone) => self.gone(|chat| chat.project_id == gone.project_id)?,
            Heard::Project(_) | Heard::Alert(_) => {}
        }
        Ok(())
    }

    /// Tells soon of the open chats this is news for.
    fn each_open(&mut self, hears: impl Fn(&mut Chat) -> bool) {
        for open in self.chats.values_mut() {
            if let Open::Ready(chat) = open
                && hears(chat)
            {
                chat.changed = true;
                self.due.get_or_insert_with(|| Instant::now() + GATHER);
            }
        }
    }

    fn gone(&mut self, went: impl Fn(&Chat) -> bool) -> Result<(), End> {
        let gone: Vec<ThreadId> = self
            .chats
            .iter()
            .filter(|(_, open)| matches!(open, Open::Ready(chat) if went(chat)))
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            self.chats.remove(&id);
            self.out.event(Event::ChatGone { thread_id: id.0 })?;
        }
        Ok(())
    }

    /// The phone shows this chat, so what ends in it has been seen. Only once the phone has been
    /// heard from since: iOS may have stopped the app without the connection knowing yet.
    fn read_along(&mut self, thread_id: &ThreadId) {
        let Some(Open::Ready(chat)) = self.chats.get_mut(thread_id) else {
            return;
        };
        if std::mem::replace(&mut chat.reading, true) {
            chat.read_again = true;
            return;
        }
        let (phone, thread_id) = (self.conn.clone(), thread_id.clone());
        self.beside(async move {
            let there = is_there(&phone).await;
            move |talk: &mut Talk| {
                talk.mark_read(thread_id, there);
                Ok(())
            }
        });
    }

    fn mark_read(&mut self, thread_id: ThreadId, there: bool) {
        // What is said once the phone has closed the chat was not seen on it.
        if !there || !matches!(self.chats.get(&thread_id), Some(Open::Ready(_))) {
            return;
        }
        let (core, conn) = (self.core.clone(), self.client.conn.clone());
        self.beside(async move {
            let params = ThreadMarkReadParams {
                thread_id: thread_id.clone(),
            };
            let read = core
                .phones
                .call::<ThreadMarkRead>(&core, &conn, params)
                .await;
            if let Err(err) = read {
                tracing::debug!("a chat a phone shows was not marked read: {}", err.message);
            }
            core.threads.tell(&thread_id, Command::ReadSoFar);
            move |talk: &mut Talk| {
                if let Some(Open::Ready(chat)) = talk.chats.get_mut(&thread_id) {
                    chat.reading = false;
                    if std::mem::take(&mut chat.read_again) {
                        talk.read_along(&thread_id);
                    }
                }
                Ok(())
            }
        });
    }

    fn leave(&self, thread_id: &ThreadId) {
        let params = ThreadCloseParams {
            thread_id: thread_id.clone(),
        };
        // It has done its work by the time it is called; the answer says nothing.
        drop(
            self.core
                .phones
                .call::<ThreadClose>(&self.core, &self.client.conn, params),
        );
    }

    fn soon(&mut self) {
        self.due.get_or_insert_with(|| Instant::now() + GATHER);
    }

    /// Reads the commands the open chats suggest since; those chats are told of after that.
    fn look_up(&mut self) {
        let mut unknown = Vec::new();
        for (thread_id, open) in &mut self.chats {
            if let Open::Ready(chat) = open
                && chat.changed
            {
                let ids = chat.unknown_suggestions();
                if !ids.is_empty() {
                    chat.changed = false;
                    unknown.push((thread_id.clone(), ids));
                }
            }
        }
        for (thread_id, ids) in unknown {
            let core = self.core.clone();
            self.beside(async move {
                let found = pages::suggestions(&core, ids).await;
                move |talk: &mut Talk| {
                    if let Some(Open::Ready(chat)) = talk.chats.get_mut(&thread_id) {
                        for it in found {
                            chat.hear_of_suggestion(it);
                        }
                        chat.changed = true;
                        talk.soon();
                    }
                    Ok(())
                }
            });
        }
    }

    /// Sends what has changed since the last time.
    fn tell(&mut self) -> Result<(), End> {
        self.due = None;
        if self.out.unsent() > BUSY_BYTES {
            self.soon();
            return Ok(());
        }
        self.look_up();
        for open in self.chats.values_mut() {
            if let Open::Ready(chat) = open
                && std::mem::take(&mut chat.changed)
            {
                for event in chat.changes() {
                    self.out.event(event)?;
                }
            }
        }
        if let Some(told) = &self.home
            && std::mem::take(&mut self.home_changed)
        {
            let now = self.home_changes.borrow_and_update().clone();
            if let Some(now) = now {
                let (changed, removed) = home::difference(&told.sessions, &now.sessions);
                self.home = Some(now);
                if !changed.is_empty() || !removed.is_empty() {
                    self.out.event(Event::Home { changed, removed })?;
                }
            }
        }
        Ok(())
    }

    /// Runs `work` to its end even when the phone goes away meanwhile.
    fn see_through(&mut self, id: u64, work: impl Future<Output = Reply> + Send + 'static) {
        let done = self.promise(id);
        self.core.phones.spawn(async move {
            let reply = work.await;
            let _ = done.send(Box::new(move |talk| talk.reply(id, reply)));
        });
    }

    /// Takes in what is sent to it as part of this phone's work.
    fn promise(&mut self, id: u64) -> oneshot::Sender<Done> {
        let (done, result) = oneshot::channel::<Done>();
        self.work.push(Box::pin(async move {
            result.await.unwrap_or_else(|_| {
                Box::new(move |talk| talk.fail(id, Failure::Unavailable, "Feresa is stopping."))
            })
        }));
        done
    }
}

async fn live_news(looking: &mut Option<Looking>) -> Event {
    match looking {
        Some(looking) => looking.next().await,
        None => std::future::pending().await,
    }
}

/// One inside the other, for a file a page gets.
const MOST_FOLDERS: usize = 64;

/// Whether what is kept of a request, or looked up by, is no longer than it can rightly be.
fn is_brief(request: &Request) -> bool {
    match request {
        Request::Hello { app, .. } => is_short(app),
        Request::OpenChat { thread_id, .. }
        | Request::OlderRows { thread_id, .. }
        | Request::CloseChat { thread_id }
        | Request::Stop { thread_id }
        | Request::Retry { thread_id }
        | Request::RewindUndo { thread_id }
        | Request::Changes { thread_id }
        | Request::Diff { thread_id, .. } => are_short([thread_id]),
        Request::Send {
            thread_id, videos, ..
        } => videos.len() <= MOST_VIDEOS && are_short([thread_id].into_iter().chain(videos)),
        Request::PicturePart { picture_id, .. } => are_short([picture_id]),
        Request::ProjectIcon { icon } => are_short([icon]),
        Request::DeleteSession { session_id } => are_short([session_id]),
        Request::SendNow { thread_id, item_id }
        | Request::CheckHeld { thread_id, item_id }
        | Request::RewindCheck { thread_id, item_id }
        | Request::ForkCheck { thread_id, item_id }
        | Request::Fork {
            thread_id, item_id, ..
        }
        | Request::Rewind {
            thread_id, item_id, ..
        } => are_short([thread_id, item_id]),
        Request::SetModel {
            thread_id,
            model,
            effort,
        } => are_short([thread_id, model].into_iter().chain(effort)),
        Request::SetMode { thread_id, mode } => are_short([thread_id, mode]),
        Request::Picture {
            thread_id,
            picture_id,
            ..
        } => are_short([thread_id, picture_id]),
        Request::Answer {
            answer_id,
            thread_id,
            item_id,
            answer,
        } => {
            let proposal = match answer {
                Answer::Proposal { id, .. } => Some(id),
                _ => None,
            };
            are_short([answer_id, thread_id, item_id].into_iter().chain(proposal))
        }
        Request::SetPush { push } => {
            let card = push
                .card
                .iter()
                .flat_map(|card| [&card.card_id, &card.token]);
            are_short(
                [&push.device_token, &push.start_token]
                    .into_iter()
                    .flatten()
                    .chain(card),
            )
        }
        Request::Log { lines } => log::is_brief(lines),
        Request::Issues { project_id, query } => are_short([project_id, query]),
        Request::Start {
            session, videos, ..
        } => {
            let issue = session.issue.iter();
            let picks = [&session.model, &session.effort, &session.mode];
            videos.len() <= MOST_VIDEOS
                && are_short(videos)
                && are_short(
                    [&session.session_id, &session.thread_id, &session.project_id]
                        .into_iter()
                        .chain(picks.into_iter().flatten())
                        .chain(issue.flat_map(|issue| [&issue.title, &issue.url])),
                )
        }
        Request::Folders { path } => are_short(path),
        Request::BringFiles {
            batch_id,
            folder,
            files,
        } => {
            files.len() <= MOST_FILES
                && are_short([batch_id].into_iter().chain(folder))
                && are_short(files.iter().map(|file| &file.name))
        }
        Request::BringVideos {
            send_id,
            thread_id,
            files,
        } => {
            files.len() <= MOST_VIDEOS
                && are_short([send_id, thread_id])
                && are_short(files.iter().map(|file| &file.name))
        }
        Request::FilePart { batch_id, .. }
        | Request::PlaceFiles { batch_id }
        | Request::DropFiles { batch_id }
        | Request::FetchPart { batch_id, .. }
        | Request::FilesFetched { batch_id, .. } => are_short([batch_id]),
        Request::Look { at } => match at {
            Some(Look::Terminal {
                thread_id,
                terminal_id,
            }) => are_short([thread_id].into_iter().chain(terminal_id)),
            Some(Look::Page {
                thread_id, page_id, ..
            }) => are_short([thread_id].into_iter().chain(page_id)),
            None => true,
        },
        Request::StartTerminal { thread_id, .. } | Request::OpenPage { thread_id, .. } => {
            are_short([thread_id])
        }
        Request::TerminalInput {
            thread_id,
            terminal_id,
            ..
        }
        | Request::EndTerminal {
            thread_id,
            terminal_id,
        } => are_short([thread_id, terminal_id]),
        Request::UsePage {
            thread_id, page_id, ..
        } => are_short([thread_id, page_id]),
        Request::PageFilePart {
            file_id,
            folders,
            name,
            ..
        } => folders.len() <= MOST_FOLDERS && are_short(folders.iter().chain([file_id, name])),
        Request::PictureSeen { page_id, .. } => are_short([page_id]),
        Request::WatchHome {}
        | Request::WatchFiles {}
        | Request::WatchDevices {}
        | Request::WatchNotify {}
        | Request::StartOptions {}
        | Request::Unpair {} => true,
    }
}

async fn read(mut rx: RecvStream, asked: mpsc::Sender<Vec<u8>>) {
    while let Some(body) = read_frame(&mut rx, MAX_FRAME).await {
        if asked.send(body).await.is_err() {
            return;
        }
    }
}

/// Whether anything comes from the phone from now on. Its system answers for as long as the app
/// runs, so this takes a moment, not the owner.
async fn is_there(conn: &Connection) -> bool {
    let before = conn.stats().udp_rx.datagrams;
    while conn.close_reason().is_none() {
        tokio::time::sleep(HEARD_EVERY).await;
        if conn.stats().udp_rx.datagrams > before {
            return true;
        }
    }
    false
}
