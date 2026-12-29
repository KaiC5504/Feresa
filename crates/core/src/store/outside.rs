//! What the owner lets agents read of others' texts on GitHub. A repository goes by `owner/repo` in
//! small letters.

use std::collections::{HashMap, HashSet};

use feresa_protocol::{OutsideOpinion, SessionId};
use rusqlite::{Connection, params};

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
