//! The children the host still runs when the core starts, sorted by what their tags say they
//! are. Those that nothing here will take back are ended.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use feresa_agents::claude::SpawnTag;
use feresa_agents::host::{ChildInfo, ChildKey, ProcessHost, RecordBody};
use feresa_protocol::{TerminalId, ThreadId};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use crate::Core;
use crate::store::{terminals, threads};

/// How long a child someone else holds is asked for again.
const HELD_WAIT: Duration = Duration::from_secs(5);
const HELD_POLL: Duration = Duration::from_millis(50);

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

/// Keeps the chats and terminals still in the database; the rest join the unknown, which are to
/// be ended.
pub(crate) fn known(db: &Connection, mut live: LiveChildren) -> anyhow::Result<LiveChildren> {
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
    live.unknown = strays;
    Ok(live)
}

/// What a child works for, as its tag says.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Owner {
    Chat(ThreadId),
    Terminal(TerminalId),
}

fn owner(info: &ChildInfo) -> Option<Owner> {
    let sorted = sort(vec![info.clone()]);
    let chat = sorted.chats.into_keys().next().map(Owner::Chat);
    chat.or_else(|| sorted.terminals.into_keys().next().map(Owner::Terminal))
}

impl LiveChildren {
    /// The children left running for `wanted`: nobody has taken them back, or seen them exit.
    fn of(&self, wanted: &Owner) -> Vec<ChildInfo> {
        let chats = self.chats.values().map(|(info, _)| info);
        chats
            .chain(self.terminals.values())
            .chain(&self.unknown)
            .filter(|info| owner(info).as_ref() == Some(wanted))
            .cloned()
            .collect()
    }

    fn remove(&mut self, key: &str) {
        self.chats.retain(|_, (info, _)| info.key != key);
        self.terminals.retain(|_, info| info.key != key);
        self.unknown.retain(|info| info.key != key);
    }
}

/// How taking back what the last core left running goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TakingBack {
    Going,
    All,
    /// Something was stopped.
    NotAll,
}

impl Core {
    /// Something the last core left running was stopped, not taken back.
    pub(crate) fn not_taken_back(&self) {
        self.taking_back.send_replace(TakingBack::NotAll);
    }

    pub(crate) fn done_taking_back(&self) {
        self.taking_back.send_if_modified(|now| {
            let going = *now == TakingBack::Going;
            if going {
                *now = TakingBack::All;
            }
            going
        });
    }

    pub(crate) async fn all_taken_back(&self) -> bool {
        let mut taking = self.taking_back.subscribe();
        // Fails only when the sender is gone, and `self` holds it.
        let done = taking.wait_for(|now| *now != TakingBack::Going).await;
        done.is_ok_and(|now| *now == TakingBack::All)
    }

    /// Whether the last core left a child running for `owner` that is still nobody's.
    pub(crate) fn left_running(&self, owner: &Owner) -> bool {
        lock(&self.live)
            .as_ref()
            .is_some_and(|live| !live.of(owner).is_empty())
    }

    /// For a child that was taken back, or has exited.
    pub(crate) fn no_longer_left(&self, key: &str) {
        if let Some(live) = lock(&self.live).as_mut() {
            live.remove(key);
        }
    }

    /// Ends what the last core left running for `owner`; false when some of it may run on, and
    /// is still known as left.
    pub(crate) async fn end_left(&self, owner: &Owner) -> bool {
        let left = lock(&self.live)
            .as_ref()
            .map(|live| live.of(owner))
            .unwrap_or_default();
        let mut all = true;
        for info in left {
            match end(&self.host, &info).await {
                Ok(()) => self.no_longer_left(&info.key),
                Err(_) => all = false,
            }
        }
        all
    }
}

/// Ends the children nothing here takes back.
pub(crate) async fn end_strays(
    core: Weak<Core>,
    host: Arc<dyn ProcessHost>,
    strays: Vec<ChildInfo>,
) {
    for info in strays {
        if end(&host, &info).await.is_ok()
            && let Some(core) = core.upgrade()
        {
            core.no_longer_left(&info.key);
        }
    }
}

/// Ends the child and returns once it has exited, with the host told to forget it and its tape
/// deleted.
async fn end(host: &Arc<dyn ProcessHost>, info: &ChildInfo) -> io::Result<()> {
    let ended = tokio::spawn(end_child(host.clone(), info.clone()));
    // A task of its own: a caller that stops waiting must not leave the exit unread.
    let ended = ended.await.unwrap_or_else(|err| Err(io::Error::other(err)));
    if let Err(err) = &ended {
        tracing::warn!(key = %info.key, %err, "a child left running could not be ended");
    }
    ended
}

async fn end_child(host: Arc<dyn ProcessHost>, info: ChildInfo) -> io::Result<()> {
    let key = ChildKey(info.key);
    let deadline = Instant::now() + HELD_WAIT;
    let mut child = loop {
        match host.attach(&key, info.last_seq + 1).await {
            Ok(child) => break child,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            // Someone else is ending it, and it is theirs until it has exited.
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists && Instant::now() < deadline => {
                tokio::time::sleep(HELD_POLL).await;
            }
            Err(err) => return Err(err),
        }
    };
    tracing::info!(%key, tag = %info.tag, "ending a child nothing here takes back");
    let mut last = info.last_seq;
    if info.alive {
        child.control.kill();
        loop {
            let Some(record) = child.records.recv().await else {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "the core left the host before the child had exited",
                ));
            };
            last = record.seq;
            if matches!(record.body, RecordBody::Exit { .. }) {
                break;
            }
        }
    }
    child.control.saved(last);
    Ok(())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
