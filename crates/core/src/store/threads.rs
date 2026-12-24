use anyhow::Context;
use feresa_protocol::{
    AgentKind, OnSessionChanged, OnThreadChanged, ProjectId, ReadMark, Session, SessionId, Thread,
    ThreadId, ThreadStatus,
};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use super::{from_sql_name, new_id, now_ms, sessions, sql_name};
use crate::events::Outbox;

pub const DEFAULT_TITLE: &str = "New chat";

const SELECT: &str =
    "SELECT id, session_id, agent, title, status, unread, agent_session_id, created_ms, updated_ms,
    coalesce((SELECT agents FROM temp.thread_background b WHERE b.thread_id = threads.id), 0),
    read_ms, read_after FROM threads";

/// Background agents live in the agent's process, which never outlives the core, so how many a
/// thread has lives only as long as the connection.
pub(super) fn create_background_table(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TEMP TABLE thread_background (thread_id TEXT PRIMARY KEY, agents INTEGER NOT NULL)",
    )
}

/// The statuses of a thread whose turn is under way. No agent outlives the core, so a thread
/// stored with one of them when the core starts was cut off by the last stop.
pub const UNDER_WAY: [ThreadStatus; 5] = [
    ThreadStatus::Starting,
    ThreadStatus::Running,
    ThreadStatus::Resuming,
    ThreadStatus::NeedsApproval,
    ThreadStatus::NeedsAnswer,
];

/// A changed thread, and its session when the change moved what the session derives from it.
pub struct ThreadChange {
    pub thread: Thread,
    pub session: Option<Session>,
}

/// Oldest first.
pub fn list(db: &Connection, session_id: &SessionId) -> anyhow::Result<Vec<Thread>> {
    let mut statement = db.prepare_cached(&format!(
        "{SELECT} WHERE session_id = ?1 ORDER BY created_ms, id"
    ))?;
    let threads = statement
        .query_map([&session_id.0], from_row)?
        .collect::<Result<_, _>>()?;
    Ok(threads)
}

/// Every session's.
pub fn all(db: &Connection) -> anyhow::Result<Vec<Thread>> {
    let mut statement = db.prepare_cached(SELECT)?;
    let threads = statement
        .query_map([], from_row)?
        .collect::<Result<_, _>>()?;
    Ok(threads)
}

pub fn in_project(db: &Connection, project_id: &ProjectId) -> anyhow::Result<Vec<ThreadId>> {
    let mut statement = db.prepare_cached(
        "SELECT threads.id FROM threads JOIN sessions ON threads.session_id = sessions.id
         WHERE sessions.project_id = ?1",
    )?;
    let ids = statement
        .query_map([&project_id.0], |row| Ok(ThreadId(row.get(0)?)))?
        .collect::<Result<_, _>>()?;
    Ok(ids)
}

/// Threads whose status is one of [`UNDER_WAY`], in sessions that run on this device, longest
/// untouched first.
pub fn under_way(db: &Connection) -> anyhow::Result<Vec<ThreadId>> {
    let names = UNDER_WAY
        .iter()
        .map(sql_name)
        .collect::<anyhow::Result<Vec<_>>>()?;
    let mut statement = db.prepare_cached(
        "SELECT t.id FROM threads t JOIN sessions s ON s.id = t.session_id
         WHERE t.status IN (?1, ?2, ?3, ?4, ?5) AND s.place_json IS NULL
         ORDER BY t.updated_ms, t.id",
    )?;
    let ids = statement
        .query_map(rusqlite::params_from_iter(names), |row| {
            Ok(ThreadId(row.get(0)?))
        })?
        .collect::<Result<_, _>>()?;
    Ok(ids)
}

pub fn get(db: &Connection, id: &ThreadId) -> anyhow::Result<Option<Thread>> {
    let mut statement = db.prepare_cached(&format!("{SELECT} WHERE id = ?1"))?;
    Ok(statement.query_row([&id.0], from_row).optional()?)
}

/// The session's first chat, which shares its name.
fn first(db: &Connection, session_id: &SessionId) -> anyhow::Result<Option<ThreadId>> {
    let mut statement = db.prepare_cached(
        "SELECT id FROM threads WHERE session_id = ?1 ORDER BY created_ms, id LIMIT 1",
    )?;
    let id = statement
        .query_row([&session_id.0], |row| Ok(ThreadId(row.get(0)?)))
        .optional()?;
    Ok(id)
}

/// An idle thread; a session's first one takes the name the session was given before it.
/// `None` when there is no such session.
pub fn create(
    db: &mut Connection,
    session_id: &SessionId,
    agent: AgentKind,
) -> anyhow::Result<Option<ThreadChange>> {
    create_as(db, ThreadId(new_id()), session_id, agent)
}

/// `create` under an id made elsewhere.
pub fn create_as(
    db: &mut Connection,
    id: ThreadId,
    session_id: &SessionId,
    agent: AgentKind,
) -> anyhow::Result<Option<ThreadChange>> {
    let tx = db.transaction()?;
    let Some(before) = sessions::get(&tx, session_id)? else {
        return Ok(None);
    };
    let named = before.title != sessions::DEFAULT_TITLE && first(&tx, session_id)?.is_none();
    let title = if named {
        before.title.clone()
    } else {
        DEFAULT_TITLE.to_owned()
    };
    let now = now_ms();
    let thread = Thread {
        id,
        session_id: session_id.clone(),
        agent,
        title,
        status: ThreadStatus::Idle,
        unread: false,
        agent_session_id: None,
        background_agents: 0,
        read: Some(ReadMark {
            to_ms: now,
            after: Vec::new(),
        }),
        created_ms: now,
        updated_ms: now,
    };
    tx.execute(
        "INSERT INTO threads (id, session_id, agent, title, status, unread, created_ms, updated_ms, read_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
        params![
            thread.id.0,
            thread.session_id.0,
            sql_name(&thread.agent)?,
            thread.title,
            sql_name(&thread.status)?,
            thread.unread,
            now,
            now
        ],
    )?;
    finish(tx, thread, &before, false).map(Some)
}

/// Adds a thread that has its id already.
pub(crate) fn insert(db: &Connection, thread: &Thread, resumable: bool) -> anyhow::Result<()> {
    let read = thread.read.clone().unwrap_or_else(|| ReadMark {
        to_ms: now_ms(),
        after: Vec::new(),
    });
    db.execute(
        "INSERT INTO threads (id, session_id, agent, title, status, unread, agent_session_id,
             created_ms, updated_ms, resumable, read_ms, read_after)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            thread.id.0,
            thread.session_id.0,
            sql_name(&thread.agent)?,
            thread.title,
            sql_name(&thread.status)?,
            thread.unread,
            thread.agent_session_id,
            thread.created_ms,
            thread.updated_ms,
            resumable,
            read.to_ms,
            serde_json::to_string(&read.after)?
        ],
    )?;
    Ok(())
}

/// Renames the session too when this is its first chat. `None` when there is no such thread.
pub fn rename(
    db: &mut Connection,
    id: &ThreadId,
    title: &str,
) -> anyhow::Result<Option<ThreadChange>> {
    let tx = db.transaction()?;
    let Some(thread) = get(&tx, id)? else {
        return Ok(None);
    };
    let before =
        sessions::get(&tx, &thread.session_id)?.context("a thread outlived its session")?;
    set_title(&tx, id, title)?;
    let shared = first(&tx, &thread.session_id)?.as_ref() == Some(id);
    if shared {
        sessions::update(&tx, &thread.session_id, Some(title), None, None)?;
    }
    let thread = get(&tx, id)?.context("a renamed thread vanished")?;
    finish(tx, thread, &before, shared).map(Some)
}

/// Gives the session's first chat the name the session was given; `None` when it has no chat.
pub fn rename_first(
    db: &Connection,
    session_id: &SessionId,
    title: &str,
) -> anyhow::Result<Option<Thread>> {
    let Some(id) = first(db, session_id)? else {
        return Ok(None);
    };
    set_title(db, &id, title)?;
    get(db, &id)
}

fn set_title(db: &Connection, id: &ThreadId, title: &str) -> anyhow::Result<()> {
    db.execute(
        "UPDATE threads SET title = ?2, updated_ms = ?3 WHERE id = ?1",
        params![id.0, title, now_ms()],
    )?;
    Ok(())
}

/// `None` when there is no such thread.
pub fn set_status(
    db: &mut Connection,
    id: &ThreadId,
    status: ThreadStatus,
) -> anyhow::Result<Option<ThreadChange>> {
    let tx = db.transaction()?;
    let Some(thread) = get(&tx, id)? else {
        return Ok(None);
    };
    let before =
        sessions::get(&tx, &thread.session_id)?.context("a thread outlived its session")?;
    let now = now_ms();
    tx.execute(
        "UPDATE threads SET status = ?2, updated_ms = ?3 WHERE id = ?1",
        params![id.0, sql_name(&status)?, now],
    )?;
    // A turn starting or ending is activity in the session, whose age the sidebar shows.
    let turn_moved = UNDER_WAY.contains(&thread.status) != UNDER_WAY.contains(&status);
    if turn_moved {
        tx.execute(
            "UPDATE sessions SET updated_ms = ?2 WHERE id = ?1",
            params![thread.session_id.0, now],
        )?;
    }
    let thread = get(&tx, id)?.context("a thread vanished while its status changed")?;
    finish(tx, thread, &before, turn_moved).map(Some)
}

/// `None` when the thread already had that many, or there is no such thread.
pub fn set_background(
    db: &mut Connection,
    id: &ThreadId,
    agents: u32,
) -> anyhow::Result<Option<ThreadChange>> {
    let tx = db.transaction()?;
    let Some(thread) = get(&tx, id)? else {
        return Ok(None);
    };
    if thread.background_agents == agents {
        return Ok(None);
    }
    let before =
        sessions::get(&tx, &thread.session_id)?.context("a thread outlived its session")?;
    write_background(&tx, id, agents)?;
    let thread = get(&tx, id)?.context("a thread vanished while its background agents changed")?;
    finish(tx, thread, &before, false).map(Some)
}

/// Tells this connection of the background agents a chat kept across a core update. They never
/// stopped, so its session keeps its place. `None` when there is no such thread.
pub fn restore_background(
    db: &mut Connection,
    id: &ThreadId,
    agents: u32,
) -> anyhow::Result<Option<ThreadChange>> {
    let tx = db.transaction()?;
    write_background(&tx, id, agents)?;
    let Some(thread) = get(&tx, id)? else {
        return Ok(None);
    };
    let session = sessions::get(&tx, &thread.session_id)?;
    tx.commit()?;
    Ok(Some(ThreadChange { thread, session }))
}

fn write_background(db: &Connection, id: &ThreadId, agents: u32) -> anyhow::Result<()> {
    if agents == 0 {
        db.execute(
            "DELETE FROM temp.thread_background WHERE thread_id = ?1",
            [&id.0],
        )?;
    } else {
        db.execute(
            "INSERT INTO temp.thread_background (thread_id, agents) VALUES (?1, ?2)
             ON CONFLICT (thread_id) DO UPDATE SET agents = ?2",
            params![id.0, agents],
        )?;
    }
    Ok(())
}

/// `None` when the thread already was so, or there is no such thread.
pub fn set_unread(
    db: &mut Connection,
    id: &ThreadId,
    unread: bool,
) -> anyhow::Result<Option<ThreadChange>> {
    let tx = db.transaction()?;
    let Some(thread) = get(&tx, id)? else {
        return Ok(None);
    };
    if thread.unread == unread {
        return Ok(None);
    }
    let before =
        sessions::get(&tx, &thread.session_id)?.context("a thread outlived its session")?;
    tx.execute(
        "UPDATE threads SET unread = ?2, updated_ms = ?3 WHERE id = ?1",
        params![id.0, unread, now_ms()],
    )?;
    let thread = get(&tx, id)?.context("a thread vanished while its unread mark changed")?;
    finish(tx, thread, &before, false).map(Some)
}

/// Adds to what is read of the thread. `None` when that was read already, or there is no such thread.
pub fn add_read(
    db: &mut Connection,
    id: &ThreadId,
    more: ReadMark,
) -> anyhow::Result<Option<ThreadChange>> {
    let tx = db.transaction()?;
    let Some(mut thread) = get(&tx, id)? else {
        return Ok(None);
    };
    let before = thread.read.take().unwrap_or_default();
    let mut read = before.clone();
    if more.to_ms > read.to_ms {
        // Whoever read further says which of the later ones it still leaves out.
        read = more;
    } else {
        let new = more
            .after
            .into_iter()
            .filter(|id| !before.after.contains(id));
        read.after.extend(new);
    }
    if read == before {
        return Ok(None);
    }
    tx.execute(
        "UPDATE threads SET read_ms = ?2, read_after = ?3 WHERE id = ?1",
        params![id.0, read.to_ms, serde_json::to_string(&read.after)?],
    )?;
    tx.commit()?;
    thread.read = Some(read);
    Ok(Some(ThreadChange {
        thread,
        session: None,
    }))
}

/// The chats that go on from this conversation of their agent.
pub(crate) fn of_conversation(
    db: &Connection,
    agent_session_id: &str,
) -> anyhow::Result<Vec<Thread>> {
    let mut statement = db.prepare_cached(&format!("{SELECT} WHERE agent_session_id = ?1"))?;
    let threads = statement
        .query_map([agent_session_id], from_row)?
        .collect::<Result<_, _>>()?;
    Ok(threads)
}

pub fn set_agent_session(
    db: &Connection,
    id: &ThreadId,
    agent_session_id: Option<&str>,
) -> anyhow::Result<()> {
    db.execute(
        "UPDATE threads SET agent_session_id = ?2 WHERE id = ?1",
        params![id.0, agent_session_id],
    )?;
    Ok(())
}

/// Whether the turn the thread last gave up on can be carried on. Only a failed thread's
/// answer means anything.
pub fn resumable(db: &Connection, id: &ThreadId) -> anyhow::Result<bool> {
    let mut statement = db.prepare_cached("SELECT resumable FROM threads WHERE id = ?1")?;
    let resumable = statement.query_row([&id.0], |row| row.get(0)).optional()?;
    Ok(resumable.unwrap_or(false))
}

pub fn set_resumable(db: &Connection, id: &ThreadId, resumable: bool) -> anyhow::Result<()> {
    db.execute(
        "UPDATE threads SET resumable = ?2 WHERE id = ?1",
        params![id.0, resumable],
    )?;
    Ok(())
}

/// Names a thread still called `New chat`; `None` when it has another name.
pub fn name_if_default(
    db: &Connection,
    id: &ThreadId,
    title: &str,
) -> anyhow::Result<Option<Thread>> {
    retitle_if(db, id, DEFAULT_TITLE, title)
}

/// Renames a thread only while its title is still `expected`; `None` when it is not.
pub fn retitle_if(
    db: &Connection,
    id: &ThreadId,
    expected: &str,
    title: &str,
) -> anyhow::Result<Option<Thread>> {
    let changed = db.execute(
        "UPDATE threads SET title = ?2, updated_ms = ?3 WHERE id = ?1 AND title = ?4",
        params![id.0, title, now_ms(), expected],
    )?;
    if changed == 0 {
        return Ok(None);
    }
    get(db, id)
}

impl ThreadChange {
    /// Puts the thread, and its session when that moved too, in the outbox.
    pub fn announce(self, out: &mut Outbox) -> Thread {
        out.broadcast::<OnThreadChanged>(&self.thread);
        if let Some(session) = &self.session {
            out.broadcast::<OnSessionChanged>(session);
        }
        self.thread
    }
}

/// Commits, reporting the session too when it was `touched` or its derived status or unread
/// mark is not what it was in `before`; when those put it in another group, it goes first there.
fn finish(
    tx: Transaction,
    thread: Thread,
    before: &Session,
    touched: bool,
) -> anyhow::Result<ThreadChange> {
    let mut after = sessions::get(&tx, &before.id)?.context("a thread's session vanished")?;
    sessions::lift_if_regrouped(&tx, before, &mut after)?;
    tx.commit()?;
    let moved = after.status != before.status || after.unread != before.unread;
    let session = (touched || moved).then_some(after);
    Ok(ThreadChange { thread, session })
}

fn from_row(row: &Row) -> rusqlite::Result<Thread> {
    let agent: String = row.get(2)?;
    let status: String = row.get(4)?;
    let after: String = row.get(11)?;
    let after = serde_json::from_str(&after).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(11, rusqlite::types::Type::Text, Box::new(err))
    })?;
    Ok(Thread {
        id: ThreadId(row.get(0)?),
        session_id: SessionId(row.get(1)?),
        agent: from_sql_name(2, &agent)?,
        title: row.get(3)?,
        status: from_sql_name(4, &status)?,
        unread: row.get(5)?,
        agent_session_id: row.get(6)?,
        background_agents: row.get(9)?,
        read: Some(ReadMark {
            to_ms: row.get(10)?,
            after,
        }),
        created_ms: row.get(7)?,
        updated_ms: row.get(8)?,
    })
}

#[cfg(test)]
mod tests {
    use feresa_protocol::{DeviceId, SessionPlace};

    use super::*;
    use crate::store::testing;

    #[test]
    fn under_way_skips_sessions_not_here() {
        let mut db = testing::db();
        let session = testing::session(&db).id;
        let thread = create(&mut db, &session, AgentKind::Claude)
            .unwrap()
            .unwrap()
            .thread
            .id;
        set_status(&mut db, &thread, ThreadStatus::Running).unwrap();
        assert_eq!(under_way(&db).unwrap(), std::slice::from_ref(&thread));

        let (device_id, device) = (DeviceId("ab12".into()), "Laptop".to_owned());
        for place in [
            SessionPlace::Moving {
                device: device.clone(),
            },
            SessionPlace::Moved {
                device_id: device_id.clone(),
                device: device.clone(),
            },
            SessionPlace::Arriving { device_id, device },
        ] {
            let set = sessions::set_place(&db, &session, &place, 1).unwrap();
            assert_eq!(set.unwrap().place, place);
            assert!(!sessions::runs_here(&db, &session).unwrap());
            assert!(under_way(&db).unwrap().is_empty(), "{place:?}");
        }

        sessions::set_place(&db, &session, &SessionPlace::Here, 2).unwrap();
        assert!(sessions::runs_here(&db, &session).unwrap());
        assert_eq!(under_way(&db).unwrap(), [thread]);
    }
}
