//! What commands failed on, by cause: how often, in which chats and since when. A cause that left
//! the list keeps its row, so that it is back on it with its next failure. Beside it stand the
//! session that fixes it and what chats are told when they fail on it.

use feresa_protocol::{ProjectId, SessionId, ThreadId, TripId, TripKind};
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::{exec, from_sql_name, outside, row, rows, sql_name};
use crate::trips::Cause;

/// A cause nothing failed on for this long is taken for fixed, and forgotten.
const FORGOTTEN_AFTER_MS: i64 = 14 * 24 * 60 * 60 * 1000;
/// One chat's wrong guess is no cause to fix.
const CHATS_TO_LIST: u32 = 2;
/// What fails this soon after the answer can have been asked for before it was read, as several
/// commands of one message are.
const READ_AFTER_MS: i64 = 2 * 60 * 1000;
/// How long a fix shows what was done.
const FIXED_SHOWS_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq)]
pub struct Kept {
    pub id: TripId,
    pub kind: TripKind,
    pub name: String,
    /// The Python that failed last, as in its `Cause`.
    pub python: Option<String>,
    /// The one it is missing in.
    pub project: Option<Within>,
    /// It was missing in a worktree, which can lack what the project's folder has.
    pub in_worktree: bool,
    pub times: u32,
    pub chats: u32,
    pub since_ms: i64,
    /// Feresa has begun on it by itself before.
    pub tried: bool,
    pub answer: Option<String>,
    pub fix: Option<Fix>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Within {
    pub id: ProjectId,
    pub name: String,
    pub folder: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fix {
    /// `None` once it is deleted, and when Feresa installed what was missing.
    pub session: Option<SessionId>,
    /// What its Claude says it did. It can still have to be merged.
    pub done: Option<String>,
    pub is_fixed: bool,
    /// It was fixed, and has failed again often enough to be listed.
    pub came_back: bool,
}

impl Fix {
    pub fn is_under_way(&self) -> bool {
        !self.is_fixed
    }
}

/// What came of an earlier fix, for a command that fails on the same again.
#[derive(Debug, Default, PartialEq)]
pub struct Known {
    /// What the chat is told.
    pub answer: Option<String>,
    /// Whether the failure says that the cause is still there.
    pub counts: bool,
}

/// The chat, or the subagent in it, that the command failed in.
pub struct Reader<'a> {
    pub session: &'a SessionId,
    pub name: &'a str,
    /// Whether it is told the answer now.
    pub hears: bool,
    /// When the command was asked for, which for one in the background is long before its end.
    pub asked_ms: i64,
}

pub fn known(
    db: &Connection,
    cause: &Cause,
    project: &ProjectId,
    reader: &Reader,
    now_ms: i64,
) -> anyhow::Result<Known> {
    let project = if cause.in_project { &project.0 } else { "" };
    let sql = "SELECT t.id, t.answer, f.session_id,
             f.fixed_ms > (SELECT created_ms FROM sessions WHERE id = ?4)
         FROM trips t LEFT JOIN trip_fixes f ON f.trip_id = t.id
         WHERE t.kind = ?1 AND t.name = ?2 AND t.project_id = ?3";
    let given = params![
        sql_name(&cause.kind)?,
        cause.name,
        project,
        reader.session.0
    ];
    let found = row(db, sql, given, |row| {
        let by: Option<String> = row.get(2)?;
        let is_older: Option<bool> = row.get(3)?;
        let answer: Option<String> = row.get(1)?;
        Ok((row.get::<_, i64>(0)?, answer, by, is_older == Some(true)))
    })?;
    let Some((id, answer, by, is_older)) = found else {
        return Ok(Known {
            answer: None,
            counts: true,
        });
    };
    // It looks into the failure, and so has it again.
    if by.as_deref() == Some(reader.session.0.as_str()) {
        return Ok(Known::default());
    }
    if answer.is_none() {
        // The folder of a session from before the fix can be as it was.
        return Ok(Known {
            answer,
            counts: !is_older,
        });
    }
    if reader.hears {
        let sql = "INSERT OR IGNORE INTO trip_told (trip_id, reader, told_ms) VALUES (?1, ?2, ?3)";
        exec(db, sql, params![id, reader.name, now_ms])?;
    }
    let sql = "SELECT told_ms FROM trip_told WHERE trip_id = ?1 AND reader = ?2";
    let told_ms: Option<i64> = row(db, sql, params![id, reader.name], |row| row.get(0))?;
    Ok(Known {
        answer,
        counts: told_ms.is_some_and(|told_ms| reader.asked_ms - told_ms > READ_AFTER_MS),
    })
}

pub fn add(
    db: &Connection,
    cause: &Cause,
    project: &ProjectId,
    thread: &ThreadId,
    now_ms: i64,
) -> anyhow::Result<()> {
    let old = now_ms - FORGOTTEN_AFTER_MS;
    let sql = "DELETE FROM trips WHERE last_ms < ?1 AND answer IS NULL
         AND id NOT IN (SELECT trip_id FROM trip_fixes)";
    exec(db, sql, [old])?;
    begin_anew(db, old)?;
    let project = if cause.in_project { &project.0 } else { "" };
    let id: i64 = db.query_row(
        "INSERT INTO trips (kind, name, project_id, times, since_ms, last_ms, python, in_worktree)
             VALUES (?1, ?2, ?3, 1, ?4, ?4, ?5, ?3 <> '' AND EXISTS (
                 SELECT 1 FROM threads t JOIN sessions s ON s.id = t.session_id
                 WHERE t.id = ?6 AND s.wt_branch IS NOT NULL))
         ON CONFLICT (kind, name, project_id) DO UPDATE SET
             times = times + 1,
             since_ms = CASE times WHEN 0 THEN excluded.since_ms ELSE since_ms END,
             last_ms = excluded.last_ms,
             python = excluded.python,
             in_worktree = excluded.in_worktree OR (times > 0 AND in_worktree)
         RETURNING id",
        params![
            sql_name(&cause.kind)?,
            cause.name,
            project,
            now_ms,
            cause.python,
            thread.0
        ],
        |row| row.get(0),
    )?;
    let sql = "INSERT OR IGNORE INTO trip_chats (trip_id, thread_id) VALUES (?1, ?2)";
    exec(db, sql, params![id, thread.0])
}

/// What has an earlier fix is kept when it is forgotten, and then counts as one never seen.
fn begin_anew(db: &Connection, old: i64) -> anyhow::Result<()> {
    const QUIET: &str = "last_ms < ?1 AND times > 0
         AND id NOT IN (SELECT trip_id FROM trip_fixes WHERE fixed_ms IS NULL)";
    let sql =
        format!("DELETE FROM trip_chats WHERE trip_id IN (SELECT id FROM trips WHERE {QUIET})");
    exec(db, &sql, [old])?;
    let sql = format!(
        "UPDATE trips SET times = 0, was_listed = answer IS NOT NULL, tried = 0 WHERE {QUIET}"
    );
    exec(db, &sql, [old])
}

const LISTED: &str = "SELECT t.id, t.kind, t.name, p.name, p.path, t.times, t.chats, t.since_ms,
         p.id, t.tried, t.answer, s.id, f.done, t.is_open, f.trip_id IS NOT NULL,
         f.fixed_ms IS NOT NULL, t.python, t.in_worktree
     FROM (SELECT *, times > 0 AND last_ms >= ?2 AND (chats >= ?1 OR was_listed) AS is_open
           FROM (SELECT *, (SELECT count(*) FROM trip_chats WHERE trip_id = trips.id) AS chats
                 FROM trips)) t
     LEFT JOIN projects p ON p.id = t.project_id
     LEFT JOIN trip_fixes f ON f.trip_id = t.id
     LEFT JOIN sessions s ON s.id = f.session_id
     WHERE (t.is_open OR (f.fixed_ms IS NULL AND s.id IS NOT NULL)
            OR (f.fixed_ms >= ?3 AND f.shown))
       AND (t.project_id = '' OR p.id IS NOT NULL)";

fn read(row: &Row) -> rusqlite::Result<Kept> {
    let project: Option<String> = row.get(3)?;
    let folder: Option<String> = row.get(4)?;
    let project_id: Option<String> = row.get(8)?;
    let session: Option<String> = row.get(11)?;
    let done: Option<String> = row.get(12)?;
    let has_fix: bool = row.get(14)?;
    // One whose session was deleted before it was done is as if it never was.
    let is_fixed: bool = row.get(15)?;
    let has_fix = has_fix && (session.is_some() || is_fixed);
    let came_back = is_fixed && row.get(13)?;
    Ok(Kept {
        id: TripId(row.get::<_, i64>(0)?.to_string()),
        kind: from_sql_name(1, &row.get::<_, String>(1)?)?,
        name: row.get(2)?,
        python: row.get(16)?,
        in_worktree: row.get(17)?,
        project: project
            .zip(folder)
            .zip(project_id)
            .map(|((name, folder), id)| Within {
                id: ProjectId(id),
                name,
                folder,
            }),
        times: row.get(5)?,
        chats: row.get(6)?,
        since_ms: row.get(7)?,
        tried: row.get(9)?,
        answer: row.get(10)?,
        fix: has_fix.then(|| Fix {
            session: session.map(SessionId),
            done,
            is_fixed,
            came_back,
        }),
    })
}

/// The most frequent first.
pub fn listed(db: &Connection, now_ms: i64) -> anyhow::Result<Vec<Kept>> {
    let sql = format!("{LISTED} ORDER BY t.times DESC, t.last_ms DESC, t.id");
    rows(
        db,
        &sql,
        params![
            CHATS_TO_LIST,
            now_ms - FORGOTTEN_AFTER_MS,
            now_ms - FIXED_SHOWS_MS
        ],
        read,
    )
}

pub fn get(db: &Connection, id: &TripId, now_ms: i64) -> anyhow::Result<Option<Kept>> {
    let sql = format!("{LISTED} AND t.id = ?4");
    let found = db.query_row(
        &sql,
        params![
            CHATS_TO_LIST,
            now_ms - FORGOTTEN_AFTER_MS,
            now_ms - FIXED_SHOWS_MS,
            id.0
        ],
        read,
    );
    Ok(found.optional()?)
}

/// Takes one off the list; its next failure counts from one again.
pub fn clear(db: &Connection, id: &TripId) -> anyhow::Result<()> {
    // One that only still shows its fix comes back as any other does.
    let sql = "UPDATE trips SET times = 0, was_listed = was_listed
             OR (SELECT count(*) FROM trip_chats WHERE trip_id = trips.id) >= ?2
         WHERE id = ?1";
    exec(db, sql, params![id.0, CHATS_TO_LIST])?;
    exec(db, "DELETE FROM trip_chats WHERE trip_id = ?1", [&id.0])?;
    let sql = "DELETE FROM trip_fixes WHERE trip_id = ?1 AND fixed_ms IS NULL";
    exec(db, sql, [&id.0])?;
    let sql = "UPDATE trip_fixes SET shown = 0 WHERE trip_id = ?1";
    exec(db, sql, [&id.0])
}

/// Feresa begins on each only once by itself.
pub fn set_tried(db: &Connection, id: &TripId) -> anyhow::Result<()> {
    exec(db, "UPDATE trips SET tried = 1 WHERE id = ?1", [&id.0])
}

pub fn begin_fix(db: &Connection, id: &TripId, session: &SessionId) -> anyhow::Result<()> {
    set_tried(db, id)?;
    let sql = "INSERT OR REPLACE INTO trip_fixes (trip_id, session_id) VALUES (?1, ?2)";
    exec(db, sql, [&id.0, &session.0])
}

/// What its Claude says came of it, until that stands.
pub fn set_done(
    db: &Connection,
    id: &TripId,
    done: &str,
    answer: Option<&str>,
) -> anyhow::Result<()> {
    let sql = "UPDATE trip_fixes SET done = ?2, answer = ?3 WHERE trip_id = ?1";
    exec(db, sql, params![id.0, done, answer])
}

/// Feresa installed what was missing, by itself.
pub fn installed(db: &Connection, id: &TripId, done: &str, now_ms: i64) -> anyhow::Result<()> {
    let sql = "INSERT OR REPLACE INTO trip_fixes (trip_id, session_id, done) VALUES (?1, '', ?2)";
    exec(db, sql, [&id.0, done])?;
    fixed(db, id, now_ms)
}

/// Whether the session is to fix something and its Claude has not said that it did.
pub fn is_unsaid(db: &Connection, session: &SessionId) -> anyhow::Result<bool> {
    let sql = "SELECT 1 FROM trip_fixes WHERE session_id = ?1 AND done IS NULL";
    Ok(row(db, sql, [&session.0], |_| Ok(()))?.is_some())
}

/// What the session says it fixed, and that waited for its merge.
pub fn unmerged(db: &Connection, session: &SessionId) -> anyhow::Result<Option<TripId>> {
    let sql = "SELECT trip_id FROM trip_fixes
         WHERE session_id = ?1 AND done IS NOT NULL AND fixed_ms IS NULL";
    let id = row(db, sql, [&session.0], |row| row.get::<_, i64>(0))?;
    Ok(id.map(|id| TripId(id.to_string())))
}

/// The cause the session was started for.
pub fn fixed_by(db: &Connection, session: &SessionId) -> anyhow::Result<Option<TripId>> {
    let sql = "SELECT trip_id FROM trip_fixes WHERE session_id = ?1";
    let id = row(db, sql, [&session.0], |row| row.get::<_, i64>(0))?;
    Ok(id.map(|id| TripId(id.to_string())))
}

/// Takes it off the list and counts anew. With an answer, the first chat that fails although it
/// was told brings it back; without one it takes as many chats as at first.
pub fn fixed(db: &Connection, id: &TripId, now_ms: i64) -> anyhow::Result<()> {
    let sql = "UPDATE trips SET times = 0, was_listed = f.answer IS NOT NULL, answer = f.answer
         FROM trip_fixes f WHERE trips.id = ?1 AND f.trip_id = trips.id";
    exec(db, sql, [&id.0])?;
    exec(db, "DELETE FROM trip_chats WHERE trip_id = ?1", [&id.0])?;
    exec(db, "DELETE FROM trip_told WHERE trip_id = ?1", [&id.0])?;
    let sql = "UPDATE trip_fixes SET fixed_ms = ?2, shown = 1 WHERE trip_id = ?1";
    exec(db, sql, params![id.0, now_ms])
}

/// What the last fix did, for the next one to read: nothing when a stranger's words can be in it, or
/// nobody can tell any more.
pub fn earlier(db: &Connection, trip: &Kept) -> anyhow::Result<Option<String>> {
    let Some(Fix {
        session: Some(session),
        done: Some(done),
        is_fixed: true,
        ..
    }) = &trip.fix
    else {
        return Ok(None);
    };
    Ok((!outside::has_any(db, session)?).then(|| done.clone()))
}

/// Claude Code's ids of the newest chats that failed on it, without those that a stranger's words
/// or code can be in.
pub fn conversations(db: &Connection, id: &TripId, most: usize) -> anyhow::Result<Vec<String>> {
    let sql = "SELECT t.agent_session_id, t.session_id FROM trip_chats c
         JOIN threads t ON t.id = c.thread_id
         WHERE c.trip_id = ?1 AND t.agent_session_id IS NOT NULL
         ORDER BY t.updated_ms DESC";
    let found = rows(db, sql, [&id.0], |row| {
        Ok((row.get::<_, String>(0)?, SessionId(row.get(1)?)))
    })?;
    let mut ours = Vec::new();
    for (conversation, session) in found {
        if ours.len() < most && !outside::has_any(db, &session)? {
            ours.push(conversation);
        }
    }
    Ok(ours)
}
