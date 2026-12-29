//! The folders a session's Claude was stopped from deleting, or asked the owner about.

use std::path::{Path, PathBuf};

use anyhow::Context;
use feresa_protocol::SessionId;
use rusqlite::{Connection, params};

use super::{folders, forget_folder};
use crate::worktrees::path_key;

pub fn of(db: &Connection, id: &SessionId) -> anyhow::Result<Vec<PathBuf>> {
    let sql = "SELECT path FROM session_refused WHERE session_id = ?1 ORDER BY path";
    folders(db, sql, [&id.0])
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
    forget_folder(db, "session_refused", path)
}
