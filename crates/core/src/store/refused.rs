//! The folders a session's Claude was stopped from deleting, or asked the owner about.

use std::path::{Path, PathBuf};

use anyhow::Context;
use feresa_protocol::SessionId;
use rusqlite::{Connection, params};

use crate::worktrees::path_key;

pub fn of(db: &Connection, id: &SessionId) -> anyhow::Result<Vec<PathBuf>> {
    let mut statement =
        db.prepare_cached("SELECT path FROM session_refused WHERE session_id = ?1 ORDER BY path")?;
    let paths = statement
        .query_map([&id.0], |row| row.get::<_, String>(0))?
        .map(|path| path.map(PathBuf::from))
        .collect::<Result<_, _>>()?;
    Ok(paths)
}

pub fn has(db: &Connection, id: &SessionId, path: &Path) -> anyhow::Result<bool> {
    let key = path_key(path);
    Ok(of(db, id)?.iter().any(|one| path_key(one) == key))
}

pub fn add(db: &Connection, id: &SessionId, path: &Path) -> anyhow::Result<()> {
    if has(db, id, path)? {
        return Ok(());
    }
    let path = path.to_str().context("the folder is not valid text")?;
    db.execute(
        "INSERT INTO session_refused (session_id, path) VALUES (?1, ?2)",
        params![id.0, path],
    )?;
    Ok(())
}

/// Takes the folder from every session, so that one made there later is not taken for it.
pub fn forget(db: &Connection, path: &Path) -> anyhow::Result<()> {
    let key = path_key(path);
    let mut statement = db.prepare_cached("SELECT DISTINCT path FROM session_refused")?;
    let paths: Vec<String> = statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for path in paths.iter().filter(|path| path_key(Path::new(path)) == key) {
        db.execute("DELETE FROM session_refused WHERE path = ?1", [path])?;
    }
    Ok(())
}
