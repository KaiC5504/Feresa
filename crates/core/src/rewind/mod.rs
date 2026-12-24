//! Taking a chat back to an earlier message, and starting another from one of its replies: what
//! the files were at each message, and a copy of the conversation that ends where it should.

pub(crate) mod points;
pub(crate) mod store;
pub(crate) mod transcript;

use std::path::{Path, PathBuf};

use feresa_protocol::{Item, ItemBody, SessionId, ThreadMeta};
use points::Point;
use transcript::Prompt;

const POINTS_DIR: &str = "points";

/// What a fork starts from: the chat as it was at one of the agent's replies.
pub(crate) struct ForkPoint {
    pub items: Vec<Item>,
    pub meta: ThreadMeta,
    pub agent_session_id: Option<String>,
    /// The owner's message that came after the reply.
    pub next: Option<Prompt>,
    pub files: Option<Point>,
}

/// What the owner said, for one of their messages that is not still waiting.
pub(crate) fn owners(item: &Item) -> Option<&str> {
    match &item.body {
        ItemBody::UserMessage {
            text,
            queued: false,
            ..
        } if item.parent_id.is_none() => Some(text),
        _ => None,
    }
}

/// Where a session's copies of its files are kept.
pub(crate) fn folder(data_dir: &Path, session: &SessionId) -> PathBuf {
    data_dir.join(POINTS_DIR).join(&session.0)
}

/// A folder that cannot go is only logged: nothing refers to it any more.
pub(crate) async fn forget(data_dir: &Path, session: &SessionId) {
    let folder = folder(data_dir, session);
    let deleted = tokio::task::spawn_blocking(move || match std::fs::remove_dir_all(&folder) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
            tracing::warn!("cannot delete {}: {err}", folder.display());
        }
        _ => {}
    });
    let _ = deleted.await;
}
