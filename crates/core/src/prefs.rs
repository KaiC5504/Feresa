//! What a new Claude chat starts on: the owner's last picks, and the models and efforts the
//! last agent offered, so the pickers are full before the new chat's agent runs. Also each
//! project's slash commands, for a session not made yet, and how the last compaction went, which
//! the next one's progress is estimated from.

use feresa_protocol::{
    Choice, Compacted, ModelEfforts, ProjectId, SlashCommand, ThreadId, ThreadMeta,
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::load::warn::Told;
use crate::store::{prefs, projects};

const PICKS: &str = "claude.picks";
const CATALOG: &str = "claude.catalog";
const COMMANDS: &str = "claude.commands";
const LAST_COMPACTION: &str = "claude.last_compaction";
const DEFAULT_MODE: &str = "auto";
/// Plan is for the chat it was picked in; a new chat never starts in it.
const PLAN_MODE: &str = "plan";
/// The picker shows one line of a description, and some skills' run past a thousand characters.
const DESCRIPTION_KEPT: usize = 200;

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

pub fn forget_remote(db: &Connection, id: &ThreadId) -> anyhow::Result<()> {
    prefs::remove(db, &remote_key(id))
}

fn note_key(id: &ThreadId) -> String {
    format!("note.{}", id.0)
}

/// What the chat's agent is to hear ahead of the owner's next message.
pub fn note(db: &Connection, id: &ThreadId) -> anyhow::Result<Option<String>> {
    prefs::get(db, &note_key(id))
}

pub fn keep_note(db: &Connection, id: &ThreadId, note: &str) -> anyhow::Result<()> {
    prefs::set(db, &note_key(id), &note)
}

pub fn forget_note(db: &Connection, id: &ThreadId) -> anyhow::Result<()> {
    prefs::remove(db, &note_key(id))
}

fn told_key(id: &ThreadId) -> String {
    format!("load.told.{}", id.0)
}

/// When the chat's Claude was told that the PC is overloaded.
pub fn told(db: &Connection, id: &ThreadId) -> anyhow::Result<Told> {
    Ok(prefs::get(db, &told_key(id))?.unwrap_or_default())
}

pub fn remember_told(db: &Connection, id: &ThreadId, told: &Told) -> anyhow::Result<()> {
    prefs::set(db, &told_key(id), told)
}

pub fn remember_catalog(db: &Connection, catalog: &Catalog) -> anyhow::Result<()> {
    prefs::set(db, CATALOG, catalog)
}

fn commands_key(project: &ProjectId) -> String {
    format!("{COMMANDS}.{}", project.0)
}

/// Claude Code ends a command's description with where it comes from: "(user)", "(project)",
/// "(project, gitignored)", "(project:folder)".
fn of_a_project(command: &SlashCommand) -> bool {
    command
        .description
        .strip_suffix(')')
        .and_then(|text| text.rsplit_once('('))
        .is_some_and(|(_, source)| {
            source == "project" || source.starts_with("project,") || source.starts_with("project:")
        })
}

/// Keeps what Claude just listed in one of the project's chats: for the project, and without the
/// project's own commands for projects where it has listed none yet. A list given `long_ago` only
/// fills in where none is kept.
pub fn remember_commands(
    db: &Connection,
    project: &ProjectId,
    commands: &[SlashCommand],
    long_ago: bool,
) -> anyhow::Result<()> {
    // A chat can still be ending after its project was removed.
    if commands.is_empty() || projects::path(db, project)?.is_none() {
        return Ok(());
    }
    let short = |command: &SlashCommand| SlashCommand {
        name: command.name.clone(),
        description: command.description.chars().take(DESCRIPTION_KEPT).collect(),
    };
    let all: Vec<SlashCommand> = commands.iter().map(short).collect();
    let shared: Vec<SlashCommand> = commands
        .iter()
        .filter(|command| !of_a_project(command))
        .map(short)
        .collect();
    for (key, list) in [(commands_key(project).as_str(), all), (COMMANDS, shared)] {
        if !long_ago || prefs::get::<Vec<SlashCommand>>(db, key)?.is_none() {
            prefs::set(db, key, &list)?;
        }
    }
    Ok(())
}

/// The commands a new session in the project will have, as far as they are known.
pub fn commands(db: &Connection, project: &ProjectId) -> anyhow::Result<Vec<SlashCommand>> {
    if let Some(own) = prefs::get(db, &commands_key(project))? {
        return Ok(own);
    }
    Ok(prefs::get(db, COMMANDS)?.unwrap_or_default())
}

pub fn forget_commands(db: &Connection, project: &ProjectId) -> anyhow::Result<()> {
    prefs::remove(db, &commands_key(project))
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
