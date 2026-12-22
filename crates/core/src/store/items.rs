use anyhow::Context;
use feresa_agents::claude::Position;
use feresa_protocol::{Item, SessionId, ThreadId, ThreadMeta};
use rusqlite::{Connection, OptionalExtension, params};

/// What is kept of a thread between runs.
pub struct Stored {
    pub seq: u64,
    pub meta: ThreadMeta,
    pub items: Vec<Item>,
    /// The key of the agent's child and how far into its records the saved chat reaches.
    pub agent: Option<(String, Position)>,
}

/// One item as stored: its id, its index in the thread, and its JSON.
pub struct Row {
    pub item_id: String,
    pub pos: u32,
    pub json: String,
}

/// A thread that has never been saved has seq 0 and no items.
pub fn load(db: &Connection, thread_id: &ThreadId) -> anyhow::Result<Stored> {
    type StateRow = (i64, String, Option<String>, i64, i64, i64);
    let state: Option<StateRow> = db
        .prepare_cached(
            "SELECT seq, meta_json, agent_key, tape_seq, tape_out, tape_writes
             FROM thread_state WHERE thread_id = ?1",
        )?
        .query_row([&thread_id.0], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })
        .optional()?;
    let (seq, meta, agent) = match state {
        Some((seq, meta, key, tape_seq, tape_out, tape_writes)) => {
            let agent = match key {
                Some(key) => Some((
                    key,
                    Position {
                        seq: u64::try_from(tape_seq).context("a stored tape seq is negative")?,
                        out_bytes: u64::try_from(tape_out)
                            .context("a stored tape offset is negative")?,
                        writes: u64::try_from(tape_writes)
                            .context("a stored write count is negative")?,
                    },
                )),
                None => None,
            };
            (
                u64::try_from(seq).context("a stored seq is negative")?,
                serde_json::from_str(&meta).context("reading a thread's meta")?,
                agent,
            )
        }
        None => (0, ThreadMeta::default(), None),
    };
    let mut statement =
        db.prepare_cached("SELECT json FROM items WHERE thread_id = ?1 ORDER BY pos")?;
    let items = statement
        .query_map([&thread_id.0], |row| row.get::<_, String>(0))?
        .map(|json| {
            let json = json?;
            serde_json::from_str(&json).context("reading a stored item")
        })
        .collect::<anyhow::Result<_>>()?;
    Ok(Stored {
        seq,
        meta,
        items,
        agent,
    })
}

/// 0 for a thread that is not here, too.
pub fn seq(db: &Connection, thread_id: &ThreadId) -> anyhow::Result<u64> {
    let seq: Option<i64> = db
        .prepare_cached("SELECT seq FROM thread_state WHERE thread_id = ?1")?
        .query_row([&thread_id.0], |row| row.get(0))
        .optional()?;
    u64::try_from(seq.unwrap_or(0)).context("a stored seq is negative")
}

/// The session's threads with messages that wait for it to run here.
pub fn holding(db: &Connection, session_id: &SessionId) -> anyhow::Result<Vec<ThreadId>> {
    let mut statement = db.prepare_cached(
        r#"SELECT DISTINCT t.id FROM threads t JOIN items i ON i.thread_id = t.id
         WHERE t.session_id = ?1 AND i.json LIKE '%"held_back":true%'"#,
    )?;
    let ids = statement
        .query_map([&session_id.0], |row| Ok(ThreadId(row.get(0)?)))?
        .collect::<Result<_, _>>()?;
    Ok(ids)
}

/// The chat's last `count` stored items, in order.
pub fn last(db: &Connection, thread_id: &ThreadId, count: u32) -> anyhow::Result<Vec<Item>> {
    let mut statement = db
        .prepare_cached("SELECT json FROM items WHERE thread_id = ?1 ORDER BY pos DESC LIMIT ?2")?;
    let mut items = statement
        .query_map(params![thread_id.0, count], |row| row.get::<_, String>(0))?
        .map(|json| serde_json::from_str(&json?).context("reading a stored item"))
        .collect::<anyhow::Result<Vec<Item>>>()?;
    items.reverse();
    Ok(items)
}

/// Writes the changed items, the seq they are current at and where the agent stands in its
/// child's records, all at once.
pub fn save(
    db: &mut Connection,
    thread_id: &ThreadId,
    seq: u64,
    meta_json: &str,
    rows: &[Row],
    agent: Option<(&str, Position)>,
) -> anyhow::Result<()> {
    let tx = db.transaction()?;
    save_in(&tx, thread_id, seq, meta_json, rows, agent)?;
    tx.commit()?;
    Ok(())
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
    let (key, position) = agent.unzip();
    let position = position.unwrap_or_default();
    let mut upsert = db.prepare_cached(
        "INSERT INTO items (thread_id, item_id, pos, json) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (thread_id, item_id) DO UPDATE SET pos = excluded.pos, json = excluded.json",
    )?;
    for row in rows {
        upsert.execute(params![thread_id.0, row.item_id, row.pos, row.json])?;
    }
    db.execute(
        "INSERT INTO thread_state
            (thread_id, seq, meta_json, agent_key, tape_seq, tape_out, tape_writes)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (thread_id) DO UPDATE SET seq = excluded.seq,
            meta_json = excluded.meta_json, agent_key = excluded.agent_key,
            tape_seq = excluded.tape_seq, tape_out = excluded.tape_out,
            tape_writes = excluded.tape_writes",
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
