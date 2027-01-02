use std::collections::HashMap;
use std::path::Path;

use anyhow::Context;
use feresa_protocol::{GithubRepo, Project, ProjectId};
use rusqlite::{Connection, Row, params};

use super::{Ordered, exec, first_position, made, new_id, now_ms, row, rows};

pub struct NewProject {
    pub name: String,
    pub path: String,
    pub path_key: String,
    pub is_git: bool,
    pub github: Option<GithubRepo>,
}

const CHATS: &str = "Chats";

const SELECT: &str =
    "SELECT id, name, path, is_git, github_owner, github_repo, created_ms, position,
    collapsed, chats, (SELECT small FROM project_icons i WHERE i.project_id = projects.id)
    FROM projects";

/// In the sidebar's order.
pub fn list(db: &Connection) -> anyhow::Result<Vec<Project>> {
    rows(db, &format!("{SELECT} ORDER BY position, id"), [], from_row)
}

pub fn get(db: &Connection, id: &ProjectId) -> anyhow::Result<Option<Project>> {
    row(db, &format!("{SELECT} WHERE id = ?1"), [&id.0], from_row)
}

pub fn path(db: &Connection, id: &ProjectId) -> anyhow::Result<Option<String>> {
    let sql = "SELECT path FROM projects WHERE id = ?1";
    row(db, sql, [&id.0], |row| row.get(0))
}

/// A project's own icon, as PNG.
pub struct Icon {
    pub id: String,
    pub picture: Vec<u8>,
    /// A small one as a `data:` address.
    pub small: String,
}

/// The id of each project's icon.
pub fn icons(db: &Connection) -> anyhow::Result<HashMap<ProjectId, String>> {
    let sql = "SELECT project_id, id FROM project_icons";
    let found = rows(db, sql, [], |row| Ok((ProjectId(row.get(0)?), row.get(1)?)))?;
    Ok(found.into_iter().collect())
}

pub fn icon_picture(db: &Connection, icon: &str) -> anyhow::Result<Option<Vec<u8>>> {
    let sql = "SELECT picture FROM project_icons WHERE id = ?1 LIMIT 1";
    row(db, sql, [icon], |row| row.get(0))
}

/// `None` when there is no such project any more.
pub fn set_icon(
    db: &Connection,
    id: &ProjectId,
    icon: Option<&Icon>,
) -> anyhow::Result<Option<Project>> {
    match icon {
        Some(icon) => {
            let sql = "INSERT OR REPLACE INTO project_icons (project_id, id, picture, small)
                SELECT id, ?2, ?3, ?4 FROM projects WHERE id = ?1";
            exec(db, sql, params![id.0, icon.id, icon.picture, icon.small])?;
        }
        None => exec(
            db,
            "DELETE FROM project_icons WHERE project_id = ?1",
            [&id.0],
        )?,
    }
    get(db, id)
}

/// The project that holds the chats without one.
pub fn chats(db: &Connection) -> anyhow::Result<Option<Project>> {
    row(db, &format!("{SELECT} WHERE chats"), [], from_row)
}

/// Adds the project that holds the chats without one, first in the list.
pub fn insert_chats(db: &Connection, path: &str, path_key: &str) -> anyhow::Result<Project> {
    let new = NewProject {
        name: CHATS.into(),
        path: path.into(),
        path_key: path_key.into(),
        is_git: false,
        github: None,
    };
    let sql = "UPDATE projects SET chats = 1, name = ?2, is_git = 0 WHERE path_key = ?1";
    insert(db, new)?;
    exec(db, sql, [path_key, CHATS])?;
    chats(db)?.context("the chats' project vanished")
}

/// Puts the new project first. `None` when a project with the same `path_key` is already stored.
pub fn insert(db: &Connection, new: NewProject) -> anyhow::Result<Option<Project>> {
    made::forget(db, Path::new(&new.path))?;
    let project = Project {
        id: ProjectId(new_id()),
        name: new.name,
        path: new.path,
        is_git: new.is_git,
        github: new.github,
        position: first_position(db, Ordered::Projects)?,
        collapsed: false,
        chats: false,
        icon: None,
        created_ms: now_ms(),
    };
    let (owner, repo) = match &project.github {
        Some(github) => (Some(&github.owner), Some(&github.repo)),
        None => (None, None),
    };
    let inserted = db.execute(
        "INSERT INTO projects (id, name, path, path_key, is_git, github_owner, github_repo, created_ms,
             position)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT (path_key) DO NOTHING",
        params![project.id.0, project.name, project.path, new.path_key, project.is_git, owner, repo, project.created_ms, project.position],
    )?;
    Ok((inserted == 1).then_some(project))
}

/// Keeps the GitHub repository a project got after it was added. `None` when it has one already, or
/// there is no such project.
pub fn set_github(
    db: &Connection,
    id: &ProjectId,
    repo: &GithubRepo,
) -> anyhow::Result<Option<Project>> {
    let sql = "UPDATE projects SET is_git = 1, github_owner = ?2, github_repo = ?3
         WHERE id = ?1 AND github_owner IS NULL";
    if db.execute(sql, params![id.0, repo.owner, repo.repo])? == 0 {
        return Ok(None);
    }
    get(db, id)
}

/// `None` when there is no such project.
pub fn set_collapsed(
    db: &Connection,
    id: &ProjectId,
    collapsed: bool,
) -> anyhow::Result<Option<Project>> {
    let sql = "UPDATE projects SET collapsed = ?2 WHERE id = ?1";
    if db.execute(sql, params![id.0, collapsed])? == 0 {
        return Ok(None);
    }
    get(db, id)
}

/// Puts the projects in this order in the places they held; returns the ones that moved.
pub fn reorder(db: &mut Connection, ids: &[ProjectId]) -> anyhow::Result<Vec<Project>> {
    let tx = db.transaction()?;
    let ids: Vec<String> = ids.iter().map(|id| id.0.clone()).collect();
    let moved = super::reorder(&tx, Ordered::Projects, &ids)?
        .into_iter()
        .map(|id| get(&tx, &ProjectId(id))?.context("a reordered project vanished"))
        .collect::<anyhow::Result<_>>()?;
    tx.commit()?;
    Ok(moved)
}

/// `false` when there is no such project. Its sessions and threads go with it.
pub fn remove(db: &Connection, id: &ProjectId) -> anyhow::Result<bool> {
    Ok(db.execute("DELETE FROM projects WHERE id = ?1", [&id.0])? == 1)
}

fn from_row(row: &Row) -> rusqlite::Result<Project> {
    let owner: Option<String> = row.get(4)?;
    let repo: Option<String> = row.get(5)?;
    Ok(Project {
        id: ProjectId(row.get(0)?),
        name: row.get(1)?,
        path: row.get(2)?,
        is_git: row.get(3)?,
        github: owner
            .zip(repo)
            .map(|(owner, repo)| GithubRepo { owner, repo }),
        created_ms: row.get(6)?,
        position: row.get(7)?,
        collapsed: row.get(8)?,
        chats: row.get(9)?,
        icon: row.get(10)?,
    })
}
