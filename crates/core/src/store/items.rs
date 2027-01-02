use std::panic::resume_unwind;
use std::thread;

use anyhow::Context;
use feresa_agents::claude::Position;
use feresa_protocol::{Item, ItemBody, ItemId, SessionId, ThreadId, ThreadMeta};
use rusqlite::{Connection, Params, params};

use super::{row, rows};

/// What is kept of a thread between runs.
pub struct Stored {
    pub seq: u64,
    pub meta: ThreadMeta,
    pub items: Vec<Item>,
    /// The key of the agent's child and how far into its records the saved chat reaches.
    pub agent: Option<(String, Position)>,
    /// Work ran in the background when it was saved, or a wake-up was set.
    pub in_background: bool,
}

/// One item as stored: its id, its index in the thread, and its JSON.
pub struct Row {
    pub item_id: String,
    pub pos: u32,
    pub json: String,
}

/// A thread that has never been saved has seq 0 and no items.
pub fn load(db: &Connection, thread_id: &ThreadId) -> anyhow::Result<Stored> {
    type StateRow = (i64, String, Option<String>, [i64; 3], bool);
    let sql = "SELECT seq, meta_json, agent_key, tape_seq, tape_out, tape_writes, in_background
         FROM thread_state WHERE thread_id = ?1";
    let state: Option<StateRow> = row(db, sql, [&thread_id.0], |row| {
        let tape = [row.get(3)?, row.get(4)?, row.get(5)?];
        Ok((row.get(0)?, row.get(1)?, row.get(2)?, tape, row.get(6)?))
    })?;
    let mut stored = Stored {
        seq: 0,
        meta: ThreadMeta::default(),
        items: Vec::new(),
        agent: None,
        in_background: false,
    };
    if let Some((seq, meta, key, [tape_seq, tape_out, tape_writes], in_background)) = state {
        stored.in_background = in_background;
        if let Some(key) = key {
            let position = Position {
                seq: u64::try_from(tape_seq).context("a stored tape seq is negative")?,
                out_bytes: u64::try_from(tape_out).context("a stored tape offset is negative")?,
                writes: u64::try_from(tape_writes).context("a stored write count is negative")?,
            };
            stored.agent = Some((key, position));
        }
        stored.seq = u64::try_from(seq).context("a stored seq is negative")?;
        stored.meta = serde_json::from_str(&meta).context("reading a thread's meta")?;
    }
    let sql = "SELECT json FROM items WHERE thread_id = ?1 ORDER BY pos";
    stored.items = parse(&rows(db, sql, [&thread_id.0], |row| row.get(0))?)?;
    Ok(stored)
}

/// Fewer rows than this are read sooner than another thread has started.
const ROWS_A_THREAD: usize = 250;
const MOST_THREADS: usize = 8;

/// Reads the rows of a chat, a long one on several threads: someone waits for it to open.
fn parse(rows: &[String]) -> anyhow::Result<Vec<Item>> {
    let read = |rows: &[String]| -> anyhow::Result<Vec<Item>> {
        rows.iter()
            .map(|json| serde_json::from_str(json).context("reading a stored item"))
            .collect()
    };
    let cores = thread::available_parallelism().map_or(1, usize::from);
    let threads = (rows.len() / ROWS_A_THREAD).clamp(1, cores.min(MOST_THREADS));
    if threads == 1 {
        return read(rows);
    }
    thread::scope(|scope| {
        let mut parts = rows.chunks(rows.len().div_ceil(threads));
        let first = parts.next().unwrap_or_default();
        let others: Vec<_> = parts.map(|part| scope.spawn(move || read(part))).collect();
        let mut items = read(first)?;
        items.reserve_exact(rows.len() - items.len());
        for other in others {
            let part = other.join().unwrap_or_else(|panic| resume_unwind(panic));
            items.extend(part?);
        }
        Ok(items)
    })
}

/// 0 for a thread that is not here, too.
pub fn seq(db: &Connection, thread_id: &ThreadId) -> anyhow::Result<u64> {
    let sql = "SELECT seq FROM thread_state WHERE thread_id = ?1";
    let seq: Option<i64> = row(db, sql, [&thread_id.0], |row| row.get(0))?;
    u64::try_from(seq.unwrap_or(0)).context("a stored seq is negative")
}

/// The session's threads with messages that wait for it to run here.
pub fn holding(db: &Connection, session_id: &SessionId) -> anyhow::Result<Vec<ThreadId>> {
    let sql = r#"SELECT DISTINCT t.id FROM threads t JOIN items i ON i.thread_id = t.id
         WHERE t.session_id = ?1 AND i.json LIKE '%"held_back":true%'"#;
    rows(db, sql, [&session_id.0], |row| row.get(0).map(ThreadId))
}

/// Whether one of the chat's messages waits for its agent.
pub fn has_queued(db: &Connection, thread_id: &ThreadId) -> anyhow::Result<bool> {
    let is_queued = |item: &Item| matches!(item.body, ItemBody::UserMessage { queued: true, .. });
    Ok(with(db, thread_id, r#""queued":true"#)?
        .iter()
        .any(is_queued))
}

pub fn has(db: &Connection, thread_id: &ThreadId, item_id: &ItemId) -> anyhow::Result<bool> {
    let mut statement =
        db.prepare_cached("SELECT 1 FROM items WHERE thread_id = ?1 AND item_id = ?2")?;
    Ok(statement.exists([&thread_id.0, &item_id.0])?)
}

/// The JSON with this in it of every chat's items, and of what a rewind can still bring back.
/// Looks through them all.
pub fn all_with(db: &Connection, text: &str) -> anyhow::Result<Vec<String>> {
    let sql = "SELECT json FROM items WHERE instr(json, ?1)
         UNION ALL SELECT json FROM rewinds WHERE instr(json, ?1)";
    rows(db, sql, [text], |row| row.get(0))
}

/// The chat's items that have this in their JSON.
pub fn with(db: &Connection, thread_id: &ThreadId, text: &str) -> anyhow::Result<Vec<Item>> {
    let sql = "SELECT json FROM items WHERE thread_id = ?1 AND instr(json, ?2)";
    parse(&rows(db, sql, [&*thread_id.0, text], |row| row.get(0))?)
}

pub fn get(
    db: &Connection,
    thread_id: &ThreadId,
    item_id: &ItemId,
) -> anyhow::Result<Option<Item>> {
    let sql = "SELECT json FROM items WHERE thread_id = ?1 AND item_id = ?2";
    one(db, sql, [&thread_id.0, &item_id.0], "reading a stored item")
}

/// The items with these ids in any of the session's chats, in the order of the ids.
pub fn of_session(
    db: &Connection,
    session_id: &SessionId,
    ids: &[String],
) -> anyhow::Result<Vec<Item>> {
    let sql = "SELECT items.json FROM items JOIN threads ON threads.id = items.thread_id
               WHERE threads.session_id = ?1 AND items.item_id = ?2";
    let mut found = Vec::new();
    for id in ids {
        found.extend(one(db, sql, [&session_id.0, id], "reading a stored item")?);
    }
    Ok(found)
}

fn one(
    db: &Connection,
    sql: &str,
    params: impl Params,
    doing: &'static str,
) -> anyhow::Result<Option<Item>> {
    row(db, sql, params, |row| row.get::<_, String>(0))?
        .map(|json| serde_json::from_str(&json).context(doing))
        .transpose()
}

/// The chat's last `count` stored items, in order.
pub fn last(db: &Connection, thread_id: &ThreadId, count: u32) -> anyhow::Result<Vec<Item>> {
    let sql = "SELECT json FROM items WHERE thread_id = ?1 ORDER BY pos DESC LIMIT ?2";
    let mut rows = rows(db, sql, params![thread_id.0, count], |row| row.get(0))?;
    rows.reverse();
    parse(&rows)
}

/// The main agent's latest list of steps.
pub fn last_plan(db: &Connection, thread_id: &ThreadId) -> anyhow::Result<Option<Item>> {
    let sql = "SELECT json FROM items WHERE thread_id = ?1
         AND json_extract(json, '$.body.type') = 'todo'
         AND json_extract(json, '$.parent_id') IS NULL
         ORDER BY pos DESC LIMIT 1";
    one(db, sql, [&thread_id.0], "reading a stored plan")
}

/// Writes the changed items, deletes the `gone` ones, and writes the seq they are current at and
/// where the agent stands in its child's records, all at once. A stored chat with a higher seq went
/// on without this one, on another device: it stays as it is and gains only the items it lacks.
pub fn save(
    db: &mut Connection,
    thread_id: &ThreadId,
    seq: u64,
    meta_json: &str,
    rows: &[Row],
    gone: &[ItemId],
    agent: Option<(&str, Position)>,
) -> anyhow::Result<()> {
    let tx = db.transaction()?;
    if self::seq(&tx, thread_id)? <= seq {
        let mut delete =
            tx.prepare_cached("DELETE FROM items WHERE thread_id = ?1 AND item_id = ?2")?;
        for id in gone {
            delete.execute(params![thread_id.0, id.0])?;
        }
    }
    save_in(&tx, thread_id, seq, meta_json, rows, agent)?;
    Ok(tx.commit()?)
}

/// `save` as part of a caller's transaction.
pub fn save_in(
    db: &Connection,
    thread_id: &ThreadId,
    seq: u64,
    meta_json: &str,
    rows: &[Row],
    agent: Option<(&str, Position)>,
) -> anyhow::Result<()> {
    let went_on = self::seq(db, thread_id)? > seq;
    let known = if went_on {
        "NOTHING"
    } else {
        "UPDATE SET pos = excluded.pos, json = excluded.json"
    };
    let mut add = db.prepare_cached(&format!(
        "INSERT INTO items (thread_id, item_id, pos, json) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (thread_id, item_id) DO {known}"
    ))?;
    for row in rows {
        add.execute(params![thread_id.0, row.item_id, row.pos, row.json])?;
    }
    if went_on {
        return Ok(());
    }
    let (key, position) = agent.unzip();
    let position = position.unwrap_or_default();
    db.execute(
        "INSERT INTO thread_state
            (thread_id, seq, meta_json, agent_key, tape_seq, tape_out, tape_writes,
             in_background)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7,
             EXISTS (SELECT 1 FROM json_each(?3, '$.background_tasks')
                     WHERE json_extract(value, '$.ended') IS NULL)
             OR coalesce(json_array_length(?3, '$.wake_ups'), 0) > 0)
         ON CONFLICT (thread_id) DO UPDATE SET seq = excluded.seq,
            meta_json = excluded.meta_json, agent_key = excluded.agent_key,
            tape_seq = excluded.tape_seq, tape_out = excluded.tape_out,
            tape_writes = excluded.tape_writes, in_background = excluded.in_background",
        params![
            thread_id.0,
            i64::try_from(seq)?,
            meta_json,
            key,
            i64::try_from(position.seq)?,
            i64::try_from(position.out_bytes)?,
            i64::try_from(position.writes)?,
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use feresa_protocol::{AgentKind, ItemBody, ItemId};

    use super::*;
    use crate::store::{testing, threads};

    fn row(id: &str, pos: u32, text: &str) -> Row {
        let item = Item {
            id: ItemId(id.into()),
            turn_id: None,
            parent_id: None,
            at_ms: 1,
            body: ItemBody::AssistantText {
                text: text.into(),
                streaming: false,
            },
        };
        Row {
            item_id: id.into(),
            pos,
            json: serde_json::to_string(&item).unwrap(),
        }
    }

    #[test]
    fn a_long_chat_is_read_in_its_order_and_not_at_all_with_a_spoilt_row() {
        let mut rows: Vec<String> = (0..2_777)
            .map(|n| row(&n.to_string(), n, "words").json)
            .collect();
        let ids: Vec<String> = parse(&rows)
            .unwrap()
            .into_iter()
            .map(|it| it.id.0)
            .collect();
        assert_eq!(ids, (0..2_777).map(|n| n.to_string()).collect::<Vec<_>>());
        rows[2_000] = "{".into();
        assert!(parse(&rows).is_err());
    }

    #[test]
    fn an_older_copy_of_a_chat_never_writes_over_a_newer_one() {
        let mut db = testing::db();
        let session = testing::session(&db).id;
        let chat = threads::create(&mut db, &session, AgentKind::Claude)
            .unwrap()
            .unwrap()
            .thread
            .id;
        let meta = |mode: &str| {
            let meta = ThreadMeta {
                mode: Some(mode.into()),
                ..ThreadMeta::default()
            };
            serde_json::to_string(&meta).unwrap()
        };
        let newer = [row("a", 0, "new"), row("b", 1, "new")];
        save(&mut db, &chat, 9, &meta("plan"), &newer, &[], None).unwrap();

        let older = [row("a", 0, "old"), row("c", 1, "said here")];
        let agent = Some(("agent-key", Position::default()));
        save(&mut db, &chat, 5, &meta("default"), &older, &[], agent).unwrap();

        let now = load(&db, &chat).unwrap();
        assert_eq!(now.seq, 9);
        assert_eq!(now.meta.mode.as_deref(), Some("plan"));
        assert_eq!(now.agent, None);
        let items = serde_json::to_string(&now.items).unwrap();
        assert_eq!(now.items.len(), 3, "what only the older one had is kept");
        assert!(
            items.contains("said here") && !items.contains("old"),
            "{items}"
        );
    }
}
