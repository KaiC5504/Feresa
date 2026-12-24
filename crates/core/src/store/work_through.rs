use std::collections::HashMap;

use feresa_protocol::{ProjectId, RateLimit, SessionId, ThreadId, WorkThrough};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

/// A project's run through its issues, with what only the core needs of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub shown: WorkThrough,
    /// By issue number, once its session has a chat.
    #[serde(default)]
    pub chats: HashMap<u32, Chat>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Chat {
    pub id: ThreadId,
    /// The messages Feresa sent in it; any more are the owner's.
    pub sent: u32,
    /// The owner pressed Stop in it.
    #[serde(default)]
    pub stopped: bool,
    /// It ended on an error, so no other issue takes its place.
    #[serde(default)]
    pub failed: bool,
    /// It was asked to go on after it ended early.
    #[serde(default)]
    pub nudged: bool,
    /// A full limit of the plan cut it off, and it goes on after the reset.
    #[serde(default)]
    pub limited: bool,
}

pub fn get(db: &Connection, project: &ProjectId) -> anyhow::Result<Option<Kept>> {
    let json: Option<String> = db
        .prepare_cached("SELECT json FROM work_throughs WHERE project_id = ?1")?
        .query_row([&project.0], |row| row.get(0))
        .optional()?;
    json.map(|json| serde_json::from_str(&json))
        .transpose()
        .map_err(Into::into)
}

pub fn list(db: &Connection) -> anyhow::Result<Vec<Kept>> {
    let mut statement = db.prepare_cached("SELECT json FROM work_throughs ORDER BY project_id")?;
    let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
    rows.map(|json| Ok(serde_json::from_str(&json?)?)).collect()
}

/// `false` when the project is not in Feresa any more.
pub fn set(db: &Connection, kept: &Kept) -> anyhow::Result<bool> {
    let changed = db.execute(
        "INSERT INTO work_throughs (project_id, json)
         SELECT id, ?2 FROM projects WHERE id = ?1
         ON CONFLICT (project_id) DO UPDATE SET json = excluded.json",
        params![kept.shown.project_id.0, serde_json::to_string(kept)?],
    )?;
    Ok(changed > 0)
}

pub fn remove(db: &Connection, project: &ProjectId) -> anyhow::Result<()> {
    db.execute(
        "DELETE FROM work_throughs WHERE project_id = ?1",
        [&project.0],
    )?;
    Ok(())
}

/// Marks the session as one Claude works in by itself, which it stays.
pub fn mark_session(db: &Connection, id: &SessionId) -> anyhow::Result<()> {
    db.execute("UPDATE sessions SET by_itself = 1 WHERE id = ?1", [&id.0])?;
    Ok(())
}

pub fn is_by_itself(db: &Connection, id: &SessionId) -> anyhow::Result<bool> {
    let marked = db
        .prepare_cached("SELECT by_itself FROM sessions WHERE id = ?1")?
        .query_row([&id.0], |row| row.get(0))
        .optional()?;
    Ok(marked.unwrap_or(false))
}

/// How many messages were sent in the chat, the owner's and Feresa's.
pub fn messages(db: &Connection, chat: &ThreadId) -> anyhow::Result<u32> {
    Ok(db
        .prepare_cached(
            "SELECT count(*) FROM items
             WHERE thread_id = ?1 AND json_extract(json, '$.body.type') = 'user_message'",
        )?
        .query_row([&chat.0], |row| row.get(0))?)
}

/// Whether the chat's last turn ended on an error, which is said last in it.
pub fn ended_on_error(db: &Connection, chat: &ThreadId) -> anyhow::Result<bool> {
    let kind: Option<Option<String>> = db
        .prepare_cached(
            "SELECT json_extract(json, '$.body.kind') FROM items
             WHERE thread_id = ?1
               AND (json_extract(json, '$.body.type') != 'notice'
                    OR json_extract(json, '$.body.kind') = 'error')
             ORDER BY pos DESC LIMIT 1",
        )?
        .query_row([&chat.0], |row| row.get(0))
        .optional()?;
    Ok(kind.flatten().as_deref() == Some("error"))
}

/// The plan's limits, as the chat that worked last heard them.
pub fn last_limits(db: &Connection) -> anyhow::Result<Vec<RateLimit>> {
    let json: Option<String> = db
        .prepare_cached(
            "SELECT json_extract(s.meta_json, '$.rate_limits')
             FROM thread_state s JOIN threads t ON t.id = s.thread_id
             WHERE json_array_length(s.meta_json, '$.rate_limits') > 0
             ORDER BY t.updated_ms DESC LIMIT 1",
        )?
        .query_row([], |row| row.get(0))
        .optional()?;
    let limits = json.map(|json| serde_json::from_str(&json)).transpose()?;
    Ok(limits.unwrap_or_default())
}
