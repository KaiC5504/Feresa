//! Messages on their way to the PC, one at a time and in the order they were written. Each goes
//! again on every connection, with the same id, until the PC has it.

use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_phone_protocol::{LogLevel, PICTURE_PART, Reply, Request, SentPicture};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tokio::time::Instant;

use crate::link::{Link, What};
use crate::state::{Due, KEPT_FOR_MS, State, Tell, tell};
use crate::{NewPicture, PhoneError, TakenBack, WaitingMessage};

/// How often a PC that says "soon" is asked again.
const TRIES: u32 = 20;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedMessage {
    pub send_id: String,
    pub thread_id: String,
    pub text: String,
    #[serde(default)]
    pub pictures: Vec<SentPicture>,
    pub at_ms: i64,
    /// Why the PC would not take it. It then waits for the owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
}

pub struct Outgoing {
    pub saved: SavedMessage,
    /// In the order of `saved.pictures`.
    pictures: Vec<Arc<Vec<u8>>>,
    due: Due,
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
            None => Request::Send {
                send_id: self.saved.send_id.clone(),
                thread_id: self.saved.thread_id.clone(),
                text: self.saved.text.clone(),
                pictures: self.saved.pictures.clone(),
            },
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
        let text = format!("kept {}, {} pictures", saved.send_id, saved.pictures.len());
        self.note(LogLevel::Info, "message", &text);
        let mut message = Outgoing::new(saved, Some(pictures));
        message.waiters.push(tx);
        self.messages.push(message);
        self.messages_changed(&thread_id);
        self.send_due();
        rx
    }

    /// The chat's messages the page does not show yet, oldest first.
    pub fn waiting_messages(&self, thread_id: &str) -> Vec<WaitingMessage> {
        self.messages
            .iter()
            .filter(|message| message.saved.thread_id == thread_id)
            .map(|message| WaitingMessage {
                send_id: message.saved.send_id.clone(),
                text: message.saved.text.clone(),
                pictures: message.saved.pictures.len() as u32,
                refused: message.saved.refused.clone(),
            })
            .collect()
    }

    /// Only one the PC refused: another may be there already.
    pub fn take_back(&mut self, send_id: &str) -> Option<TakenBack> {
        let refused = |message: &Outgoing| {
            message.saved.send_id == send_id && message.saved.refused.is_some()
        };
        let at = self.messages.iter().position(refused)?;
        let message = self.messages.remove(at);
        self.messages_changed(&message.saved.thread_id);
        let pictures = message.saved.pictures.into_iter().zip(message.pictures);
        Some(TakenBack {
            text: message.saved.text,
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
        let mut old = Vec::new();
        for message in self.messages.iter_mut().filter(|message| message.waits()) {
            message.start_over(Due::Now);
            message.tries = 0;
            if message.waiters.iter().all(oneshot::Sender::is_closed)
                && now_ms - message.saved.at_ms >= KEPT_FOR_MS
            {
                old.push(message.saved.send_id.clone());
            }
        }
        for send_id in old {
            let why =
                "It waited for more than a day, and your PC never said that it has it.".into();
            self.refuse_message(&send_id, PhoneError::Failed { message: why });
        }
    }

    pub fn messages_due(&self) -> Option<Due> {
        let next = self.messages.iter().find(|message| message.waits())?;
        Some(next.due)
    }

    pub fn send_messages(&mut self, link: &Link) {
        let Some(next) = self.messages.iter_mut().find(|message| message.waits()) else {
            return;
        };
        if next.due.is_ready(Instant::now()) {
            next.due = Due::Sent;
            let what = What::Message(next.saved.send_id.clone());
            link.ask(next.next_request(), what);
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
                let error = failed.unwrap_or(PhoneError::Failed {
                    message: "The PC answered something else than was asked.".into(),
                });
                self.refuse_message(send_id, error);
            }
        }
        self.send_due();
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
        }
        self.unsaved.messages = true;
        // The page can show one before its reply is here, and the next waited for it.
        self.send_due();
    }

    fn messages_changed(&mut self, thread_id: &str) {
        self.unsaved.messages = true;
        self.unsaved.urgent = true;
        self.news.chat(thread_id);
    }

    /// Those the PC does not have.
    pub fn messages_to_save(&self) -> Vec<SavedMessage> {
        let kept = self.messages.iter().filter(|message| !message.taken);
        kept.map(|message| message.saved.clone()).collect()
    }
}
