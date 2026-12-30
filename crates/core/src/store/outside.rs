//! What the owner lets agents read of others' texts on GitHub. A repository goes by `owner/repo` in
//! small letters.

use std::collections::{HashMap, HashSet};

use feresa_protocol::{OutsideOpinion, SessionId};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use super::{exec, rows};

/// Everything kept about one repository.
#[derive(Debug, Default)]
pub struct Kept {
    /// The print of each text allowed by itself, by the text's id.
    pub texts: HashMap<String, String>,
    pub people: HashSet<String>,
    /// What Claude said of a text, with the print it had.
    pub opinions: HashMap<String, (String, OutsideOpinion)>,
}

pub fn of(db: &Connection, repo: &str) -> anyhow::Result<Kept> {
    let texts = "SELECT text_id, print FROM outside_texts WHERE repo = ?1";
    let people = "SELECT login FROM outside_people WHERE repo = ?1";
    let opinions = "SELECT text_id, print, json FROM outside_opinions WHERE repo = ?1";
    let opinions = rows(db, opinions, [repo], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get::<_, String>(2)?))
    })?;
    // One a later version wrote may not be readable here, and only advises.
    let opinions = opinions
        .into_iter()
        .filter_map(|(id, print, json)| Some((id, (print, serde_json::from_str(&json).ok()?))));
    Ok(Kept {
        texts: rows(db, texts, [repo], |row| Ok((row.get(0)?, row.get(1)?)))?
            .into_iter()
            .collect(),
        people: rows(db, people, [repo], |row| row.get(0))?
            .into_iter()
            .collect(),
        opinions: opinions.collect(),
    })
}

pub fn allow_text(db: &Connection, repo: &str, id: &str, print: &str) -> anyhow::Result<()> {
    let sql = "INSERT OR REPLACE INTO outside_texts (repo, text_id, print) VALUES (?1, ?2, ?3)";
    exec(db, sql, params![repo, id, print])
}

pub fn allow_person(db: &Connection, repo: &str, login: &str) -> anyhow::Result<()> {
    let sql = "INSERT OR IGNORE INTO outside_people (repo, login) VALUES (?1, ?2)";
    exec(db, sql, params![repo, login])
}

pub fn forbid(db: &Connection, repo: &str, id: &str, login: &str) -> anyhow::Result<()> {
    let text = "DELETE FROM outside_texts WHERE repo = ?1 AND text_id = ?2";
    exec(db, text, params![repo, id])?;
    let person = "DELETE FROM outside_people WHERE repo = ?1 AND login = ?2";
    exec(db, person, params![repo, login])
}

pub fn keep_opinion(
    db: &Connection,
    repo: &str,
    id: &str,
    print: &str,
    opinion: &OutsideOpinion,
) -> anyhow::Result<()> {
    let sql = "INSERT OR REPLACE INTO outside_opinions (repo, text_id, print, json)
               VALUES (?1, ?2, ?3, ?4)";
    exec(
        db,
        sql,
        params![repo, id, print, serde_json::to_string(opinion)?],
    )
}

/// The session's agents were given a text of somebody else's.
pub fn has_read(db: &Connection, id: &SessionId) -> anyhow::Result<()> {
    let sql = "INSERT OR IGNORE INTO outside_readers (session_id)
               SELECT id FROM sessions WHERE id = ?1";
    exec(db, sql, [&id.0])
}

pub fn is_reader(db: &Connection, id: &SessionId) -> anyhow::Result<bool> {
    let sql = "SELECT 1 FROM outside_readers WHERE session_id = ?1";
    Ok(!rows(db, sql, [&id.0], |_| Ok(()))?.is_empty())
}

/// The code of somebody else's pull request, or of a fork by its address, in a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pull {
    pub repo: String,
    /// 0 for a fork's, and for one the command did not tell.
    pub number: u32,
    /// Empty when GitHub could not say.
    pub author: String,
    /// The commit it was at, empty when that is not known.
    pub head: String,
    /// What it changes of the files that run by themselves; `None` when that is not known.
    pub files: Option<Vec<String>>,
    /// It is in the repository, and was not only printed.
    pub here: bool,
    /// The owner lets it run.
    pub allowed: bool,
}

/// Keeps that the session has the code, which counts as a text read too. What the owner allowed
/// stays allowed only while the commit is the same.
pub fn take_code(db: &Connection, id: &SessionId, pull: &Pull) -> anyhow::Result<()> {
    has_read(db, id)?;
    let files = pull.files.as_ref().map(serde_json::to_string).transpose()?;
    let sql = "INSERT INTO outside_code
                   (session_id, repo, number, author, head, files, here, allowed)
               SELECT id, ?2, ?3, ?4, ?5, ?6, ?7, ?8 FROM sessions WHERE id = ?1
               ON CONFLICT (session_id, repo, number) DO UPDATE SET
                   allowed = allowed AND head = excluded.head AND head <> '',
                   author = excluded.author,
                   head = excluded.head,
                   files = excluded.files,
                   here = here OR excluded.here";
    let (repo, number, author, head) = (&pull.repo, pull.number, &pull.author, &pull.head);
    exec(
        db,
        sql,
        params![
            id.0,
            repo,
            number,
            author,
            head,
            files,
            pull.here,
            pull.allowed
        ],
    )
}

pub fn code_of(db: &Connection, id: &SessionId) -> anyhow::Result<Vec<Pull>> {
    let sql = "SELECT repo, number, author, head, files, here, allowed FROM outside_code
               WHERE session_id = ?1 ORDER BY rowid";
    let found = rows(db, sql, [&id.0], |row| {
        let files: Option<String> = row.get(4)?;
        Ok(Pull {
            repo: row.get(0)?,
            number: row.get(1)?,
            author: row.get(2)?,
            head: row.get(3)?,
            files: files.and_then(|files| serde_json::from_str(&files).ok()),
            here: row.get(5)?,
            allowed: row.get(6)?,
        })
    })?;
    Ok(found)
}

/// The code that is there and that the owner has not let run.
pub fn waiting_code(db: &Connection, id: &SessionId) -> anyhow::Result<Vec<Pull>> {
    let mut code = code_of(db, id)?;
    code.retain(|pull| pull.here && !pull.allowed);
    Ok(code)
}

/// What was only printed is in the files now.
pub fn code_lands(db: &Connection, id: &SessionId) -> anyhow::Result<()> {
    let sql = "UPDATE outside_code SET here = 1 WHERE session_id = ?1";
    exec(db, sql, [&id.0])
}

pub fn allow_code(db: &Connection, id: &SessionId, pull: &Pull) -> anyhow::Result<()> {
    let sql = "UPDATE outside_code SET allowed = 1
               WHERE session_id = ?1 AND repo = ?2 AND number = ?3 AND head = ?4";
    exec(db, sql, params![id.0, pull.repo, pull.number, pull.head])
}
