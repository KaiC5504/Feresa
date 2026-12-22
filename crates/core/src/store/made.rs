use std::path::{Path, PathBuf};

use anyhow::Context;
use feresa_protocol::SessionId;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use super::{from_sql_name, now_ms, projects, sessions, sql_name};
use crate::worktrees::path_key;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Temp,
    Worktree,
}

/// A folder a session made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub path: PathBuf,
    pub kind: Kind,
}

pub fn of(db: &Connection, id: &SessionId) -> anyhow::Result<Vec<Row>> {
    let mut statement = db.prepare_cached(
        "SELECT path, kind FROM session_made WHERE session_id = ?1 ORDER BY kind, path",
    )?;
    let rows = statement
        .query_map([&id.0], |row| {
            Ok(Row {
                path: PathBuf::from(row.get::<_, String>(0)?),
                kind: from_sql_name(1, &row.get::<_, String>(1)?)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

/// What the other sessions made.
pub fn of_others(db: &Connection, id: &SessionId) -> anyhow::Result<Vec<PathBuf>> {
    let mut statement =
        db.prepare_cached("SELECT DISTINCT path FROM session_made WHERE session_id != ?1")?;
    let paths = statement
        .query_map([&id.0], |row| row.get::<_, String>(0))?
        .map(|path| path.map(PathBuf::from))
        .collect::<Result<_, _>>()?;
    Ok(paths)
}

pub fn is_recorded(db: &Connection, path: &str) -> anyhow::Result<bool> {
    let found = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM session_made WHERE path = ?1)",
        [path],
        |row| row.get(0),
    )?;
    Ok(found)
}

pub fn remove(db: &Connection, id: &SessionId, path: &Path) -> anyhow::Result<()> {
    let path = path.to_str().context("the folder is not valid text")?;
    db.execute(
        "DELETE FROM session_made WHERE session_id = ?1 AND path = ?2",
        params![id.0, path],
    )?;
    Ok(())
}

/// Records a worktree git has only just made for a command of the session, unless it is a
/// session's or a project's folder. Whoever had one at this path before has it no more.
pub fn add_worktree(db: &Connection, id: &SessionId, path: &Path) -> anyhow::Result<bool> {
    let key = path_key(path);
    let taken = |folder: &str| path_key(Path::new(folder)) == key;
    if sessions::list(db, None)?.iter().any(|s| taken(&s.workdir))
        || projects::list(db)?.iter().any(|p| taken(&p.path))
    {
        return Ok(false);
    }
    forget(db, path)?;
    add(db, id, path, Kind::Worktree)?;
    Ok(true)
}

/// `false` when the session has it already.
pub fn add(db: &Connection, id: &SessionId, path: &Path, kind: Kind) -> anyhow::Result<bool> {
    let path = path.to_str().context("the folder is not valid text")?;
    let added = db.execute(
        "INSERT OR IGNORE INTO session_made (session_id, kind, path, made_ms) VALUES (?1, ?2, ?3, ?4)",
        params![id.0, sql_name(&kind)?, path, now_ms()],
    )?;
    Ok(added > 0)
}

/// Takes the folder from every session that recorded it.
pub fn forget(db: &Connection, path: &Path) -> anyhow::Result<()> {
    let key = path_key(path);
    let mut statement = db.prepare_cached("SELECT DISTINCT path FROM session_made")?;
    let paths: Vec<String> = statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for path in paths.iter().filter(|path| path_key(Path::new(path)) == key) {
        db.execute("DELETE FROM session_made WHERE path = ?1", [path])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use crate::store::projects::NewProject;
    use crate::store::sessions::Place;

    #[tokio::test]
    async fn a_worktree_recorded_just_before_its_session_was_made_is_that_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("t.db"), None).unwrap();
        let folder = dir.path().join("issue-7");
        std::fs::create_dir(&folder).unwrap();
        store
            .call(move |db| {
                let project = |path: &str| {
                    let new = NewProject {
                        name: "app".into(),
                        path: path.into(),
                        path_key: path.to_lowercase(),
                        is_git: true,
                        github: None,
                    };
                    projects::insert(db, new).unwrap().unwrap()
                };
                project("C:\\other");
                let project = project("C:\\app");
                let session = |place| sessions::create(db, &project.id, None, place);
                let first = session(Place::Folder { branch: None })?.unwrap();
                assert!(add_worktree(db, &first.id, &folder)?);
                assert_eq!(of(db, &first.id)?.len(), 1);
                session(Place::Worktree {
                    workdir: folder.to_str().unwrap().into(),
                    branch: "issue-7".into(),
                    base: "main".into(),
                    made_branch: true,
                })?;
                assert_eq!(of(db, &first.id)?, []);
                assert!(!add_worktree(db, &first.id, &folder)?);
                assert!(!add_worktree(db, &first.id, Path::new("C:\\OTHER\\"))?);
                Ok(())
            })
            .await
            .unwrap();
    }
}
