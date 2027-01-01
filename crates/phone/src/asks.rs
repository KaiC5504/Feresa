//! What the app asks of one device: a chat on it, a message, a new session.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_phone_protocol::{
    Answer, Answered, ChatPage, MOST_PICTURE_BYTES, MOST_PICTURES, MOST_VIDEOS, NewSession, Reply,
    Request, SentPicture, StartOptions,
};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::device::{PATIENCE, call, within};
use crate::messages::{NEW_SESSION, SavedMessage};
use crate::state::Shared;
use crate::{
    NewPicture, NewVideos, Phone, PhoneError, SessionPicks, broken, failed, files, lock, safely,
    saved,
};

/// A longer one would not fit one frame.
const MOST_TEXT: usize = 1 << 20;

#[uniffi::export]
impl Phone {
    /// The chat's last rows; it then stays up to date through `chat_changed` until `close_chat`,
    /// also when this fails because its device is out of reach.
    pub async fn open_chat(&self, thread_id: String) -> Result<ChatPage, PhoneError> {
        let device = self.all.with_chat(&thread_id);
        self.all.leave_elsewhere(&device, &thread_id);
        let page = device.attempt(|shared| async move {
            let _need = shared.need();
            let saved = shared.saved_chat(&thread_id);
            let page = shared.with(|state| state.open_chat(&thread_id, saved));
            within(&shared, PATIENCE, page).await?;
            let page = shared.lock().open_page(&thread_id);
            page.ok_or(PhoneError::NotFound)
        });
        page.await
    }

    /// The whole page of an open chat, with earlier rows added in front.
    pub async fn older(&self, thread_id: String) -> Result<ChatPage, PhoneError> {
        let device = self.all.with_page(&thread_id);
        let page = device.attempt(|shared| async move {
            if let Some(rows) = shared.with(|state| state.older(&thread_id))? {
                within(&shared, PATIENCE, rows).await?;
            }
            let page = shared.lock().open_page(&thread_id);
            page.ok_or(PhoneError::NotFound)
        });
        page.await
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
        let answered = device.attempt(|shared| async move {
            let _need = shared.need();
            let answered = shared.with(|state| {
                if state.pairing.is_none() {
                    return Err(PhoneError::NotPaired);
                }
                Ok(state.keep_answer(thread_id, item_id, answer))
            })?;
            within(&shared, Duration::from_millis(within_ms), answered).await
        });
        answered.await
    }

    /// Returns once the chat's device has the message, or with `OutOfReach` after `within_ms`: it
    /// then goes again by itself on every connection until the device has it, once.
    pub async fn send(
        &self,
        thread_id: String,
        text: String,
        pictures: Vec<NewPicture>,
        videos: Option<NewVideos>,
        within_ms: u64,
    ) -> Result<(), PhoneError> {
        let device = self.all.with_chat(&thread_id);
        let sent = device.attempt(|shared| async move {
            fits(&text, &pictures, videos.as_ref())?;
            let _need = shared.need();
            let sent = keep_message(&shared, thread_id, None, text, pictures, videos)?;
            within(&shared, Duration::from_millis(within_ms), sent).await
        });
        sent.await
    }

    /// Keeps a new session with its first message, and returns its chat at once. The device makes
    /// the session on the connection there is or the next one, once.
    pub async fn start(
        &self,
        picks: SessionPicks,
        text: String,
        pictures: Vec<NewPicture>,
        videos: Option<NewVideos>,
    ) -> Result<String, PhoneError> {
        let device = self.all.one(picks.device.as_deref())?;
        let thread_id = device.attempt(|shared| async move {
            fits(&text, &pictures, videos.as_ref())?;
            let thread_id = Uuid::now_v7().to_string();
            let chat = thread_id.clone();
            let kept = keep_message(&shared, chat, Some(picks), text, pictures, videos)?;
            // It is told of like any message nobody waits for.
            drop(kept);
            Ok(thread_id)
        });
        thread_id.await
    }

    /// What a new session can start with, as the device last said.
    pub fn saved_start_options(&self, device: Option<String>) -> Option<StartOptions> {
        let saved = || saved::load_start(&self.all.one(device.as_deref()).ok()?.shared.dir);
        safely(saved).flatten()
    }

    pub async fn start_options(&self, device: Option<String>) -> Result<StartOptions, PhoneError> {
        let device = self.all.one(device.as_deref())?;
        let Reply::StartOptions(options) = device.call(Request::StartOptions {}).await? else {
            return Err(broken());
        };
        let _disk = lock(&device.shared.disk);
        // Not into the folder of a pairing that ended meanwhile.
        if device.shared.lock().pairing.is_some() {
            saved::put_start(&device.shared.dir, &options);
        }
        Ok(options)
    }

    /// The icon of a project on Home, from the device its session is on.
    pub async fn project_icon(
        &self,
        device: Option<String>,
        icon: String,
    ) -> Result<Vec<u8>, PhoneError> {
        let device = self.all.one(device.as_deref())?;
        let Reply::Picture { data, .. } = device.call(Request::ProjectIcon { icon }).await? else {
            return Err(broken());
        };
        BASE64.decode(data).map_err(|_| broken())
    }

    /// A picture in a chat, kept on the phone once it has come.
    pub async fn picture(
        &self,
        thread_id: String,
        picture_id: String,
    ) -> Result<Vec<u8>, PhoneError> {
        let device = self.all.with_page(&thread_id);
        let picture = device.attempt(|shared| async move {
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
            let _disk = lock(&shared.disk);
            // Not into the folder of a pairing that ended meanwhile.
            if shared.lock().pairing.is_some() {
                saved::put_picture(&shared.dir, &picture_id, &picture);
            }
            Ok(picture)
        });
        picture.await
    }
}

/// Whether one message can carry it all.
fn fits(text: &str, pictures: &[NewPicture], videos: Option<&NewVideos>) -> Result<(), PhoneError> {
    let size: usize = pictures.iter().map(|picture| picture.data.len()).sum();
    let why = if pictures.len() > MOST_PICTURES || size > MOST_PICTURE_BYTES {
        "Those pictures are too big to send at once."
    } else if videos.is_some_and(|it| it.again.len() + it.files.len() > MOST_VIDEOS) {
        "Those are too many videos for one message."
    } else if text.len() > MOST_TEXT {
        "That message is too long to send."
    } else {
        return Ok(());
    };
    Err(failed(why))
}

/// Keeps the message, on disk first, and starts it on its way. With `picks` it is to start the
/// session its chat is in.
fn keep_message(
    shared: &Arc<Shared>,
    thread_id: String,
    picks: Option<SessionPicks>,
    text: String,
    pictures: Vec<NewPicture>,
    videos: Option<NewVideos>,
) -> Result<oneshot::Receiver<Result<(), PhoneError>>, PhoneError> {
    let (title, project) = match &picks {
        Some(picks) => (NEW_SESSION.into(), picks.project.clone()),
        None => shared.chat_names(&thread_id),
    };
    let start = picks.map(|picks| NewSession {
        session_id: Uuid::now_v7().to_string(),
        thread_id: thread_id.clone(),
        project_id: picks.project_id,
        worktree: picks.worktree,
        issue: picks.issue,
        model: picks.model,
        effort: picks.effort,
        mode: picks.mode,
    });
    // Held throughout, so that the saver does not take the pictures for left ones.
    let _disk = lock(&shared.disk);
    if shared.lock().pairing.is_none() {
        return Err(PhoneError::NotPaired);
    }
    let mut sent = Vec::new();
    let mut bytes = Vec::new();
    for picture in pictures {
        let picture_id = Uuid::now_v7().to_string();
        saved::put_outgoing(&shared.dir, &picture_id, &picture.data)
            .map_err(|err| failed(format!("The picture could not be kept: {err}")))?;
        sent.push(SentPicture {
            picture_id,
            media_type: picture.media_type,
            size: picture.data.len() as u64,
        });
        bytes.push(picture.data);
    }
    let (send_id, again, videos) = match videos {
        // Last, as what fails after it would lose them.
        Some(NewVideos {
            send_id,
            again,
            files,
        }) => {
            let send_id = Uuid::parse_str(&send_id).map_err(failed)?.to_string();
            let names = files::take_videos(shared, &send_id, &thread_id, files)?;
            (send_id, again, names)
        }
        None => (Uuid::now_v7().to_string(), Vec::new(), Vec::new()),
    };
    let message = SavedMessage {
        send_id,
        thread_id,
        text,
        pictures: sent,
        again,
        videos,
        at_ms: shared.lock().now_ms(),
        title,
        project,
        tried_ms: None,
        start,
        refused: None,
        handed_over: 0,
    };
    Ok(shared.with(|state| state.keep_message(message, bytes)))
}
