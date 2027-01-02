//! What a phone does in a chat, and the parts of it that are too big for its page: pictures,
//! changed files and their diffs.

use std::collections::HashMap;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use feresa_phone_protocol as phone;
use feresa_phone_protocol::{
    MOST_PICTURE_BYTES, MOST_PICTURES, PICTURE_PART, Reply, Request, SentPicture,
};
use feresa_protocol::{
    ChangesDiff, ChangesDiffParams, ChangesList, ChangesListParams, Empty, FileAttachment,
    FileChange, FileDiff, HeldCheckAgain, HeldCheckParams, ImageInput, ItemId, LineKind, Method,
    RpcError, ThreadId, ThreadRetry, ThreadRetryParams, ThreadSendNow, ThreadSendNowParams,
    ThreadSetMode, ThreadSetModeParams, ThreadSetModel, ThreadSetModelParams, ThreadStop,
    ThreadStopParams,
};
use futures_util::FutureExt;
use futures_util::future::{BoxFuture, ready};

use super::answers::refused;
use super::{starts, videos};
use crate::Core;
use crate::events::Conn;
use crate::handlers::images;
use crate::router::{bad_request, unavailable};
use crate::store::{is_id, projects};
use crate::threads::Command;

const MOST_FILES: usize = 5_000;
/// The text of one diff, which JSON can make several times longer.
const DIFF_BYTES: usize = 512 << 10;

/// Pictures a phone has sent ahead of their message, over one connection.
#[derive(Default)]
pub(super) struct Pictures(HashMap<String, Vec<u8>>);

impl Pictures {
    pub fn add(&mut self, id: String, at: u64, data: &str) -> Reply {
        match self.put(id, at, data) {
            Ok(()) => Reply::Done {},
            Err(err) => refused(err),
        }
    }

    fn put(&mut self, id: String, at: u64, data: &str) -> Result<(), RpcError> {
        let part = BASE64
            .decode(data)
            .ok()
            .filter(|part| part.len() <= PICTURE_PART)
            .ok_or_else(|| bad_request("That is not a part of a picture."))?;
        if at == 0 {
            self.0.remove(&id);
        }
        let held: usize = self.0.values().map(Vec::len).sum();
        let is_new = !self.0.contains_key(&id);
        if held + part.len() > MOST_PICTURE_BYTES || (is_new && self.0.len() >= MOST_PICTURES) {
            return Err(bad_request("Those pictures are too big to send at once."));
        }
        let picture = self.0.entry(id).or_default();
        if picture.len() as u64 != at {
            return Err(bad_request("A part of the picture is missing."));
        }
        picture.extend(part);
        Ok(())
    }

    /// The pictures of one message, which must have an id and say something.
    pub fn of_message(
        &mut self,
        send_id: &str,
        text: &str,
        sent: &[SentPicture],
        videos: &[String],
    ) -> Result<Vec<ImageInput>, RpcError> {
        let images = self.take(sent)?;
        let is_empty = text.trim().is_empty() && images.is_empty() && videos.is_empty();
        if !is_id(send_id) || is_empty {
            return Err(bad_request("That message says nothing."));
        }
        Ok(images)
    }

    /// The pictures of one message. Whatever else was sent ahead goes with them.
    fn take(&mut self, sent: &[SentPicture]) -> Result<Vec<ImageInput>, RpcError> {
        let mut held = std::mem::take(&mut self.0);
        let whole = |picture: &SentPicture| {
            let bytes = held.remove(&picture.picture_id)?;
            (bytes.len() as u64 == picture.size).then(|| ImageInput {
                media_type: picture.media_type.clone(),
                data_base64: BASE64.encode(bytes),
            })
        };
        let all: Option<Vec<ImageInput>> = sent.iter().map(whole).collect();
        all.ok_or_else(|| bad_request("A picture did not arrive whole."))
    }
}

/// Takes a message for a chat. On its way when this returns.
pub(super) fn send(
    core: &Arc<Core>,
    pictures: &mut Pictures,
    send_id: String,
    thread_id: String,
    text: String,
    sent: &[SentPicture],
    videos: Vec<String>,
) -> BoxFuture<'static, Reply> {
    let images = match pictures.of_message(&send_id, &text, sent, &videos) {
        Ok(images) => images,
        Err(err) => return ready(refused(err)).boxed(),
    };
    let thread_id = ThreadId(thread_id);
    if videos.is_empty() {
        let sending = put_message(core, thread_id, send_id, text, images, Vec::new());
        return replied(async move { sending.await.map(|()| Reply::Sent {}) });
    }
    let core = core.clone();
    replied(async move {
        let files = videos::of_message(&core, &thread_id, &send_id, videos).await?;
        put_message(&core, thread_id, send_id, text, images, files).await?;
        Ok(Reply::Sent {})
    })
}

/// Puts the message in the chat unless it is there already. On its way when this returns.
pub(super) fn put_message(
    core: &Arc<Core>,
    thread_id: ThreadId,
    send_id: String,
    text: String,
    images: Vec<ImageInput>,
    files: Vec<FileAttachment>,
) -> impl Future<Output = Result<(), RpcError>> + Send + use<> {
    let text = videos::with_references(text, &files);
    let sending = core
        .threads
        .ask(core, &thread_id, move |reply| Command::Send {
            id: Some(ItemId(send_id.clone())),
            text: text.clone(),
            images: images.clone(),
            mentions: Vec::new(),
            attachments: files.clone(),
            reply,
        });
    async move { sending.await.map(drop) }
}

/// Does what the request asks of a chat, or looks up what one can start with; a request that is
/// not one of these comes back.
pub(super) fn act(
    core: &Arc<Core>,
    conn: &Conn,
    request: Request,
) -> Result<BoxFuture<'static, Reply>, Request> {
    Ok(match request {
        Request::Stop { thread_id } => {
            let thread_id = ThreadId(thread_id);
            pass::<ThreadStop>(core, conn, ThreadStopParams { thread_id })
        }
        Request::Retry { thread_id } => {
            let thread_id = ThreadId(thread_id);
            pass::<ThreadRetry>(core, conn, ThreadRetryParams { thread_id })
        }
        Request::SendNow { thread_id, item_id } => {
            let params = ThreadSendNowParams {
                thread_id: ThreadId(thread_id),
                item_id: ItemId(item_id),
            };
            pass::<ThreadSendNow>(core, conn, params)
        }
        Request::CheckHeld { thread_id, item_id } => {
            let params = HeldCheckParams {
                thread_id: ThreadId(thread_id),
                item_id: ItemId(item_id),
            };
            pass::<HeldCheckAgain>(core, conn, params)
        }
        Request::SetModel {
            thread_id,
            model,
            effort,
        } => {
            let params = ThreadSetModelParams {
                thread_id: ThreadId(thread_id),
                model,
                effort,
            };
            pass::<ThreadSetModel>(core, conn, params)
        }
        Request::SetMode { thread_id, mode } => {
            let params = ThreadSetModeParams {
                thread_id: ThreadId(thread_id),
                mode,
            };
            pass::<ThreadSetMode>(core, conn, params)
        }
        Request::Changes { thread_id } => {
            let (core, conn) = (core.clone(), conn.clone());
            replied(async move {
                let session_id = core.chat(&ThreadId(thread_id)).await?.session_id;
                let params = ChangesListParams { session_id };
                let changes = core.phones.call::<ChangesList>(&core, &conn, params);
                let mut files = changes.await?.files;
                files.truncate(MOST_FILES);
                let files = files
                    .into_iter()
                    .map(|file| phone::ChangedFile {
                        path: file.path,
                        change: change(file.change),
                        added: file.added,
                        removed: file.removed,
                        binary: file.binary,
                    })
                    .collect();
                Ok(Reply::Changes { files })
            })
        }
        Request::Diff { thread_id, path } => {
            let (core, conn) = (core.clone(), conn.clone());
            replied(async move {
                let session_id = core.chat(&ThreadId(thread_id)).await?.session_id;
                let params = ChangesDiffParams { session_id, path };
                let diff = core.phones.call::<ChangesDiff>(&core, &conn, params);
                let diff = cut(diff.await?);
                Ok(Reply::Diff { diff })
            })
        }
        Request::Picture {
            thread_id,
            picture_id,
            at,
        } => {
            let dir = core.config.data_dir.clone();
            replied(async move {
                let thread_id = ThreadId(thread_id);
                let part = images::part(&dir, &thread_id, &picture_id, at, PICTURE_PART);
                let (size, part) = part.await?;
                let data = BASE64.encode(part);
                Ok(Reply::Picture { size, data })
            })
        }
        Request::ProjectIcon { icon } => {
            let core = core.clone();
            replied(async move {
                let picture = core.db(move |db| projects::icon_picture(db, &icon)).await?;
                let picture = picture.ok_or_else(|| unavailable("That icon has changed."))?;
                Ok(Reply::Picture {
                    size: picture.len() as u64,
                    data: BASE64.encode(picture),
                })
            })
        }
        Request::StartOptions {} => {
            let core = core.clone();
            replied(async move { starts::options(&core).await })
        }
        Request::Issues { project_id, query } => {
            let core = core.clone();
            replied(async move { starts::issues(&core, project_id, query).await })
        }
        other => return Err(other),
    })
}

pub(super) fn pass<M: Method<Result = Empty> + 'static>(
    core: &Arc<Core>,
    conn: &Conn,
    params: M::Params,
) -> BoxFuture<'static, Reply> {
    let done = core.phones.call::<M>(core, conn, params);
    replied(async move { done.await.map(|Empty {}| Reply::Done {}) })
}

pub(super) fn replied(
    work: impl Future<Output = Result<Reply, RpcError>> + Send + 'static,
) -> BoxFuture<'static, Reply> {
    work.map(|result| result.unwrap_or_else(refused)).boxed()
}

fn change(change: FileChange) -> phone::FileChange {
    match change {
        FileChange::Added => phone::FileChange::Added,
        FileChange::Modified => phone::FileChange::Modified,
        FileChange::Deleted => phone::FileChange::Deleted,
        FileChange::Renamed => phone::FileChange::Renamed,
    }
}

/// As much of the diff as a phone is sent.
fn cut(diff: FileDiff) -> phone::Diff {
    let mut room = DIFF_BYTES;
    let mut cut = diff.truncated;
    let mut hunks = Vec::new();
    for hunk in diff.hunks {
        let mut lines = Vec::new();
        for line in hunk.lines {
            let Some(left) = room.checked_sub(line.text.len() + 1) else {
                cut = true;
                room = 0;
                break;
            };
            room = left;
            lines.push(phone::DiffLine {
                kind: match line.kind {
                    LineKind::Add => phone::LineKind::Add,
                    LineKind::Del => phone::LineKind::Del,
                    LineKind::Context => phone::LineKind::Context,
                },
                text: line.text,
            });
        }
        if !lines.is_empty() {
            hunks.push(phone::Hunk {
                old_start: hunk.old_start,
                new_start: hunk.new_start,
                lines,
            });
        }
        if room == 0 {
            break;
        }
    }
    phone::Diff { hunks, cut }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(id: &str, size: u64) -> SentPicture {
        SentPicture {
            picture_id: id.into(),
            media_type: "image/jpeg".into(),
            size,
        }
    }

    #[test]
    fn a_picture_is_taken_only_whole() {
        let part = |bytes: &[u8]| BASE64.encode(bytes);
        let mut pictures = Pictures::default();
        assert!(pictures.put("a".into(), 0, &part(b"lost")).is_ok());
        assert!(pictures.put("a".into(), 0, &part(b"one ")).is_ok());
        assert!(pictures.put("a".into(), 9, &part(b"gap")).is_err());
        assert!(pictures.put("a".into(), 4, &part(b"two")).is_ok());
        let images = pictures.take(&[sent("a", 7)]).unwrap();
        assert_eq!(images[0].data_base64, part(b"one two"));
        assert!(pictures.take(&[sent("a", 7)]).is_err(), "it was used");
        pictures.put("b".into(), 0, &part(b"half")).unwrap();
        assert!(pictures.take(&[sent("b", 7)]).is_err());
    }

    #[test]
    fn a_phone_cannot_fill_the_pcs_memory() {
        let part = BASE64.encode(vec![0; PICTURE_PART]);
        let mut pictures = Pictures::default();
        let fits = MOST_PICTURE_BYTES / PICTURE_PART;
        for n in 0..fits {
            let at = (n * PICTURE_PART) as u64;
            assert!(pictures.put("a".into(), at, &part).is_ok());
        }
        let at = (fits * PICTURE_PART) as u64;
        assert!(pictures.put("a".into(), at, &part).is_err());
        assert!(pictures.put("b".into(), 0, &part).is_err());
        let long = BASE64.encode(vec![0; PICTURE_PART + 1]);
        assert!(Pictures::default().put("a".into(), 0, &long).is_err());
    }
}
