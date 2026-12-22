//! What a new Claude chat starts on: the owner's last picks, and the models and efforts the
//! last agent offered, so the pickers are full before the new chat's agent runs. Also how the
//! last compaction went, which the next one's progress is estimated from.

use feresa_protocol::{Choice, Compacted, ModelEfforts, ThreadId, ThreadMeta};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::store::prefs;

const PICKS: &str = "claude.picks";
const CATALOG: &str = "claude.catalog";
const LAST_COMPACTION: &str = "claude.last_compaction";
const DEFAULT_MODE: &str = "auto";
/// Plan is for the chat it was picked in; a new chat never starts in it.
const PLAN_MODE: &str = "plan";

/// What the owner picked; what the agent reports never changes these. A model moves on only to
/// the newest of its family (`follow_model`).
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Picks {
    pub model: Option<String>,
    pub effort: Option<String>,
    pub mode: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Catalog {
    pub models: Vec<Choice>,
    pub efforts: Vec<Choice>,
    #[serde(default)]
    pub model_efforts: Vec<ModelEfforts>,
}

pub fn picks(db: &Connection) -> anyhow::Result<Picks> {
    Ok(prefs::get(db, PICKS)?.unwrap_or_default())
}

pub fn seed_meta(db: &Connection) -> anyhow::Result<ThreadMeta> {
    let picks = picks(db)?;
    let catalog: Catalog = prefs::get(db, CATALOG)?.unwrap_or_default();
    Ok(ThreadMeta {
        model: picks.model,
        effort: picks.effort,
        mode: Some(picks.mode.unwrap_or_else(|| DEFAULT_MODE.into())),
        models: catalog.models,
        efforts: catalog.efforts,
        model_efforts: catalog.model_efforts,
        modes: feresa_agents::claude::modes(),
        ..ThreadMeta::default()
    })
}

/// An effort left out keeps the one picked before, as it does in the chat.
pub fn pick_model(db: &Connection, model: String, effort: Option<String>) -> anyhow::Result<()> {
    let mut picks: Picks = prefs::get(db, PICKS)?.unwrap_or_default();
    picks.model = Some(model);
    if effort.is_some() {
        picks.effort = effort;
    }
    prefs::set(db, PICKS, &picks)
}

/// The owner's pick goes along when a chat on it starts on the newest model of its family.
pub fn follow_model(db: &Connection, from: &str, to: String) -> anyhow::Result<()> {
    let mut picks: Picks = prefs::get(db, PICKS)?.unwrap_or_default();
    if picks.model.as_deref() != Some(from) {
        return Ok(());
    }
    picks.model = Some(to);
    prefs::set(db, PICKS, &picks)
}

pub fn pick_mode(db: &Connection, mode: String) -> anyhow::Result<()> {
    if mode == PLAN_MODE {
        return Ok(());
    }
    let mut picks: Picks = prefs::get(db, PICKS)?.unwrap_or_default();
    picks.mode = Some(mode);
    prefs::set(db, PICKS, &picks)
}

fn remote_key(id: &ThreadId) -> String {
    format!("remote.{}", id.0)
}

/// Whether the owner turned Remote Control on or off in this chat; `None` before they chose.
pub fn remote_choice(db: &Connection, id: &ThreadId) -> anyhow::Result<Option<bool>> {
    prefs::get(db, &remote_key(id))
}

pub fn choose_remote(db: &Connection, id: &ThreadId, on: bool) -> anyhow::Result<()> {
    prefs::set(db, &remote_key(id), &on)
}

pub fn remember_catalog(db: &Connection, catalog: &Catalog) -> anyhow::Result<()> {
    prefs::set(db, CATALOG, catalog)
}

pub fn last_compaction(db: &Connection) -> anyhow::Result<Option<Compacted>> {
    prefs::get(db, LAST_COMPACTION)
}

/// Kept only with all its figures: the next estimate is scaled by its time against its size.
pub fn remember_compaction(db: &Connection, compacted: &Compacted) -> anyhow::Result<()> {
    if compacted.duration_ms.is_none() || compacted.before == 0 {
        return Ok(());
    }
    prefs::set(db, LAST_COMPACTION, compacted)
}
