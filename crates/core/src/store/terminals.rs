use feresa_protocol::{SessionId, Terminal, TerminalId, TerminalStatus};
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::{new_id, now_ms};

/// A new terminal row, titled `name` or, where the session has that already, the
/// next free number after it; `None` when there is
/// no such session. It reads as running, since a shell is started for it straight away.
pub fn create(
    db: &mut Connection,
    session_id: &SessionId,
    shell: &str,
    host: Option<&str>,
    name: &str,
) -> anyhow::Result<Option<Terminal>> {
    let tx = db.transaction()?;
    let exists = tx
        .query_row(
            "SELECT 1 FROM sessions WHERE id = ?1",
            [&session_id.0],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if !exists {
        return Ok(None);
    }
    let taken: Vec<String> = tx
        .prepare_cached("SELECT title FROM terminals WHERE session_id = ?1")?
        .query_map([&session_id.0], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let terminal = Terminal {
        id: TerminalId(new_id()),
        session_id: session_id.clone(),
        title: free_title(name, &taken),
        shell: shell.to_owned(),
        host: host.map(str::to_owned),
        status: TerminalStatus::Running,
        exit_code: None,
        created_ms: now_ms(),
    };
    insert(&tx, &terminal)?;
    tx.commit()?;
    Ok(Some(terminal))
}

/// Every stored terminal, as exited: no shell outlives the core that started it.
pub fn all(db: &Connection) -> anyhow::Result<Vec<Terminal>> {
    let mut statement = db.prepare_cached(
        "SELECT id, session_id, title, shell, created_ms, host FROM terminals ORDER BY created_ms, id",
    )?;
    let terminals = statement
        .query_map([], from_row)?
        .collect::<Result<_, _>>()?;
    Ok(terminals)
}

pub fn of_session(db: &Connection, session_id: &SessionId) -> anyhow::Result<Vec<Terminal>> {
    let mut terminals = all(db)?;
    terminals.retain(|terminal| terminal.session_id == *session_id);
    Ok(terminals)
}

/// The session a stored terminal belongs to.
pub fn session_of(db: &Connection, id: &TerminalId) -> anyhow::Result<Option<SessionId>> {
    let mut statement = db.prepare_cached("SELECT session_id FROM terminals WHERE id = ?1")?;
    Ok(statement
        .query_row([&id.0], |row| Ok(SessionId(row.get(0)?)))
        .optional()?)
}

/// Adds a terminal that has its id already.
pub fn insert(db: &Connection, terminal: &Terminal) -> anyhow::Result<()> {
    db.execute(
        "INSERT INTO terminals (id, session_id, title, shell, created_ms, host)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            terminal.id.0,
            terminal.session_id.0,
            terminal.title,
            terminal.shell,
            terminal.created_ms,
            terminal.host
        ],
    )?;
    Ok(())
}

pub fn delete(db: &Connection, id: &TerminalId) -> anyhow::Result<bool> {
    Ok(db.execute("DELETE FROM terminals WHERE id = ?1", [&id.0])? > 0)
}

fn free_title(first: &str, taken: &[String]) -> String {
    let mut title = first.to_owned();
    let mut n = 1;
    while taken.contains(&title) {
        n += 1;
        title = format!("{first} {n}");
    }
    title
}

fn from_row(row: &Row) -> rusqlite::Result<Terminal> {
    Ok(Terminal {
        id: TerminalId(row.get(0)?),
        session_id: SessionId(row.get(1)?),
        title: row.get(2)?,
        shell: row.get(3)?,
        status: TerminalStatus::Exited,
        exit_code: None,
        created_ms: row.get(4)?,
        host: row.get(5)?,
    })
}
