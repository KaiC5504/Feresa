//! The children the host still runs when the core starts, sorted by what their tags say they
//! are. Those that nothing here will take back are ended.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use feresa_agents::claude::SpawnTag;
use feresa_agents::host::{ChildInfo, ChildKey, ProcessHost, RecordBody};
use feresa_protocol::{TerminalId, ThreadId};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::store::{terminals, threads};

#[derive(Debug, Default)]
pub struct LiveChildren {
    pub chats: BTreeMap<ThreadId, (ChildInfo, SpawnTag)>,
    pub terminals: BTreeMap<TerminalId, ChildInfo>,
    pub unknown: Vec<ChildInfo>,
}

/// The tag of a terminal's shell.
#[derive(Serialize, Deserialize)]
struct TerminalTag {
    kind: String,
    terminal_id: String,
}

const TERMINAL: &str = "terminal";

pub fn terminal_tag(id: &TerminalId) -> String {
    serde_json::to_string(&TerminalTag {
        kind: TERMINAL.into(),
        terminal_id: id.0.clone(),
    })
    .expect("a terminal tag is plain JSON")
}

/// Sorts by the tag's `kind`. Children come in the order they started, so of two for one chat
/// or terminal the later is kept and the earlier is unknown.
pub fn sort(children: Vec<ChildInfo>) -> LiveChildren {
    let mut live = LiveChildren::default();
    for info in children {
        let kind = serde_json::from_str::<serde_json::Value>(&info.tag)
            .ok()
            .and_then(|tag| tag.get("kind")?.as_str().map(str::to_owned));
        let earlier = match kind.as_deref() {
            Some(SpawnTag::KIND) => match SpawnTag::decode(&info.tag) {
                Some(tag) => live
                    .chats
                    .insert(ThreadId(tag.thread_id.clone()), (info, tag))
                    .map(|(info, _)| info),
                None => Some(info),
            },
            Some(TERMINAL) => match serde_json::from_str::<TerminalTag>(&info.tag) {
                Ok(tag) => live.terminals.insert(TerminalId(tag.terminal_id), info),
                Err(_) => Some(info),
            },
            _ => Some(info),
        };
        live.unknown.extend(earlier);
    }
    live
}

/// Keeps the chats and terminals still in the database; the rest, with the unknown, are
/// returned to be ended.
pub(crate) fn known(
    db: &Connection,
    mut live: LiveChildren,
) -> anyhow::Result<(LiveChildren, Vec<ChildInfo>)> {
    let mut strays = std::mem::take(&mut live.unknown);
    let mut chats = BTreeMap::new();
    for (id, child) in std::mem::take(&mut live.chats) {
        if threads::get(db, &id)?.is_some() {
            chats.insert(id, child);
        } else {
            strays.push(child.0);
        }
    }
    live.chats = chats;
    let stored: BTreeSet<TerminalId> = terminals::all(db)?.into_iter().map(|t| t.id).collect();
    let (kept, gone) = std::mem::take(&mut live.terminals)
        .into_iter()
        .partition(|(id, _)| stored.contains(id));
    live.terminals = kept;
    strays.extend(gone.into_values());
    Ok((live, strays))
}

/// Ends each child, waits for its exit and tells the host it is saved, so the host forgets it
/// and deletes its tape.
pub(crate) async fn end(host: Arc<dyn ProcessHost>, strays: Vec<ChildInfo>) {
    for info in strays {
        let key = ChildKey(info.key.clone());
        let mut child = match host.attach(&key, info.last_seq + 1).await {
            Ok(child) => child,
            Err(err) => {
                tracing::warn!(%key, %err, "cannot take a stray child to end it");
                continue;
            }
        };
        tracing::info!(%key, tag = %info.tag, "ending a child nothing here takes back");
        let mut last = info.last_seq;
        if info.alive {
            child.control.kill();
            while let Some(record) = child.records.recv().await {
                last = record.seq;
                if matches!(record.body, RecordBody::Exit { .. }) {
                    break;
                }
            }
        }
        child.control.saved(last);
    }
}
