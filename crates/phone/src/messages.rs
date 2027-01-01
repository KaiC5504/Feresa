//! Messages on their way to the PC, in the order they were written, and the sessions some of them
//! start. Each goes again on every connection, with the same id, until the PC has it.

use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_phone_protocol::{
    ChatPage, LogLevel, Mark, NewSession, PICTURE_PART, Reply, Request, SentPicture,
};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tokio::time::Instant;

use crate::files::Over;
use crate::link::{Link, What};
use crate::state::{Due, KEPT_FOR_MS, State, Tell, add_chat, tell};
use crate::{NewPicture, PhoneError, SessionPicks, TakenBack, WaitingMessage, failed};

/// How often a PC that says "soon" is asked again.
const TRIES: u32 = 20;
/// What a chat is called until the PC has named it.
pub const NEW_SESSION: &str = "New session";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedMessage {
    pub send_id: String,
    pub thread_id: String,
    pub text: String,
    #[serde(default)]
    pub pictures: Vec<SentPicture>,
    /// The videos the PC has from earlier messages.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub again: Vec<String>,
    /// By name; the files are those of the transfer with this `send_id`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub videos: Vec<String>,
    pub at_ms: i64,
    /// What its chat was called when it was written.
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub project: String,
    /// Since when the PC may have it, so that only the PC can say what came of it.
    #[serde(default = "long_ago")]
    pub tried_ms: Option<i64>,
    /// The session it starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<NewSession>,
    /// Why the PC would not take it. It then waits for the owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// How many times it went to another device. Should the app end with a copy on both, this
    /// tells the one that counts.
    #[serde(default)]
    pub handed_over: u32,
}

impl SavedMessage {
    fn videos_in_all(&self) -> usize {
        self.again.len() + self.videos.len()
    }
}

/// Messages kept before `tried_ms` was may all have been sent, as soon as they were written.
fn long_ago() -> Option<i64> {
    Some(0)
}

pub struct Outgoing {
    pub saved: SavedMessage,
    /// In the order of `saved.pictures`.
    pictures: Vec<Arc<Vec<u8>>>,
    due: Due,
    /// Its videos are not all on the PC yet, and go before it.
    waits_for_videos: bool,
    /// The picture being sent, and how much of it the PC has.
    at: (usize, usize),
    tries: u32,
    /// The PC has it, but the page does not show it yet.
    taken: bool,
    waiters: Vec<Tell<()>>,
}

impl Outgoing {
    /// `pictures` is `None` when they could not all be read back.
    pub fn new(mut saved: SavedMessage, pictures: Option<Vec<Vec<u8>>>) -> Self {
        if pictures.is_none() && saved.refused.is_none() {
            saved.refused = Some("Its pictures are gone from your iPhone.".into());
        }
        Self {
            waits_for_videos: !saved.videos.is_empty(),
            saved,
            pictures: pictures.into_iter().flatten().map(Arc::new).collect(),
            due: Due::Now,
            at: (0, 0),
            tries: 0,
            taken: false,
            waiters: Vec::new(),
        }
    }

    fn waits(&self) -> bool {
        !self.taken && self.saved.refused.is_none()
    }

    /// Its session is being made, which can take the PC a while.
    fn is_starting(&self) -> bool {
        self.saved.start.is_some() && self.due == Due::Sent && self.is_all_there()
    }

    /// The PC has its pictures, so what goes next is the message itself.
    fn is_all_there(&self) -> bool {
        self.at.0 >= self.pictures.len()
    }

    /// No device can have it, and the one its chat is on is to get it.
    fn is_unclaimed(&self) -> bool {
        self.waits() && self.saved.tried_ms.is_none() && self.saved.start.is_none()
    }

    fn is_untouched(&self) -> bool {
        self.at == (0, 0) && self.due != Due::Sent
    }

    /// Others can go before it, but not those of its own chat.
    fn holds_up_its_chat(&self) -> bool {
        self.waits_for_videos || self.is_starting()
    }

    fn start_over(&mut self, due: Due) {
        self.due = due;
        self.at = (0, 0);
    }

    fn next_request(&self) -> Request {
        let (picture, at) = self.at;
        match self.pictures.get(picture) {
            Some(bytes) => {
                let end = bytes.len().min(at + PICTURE_PART);
                Request::PicturePart {
                    picture_id: self.saved.pictures[picture].picture_id.clone(),
                    at: at as u64,
                    data: BASE64.encode(&bytes[at..end]),
                }
            }
            None => {
                let SavedMessage {
                    send_id,
                    thread_id,
                    text,
                    pictures,
                    again,
                    videos,
                    start,
                    ..
                } = self.saved.clone();
                let videos = [again, videos].concat();
                match start {
                    Some(session) => Request::Start {
                        send_id,
                        session: Box::new(session),
                        text,
                        pictures,
                        videos,
                    },
                    None => Request::Send {
                        send_id,
                        thread_id,
                        text,
                        pictures,
                        videos,
                    },
                }
            }
        }
    }

    /// The PC has the part last sent.
    fn part_sent(&mut self) {
        let (picture, at) = self.at;
        let Some(bytes) = self.pictures.get(picture) else {
            return;
        };
        self.at = match at + PICTURE_PART {
            next if next < bytes.len() => (picture, next),
            _ => (picture + 1, 0),
        };
        self.due = Due::Now;
    }
}

impl State {
    pub fn keep_message(
        &mut self,
        saved: SavedMessage,
        pictures: Vec<Vec<u8>>,
    ) -> oneshot::Receiver<Result<(), PhoneError>> {
        let (tx, rx) = oneshot::channel();
        let thread_id = saved.thread_id.clone();
        let send_id = saved.send_id.clone();
        let (pictures_kept, videos) = (saved.pictures.len(), saved.videos_in_all());
        let text = format!("kept {send_id}, {pictures_kept} pictures, {videos} videos");
        self.note(LogLevel::Info, "message", &text);
        let mut message = Outgoing::new(saved, Some(pictures));
        message.waiters.push(tx);
        self.messages.push(message);
        self.settle_videos(&send_id);
        self.wrote_back(&thread_id);
        self.messages_changed(&thread_id);
        self.send_due();
        rx
    }

    /// The chat's messages the page does not show yet, oldest first.
    pub fn waiting_messages(&self, thread_id: &str) -> Vec<WaitingMessage> {
        self.messages
            .iter()
            .filter(|message| message.saved.thread_id == thread_id)
            .map(|message| self.waiting(message))
            .collect()
    }

    /// Every chat's messages the PC does not have, oldest first.
    pub fn all_waiting(&self) -> Vec<WaitingMessage> {
        let kept = self.messages.iter().filter(|message| !message.taken);
        kept.map(|message| self.waiting(message)).collect()
    }

    fn waiting(&self, message: &Outgoing) -> WaitingMessage {
        let saved = message.saved.clone();
        let videos = saved.videos_in_all() as u32;
        WaitingMessage {
            send_id: saved.send_id,
            device: self.device_id(),
            thread_id: saved.thread_id,
            title: saved.title,
            project: saved.project,
            text: saved.text,
            pictures: saved.pictures.len() as u32,
            videos,
            at_ms: saved.at_ms,
            starts: saved.start.is_some(),
            can_change: self.can_change(message),
            refused: saved.refused,
        }
    }

    /// The PC refused it or was never given any of it; another may be there already.
    fn can_change(&self, message: &Outgoing) -> bool {
        message.saved.refused.is_some()
            || (message.saved.tried_ms.is_none() && (message.is_untouched() || self.link.is_none()))
    }

    pub fn anything_waits(&self) -> bool {
        self.messages.iter().any(Outgoing::waits)
    }

    /// The message that starts this chat, while the PC does not have it.
    fn start_of(&self, thread_id: &str) -> Option<&SavedMessage> {
        let mut kept = self.messages.iter().filter(|message| !message.taken);
        let of_it = |message: &&Outgoing| {
            message.saved.start.is_some() && message.saved.thread_id == thread_id
        };
        kept.find(of_it).map(|message| &message.saved)
    }

    /// The PC cannot know this chat yet.
    pub fn is_to_start(&self, thread_id: &str) -> bool {
        self.start_of(thread_id).is_some()
    }

    /// An empty page for a chat the PC has not made yet.
    pub fn page_to_start(&self, thread_id: &str) -> Option<ChatPage> {
        let saved = self.start_of(thread_id)?;
        let session = saved.start.as_ref()?;
        Some(ChatPage {
            thread_id: thread_id.to_owned(),
            session_id: session.session_id.clone(),
            title: saved.title.clone(),
            project: saved.project.clone(),
            mark: Mark::Idle,
            first_item: 0,
            rows: Vec::new(),
            about: None,
            read: None,
        })
    }

    /// The messages that can still go to another device, in their order.
    pub fn unclaimed(&self) -> Vec<SavedMessage> {
        let kept = self.messages.iter().filter(|it| it.is_unclaimed());
        kept.map(|message| message.saved.clone()).collect()
    }

    pub fn pictures_of(&self, send_id: &str) -> Vec<Arc<Vec<u8>>> {
        let mut kept = self.messages.iter();
        let message = kept.find(|message| message.saved.send_id == send_id);
        message.map_or_else(Vec::new, |message| message.pictures.clone())
    }

    /// Takes it out for another device, unless this one may have it by now.
    pub fn give_away(&mut self, send_id: &str) -> Option<Outgoing> {
        let of_it = |it: &Outgoing| it.is_unclaimed() && it.saved.send_id == send_id;
        let at = self.messages.iter().position(of_it)?;
        let message = self.messages.remove(at);
        self.let_videos_go(send_id);
        self.messages_changed(&message.saved.thread_id);
        self.note(LogLevel::Info, "message", &format!("given away {send_id}"));
        self.send_due();
        Some(message)
    }

    /// `saved` is how the message is kept here.
    pub fn take_over(&mut self, mut message: Outgoing, saved: SavedMessage) {
        message.start_over(Due::Now);
        message.tries = 0;
        message.waits_for_videos = !saved.videos.is_empty();
        message.saved = saved;
        let SavedMessage {
            send_id,
            thread_id,
            at_ms,
            ..
        } = message.saved.clone();
        let later = |it: &Outgoing| it.saved.at_ms > at_ms && it.is_untouched();
        let place = self.messages.iter().position(later);
        let place = place.unwrap_or(self.messages.len());
        self.messages.insert(place, message);
        self.note(LogLevel::Info, "message", &format!("taken over {send_id}"));
        self.messages_changed(&thread_id);
        self.send_due();
    }

    pub fn take_back(&mut self, send_id: &str) -> Option<TakenBack> {
        let of_it = |message: &Outgoing| message.saved.send_id == send_id;
        let at = self.messages.iter().position(of_it)?;
        if !self.can_change(&self.messages[at]) {
            return None;
        }
        let message = self.messages.remove(at);
        let videos = self.take_back_videos(send_id);
        self.messages_changed(&message.saved.thread_id);
        self.send_due();
        let device = self.device_id();
        let project = message.saved.project;
        let picks = message.saved.start.map(|session| SessionPicks {
            device: Some(device.clone()),
            project_id: session.project_id,
            project,
            worktree: session.worktree,
            issue: session.issue,
            model: session.model,
            effort: session.effort,
            mode: session.mode,
        });
        let pictures = message.saved.pictures.into_iter().zip(message.pictures);
        Some(TakenBack {
            text: message.saved.text,
            picks,
            again: message.saved.again,
            videos,
            pictures: pictures
                .map(|(sent, bytes)| NewPicture {
                    media_type: sent.media_type,
                    data: bytes.to_vec(),
                })
                .collect(),
        })
    }

    /// A new connection: nothing the last one was sent counts but a whole message.
    pub fn start_messages(&mut self, now_ms: i64) {
        self.linked_ms = now_ms;
        let mut old = Vec::new();
        for message in self.messages.iter_mut().filter(|message| message.waits()) {
            message.start_over(Due::Now);
            message.tries = 0;
            let saved = &message.saved;
            let is_old = |tried_ms: i64| now_ms - tried_ms.max(saved.at_ms) >= KEPT_FOR_MS;
            if saved.tried_ms.is_some_and(is_old)
                && message.waiters.iter().all(oneshot::Sender::is_closed)
            {
                old.push(message.saved.send_id.clone());
            }
        }
        for send_id in old {
            let device = self.called();
            let device = device.as_deref().unwrap_or("your PC");
            let why =
                format!("It was sent more than a day ago, and {device} never said that it has it.");
            self.refuse_message(&send_id, failed(why));
        }
    }

    pub fn messages_due(&self) -> Option<Due> {
        Some(self.messages[self.next_message()?].due)
    }

    /// One at a time, but a session being made, or videos on their way, hold up only their own chat.
    fn next_message(&self) -> Option<usize> {
        let mut held_up = Vec::new();
        self.messages.iter().position(|message| {
            let thread_id = message.saved.thread_id.as_str();
            if !message.waits() || held_up.contains(&thread_id) {
                return false;
            }
            if self.seeks_places() && message.is_unclaimed() {
                return false;
            }
            if message.holds_up_its_chat() {
                held_up.push(thread_id);
                return false;
            }
            true
        })
    }

    pub fn send_messages(&mut self, link: &Link) {
        while let Some(at) = self.next_message() {
            let next = &mut self.messages[at];
            if !next.due.is_ready(Instant::now()) {
                return;
            }
            next.due = Due::Sent;
            let what = What::Message(next.saved.send_id.clone());
            let request = next.next_request();
            if next.is_all_there() && next.saved.tried_ms.is_none() {
                next.saved.tried_ms = Some(self.linked_ms);
                let thread_id = next.saved.thread_id.clone();
                self.messages_changed(&thread_id);
            }
            link.ask(request, what);
        }
    }

    /// `soon` when the PC says that trying again may work, else why it would not take it.
    pub fn message_replied(
        &mut self,
        send_id: &str,
        reply: &Reply,
        soon: Option<Due>,
        failed: Option<PhoneError>,
    ) {
        let of_it = |message: &&mut Outgoing| message.saved.send_id == send_id;
        let Some(message) = self.messages.iter_mut().find(of_it) else {
            return;
        };
        match (reply, soon) {
            (Reply::Done {}, _) => message.part_sent(),
            (Reply::Sent {}, _) => {
                message.taken = true;
                tell(std::mem::take(&mut message.waiters), &Ok(()));
                let thread_id = message.saved.thread_id.clone();
                self.drop_shown_messages(&thread_id);
                self.messages_changed(&thread_id);
                self.note(LogLevel::Info, "message", &format!("sent {send_id}"));
            }
            (_, Some(due)) if message.tries < TRIES => {
                message.tries += 1;
                message.start_over(due);
            }
            _ => {
                let error = failed.unwrap_or_else(|| self.odd());
                self.refuse_message(send_id, error);
            }
        }
        self.send_due();
    }

    /// Has the message go on, or wait for the owner, by how its videos have fared.
    pub fn settle_videos(&mut self, send_id: &str) {
        let of_it = |message: &&mut Outgoing| message.saved.send_id == send_id;
        let Some(message) = self.messages.iter_mut().find(of_it) else {
            return;
        };
        if message.saved.videos.is_empty() {
            return;
        }
        if message.saved.refused.is_some() {
            return self.videos_refused(send_id);
        }
        match self.files.over(send_id) {
            Some(None) => {}
            Some(Some(Over::Done)) => {
                message.waits_for_videos = false;
                self.send_due();
            }
            Some(Some(Over::Failed(why))) => self.refuse_message(send_id, failed(why)),
            None => {
                let gone = failed("Its video is gone from your iPhone.");
                self.refuse_message(send_id, gone);
            }
        }
    }

    fn refuse_message(&mut self, send_id: &str, error: PhoneError) {
        let of_it = |message: &&mut Outgoing| message.saved.send_id == send_id;
        let Some(message) = self.messages.iter_mut().find(of_it) else {
            return;
        };
        message.saved.refused = Some(error.to_string());
        let refused = format!("refused {send_id}: {}", error.name());
        let thread_id = message.saved.thread_id.clone();
        self.news.unsent.push((thread_id.clone(), error.clone()));
        tell(std::mem::take(&mut message.waiters), &Err(error));
        self.messages_changed(&thread_id);
        self.videos_refused(send_id);
        self.note(LogLevel::Warn, "message", &refused);
    }

    /// Lets go of messages the PC has, once the chat's page shows them or nobody looks at it.
    pub fn drop_shown_messages(&mut self, thread_id: &str) {
        let page = self.open_page(thread_id);
        let shown = |message: &mut Outgoing| {
            message.saved.thread_id == thread_id
                && match &page {
                    Some(page) => page.rows.iter().any(|row| row.id == message.saved.send_id),
                    None => message.taken,
                }
        };
        self.let_go(shown);
    }

    /// The PC's page is new, so a message it has but does not show has scrolled out of it.
    pub fn drop_taken_messages(&mut self, thread_id: &str) {
        self.drop_shown_messages(thread_id);
        self.let_go(|message| message.saved.thread_id == thread_id && message.taken);
    }

    fn let_go(&mut self, which: impl FnMut(&mut Outgoing) -> bool) {
        let gone: Vec<Outgoing> = self.messages.extract_if(.., which).collect();
        if gone.is_empty() {
            return;
        }
        for message in gone {
            tell(message.waiters, &Ok(()));
            self.videos_through(&message.saved.send_id);
        }
        self.unsaved.messages = true;
        self.news.home = true;
        // The page can show one before its reply is here, and the next waited for it.
        self.send_due();
    }

    fn messages_changed(&mut self, thread_id: &str) {
        self.unsaved.messages = true;
        self.unsaved.urgent = true;
        self.news.home = true;
        add_chat(&mut self.news.chats, thread_id);
    }

    /// Those the PC does not have.
    pub fn messages_to_save(&self) -> Vec<SavedMessage> {
        let kept = self.messages.iter().filter(|message| !message.taken);
        kept.map(|message| message.saved.clone()).collect()
    }
}
