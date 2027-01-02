use anyhow::Context;
use feresa_protocol::{
    AgentKind, Item, ItemBody, OnSessionChanged, OnThreadChanged, ProjectId, ReadMark, Session,
    SessionId, Thread, ThreadId, ThreadStatus, Waiting,
};
use rusqlite::{Connection, Row, Transaction, params};

use super::{exec, from_sql_json, from_sql_name, new_id, now_ms, row, rows, sessions, sql_name};
use crate::events::Outbox;

pub const DEFAULT_TITLE: &str = "New chat";

const SELECT: &str =
    "SELECT id, session_id, agent, title, status, unread, agent_session_id, created_ms, updated_ms,
    coalesce((SELECT waits FROM temp.thread_background b WHERE b.thread_id = threads.id), 0),
    read_ms, read_after,
    coalesce((SELECT commands FROM temp.thread_background b WHERE b.thread_id = threads.id), 0),
    (SELECT shown FROM temp.thread_background b WHERE b.thread_id = threads.id)
    FROM threads";

/// What runs in the background lives in the agent's process, which never outlives the core, so
/// how much a thread waits for lives only as long as the connection.
pub(super) const OWN_TABLE: &str =
    "CREATE TEMP TABLE thread_background (thread_id TEXT PRIMARY KEY, waits INTEGER NOT NULL,
        commands INTEGER NOT NULL, shown TEXT)";

/// What a chat waits for in the background: how much, how much of it is no agent, and in words.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Waits {
    pub all: u32,
    pub commands: u32,
    pub shown: Option<Waiting>,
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

/// Whether a stored thread with these items was in a turn. A background agent can wait for the owner
/// with none, which leaves no message being worked on.
pub fn in_a_turn(status: ThreadStatus, items: &[Item]) -> bool {
    let worked_on = |item: &Item| match &item.body {
        ItemBody::UserMessage { worked, .. } => worked.is_some_and(|it| it.since_ms.is_some()),
        _ => false,
    };
    match status {
        ThreadStatus::NeedsApproval | ThreadStatus::NeedsAnswer => items.iter().any(worked_on),
        _ => UNDER_WAY.contains(&status),
    }
}

/// A changed thread, and its session when the change moved what the session derives from it.
pub struct ThreadChange {
    pub thread: Thread,
    pub session: Option<Session>,
}

/// Oldest first.
pub fn list(db: &Connection, session_id: &SessionId) -> anyhow::Result<Vec<Thread>> {
    let sql = format!("{SELECT} WHERE session_id = ?1 ORDER BY created_ms, id");
    rows(db, &sql, [&session_id.0], from_row)
}

/// Every session's.
pub fn all(db: &Connection) -> anyhow::Result<Vec<Thread>> {
    rows(db, SELECT, [], from_row)
}

pub fn in_project(db: &Connection, project_id: &ProjectId) -> anyhow::Result<Vec<ThreadId>> {
    rows(
        db,
        "SELECT threads.id FROM threads JOIN sessions ON threads.session_id = sessions.id
         WHERE sessions.project_id = ?1",
        [&project_id.0],
        id_from_row,
    )
}

/// The project's chat last used, of the sessions on this device.
pub fn newest_in(db: &Connection, project_id: &ProjectId) -> anyhow::Result<Option<ThreadId>> {
    let found = rows(
        db,
        "SELECT threads.id FROM threads JOIN sessions ON threads.session_id = sessions.id
         WHERE sessions.project_id = ?1 AND sessions.place_json IS NULL
         ORDER BY threads.updated_ms DESC LIMIT 1",
        [&project_id.0],
        id_from_row,
    )?;
    Ok(found.into_iter().next())
}

/// Threads whose status is one of [`UNDER_WAY`], or that were saved with work running in the
/// background, in sessions that run on this device, longest untouched first.
pub fn under_way(db: &Connection) -> anyhow::Result<Vec<ThreadId>> {
    let names = UNDER_WAY
        .iter()
        .map(sql_name)
        .collect::<anyhow::Result<Vec<_>>>()?;
    rows(
        db,
        "SELECT t.id FROM threads t JOIN sessions s ON s.id = t.session_id
         LEFT JOIN thread_state k ON k.thread_id = t.id
         WHERE (t.status IN (?1, ?2, ?3, ?4, ?5) OR k.in_background) AND s.place_json IS NULL
         ORDER BY t.updated_ms, t.id",
        rusqlite::params_from_iter(names),
        id_from_row,
    )
}

pub fn get(db: &Connection, id: &ThreadId) -> anyhow::Result<Option<Thread>> {
    row(db, &format!("{SELECT} WHERE id = ?1"), [&id.0], from_row)
}

/// The session's first chat, which shares its name.
fn first(db: &Connection, session_id: &SessionId) -> anyhow::Result<Option<ThreadId>> {
    let sql = "SELECT id FROM threads WHERE session_id = ?1 ORDER BY created_ms, id LIMIT 1";
    row(db, sql, [&session_id.0], id_from_row)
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
        background_commands: 0,
        waiting: None,
        read: Some(ReadMark {
            to_ms: now,
            after: Vec::new(),
        }),
        created_ms: now,
        updated_ms: now,
    };
    insert(&tx, &thread, false)?;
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
    change(
        db,
        id,
        |_| true,
        |tx, thread| {
            set_title(tx, id, title)?;
            let shared = first(tx, &thread.session_id)?.as_ref() == Some(id);
            if shared {
                sessions::update(tx, &thread.session_id, Some(title), None, None)?;
            }
            Ok(shared)
        },
    )
}

/// Changes a thread that `differs` from what it is to be; `write` tells whether that touched its
/// session as well. `None` when it does not differ, or there is no such thread.
fn change(
    db: &mut Connection,
    id: &ThreadId,
    differs: impl FnOnce(&Thread) -> bool,
    write: impl FnOnce(&Connection, &Thread) -> anyhow::Result<bool>,
) -> anyhow::Result<Option<ThreadChange>> {
    let tx = db.transaction()?;
    let Some(thread) = get(&tx, id)?.filter(differs) else {
        return Ok(None);
    };
    let before =
        sessions::get(&tx, &thread.session_id)?.context("a thread outlived its session")?;
    let touched = write(&tx, &thread)?;
    let thread = get(&tx, id)?.context("a thread vanished while it changed")?;
    finish(tx, thread, &before, touched).map(Some)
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
    let sql = "UPDATE threads SET title = ?2, updated_ms = ?3 WHERE id = ?1";
    exec(db, sql, params![id.0, title, now_ms()])
}

/// `None` when there is no such thread.
pub fn set_status(
    db: &mut Connection,
    id: &ThreadId,
    status: ThreadStatus,
) -> anyhow::Result<Option<ThreadChange>> {
    change(
        db,
        id,
        |_| true,
        |tx, thread| {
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
            Ok(turn_moved)
        },
    )
}

/// `None` when there is no such thread.
pub fn set_background(
    db: &mut Connection,
    id: &ThreadId,
    waits: &Waits,
) -> anyhow::Result<Option<ThreadChange>> {
    let any = |_: &Thread| true;
    change(db, id, any, |tx, _| {
        write_background(tx, id, waits)?;
        Ok(false)
    })
}

/// Tells this connection of what a chat went on waiting for across a core update. It never
/// stopped, so its session keeps its place. `None` when there is no such thread.
pub fn restore_background(
    db: &mut Connection,
    id: &ThreadId,
    waits: &Waits,
) -> anyhow::Result<Option<ThreadChange>> {
    let tx = db.transaction()?;
    write_background(&tx, id, waits)?;
    let Some(thread) = get(&tx, id)? else {
        return Ok(None);
    };
    let session = sessions::get(&tx, &thread.session_id)?;
    tx.commit()?;
    Ok(Some(ThreadChange { thread, session }))
}

fn write_background(db: &Connection, id: &ThreadId, waits: &Waits) -> anyhow::Result<()> {
    if waits.all == 0 {
        let sql = "DELETE FROM temp.thread_background WHERE thread_id = ?1";
        return exec(db, sql, [&id.0]);
    }
    let shown = waits
        .shown
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    let sql = "INSERT OR REPLACE INTO temp.thread_background (thread_id, waits, commands, shown)
             VALUES (?1, ?2, ?3, ?4)";
    exec(db, sql, params![id.0, waits.all, waits.commands, shown])
}

/// `None` when the thread already was so, or there is no such thread.
pub fn set_unread(
    db: &mut Connection,
    id: &ThreadId,
    unread: bool,
) -> anyhow::Result<Option<ThreadChange>> {
    let differs = |thread: &Thread| thread.unread != unread;
    change(db, id, differs, |tx, _| {
        tx.execute(
            "UPDATE threads SET unread = ?2, updated_ms = ?3 WHERE id = ?1",
            params![id.0, unread, now_ms()],
        )?;
        Ok(false)
    })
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
    let sql = format!("{SELECT} WHERE agent_session_id = ?1");
    rows(db, &sql, [agent_session_id], from_row)
}

pub fn set_agent_session(
    db: &Connection,
    id: &ThreadId,
    agent_session_id: Option<&str>,
) -> anyhow::Result<()> {
    let sql = "UPDATE threads SET agent_session_id = ?2 WHERE id = ?1";
    exec(db, sql, params![id.0, agent_session_id])
}

/// Whether the turn the thread last gave up on can be carried on. Only a failed thread's
/// answer means anything.
pub fn resumable(db: &Connection, id: &ThreadId) -> anyhow::Result<bool> {
    let sql = "SELECT resumable FROM threads WHERE id = ?1";
    Ok(row(db, sql, [&id.0], |row| row.get(0))?.unwrap_or(false))
}

pub fn set_resumable(db: &Connection, id: &ThreadId, resumable: bool) -> anyhow::Result<()> {
    let sql = "UPDATE threads SET resumable = ?2 WHERE id = ?1";
    exec(db, sql, params![id.0, resumable])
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
    let sql = "UPDATE threads SET title = ?2, updated_ms = ?3 WHERE id = ?1 AND title = ?4";
    if db.execute(sql, params![id.0, title, now_ms(), expected])? == 0 {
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

/// Commits, reporting the session too when it was `touched` or its derived status, its unread
/// mark or what it waits for is not what it was in `before`; when those put it in another group,
/// it goes first there.
fn finish(
    tx: Transaction,
    thread: Thread,
    before: &Session,
    touched: bool,
) -> anyhow::Result<ThreadChange> {
    let mut after = sessions::get(&tx, &before.id)?.context("a thread's session vanished")?;
    sessions::lift_if_regrouped(&tx, before, &mut after, now_ms())?;
    tx.commit()?;
    let moved = (after.status, after.unread, &after.waiting)
        != (before.status, before.unread, &before.waiting);
    let session = (touched || moved).then_some(after);
    Ok(ThreadChange { thread, session })
}

fn id_from_row(row: &Row) -> rusqlite::Result<ThreadId> {
    row.get(0).map(ThreadId)
}

fn from_row(row: &Row) -> rusqlite::Result<Thread> {
    let agent: String = row.get(2)?;
    let status: String = row.get(4)?;
    let after: String = row.get(11)?;
    let status: ThreadStatus = from_sql_name(4, &status)?;
    let waiting: Option<String> = row.get(13)?;
    let waiting = waiting.filter(|_| !UNDER_WAY.contains(&status));
    Ok(Thread {
        id: ThreadId(row.get(0)?),
        session_id: SessionId(row.get(1)?),
        agent: from_sql_name(2, &agent)?,
        title: row.get(3)?,
        status,
        unread: row.get(5)?,
        agent_session_id: row.get(6)?,
        background_agents: row.get(9)?,
        background_commands: row.get(12)?,
        waiting: waiting.map(|json| from_sql_json(13, &json)).transpose()?,
        read: Some(ReadMark {
            to_ms: row.get(10)?,
            after: from_sql_json(11, &after)?,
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
