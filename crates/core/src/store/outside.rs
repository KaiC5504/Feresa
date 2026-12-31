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

/// Only the newest of what one session read are kept, as a card cannot name it all.
const MOST_READ: usize = 20;

/// The session's agents were given texts of somebody else's: `what` names each for the owner.
pub fn has_read(db: &Connection, id: &SessionId, what: &[String]) -> anyhow::Result<()> {
    let mut all = was_read(db, id)?.unwrap_or_default();
    for one in what {
        all.retain(|it| it != one);
        all.push(one.clone());
    }
    all.drain(..all.len().saturating_sub(MOST_READ));
    let all = (!all.is_empty()).then(|| all.join("\n"));
    let sql = "INSERT INTO outside_readers (session_id, what)
               SELECT id, ?2 FROM sessions WHERE id = ?1
               ON CONFLICT (session_id) DO UPDATE SET what = excluded.what";
    exec(db, sql, params![id.0, all])
}

/// What the session's agents read of somebody else's, the newest last: `None` for nothing, and an empty list when
/// it was not kept what.
pub fn was_read(db: &Connection, id: &SessionId) -> anyhow::Result<Option<Vec<String>>> {
    let sql = "SELECT what FROM outside_readers WHERE session_id = ?1";
    let found = rows(db, sql, [&id.0], |row| row.get::<_, Option<String>>(0))?;
    let lines = |what: String| what.lines().map(str::to_owned).collect();
    let found = found.into_iter().next();
    Ok(found.map(|what| what.map(lines).unwrap_or_default()))
}

/// The code of somebody else's pull request, or of a fork by its address, in a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pull {
    pub repo: String,
    /// 0 for a fork's, and for one the command did not tell.
    pub number: u32,
    /// Empty when GitHub could not say.
    pub author: String,
    /// The commit it was at, or several with a space between when none stands on another. Empty
    /// when that is not known.
    pub head: String,
    /// What it changes of the files that run by themselves; `None` when that is not known.
    pub files: Option<Vec<String>>,
    /// Every path it changes, and the ids of what it puts there. Kept only of a printed diff, whose
    /// commits need not be in the repository; `None` when that is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<Vec<String>>,
    /// It is in the repository, and is not only about to come.
    pub here: bool,
    /// The owner lets it run.
    pub allowed: bool,
}

impl Pull {
    /// In words for the owner.
    pub fn code_named(&self) -> String {
        let by = match self.author.as_str() {
            "" => "somebody Feresa could not look up",
            author => author,
        };
        match (self.number, self.repo.as_str()) {
            (0, "") => format!("code by {by}"),
            (0, repo) => format!("code in {repo}, by {by}"),
            (number, "") => format!("the code of pull request #{number}, by {by}"),
            (number, repo) => format!("the code of pull request #{number} in {repo}, by {by}"),
        }
    }
}

/// Keeps that the session has the code, which counts as a text read too.
pub fn take_code(db: &Connection, id: &SessionId, pull: &Pull) -> anyhow::Result<()> {
    has_read(db, id, &[pull.code_named()])?;
    let files = pull.files.as_ref().map(serde_json::to_string).transpose()?;
    let sql = "INSERT INTO outside_code
                   (session_id, repo, number, author, head, files, here, allowed, came_at)
               SELECT id, ?2, ?3, ?4, ?5, ?6, ?7, ?8, unixepoch() FROM sessions WHERE id = ?1
               ON CONFLICT (session_id, repo, number) DO UPDATE SET
                   came_at = CASE WHEN here THEN came_at ELSE excluded.came_at END,
                   allowed = excluded.allowed,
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

fn code_rows(db: &Connection, id: &SessionId) -> anyhow::Result<Vec<(Pull, i64)>> {
    let sql = "SELECT repo, number, author, head, files, here, allowed,
                   coalesce(came_at, unixepoch())
               FROM outside_code WHERE session_id = ?1 ORDER BY rowid";
    rows(db, sql, [&id.0], |row| {
        let files: Option<String> = row.get(4)?;
        let pull = Pull {
            repo: row.get(0)?,
            number: row.get(1)?,
            author: row.get(2)?,
            head: row.get(3)?,
            files: files.and_then(|files| serde_json::from_str(&files).ok()),
            changes: None,
            here: row.get(5)?,
            allowed: row.get(6)?,
        };
        Ok((pull, row.get(7)?))
    })
}

pub fn code_of(db: &Connection, id: &SessionId) -> anyhow::Result<Vec<Pull>> {
    let code = code_rows(db, id)?;
    Ok(code.into_iter().map(|(pull, _)| pull).collect())
}

/// The code that is there, with when it came, in seconds.
pub fn came(db: &Connection, id: &SessionId) -> anyhow::Result<Vec<(Pull, i64)>> {
    // An earlier Feresa, which an update can go back to, does not keep when.
    let sql = "UPDATE outside_code SET came_at = unixepoch()
               WHERE session_id = ?1 AND came_at IS NULL";
    exec(db, sql, [&id.0])?;
    let mut code = code_rows(db, id)?;
    code.retain(|(pull, _)| pull.here);
    Ok(code)
}

/// The code can have been there since then, as the command that brought it took a while.
pub fn came_by(db: &Connection, id: &SessionId, pull: &Pull, since: i64) -> anyhow::Result<()> {
    let sql = "UPDATE outside_code SET came_at = min(came_at, ?4)
               WHERE session_id = ?1 AND repo = ?2 AND number = ?3";
    exec(db, sql, params![id.0, pull.repo, pull.number, since])
}

/// The code of others that a command printed and that a patch can bring in later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Printed {
    /// Its head is every commit that what was printed can be of, as far as that is known.
    pub pull: Pull,
    /// The command that prints it, until GitHub said after its end what that was.
    pub by: Option<String>,
}

/// Keeps what was printed, which counts as a text read too.
pub fn print_code(db: &Connection, id: &SessionId, printed: &Printed) -> anyhow::Result<()> {
    has_read(db, id, &[printed.pull.code_named()])?;
    let sql = "INSERT OR REPLACE INTO outside_printed (session_id, repo, number, json)
               SELECT id, ?2, ?3, ?4 FROM sessions WHERE id = ?1";
    let Pull { repo, number, .. } = &printed.pull;
    let json = serde_json::to_string(printed)?;
    exec(db, sql, params![id.0, repo, number, json])
}

/// It is the owner's, or its code is there by now.
pub fn forget_printed(db: &Connection, id: &SessionId, pull: &Pull) -> anyhow::Result<()> {
    let sql = "DELETE FROM outside_printed WHERE session_id = ?1 AND repo = ?2 AND number = ?3";
    exec(db, sql, params![id.0, pull.repo, pull.number])?;
    let sql = "DELETE FROM outside_code
               WHERE session_id = ?1 AND repo = ?2 AND number = ?3 AND NOT here";
    exec(db, sql, params![id.0, pull.repo, pull.number])
}

pub fn printed(db: &Connection, id: &SessionId) -> anyhow::Result<Vec<Printed>> {
    let sql = "SELECT json FROM outside_printed WHERE session_id = ?1 ORDER BY rowid";
    let found = rows(db, sql, [&id.0], |row| row.get::<_, String>(0))?;
    let read = found.iter().map(|json| Ok(serde_json::from_str(json)?));
    let mut found = read.collect::<anyhow::Result<Vec<Printed>>>()?;
    // An earlier Feresa keeps it among the code that is there.
    for pull in code_of(db, id)?.into_iter().filter(|pull| !pull.here) {
        let is_its = |it: &Printed| (&it.pull.repo, it.pull.number) == (&pull.repo, pull.number);
        if !found.iter().any(is_its) {
            found.push(Printed { pull, by: None });
        }
    }
    Ok(found)
}

/// The code that is there and that the owner has not let run.
pub fn waiting_code(db: &Connection, id: &SessionId) -> anyhow::Result<Vec<Pull>> {
    let mut code = code_of(db, id)?;
    code.retain(|pull| pull.here && !pull.allowed);
    Ok(code)
}

/// It turned out to be the owner's.
pub fn forget_code(db: &Connection, id: &SessionId, pull: &Pull) -> anyhow::Result<()> {
    let sql = "DELETE FROM outside_code WHERE session_id = ?1 AND repo = ?2 AND number = ?3";
    exec(db, sql, params![id.0, pull.repo, pull.number])
}

/// Who brought a commit that the project's default branch does not have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Whose {
    pub repo: String,
    /// 0 for one that came with no pull request.
    pub number: u32,
    /// Empty when GitHub could not say.
    pub author: String,
}

/// A commit with whose it is, `None` for the owner's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Known {
    pub id: String,
    pub whose: Option<Whose>,
    /// Who wrote it and when. Empty for one that is a stranger's only by what is in it, as it tells
    /// of whoever put it together.
    pub written: String,
}

/// The owner's stay theirs. A pull request tells better than a branch whose code it is, and the
/// first one that brought it stays.
pub fn keep_commits(db: &Connection, commits: &[Known]) -> anyhow::Result<()> {
    let sql = "INSERT INTO outside_commits (id, repo, number, author, written)
               VALUES (?1, ?2, ?3, ?4, ?5)
               ON CONFLICT (id) DO UPDATE SET
                   repo = excluded.repo, number = excluded.number, author = excluded.author
               WHERE outside_commits.author IS NOT NULL AND outside_commits.number = 0
                   AND excluded.number > 0";
    for Known { id, whose, written } in commits {
        let (repo, number, author) = match whose {
            Some(it) => (it.repo.as_str(), it.number, Some(&it.author)),
            None => ("", 0, None),
        };
        exec(db, sql, params![id, repo, number, author, written])?;
    }
    Ok(())
}

fn known(row: &rusqlite::Row) -> rusqlite::Result<Known> {
    let author: Option<String> = row.get(3)?;
    let (repo, number) = (row.get(1)?, row.get(2)?);
    let whose = author.map(|author| Whose {
        repo,
        number,
        author,
    });
    Ok(Known {
        id: row.get(0)?,
        whose,
        written: row.get(4)?,
    })
}

/// The session made this commit of the code. An OK it has covers that too.
pub fn made_of(db: &Connection, id: &SessionId, pull: &Pull, commit: &Known) -> anyhow::Result<()> {
    keep_commits(db, std::slice::from_ref(commit))?;
    // Beside a commit, code at none that is known would look as if all of it were.
    let sql = "UPDATE outside_code SET head = head || ' ' || ?4
               WHERE session_id = ?1 AND repo = ?2 AND number = ?3 AND head <> ''";
    exec(db, sql, params![id.0, pull.repo, pull.number, commit.id])
}

/// The commits of the code the session has, with those of it that turned out to be the owner's.
pub fn commits_in(db: &Connection, id: &SessionId) -> anyhow::Result<Vec<Known>> {
    let sql = "SELECT id, repo, number, its.author, written FROM outside_commits AS its
               JOIN outside_code USING (repo, number)
               WHERE session_id = ?1 AND (its.author IS NOT NULL OR repo <> '') ORDER BY id";
    rows(db, sql, [&id.0], known)
}

/// The ones of these commits that are kept as the owner's.
pub fn owners_among(db: &Connection, ids: &[String]) -> anyhow::Result<HashSet<String>> {
    let sql = "SELECT id FROM outside_commits
               WHERE author IS NULL AND id IN (SELECT value FROM json_each(?1))";
    let found = rows(db, sql, [serde_json::to_string(ids)?], |row| row.get(0))?;
    Ok(found.into_iter().collect())
}

/// Why a commit is kept as a stranger's while GitHub cannot say whether it is the owner's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Undecided {
    pub id: String,
    /// The commits the stranger's code was at, as `Pull` has them.
    pub head: String,
    /// What it has of each of the stranger's commits: paths, and ids of what is there. `None` while
    /// it is not known what these change.
    pub shared: Option<Vec<(String, Vec<String>)>>,
}

pub fn keep_undecided(db: &Connection, commit: &Undecided) -> anyhow::Result<()> {
    let sql = "INSERT OR REPLACE INTO outside_undecided (id, json) VALUES (?1, ?2)";
    exec(db, sql, params![commit.id, serde_json::to_string(commit)?])
}

fn undecided(
    db: &Connection,
    sql: &str,
    of: impl rusqlite::Params,
) -> anyhow::Result<Vec<Undecided>> {
    let found = rows(db, sql, of, |row| row.get::<_, String>(0))?;
    found
        .iter()
        .map(|json| Ok(serde_json::from_str(json)?))
        .collect()
}

/// The ones kept as the code of this pull request, or of others in the repository without one.
pub fn undecided_of(db: &Connection, repo: &str, number: u32) -> anyhow::Result<Vec<Undecided>> {
    let sql = "SELECT json FROM outside_undecided JOIN outside_commits USING (id)
               WHERE repo = ?1 AND number = ?2 AND author IS NOT NULL ORDER BY id";
    undecided(db, sql, params![repo, number])
}

/// The ones among the code the session has.
pub fn undecided_in(db: &Connection, id: &SessionId) -> anyhow::Result<Vec<Undecided>> {
    let sql = "SELECT json FROM outside_undecided JOIN outside_commits AS its USING (id)
               JOIN outside_code USING (repo, number)
               WHERE session_id = ?1 AND its.author IS NOT NULL ORDER BY id";
    undecided(db, sql, [&id.0])
}

/// GitHub told whose it is, and that stays: `None` for the owner's, and an empty name for whom it is
/// kept as.
pub fn decide(db: &Connection, id: &str, author: Option<&str>) -> anyhow::Result<()> {
    let sql = "UPDATE outside_commits SET author = CASE ?2 WHEN '' THEN author ELSE ?2 END
               WHERE id = ?1";
    exec(db, sql, params![id, author])?;
    exec(db, "DELETE FROM outside_undecided WHERE id = ?1", [id])
}

/// The ones that are known of these commits. One that was rebased or picked has another id by now,
/// and is kept as whose it was.
pub fn whose_are(
    db: &Connection,
    commits: Vec<Known>,
) -> anyhow::Result<HashMap<String, Option<Whose>>> {
    let ids: Vec<&str> = commits.iter().map(|it| it.id.as_str()).collect();
    let sql = "SELECT id, repo, number, author, written FROM outside_commits
               WHERE id IN (SELECT value FROM json_each(?1))";
    let its = rows(db, sql, [serde_json::to_string(&ids)?], known)?;
    let its = its.into_iter().map(|it| (it.id, it.whose));
    let mut found: HashMap<String, Option<Whose>> = its.collect();
    let new = commits.into_iter().filter(|it| !found.contains_key(&it.id));
    let new: Vec<Known> = new.collect();
    let written: Vec<&str> = new.iter().map(|it| it.written.as_str()).collect();
    let sql = "SELECT id, repo, number, author, written FROM outside_commits
               WHERE author IS NOT NULL AND written IN (SELECT value FROM json_each(?1))";
    let before = rows(db, sql, [serde_json::to_string(&written)?], known)?;
    let before = before.into_iter().map(|it| (it.written, it.whose));
    let before: HashMap<String, Option<Whose>> = before.collect();
    let again = new.into_iter().filter_map(|it| {
        let whose = before.get(&it.written)?.clone();
        Some(Known { whose, ..it })
    });
    let again: Vec<Known> = again.collect();
    keep_commits(db, &again)?;
    found.extend(again.into_iter().map(|it| (it.id, it.whose)));
    Ok(found)
}

/// How a command that has not ended brings code into a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum How {
    Fetched {
        /// The branch the pull request is for.
        onto: String,
        /// Its commit was in the repository before.
        was_there: bool,
    },
    /// By a commit that is in the repository already.
    Named {
        /// The command only moves HEAD there, so HEAD tells whether it did.
        moves: bool,
    },
    /// As a patch that was printed.
    Applied,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Coming {
    pub pull: Pull,
    pub how: How,
    /// Where the command puts it, empty when its text does not tell.
    pub folder: String,
    /// When the command was about to run, in seconds.
    #[serde(default = "now")]
    pub since: i64,
}

pub fn now() -> i64 {
    super::now_ms() / 1000
}

/// Keeps what the command may bring, in place of what an earlier one never did.
pub fn comes(db: &Connection, id: &SessionId, call: &str, coming: &Coming) -> anyhow::Result<()> {
    let sql = "INSERT OR REPLACE INTO outside_coming (session_id, repo, number, call, json)
               SELECT id, ?2, ?3, ?4, ?5 FROM sessions WHERE id = ?1";
    let Pull { repo, number, .. } = &coming.pull;
    let json = serde_json::to_string(coming)?;
    exec(db, sql, params![id.0, repo, number, call, json])
}

/// With the call of the command that brings each.
pub fn coming(db: &Connection, id: &SessionId) -> anyhow::Result<Vec<(String, Coming)>> {
    let sql = "SELECT call, json FROM outside_coming WHERE session_id = ?1 ORDER BY rowid";
    let found = rows(db, sql, [&id.0], |row| {
        Ok((row.get(0)?, row.get::<_, String>(1)?))
    })?;
    let read = |(call, json): (String, String)| Ok((call, serde_json::from_str(&json)?));
    found.into_iter().map(read).collect()
}

pub fn no_longer_comes(
    db: &Connection,
    id: &SessionId,
    call: &str,
    pull: &Pull,
) -> anyhow::Result<()> {
    let sql = "DELETE FROM outside_coming
               WHERE session_id = ?1 AND call = ?2 AND repo = ?3 AND number = ?4";
    exec(db, sql, params![id.0, call, pull.repo, pull.number])
}

/// The owner lets it run, as it is here or as it is about to come.
pub fn allow_code(db: &Connection, id: &SessionId, pull: &Pull) -> anyhow::Result<()> {
    let allowed = Pull {
        allowed: true,
        ..pull.clone()
    };
    if pull.here {
        let is_newer =
            |it: &Pull| (&it.repo, it.number) == (&pull.repo, pull.number) && it.head != pull.head;
        // The owner was asked about what it was before.
        if waiting_code(db, id)?.iter().any(is_newer) {
            return Ok(());
        }
        let had = code_of(db, id)?.into_iter().find(is_newer);
        let head = match had {
            Some(had) => format!("{} {}", pull.head, had.head),
            None => pull.head.clone(),
        };
        return take_code(db, id, &Pull { head, ..allowed });
    }
    for (call, one) in coming(db, id)? {
        if one.pull == *pull {
            let pull = allowed.clone();
            comes(db, id, &call, &Coming { pull, ..one })?;
        }
    }
    Ok(())
}
