//! Videos of messages from a phone, kept under `<data_dir>\videos\<thread>\<message>`. The agent
//! gets them by their paths.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use feresa_protocol::{FileAttachment, ItemId, RpcError, ThreadId};

use crate::Core;
use crate::router::{bad_request, blocking, internal};
use crate::store::{is_id, items};

const VIDEOS_DIR: &str = "videos";

pub(crate) fn of_chat(data_dir: &Path, thread: &ThreadId) -> PathBuf {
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

/// The videos of a message, which must all be here.
pub(super) async fn of_message(
    core: &Core,
    thread: &ThreadId,
    send_id: &str,
    names: Vec<String>,
) -> Result<Vec<FileAttachment>, RpcError> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let folder = folder(&core.config.data_dir, thread, send_id)?;
    let looking = move || {
        // By what is in the folder: a name from outside could lead out of it.
        let there: Vec<_> = std::fs::read_dir(&folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|file| file.file_name())
            .collect();
        let video = |name: String| {
            let is_there = there.iter().any(|it| it.to_str() == Some(&name));
            is_there.then(|| FileAttachment {
                path: folder.join(name).display().to_string(),
                folder: false,
            })
        };
        names.into_iter().map(video).collect::<Option<Vec<_>>>()
    };
    let videos = blocking(looking).await?;
    videos.ok_or_else(|| bad_request("The video did not arrive whole."))
}

/// The message as the agent gets it: with its files as `@` references after it, as the window
/// writes them.
pub(super) fn with_references(text: String, files: &[FileAttachment]) -> String {
    let reference = |file: &FileAttachment| match file.path.contains(char::is_whitespace) {
        true => format!("@\"{}\"", file.path),
        false => format!("@{}", file.path),
    };
    let references: Vec<String> = files.iter().map(reference).collect();
    match (text.is_empty(), references.is_empty()) {
        (_, true) => text,
        (true, false) => references.join(" "),
        (false, false) => format!("{text}\n\n{}", references.join(" ")),
    }
}

/// The owner took the message back: its videos go, unless it is in its chat after all.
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
    let sent = core.db(move |db| items::has(db, &thread, &message)).await;
    if !matches!(sent, Ok(false)) {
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
}
