use std::collections::{HashMap, HashSet};

use anyhow::Context;
use feresa_agents::claude::Position;
use feresa_protocol::{ItemId, Session, Thread, ThreadEvent, ThreadId, ThreadState};
use tokio::time::Instant;

use super::policy::SAVE_INTERVAL;
use crate::Core;
use crate::rewind;
use crate::store::items::{self, Row, Stored};
use crate::store::{sessions, threads};

pub(crate) struct Loaded {
    pub thread: Thread,
    pub session: Session,
    pub stored: Stored,
    pub resumable: bool,
}

/// `None` when there is no such thread.
pub(crate) async fn load(core: &Core, id: &ThreadId) -> anyhow::Result<Option<Loaded>> {
    let id = id.clone();
    core.store
        .call(move |db| {
            let Some(thread) = threads::get(db, &id)? else {
                return Ok(None);
            };
            let session =
                sessions::get(db, &thread.session_id)?.context("a thread outlived its session")?;
            let mut stored = items::load(db, &id)?;
            // A core that ended halfway through a rewind left files changed and the chat whole.
            if stored.meta.rewound.is_none() {
                stored.meta.rewound = rewind::store::undo(db, &id)?.map(|undo| undo.rewound());
            }
            let resumable = threads::resumable(db, &id)?;
            Ok(Some(Loaded {
                thread,
                session,
                stored,
                resumable,
            }))
        })
        .await
}

/// The key of the agent's child, and how far into its records the chat's state reaches.
pub(crate) type AgentPoint = Option<(String, Position)>;

/// Which items changed since the last save, and when the next save is due.
pub(crate) struct Storage {
    positions: HashMap<ItemId, u32>,
    dirty: HashSet<ItemId>,
    /// Items the database may still hold and the chat does not.
    gone: HashSet<ItemId>,
    saved_seq: u64,
    saved_agent: AgentPoint,
    last_save: Option<Instant>,
    pub due: Option<Instant>,
}

impl Storage {
    pub fn new(state: &ThreadState, agent: AgentPoint) -> Storage {
        let positions = state
            .items
            .iter()
            .enumerate()
            .map(|(pos, item)| (item.id.clone(), pos as u32))
            .collect();
        Storage {
            positions,
            dirty: HashSet::new(),
            gone: HashSet::new(),
            saved_seq: state.seq,
            saved_agent: agent,
            last_save: None,
            due: None,
        }
    }

    /// Notes what `event`, just applied to `state`, changed.
    pub fn touched(&mut self, event: &ThreadEvent, state: &ThreadState) {
        let id = match event {
            ThreadEvent::Upsert { item } => &item.id,
            ThreadEvent::TextDelta { item_id, .. } => item_id,
            ThreadEvent::Removed { item_id } => {
                if self.positions.remove(item_id).is_some() {
                    self.dirty.remove(item_id);
                    self.gone.insert(item_id.clone());
                    self.place(state, false);
                }
                return;
            }
            ThreadEvent::Moved { .. } => return self.place(state, true),
            _ => return,
        };
        if !self.positions.contains_key(id) {
            self.gone.remove(id);
            self.place(state, false);
            if !self.positions.contains_key(id) {
                return;
            }
        }
        self.dirty.insert(id.clone());
    }

    /// Notes the new places of items, looking back from the end as far as the first that kept its
    /// own: one item that came or went shifts everything after it. `all` looks through the chat.
    fn place(&mut self, state: &ThreadState, all: bool) {
        for (at, item) in state.items.iter().enumerate().rev() {
            let at = at as u32;
            if self.positions.get(&item.id) != Some(&at) {
                self.positions.insert(item.id.clone(), at);
                self.dirty.insert(item.id.clone());
            } else if !all {
                return;
            }
        }
    }

    /// The chat itself holds something that is not saved, wherever its agent stands.
    pub fn unsaved(&self, seq: u64) -> bool {
        seq != self.saved_seq || !self.dirty.is_empty() || !self.gone.is_empty()
    }

    fn unchanged(&self, seq: u64, agent: &AgentPoint) -> bool {
        !self.unsaved(seq) && *agent == self.saved_agent
    }

    /// Sets the next save no sooner than a second after the last one.
    pub fn schedule(&mut self, seq: u64, agent: &AgentPoint) {
        if self.due.is_some() || self.unchanged(seq, agent) {
            return;
        }
        let now = Instant::now();
        let due = self
            .last_save
            .map_or(now, |last| (last + SAVE_INTERVAL).max(now));
        self.due = Some(due);
    }

    /// True once the database holds `state` and `agent`, or a newer copy of the chat.
    pub async fn save(
        &mut self,
        core: &Core,
        id: &ThreadId,
        state: &ThreadState,
        agent: AgentPoint,
    ) -> bool {
        self.due = None;
        if self.unchanged(state.seq, &agent) {
            return true;
        }
        let rows = match self.rows(state) {
            Ok(rows) => rows,
            Err(err) => {
                tracing::error!(thread = %id.0, "cannot encode the chat to save it: {err:#}");
                return false;
            }
        };
        let meta_json = match serde_json::to_string(&state.meta) {
            Ok(json) => json,
            Err(err) => {
                tracing::error!(thread = %id.0, "cannot encode the chat's meta: {err}");
                return false;
            }
        };
        let seq = state.seq;
        let gone: Vec<ItemId> = self.gone.iter().cloned().collect();
        let thread_id = id.clone();
        let point = agent.clone();
        let saved = core
            .store
            .call(move |db| {
                let point = point.as_ref().map(|(key, at)| (key.as_str(), *at));
                items::save(db, &thread_id, seq, &meta_json, &rows, &gone, point)
            })
            .await;
        match saved {
            Ok(()) => {
                self.dirty.clear();
                self.gone.clear();
                self.saved_seq = seq;
                self.saved_agent = agent;
                self.last_save = Some(Instant::now());
                true
            }
            // Kept dirty: the next change schedules another try.
            Err(err) => {
                tracing::error!(thread = %id.0, "saving the chat failed: {err:#}");
                false
            }
        }
    }

    fn rows(&self, state: &ThreadState) -> anyhow::Result<Vec<Row>> {
        self.dirty
            .iter()
            .map(|id| {
                let pos = self.positions[id];
                let item = &state.items[pos as usize];
                Ok(Row {
                    item_id: id.0.clone(),
                    pos,
                    json: serde_json::to_string(item)?,
                })
            })
            .collect()
    }
}
