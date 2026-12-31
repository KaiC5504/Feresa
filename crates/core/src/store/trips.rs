//! What commands failed on, by cause: how often, in which chats and since when. A cause that left
//! the list keeps its row, so that it is back on it with its next failure.

use feresa_protocol::{ProjectId, ThreadId, TripId, TripKind};
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::{exec, from_sql_name, rows, sql_name};
use crate::trips::Cause;

/// A cause nothing failed on for this long is taken for fixed, and forgotten.
const FORGOTTEN_AFTER_MS: i64 = 14 * 24 * 60 * 60 * 1000;
/// One chat's wrong guess is no cause to fix.
const CHATS_TO_LIST: u32 = 2;

#[derive(Debug, Clone, PartialEq)]
pub struct Kept {
    pub id: TripId,
    pub kind: TripKind,
    pub name: String,
    /// The name and folder of the project it is missing in.
    pub project: Option<(String, String)>,
    pub times: u32,
    pub chats: u32,
    pub since_ms: i64,
}

pub fn add(
    db: &Connection,
    cause: &Cause,
    project: &ProjectId,
    thread: &ThreadId,
    now_ms: i64,
) -> anyhow::Result<()> {
    let old = now_ms - FORGOTTEN_AFTER_MS;
    exec(db, "DELETE FROM trips WHERE last_ms < ?1", [old])?;
    let project = if cause.in_project { &project.0 } else { "" };
    let id: i64 = db.query_row(
        "INSERT INTO trips (kind, name, project_id, times, since_ms, last_ms)
             VALUES (?1, ?2, ?3, 1, ?4, ?4)
         ON CONFLICT (kind, name, project_id) DO UPDATE SET
             times = times + 1,
             since_ms = CASE times WHEN 0 THEN excluded.since_ms ELSE since_ms END,
             last_ms = excluded.last_ms
         RETURNING id",
        params![sql_name(&cause.kind)?, cause.name, project, now_ms],
        |row| row.get(0),
    )?;
    let sql = "INSERT OR IGNORE INTO trip_chats (trip_id, thread_id) VALUES (?1, ?2)";
    exec(db, sql, params![id, thread.0])
}

const LISTED: &str = "SELECT t.id, t.kind, t.name, p.name, p.path, t.times, t.chats, t.since_ms
     FROM (SELECT *, (SELECT count(*) FROM trip_chats WHERE trip_id = trips.id) AS chats
           FROM trips) t
     LEFT JOIN projects p ON p.id = t.project_id
     WHERE t.times > 0 AND t.last_ms >= ?2 AND (t.chats >= ?1 OR t.was_listed)
       AND (t.project_id = '' OR p.id IS NOT NULL)";

fn read(row: &Row) -> rusqlite::Result<Kept> {
    let project: Option<String> = row.get(3)?;
    let path: Option<String> = row.get(4)?;
    Ok(Kept {
        id: TripId(row.get::<_, i64>(0)?.to_string()),
        kind: from_sql_name(1, &row.get::<_, String>(1)?)?,
        name: row.get(2)?,
        project: project.zip(path),
        times: row.get(5)?,
        chats: row.get(6)?,
        since_ms: row.get(7)?,
    })
}

/// The most frequent first.
pub fn listed(db: &Connection, now_ms: i64) -> anyhow::Result<Vec<Kept>> {
    let sql = format!("{LISTED} ORDER BY t.times DESC, t.last_ms DESC, t.id");
    rows(
        db,
        &sql,
        params![CHATS_TO_LIST, now_ms - FORGOTTEN_AFTER_MS],
        read,
    )
}

pub fn get(db: &Connection, id: &TripId, now_ms: i64) -> anyhow::Result<Option<Kept>> {
    let sql = format!("{LISTED} AND t.id = ?3");
    let found = db.query_row(
        &sql,
        params![CHATS_TO_LIST, now_ms - FORGOTTEN_AFTER_MS, id.0],
        read,
    );
    Ok(found.optional()?)
}

/// Takes one off the list; its next failure counts from one again.
pub fn clear(db: &Connection, id: &TripId) -> anyhow::Result<()> {
    let sql = "UPDATE trips SET times = 0, was_listed = 1 WHERE id = ?1";
    exec(db, sql, [&id.0])?;
    exec(db, "DELETE FROM trip_chats WHERE trip_id = ?1", [&id.0])
}
