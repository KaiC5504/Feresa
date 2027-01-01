//! Videos of messages from a phone, kept under `<data_dir>\videos\<thread>\<message>`. The agent
//! gets them by their paths.

use std::io::ErrorKind;
use std::path::{Component, MAIN_SEPARATOR, Path, PathBuf};
use std::sync::Arc;

use feresa_phone_protocol::SentVideos;
use feresa_protocol::{FileAttachment, ItemId, RpcError, ThreadId};

use super::rows::typed;
use crate::Core;
use crate::router::{bad_request, blocking, internal};
use crate::store::{is_id, items, threads};

pub(crate) const VIDEOS_DIR: &str = "videos";
/// In the folder of a chat that was deleted while another one still named a video in it.
const CHAT_IS_GONE: &str = "chat-is-gone";

/// A video by where it is below the folder of them all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Kept {
    pub thread: ThreadId,
    /// The message it first went with.
    pub message: String,
    pub name: String,
}

impl Kept {
    /// By its path, on this device or another one.
    pub fn at(path: &str) -> Option<Kept> {
        let (rest, name) = path.rsplit_once(['/', '\\'])?;
        let (rest, message) = rest.rsplit_once(['/', '\\'])?;
        let (rest, thread) = rest.rsplit_once(['/', '\\'])?;
        let (_, all) = rest.rsplit_once(['/', '\\'])?;
        (all == VIDEOS_DIR).then(|| Kept::new(thread, message, name))?
    }

    /// As `called` says it.
    fn by(called: &str) -> Option<Kept> {
        let (thread, rest) = called.split_once('/')?;
        let (message, name) = rest.split_once('/')?;
        Kept::new(thread, message, name)
    }

    fn new(thread: &str, message: &str, name: &str) -> Option<Kept> {
        let mut parts = Path::new(name).components();
        let is_one = matches!(parts.next(), Some(Component::Normal(part)) if part == name);
        let is_name = is_one && parts.next().is_none() && !name.contains(['/', '\\', ':']);
        (is_name && is_id(thread) && is_id(message)).then(|| Kept {
            thread: ThreadId(thread.to_owned()),
            message: message.to_owned(),
            name: name.to_owned(),
        })
    }

    /// What a phone that sends it again calls it.
    pub fn called(&self) -> String {
        format!("{}/{}/{}", self.thread.0, self.message, self.name)
    }

    pub fn path(&self, data_dir: &Path) -> Result<PathBuf, RpcError> {
        Ok(folder(data_dir, &self.thread, &self.message)?.join(&self.name))
    }

    /// By what is in the folder: a name from outside could lead out of it.
    fn is_here(&self, data_dir: &Path) -> bool {
        let files = folder(data_dir, &self.thread, &self.message).map(std::fs::read_dir);
        let mut files = files.into_iter().flatten().flatten().flatten();
        files.any(|file| file.file_name().to_str() == Some(&self.name))
    }

    /// The one at this path, if that is where this device keeps it.
    pub fn of_ours(data_dir: &Path, path: &str) -> Option<Kept> {
        let kept = Kept::at(path)?;
        let ours = kept.path(data_dir).ok()?;
        (ours == Path::new(path)).then_some(kept)
    }
}

fn of_chat(data_dir: &Path, thread: &ThreadId) -> PathBuf {
    data_dir.join(VIDEOS_DIR).join(&thread.0)
}

/// Both ids become path components, so only names Feresa itself makes are accepted.
pub(super) fn folder(
    data_dir: &Path,
    thread: &ThreadId,
    send_id: &str,
) -> Result<PathBuf, RpcError> {
    if !is_id(&thread.0) || !is_id(send_id) {
        return Err(bad_request("Those videos have no proper id."));
    }
    let folder = of_chat(data_dir, thread).join(send_id);
    std::path::absolute(folder).map_err(|err| internal(err.into()))
}

/// The videos of a message, which must all be here. One that went with an earlier message stays
/// where it is.
pub(super) async fn of_message(
    core: &Core,
    thread: &ThreadId,
    send_id: &str,
    names: Vec<String>,
) -> Result<Vec<FileAttachment>, RpcError> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let data_dir = core.config.data_dir.clone();
    folder(&data_dir, thread, send_id)?;
    let (thread, send_id) = (thread.0.clone(), send_id.to_owned());
    let looking = move || {
        let video = |name: String| {
            let (kept, missing) = match name.contains('/') {
                true => (
                    Kept::by(&name),
                    "A video of this message is not here any more. Add it again.",
                ),
                false => (
                    Kept::new(&thread, &send_id, &name),
                    "The video did not arrive whole.",
                ),
            };
            let kept = kept.filter(|kept| kept.is_here(&data_dir));
            let path = kept.ok_or_else(|| bad_request(missing))?.path(&data_dir)?;
            Ok(FileAttachment {
                path: path.display().to_string(),
                folder: false,
            })
        };
        names.into_iter().map(video).collect()
    };
    blocking(looking).await?
}

/// What a phone puts back into its box in place of the whole message; `None` unless all the
/// message's files are videos that are still here.
pub(super) async fn apart(core: &Core, text: &str, files: &[FileAttachment]) -> Option<SentVideos> {
    let data_dir = core.config.data_dir.clone();
    let ours = |file: &FileAttachment| Kept::of_ours(&data_dir, &file.path);
    let videos: Vec<Kept> = files.iter().map(ours).collect::<Option<_>>()?;
    let typed = typed(text, files).to_owned();
    if videos.is_empty() || with_references(typed.clone(), files) != text {
        return None;
    }
    let names = videos.iter().map(Kept::called).collect();
    let are_here = blocking(move || videos.iter().all(|video| video.is_here(&data_dir)));
    are_here
        .await
        .ok()?
        .then_some(SentVideos { text: typed, names })
}

/// The message as the agent gets it: with its files as `@` references after it, as the window
/// writes them.
pub(super) fn with_references(text: String, files: &[FileAttachment]) -> String {
    let references: Vec<String> = files.iter().map(|file| reference(&file.path)).collect();
    match (text.is_empty(), references.is_empty()) {
        (_, true) => text,
        (true, false) => references.join(" "),
        (false, false) => format!("{text}\n\n{}", references.join(" ")),
    }
}

pub(crate) fn reference(path: &str) -> String {
    match path.contains(char::is_whitespace) {
        true => format!("@\"{path}\""),
        false => format!("@{path}"),
    }
}

/// Deletes the videos of chats that were deleted, apart from those that another chat still
/// names, as one forked from them does: these go with the last chat that names them. What cannot
/// go is only logged.
pub(crate) async fn delete(core: &Core, chats: Vec<ThreadId>) {
    if let Err(err) = try_delete(core, chats).await {
        tracing::warn!("deleting the videos of deleted chats failed: {err:#}");
    }
}

async fn try_delete(core: &Core, chats: Vec<ThreadId>) -> anyhow::Result<()> {
    let data_dir = core.config.data_dir.clone();
    let left = tokio::task::spawn_blocking(move || {
        for chat in &chats {
            let folder = of_chat(&data_dir, chat);
            if folder.is_dir() {
                std::fs::write(folder.join(CHAT_IS_GONE), "")?;
            }
        }
        let all = folders_in(&data_dir.join(VIDEOS_DIR))?.into_iter();
        all.filter(|(_, folder)| folder.join(CHAT_IS_GONE).exists())
            .map(|(chat, folder)| {
                let messages = folders_in(&folder)?;
                Ok((ThreadId(chat), folder, messages))
            })
            .collect::<std::io::Result<Vec<_>>>()
    });
    let left = left.await??;
    if left.is_empty() {
        return Ok(());
    }
    let finding = core.store.call(move |db| {
        let naming = items::all_with(db, &in_json(&format!("{VIDEOS_DIR}{MAIN_SEPARATOR}"))?)?;
        let mut gone = Vec::new();
        for (chat, folder, messages) in left {
            // A session that moved back has its chats again.
            if threads::get(db, &chat)?.is_some() {
                continue;
            }
            let (mut nobodys, mut is_empty) = (Vec::new(), true);
            for (message, folder) in messages {
                let path = in_json(&format!("{}{MAIN_SEPARATOR}{message}", chat.0))?;
                match naming.iter().any(|json| json.contains(&path)) {
                    true => is_empty = false,
                    false => nobodys.push(folder),
                }
            }
            // Last, so that the mark stays while anything does.
            nobodys.extend(is_empty.then_some(folder));
            gone.push(nobodys);
        }
        Ok(gone)
    });
    for folders in finding.await? {
        for folder in folders {
            if let Err(err) = tokio::fs::remove_dir_all(&folder).await
                && err.kind() != ErrorKind::NotFound
            {
                tracing::warn!("cannot delete {}: {err}", folder.display());
                break;
            }
        }
    }
    Ok(())
}

/// The chat is here again, so a deletion leaves its videos alone, also before it is in the
/// database.
pub(crate) fn is_back(data_dir: &Path, chat: &ThreadId) -> std::io::Result<()> {
    match std::fs::remove_file(of_chat(data_dir, chat).join(CHAT_IS_GONE)) {
        Err(err) if err.kind() != ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// As it stands inside a string.
pub(crate) fn in_json(text: &str) -> serde_json::Result<String> {
    let quoted = serde_json::to_string(text)?;
    Ok(quoted[1..quoted.len() - 1].to_owned())
}

/// The folders with an id for a name.
fn folders_in(folder: &Path) -> std::io::Result<Vec<(String, PathBuf)>> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    let entries = entries.flatten().filter(|entry| entry.path().is_dir());
    Ok(entries
        .filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry.path())))
        .filter(|(name, _)| is_id(name))
        .collect())
}

/// The owner took the message back: its videos go, unless it is in its chat after all or
/// something else names them, such as what a rewind can bring back.
pub(super) async fn let_go(core: &Arc<Core>, send_id: &str) {
    let (all, id) = (core.config.data_dir.join(VIDEOS_DIR), send_id.to_owned());
    let finding = move || {
        let chats = std::fs::read_dir(all).into_iter().flatten().flatten();
        let mut of_it = chats.filter(|chat| chat.path().join(&id).is_dir());
        of_it
            .next()
            .and_then(|chat| chat.file_name().into_string().ok())
    };
    let Ok(Some(thread)) = blocking(finding).await else {
        return;
    };
    let (thread, message) = (ThreadId(thread), ItemId(send_id.to_owned()));
    let folder = of_chat(&core.config.data_dir, &thread).join(send_id);
    let needed = core.db(move |db| {
        let path = in_json(&format!("{}{MAIN_SEPARATOR}{}", thread.0, message.0))?;
        Ok(items::has(db, &thread, &message)? || !items::all_with(db, &path)?.is_empty())
    });
    if !matches!(needed.await, Ok(false)) {
        return;
    }
    if let Err(err) = tokio::fs::remove_dir_all(folder).await
        && err.kind() != ErrorKind::NotFound
    {
        tracing::warn!("cannot delete the videos of a message that was taken back: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_follow_the_text() {
        let file = |path: &str| FileAttachment {
            path: path.into(),
            folder: false,
        };
        let files = [file("C:\\a\\b.mov"), file("C:\\my data\\c.mov")];
        let both = "@C:\\a\\b.mov @\"C:\\my data\\c.mov\"";
        assert_eq!(with_references(String::new(), &files), both);
        let said = with_references("Look".into(), &files);
        assert_eq!(said, format!("Look\n\n{both}"));
        assert_eq!(with_references("Look".into(), &[]), "Look");
    }

    #[test]
    fn only_a_path_of_a_kept_video_is_one() {
        const ID: &str = "0193a7f0-aaaa-7bbb-8ccc-0123456789ab";
        for path in [
            format!("C:\\my data\\videos\\{ID}\\{ID}\\a b.mov"),
            format!("/home/me/videos/{ID}/{ID}/a b.mov"),
        ] {
            let kept = Kept::at(&path).expect(&path);
            assert_eq!(kept.called(), format!("{ID}/{ID}/a b.mov"));
            assert_eq!(Kept::by(&kept.called()), Some(kept));
        }
        for path in [
            format!("/me/pictures/{ID}/{ID}/a.mov"),
            format!("/me/videos/{ID}/a.mov"),
            format!("/me/videos/{ID}/../a.mov"),
            format!("/me/videos/{ID}/{ID}/.."),
            format!("/me/videos/{ID}/{ID}/"),
            format!("/me/videos/{ID}/{ID}/C:a.mov"),
        ] {
            assert_eq!(Kept::at(&path), None, "{path}");
        }
        for called in [
            format!("{ID}/{ID}"),
            format!("../{ID}/a.mov"),
            format!("{ID}/{ID}/../a.mov"),
            format!("{ID}/{ID}/..\\a.mov"),
        ] {
            assert_eq!(Kept::by(&called), None, "{called}");
        }
    }
}
