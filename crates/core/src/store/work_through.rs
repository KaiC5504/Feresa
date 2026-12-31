use std::collections::HashMap;

use feresa_protocol::{
    ProjectId, RateLimit, SessionId, ThreadId, WorkIssue, WorkPick, WorkState, WorkThrough,
};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use super::{exec, json, jsons, row};
use crate::threads::CUT_OFF_ID;

/// A project's run through its issues, with what only the core needs of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub shown: WorkThrough,
    /// By the number of its session's first issue here, once the session has a chat.
    #[serde(default)]
    pub chats: HashMap<u32, Chat>,
    /// Tells one picking of Claude's from the next.
    #[serde(default)]
    pub pick_id: String,
    /// Issues the owner took out, which Claude does not pick again.
    #[serde(default)]
    pub without: Vec<u32>,
    /// The issues Claude last found nothing to pick among, so that it is not asked again until
    /// there is another one.
    #[serde(default)]
    pub passed: Vec<u32>,
    /// How many issues were done then. One done since can be what another waited for.
    #[serde(default)]
    pub passed_with: usize,
    /// How often in a row the picking failed.
    #[serde(default)]
    pub failures: u8,
}

impl Kept {
    pub fn new(shown: WorkThrough) -> Kept {
        Kept {
            shown,
            chats: HashMap::new(),
            pick_id: String::new(),
            without: Vec::new(),
            passed: Vec::new(),
            passed_with: 0,
            failures: 0,
        }
    }

    pub fn is_picking(&self) -> bool {
        self.shown.pick.as_ref().is_some_and(|pick| pick.under_way)
    }

    /// Whether Claude picks more once these are done.
    pub fn picks_on(&self) -> bool {
        let without_end = |pick: &WorkPick| pick.how_many.is_none();
        self.shown.state == WorkState::On && self.shown.pick.as_ref().is_some_and(without_end)
    }

    /// The issues that share a session with this one, itself among them.
    pub fn together(&self, number: u32) -> impl Iterator<Item = &WorkIssue> {
        let of = |it: &WorkIssue| it.group.as_ref().map(|group| group.number);
        let mut issues = self.shown.issues.iter();
        let group = issues.find(|it| it.link.number == number).and_then(of);
        self.shown
            .issues
            .iter()
            .filter(move |it| it.link.number == number || (group.is_some() && of(it) == group))
    }

    /// What `chats` has the session of this issue by.
    pub fn first_of(&self, number: u32) -> u32 {
        self.together(number)
            .next()
            .map_or(number, |issue| issue.link.number)
    }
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
    let sql = "SELECT json FROM work_throughs WHERE project_id = ?1";
    json(db, sql, [&project.0])
}

pub fn list(db: &Connection) -> anyhow::Result<Vec<Kept>> {
    jsons(db, "SELECT json FROM work_throughs ORDER BY project_id", [])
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
    let sql = "DELETE FROM work_throughs WHERE project_id = ?1";
    exec(db, sql, [&project.0])
}

/// Marks the session as one Claude works in by itself, which it stays.
pub fn mark_session(db: &Connection, id: &SessionId) -> anyhow::Result<()> {
    exec(
        db,
        "UPDATE sessions SET by_itself = 1 WHERE id = ?1",
        [&id.0],
    )
}

pub fn is_by_itself(db: &Connection, id: &SessionId) -> anyhow::Result<bool> {
    let sql = "SELECT by_itself FROM sessions WHERE id = ?1";
    Ok(row(db, sql, [&id.0], |row| row.get(0))?.unwrap_or(false))
}

/// How many messages were sent in the chat, the owner's and Feresa's, without those that only tell
/// the agent what was cut off.
pub fn messages(db: &Connection, chat: &ThreadId) -> anyhow::Result<u32> {
    Ok(db
        .prepare_cached(
            "SELECT count(*) FROM items
             WHERE thread_id = ?1 AND json_extract(json, '$.body.type') = 'user_message'
               AND substr(item_id, 1, length(?2)) != ?2",
        )?
        .query_row([&chat.0, CUT_OFF_ID], |row| row.get(0))?)
}

/// Whether the chat's last turn ended on an error, which is said last in it.
pub fn ended_on_error(db: &Connection, chat: &ThreadId) -> anyhow::Result<bool> {
    let sql = "SELECT json_extract(json, '$.body.kind') FROM items
         WHERE thread_id = ?1
           AND (json_extract(json, '$.body.type') != 'notice'
                OR json_extract(json, '$.body.kind') = 'error')
         ORDER BY pos DESC LIMIT 1";
    let kind = row(db, sql, [&chat.0], |row| row.get::<_, Option<String>>(0))?;
    Ok(kind.flatten().as_deref() == Some("error"))
}

/// The plan's limits, as the chat that worked last heard them.
pub fn last_limits(db: &Connection) -> anyhow::Result<Vec<RateLimit>> {
    let sql = "SELECT json_extract(s.meta_json, '$.rate_limits')
         FROM thread_state s JOIN threads t ON t.id = s.thread_id
         WHERE json_array_length(s.meta_json, '$.rate_limits') > 0
         ORDER BY t.updated_ms DESC LIMIT 1";
    Ok(json(db, sql, [])?.unwrap_or_default())
}
