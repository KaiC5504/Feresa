//! Carrying the videos that the chats show. The agent knows each by its path, which is another
//! one on a device with another data folder, so what names it is changed there.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use feresa_protocol::{FileAttachment, Item, ItemBody, ThreadId};

use super::carried::{self, FilesUndo, Install, Limits, Replaces};
use super::records::{Cleared, Records};
use crate::phone::videos::{Kept, VIDEOS_DIR, is_back, reference};

/// Announced only when there are any, as a Feresa that does not know them takes no other parts.
pub(super) const PARTS: [&str; 2] = ["videos.json", "videos.data"];
const NAME: &str = "videos";

/// The path of a chat's video where it came from, and here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renamed {
    pub thread: ThreadId,
    pub from: String,
    pub to: String,
}

fn attachments(items: &[Item]) -> impl Iterator<Item = &FileAttachment> {
    let bodies = items.iter().map(|item| &item.body);
    bodies.flat_map(|body| match body {
        ItemBody::UserMessage { attachments, .. } => attachments.as_slice(),
        _ => &[],
    })
}

/// Where a video goes on the other device: with a chat of the session, so that it is deleted with
/// that one. A chat forked from another session's names the videos in that one's folder.
fn landing(chats: &HashSet<ThreadId>, thread: &ThreadId, mut kept: Kept) -> Kept {
    if !chats.contains(&kept.thread) {
        kept.thread = thread.clone();
    }
    kept
}

fn travels_as(kept: &Kept) -> String {
    format!("{VIDEOS_DIR}/{}", kept.called())
}

fn chats(records: &Records) -> HashSet<ThreadId> {
    let threads = records.threads.iter();
    threads.map(|it| it.thread.id.clone()).collect()
}

/// The bytes of the videos that these items show.
pub(super) fn bytes(data_dir: &Path, items: &[Item]) -> u64 {
    let paths: HashSet<&str> = attachments(items).map(|file| &*file.path).collect();
    let ours = paths
        .into_iter()
        .filter(|path| Kept::of_ours(data_dir, path).is_some());
    ours.filter_map(|path| Path::new(path).symlink_metadata().ok())
        .map(|about| about.len())
        .sum()
}

/// Packs them into a folder, and answers whether there were any. Blocks.
pub fn pack(records: &Records, data_dir: &Path, into: &Path) -> anyhow::Result<bool> {
    let chats = chats(records);
    let mut files: BTreeMap<String, PathBuf> = BTreeMap::new();
    for record in &records.threads {
        for file in attachments(&record.items) {
            if let Some(kept) = Kept::of_ours(data_dir, &file.path)
                && Path::new(&file.path).exists()
            {
                let lands = landing(&chats, &record.thread.id, kept);
                files.insert(travels_as(&lands), PathBuf::from(&file.path));
            }
        }
    }
    if files.is_empty() {
        return Ok(false);
    }
    let files: Vec<_> = files.into_iter().collect();
    let left_out = carried::pack(&files, None, &Limits::NONE, into, NAME)?.left_out;
    anyhow::ensure!(left_out.is_empty(), "cannot send {}", left_out.join(", "));
    Ok(true)
}

fn were_sent(from: &Path) -> bool {
    from.join(PARTS[0]).exists()
}

/// Has the messages name the videos that were sent by where they go in this data folder.
pub fn rename(from: &Path, records: &mut Records, data_dir: &Path) -> anyhow::Result<Vec<Renamed>> {
    let mut renamed = Vec::new();
    if !were_sent(from) {
        return Ok(renamed);
    }
    let sent: HashSet<String> = carried::packed(from, NAME)?.into_iter().collect();
    let chats = chats(records);
    for record in &mut records.threads {
        for item in &mut record.items {
            let ItemBody::UserMessage {
                text, attachments, ..
            } = &mut item.body
            else {
                continue;
            };
            for file in attachments {
                let Some(kept) = Kept::at(&file.path) else {
                    continue;
                };
                let lands = landing(&chats, &record.thread.id, kept);
                if !sent.contains(&travels_as(&lands)) {
                    continue;
                }
                let path = lands.path(data_dir);
                let path = path.map_err(|err| anyhow::anyhow!(err.message))?;
                let path = path.display().to_string();
                if path == file.path {
                    continue;
                }
                *text = text.replace(&reference(&file.path), &reference(&path));
                let one = Renamed {
                    thread: record.thread.id.clone(),
                    from: std::mem::replace(&mut file.path, path.clone()),
                    to: path,
                };
                if !renamed.contains(&one) {
                    renamed.push(one);
                }
            }
        }
    }
    Ok(renamed)
}

/// Puts those that were sent into the data folder. What they replace is kept under `aside`.
/// `record` gets the way back before the first change. Blocks.
pub fn install(
    from: &Path,
    records: &Cleared,
    data_dir: &Path,
    aside: &Path,
    record: impl FnOnce(&FilesUndo) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    if !were_sent(from) {
        return Ok(());
    }
    let shown: HashSet<String> = records
        .threads
        .iter()
        .flat_map(|record| attachments(&record.items))
        .filter_map(|file| Kept::at(&file.path))
        .map(|kept| travels_as(&kept))
        .collect();
    let chats = chats(records);
    let belongs = |path: &str, _| {
        let of_a_chat = Kept::at(&format!("/{path}")).is_some_and(|it| chats.contains(&it.thread));
        anyhow::ensure!(
            of_a_chat && shown.contains(path),
            "{path:?} does not belong to this session"
        );
        Ok(())
    };
    let install = Install {
        from,
        name: NAME,
        root: data_dir,
        under: "",
        aside,
        replaces: Replaces::Anything,
        keeps_unless_continued: false,
    };
    carried::install(&install, belongs, record)?;
    for chat in &chats {
        is_back(data_dir, chat)?;
    }
    Ok(())
}
