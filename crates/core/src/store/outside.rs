//! What the owner lets agents read of others' texts on GitHub. A repository goes by `owner/repo` in
//! small letters.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use feresa_protocol::{OutsideOpinion, SessionId, ThreadId};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use super::{exec, now_ms, row, rows};
use crate::guard::Wrote;
use crate::outside::Listed;
use crate::outside::code::Held;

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
    if what.is_empty() {
        return Ok(());
    }
    let mut all = kept_as_read(db, id)?;
    for one in what {
        all.retain(|it| it != one);
        all.push(one.clone());
    }
    all.drain(..all.len().saturating_sub(MOST_READ));
    let sql = "INSERT INTO outside_readers (session_id, what)
               SELECT id, ?2 FROM sessions WHERE id = ?1
               ON CONFLICT (session_id) DO UPDATE SET what = excluded.what";
    exec(db, sql, params![id.0, all.join("\n")])
}

/// Only the newest calls are kept, as Claude is given no more of them when it checks a command.
const MOST_CALLS: usize = 30;

/// The call gave the session's agents texts of somebody else's, each named in `what`.
pub fn gave(db: &Connection, id: &SessionId, call: &str, what: &[String]) -> anyhow::Result<()> {
    if what.is_empty() {
        return Ok(());
    }
    let sql = "INSERT OR REPLACE INTO outside_calls (session_id, call)
               SELECT id, ?2 FROM sessions WHERE id = ?1";
    exec(db, sql, params![id.0, call])?;
    let sql = "DELETE FROM outside_calls WHERE session_id = ?1 AND rowid NOT IN (
                   SELECT rowid FROM outside_calls WHERE session_id = ?1
                   ORDER BY rowid DESC LIMIT ?2)";
    exec(db, sql, params![id.0, MOST_CALLS as i64])?;
    has_read(db, id, what)
}

/// The calls that gave the session's agents a stranger's text, the newest first, with those still
/// at work.
pub fn calls_that_gave(db: &Connection, id: &SessionId) -> anyhow::Result<Vec<String>> {
    let sql = "SELECT call FROM outside_calls WHERE session_id = ?1 ORDER BY rowid DESC";
    let kept = rows(db, sql, [&id.0], |row| row.get(0))?;
    let printing = all_printing(db, id)?.into_iter().rev();
    let printing = printing.filter(|(_, it)| !it.what.is_empty());
    Ok(printing.map(|(call, _)| call).chain(kept).collect())
}

/// The chat's commands that wait for the owner.
pub(crate) fn keep_waiting(db: &Connection, id: &ThreadId, held: &[Held]) -> anyhow::Result<()> {
    let sql = "INSERT OR REPLACE INTO outside_held (thread_id, json)
               SELECT id, ?2 FROM threads WHERE id = ?1";
    exec(db, sql, params![id.0, serde_json::to_string(held)?])
}

/// The ones last kept, which can have been answered since.
pub(crate) fn waiting(db: &Connection, id: &ThreadId) -> anyhow::Result<Vec<Held>> {
    let sql = "SELECT json FROM outside_held WHERE thread_id = ?1";
    let kept = row(db, sql, [&id.0], |row| row.get::<_, String>(0))?;
    Ok(kept.map_or(Ok(Vec::new()), |json| serde_json::from_str(&json))?)
}

/// Whether a stranger's text or code can be in what the session's chats say.
pub fn has_any(db: &Connection, id: &SessionId) -> anyhow::Result<bool> {
    Ok(!was_read(db, id)?.is_empty() || !code_of(db, id)?.is_empty())
}

/// What the session's agents read of somebody else's, the newest last, with what the commands still
/// at work print.
pub fn was_read(db: &Connection, id: &SessionId) -> anyhow::Result<Vec<String>> {
    let mut all = kept_as_read(db, id)?;
    let printed = printed(db, id)?.into_iter().filter(|it| it.by.is_some());
    let printed = printed.map(|it| it.pull.code_named());
    let printing = all_printing(db, id)?.into_iter();
    for one in printed.chain(printing.flat_map(|(_, it)| it.what)) {
        if !all.contains(&one) {
            all.push(one);
        }
    }
    Ok(all)
}

/// A mark that names nothing is none: the owner's own texts made those too.
fn kept_as_read(db: &Connection, id: &SessionId) -> anyhow::Result<Vec<String>> {
    let sql = "SELECT what FROM outside_readers WHERE session_id = ?1 AND what IS NOT NULL";
    let found = rows(db, sql, [&id.0], |row| row.get::<_, String>(0))?;
    Ok(found
        .iter()
        .flat_map(|what| what.lines())
        .map(str::to_owned)
        .collect())
}

/// What a command that has not ended prints of what people wrote on GitHub.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Printing {
    pub since_ms: i64,
    /// What of it is a stranger's, in words for the owner.
    pub what: Vec<String>,
    /// What to look at again once it ended, as somebody can have written meanwhile.
    pub(crate) listed: Vec<Listed>,
    pub(crate) files: Vec<Wrote>,
}

/// Claude Code tells of no end of a command that was cut off.
const ENDED_MS: i64 = 60 * 60 * 1000;
/// How long a file is known to hold a stranger's text, in seconds.
const FILES_KEPT: i64 = 30 * 24 * 60 * 60;

/// The command was let run. It stays so while the core restarts.
pub fn begins_printing(
    db: &Connection,
    id: &SessionId,
    call: &str,
    printing: &Printing,
) -> anyhow::Result<()> {
    for (old, it) in all_printing(db, id)? {
        if now_ms() - it.since_ms > ENDED_MS {
            let mut what = it.what;
            what.extend(it.listed.iter().map(Listed::running_on));
            has_printed(db, id, &old, &what, &[])?;
        }
    }
    let sql = "INSERT OR REPLACE INTO outside_printing (session_id, call, json)
               SELECT id, ?2, ?3 FROM sessions WHERE id = ?1";
    exec(
        db,
        sql,
        params![id.0, call, serde_json::to_string(printing)?],
    )
}

fn all_printing(db: &Connection, id: &SessionId) -> anyhow::Result<Vec<(String, Printing)>> {
    let sql = "SELECT call, json FROM outside_printing WHERE session_id = ?1 ORDER BY rowid";
    let found = rows(db, sql, [&id.0], |row| {
        Ok((row.get(0)?, row.get::<_, String>(1)?))
    })?;
    let read = |(call, json): (String, String)| Ok((call, serde_json::from_str(&json)?));
    found.into_iter().map(read).collect()
}

pub fn printing(db: &Connection, id: &SessionId, call: &str) -> anyhow::Result<Option<Printing>> {
    let mut all = all_printing(db, id)?.into_iter();
    Ok(all.find(|(its, _)| its == call).map(|(_, it)| it))
}

/// The command has ended, or Claude Code no longer waits for it. `what` of strangers it printed is
/// read now, and is in the files that it went to, as is the `code` it printed.
pub fn has_printed(
    db: &Connection,
    id: &SessionId,
    call: &str,
    what: &[String],
    code: &[String],
) -> anyhow::Result<()> {
    gave(db, id, call, &[what, code].concat())?;
    let Some(it) = printing(db, id, call)? else {
        return Ok(());
    };
    let sql = "DELETE FROM outside_files WHERE at < ?1";
    exec(db, sql, [now() - FILES_KEPT])?;
    for file in &it.files {
        let path = &file.path;
        let gets_some = file.holds || !file.copied.is_empty();
        let stays = !file.whole || (file.gone && Path::new(path).exists());
        if !gets_some && stays {
            continue;
        }
        let mut held = match file.whole {
            true => Vec::new(),
            false => held_by(db, path)?,
        };
        if file.holds {
            held.extend([what, code].concat());
        }
        held.extend(file.copied.iter().cloned());
        let mut seen = HashSet::new();
        held.retain(|one| seen.insert(one.clone()));
        held.drain(..held.len().saturating_sub(MOST_READ));
        holds_no_more(db, path)?;
        if !held.is_empty() {
            let sql = "INSERT INTO outside_files (path, what, at) VALUES (?1, ?2, ?3)";
            exec(db, sql, params![path, held.join("\n"), now()])?;
        }
    }
    let sql = "DELETE FROM outside_printing WHERE session_id = ?1 AND call = ?2";
    exec(db, sql, params![id.0, call])
}

/// The command was refused, so nothing of what it would have printed was read.
pub fn never_printed(db: &Connection, id: &SessionId, call: &str) -> anyhow::Result<()> {
    let sql = "DELETE FROM outside_printing WHERE session_id = ?1 AND call = ?2";
    exec(db, sql, params![id.0, call])?;
    for it in printed(db, id)? {
        if it.by.as_deref() == Some(call) {
            match it.before {
                Some(before) => print_code(db, id, &before)?,
                None => forget_printed(db, id, &it.pull)?,
            }
        }
    }
    Ok(())
}

/// The files that hold what strangers wrote, as `path_key` spells them, each with what that is.
pub fn files_held(db: &Connection) -> anyhow::Result<Vec<(String, Vec<String>)>> {
    rows(db, "SELECT path, what FROM outside_files", [], |row| {
        let what: String = row.get(1)?;
        Ok((row.get(0)?, what.lines().map(str::to_owned).collect()))
    })
}

/// Something else is in the file now.
pub fn holds_no_more(db: &Connection, path: &str) -> anyhow::Result<()> {
    exec(db, "DELETE FROM outside_files WHERE path = ?1", [path])
}

pub fn holds_none(db: &Connection) -> anyhow::Result<bool> {
    let sql = "SELECT 1 FROM outside_files LIMIT 1";
    Ok(rows(db, sql, [], |_| Ok(()))?.is_empty())
}

pub fn held_by(db: &Connection, path: &str) -> anyhow::Result<Vec<String>> {
    let sql = "SELECT what FROM outside_files WHERE path = ?1";
    let found = rows(db, sql, [path], |row| row.get::<_, String>(0))?;
    let lines = found.iter().flat_map(|what| what.lines());
    Ok(lines.map(str::to_owned).collect())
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
    /// When that command began, in seconds.
    #[serde(default)]
    pub since: i64,
    /// What was printed before that command, in case it is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Box<Printed>>,
}

/// Keeps what was printed, which counts as a text read too.
pub fn print_code(db: &Connection, id: &SessionId, printed: &Printed) -> anyhow::Result<()> {
    if printed.by.is_none() {
        has_read(db, id, &[printed.pull.code_named()])?;
    }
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
    exec(db, sql, params![id.0, pull.repo, pull.number])?;
    forget_unknown(db, id, pull)
}

/// Takes back that the session read code by somebody Feresa could not look up, once it has none of
/// that pull request.
fn forget_unknown(db: &Connection, id: &SessionId, pull: &Pull) -> anyhow::Result<()> {
    let is_its = |it: &Pull| (&it.repo, it.number) == (&pull.repo, pull.number);
    if code_of(db, id)?.iter().any(is_its) || printed(db, id)?.iter().any(|it| is_its(&it.pull)) {
        return Ok(());
    }
    let unknown = Pull {
        author: String::new(),
        ..pull.clone()
    };
    let mut read = kept_as_read(db, id)?;
    read.retain(|it| *it != unknown.code_named());
    let sql = "DELETE FROM outside_readers WHERE session_id = ?1";
    exec(db, sql, [&id.0])?;
    has_read(db, id, &read)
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
            found.push(Printed {
                pull,
                by: None,
                since: 0,
                before: None,
            });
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
    exec(db, sql, params![id.0, pull.repo, pull.number])?;
    forget_unknown(db, id, pull)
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

/// The session made this commit of the code, or may have. An OK it has covers that too.
pub fn made_of(
    db: &Connection,
    id: &SessionId,
    pull: &Pull,
    commit: &Known,
    undecided: Option<&Undecided>,
) -> anyhow::Result<()> {
    keep_commits(db, std::slice::from_ref(commit))?;
    match (undecided, &commit.whose) {
        (Some(undecided), _) => keep_undecided(db, undecided)?,
        (None, Some(whose)) => is_theirs(db, &commit.id, whose)?,
        (None, None) => {}
    }
    // Beside a commit, code at none that is known would look as if all of it were.
    let sql = "UPDATE outside_code SET head = head || ' ' || ?4
               WHERE session_id = ?1 AND repo = ?2 AND number = ?3 AND head <> ''";
    exec(db, sql, params![id.0, pull.repo, pull.number, commit.id])
}

/// The commits of the code the session has.
pub fn commits_in(db: &Connection, id: &SessionId) -> anyhow::Result<Vec<Known>> {
    let sql = "SELECT id, repo, number, its.author, written FROM outside_commits AS its
               JOIN outside_code USING (repo, number)
               WHERE session_id = ?1 AND its.author IS NOT NULL ORDER BY id";
    rows(db, sql, [&id.0], known)
}

/// A pull request that a commit can have code of, which GitHub could not say as the commit was made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Undecided {
    pub id: String,
    pub repo: String,
    pub number: u32,
    /// Empty when GitHub could not say.
    pub author: String,
    /// The commits the stranger's code was at, as `Pull` has them.
    pub head: String,
    /// What it has of each of the stranger's commits: paths, and ids of what is there.
    pub shared: Vec<(String, Vec<String>)>,
    /// It can have more, of a printed diff of which it was not known what that changes.
    pub is_unknown: bool,
    /// That diff can also be of any commit the pull request was at from then on, in seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
    /// The ones in `shared` that were undecided themselves.
    pub open: Vec<String>,
}

pub fn keep_undecided(db: &Connection, one: &Undecided) -> anyhow::Result<()> {
    let sql = "INSERT OR REPLACE INTO outside_undecided (id, repo, number, json)
               VALUES (?1, ?2, ?3, ?4)";
    let json = serde_json::to_string(one)?;
    exec(db, sql, params![one.id, one.repo, one.number, json])
}

fn undecided(
    db: &Connection,
    which: &str,
    of: impl rusqlite::Params,
) -> anyhow::Result<Vec<Undecided>> {
    let sql = format!(
        "SELECT json FROM outside_undecided WHERE id IN ({which}) ORDER BY id, repo, number"
    );
    let found = rows(db, &sql, of, |row| row.get::<_, String>(0))?;
    found
        .iter()
        .map(|json| Ok(serde_json::from_str(json)?))
        .collect()
}

/// Of the commits kept as the code of this pull request, or of others in the repository without one.
pub fn undecided_of(db: &Connection, repo: &str, number: u32) -> anyhow::Result<Vec<Undecided>> {
    let which = "SELECT id FROM outside_commits
                 WHERE repo = ?1 AND number = ?2 AND author IS NOT NULL";
    undecided(db, which, params![repo, number])
}

pub fn undecided_among(db: &Connection, ids: &[String]) -> anyhow::Result<Vec<Undecided>> {
    let ids = serde_json::to_string(ids)?;
    undecided(db, "SELECT value FROM json_each(?1)", [ids])
}

/// The ones of these that are a stranger's only by what is in them.
pub fn put_together(db: &Connection, ids: &[String]) -> anyhow::Result<HashSet<String>> {
    let sql = "SELECT id FROM outside_commits
               WHERE written = '' AND id IN (SELECT value FROM json_each(?1))";
    let found = rows(db, sql, [serde_json::to_string(ids)?], |row| row.get(0))?;
    Ok(found.into_iter().collect())
}

/// The ones of these that are kept as a stranger's.
pub fn kept_among(db: &Connection, ids: &[String]) -> anyhow::Result<HashSet<String>> {
    let sql = "SELECT id FROM outside_commits
               WHERE author IS NOT NULL AND id IN (SELECT value FROM json_each(?1))";
    let found = rows(db, sql, [serde_json::to_string(ids)?], |row| row.get(0))?;
    Ok(found.into_iter().collect())
}

/// Of the commits in the code the session has.
pub fn undecided_in(db: &Connection, id: &SessionId) -> anyhow::Result<Vec<Undecided>> {
    let which = "SELECT id FROM outside_commits JOIN outside_code USING (repo, number)
                 WHERE session_id = ?1";
    undecided(db, which, [&id.0])
}

/// The commit has a stranger's code, whatever else it can have.
pub fn is_theirs(db: &Connection, id: &str, whose: &Whose) -> anyhow::Result<()> {
    let sql = "UPDATE outside_commits SET repo = ?2, number = ?3, author = ?4
               WHERE id = ?1 AND id IN (SELECT id FROM outside_undecided)";
    let Whose {
        repo,
        number,
        author,
    } = whose;
    exec(db, sql, params![id, repo, number, author])?;
    exec(db, "DELETE FROM outside_undecided WHERE id = ?1", [id])
}

/// The commit has nothing of that pull request. Without another that it can have code of, it is as
/// any commit that nobody asked about.
pub fn rule_out(db: &Connection, one: &Undecided) -> anyhow::Result<()> {
    let sql = "DELETE FROM outside_undecided WHERE id = ?1 AND repo = ?2 AND number = ?3";
    exec(db, sql, params![one.id, one.repo, one.number])?;
    let left = undecided_among(db, std::slice::from_ref(&one.id))?;
    let Some(next) = left.first() else {
        return exec(db, "DELETE FROM outside_commits WHERE id = ?1", [&one.id]);
    };
    let sql = "UPDATE outside_commits SET repo = ?2, number = ?3, author = ?4 WHERE id = ?1";
    exec(
        db,
        sql,
        params![next.id, next.repo, next.number, next.author],
    )
}

/// Puts the commits of the pull request that one stands on in its place in every session, now that
/// it has nothing of that pull request itself.
pub fn stand_in(db: &Connection, one: &Undecided, below: &str) -> anyhow::Result<()> {
    let sql = "SELECT session_id, head FROM outside_code WHERE repo = ?1 AND number = ?2";
    let found = rows(db, sql, params![one.repo, one.number], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    for (session, head) in found {
        if !head.split(' ').any(|it| it == one.id) {
            continue;
        }
        let mut heads: Vec<&str> = head.split(' ').filter(|it| *it != one.id).collect();
        for it in below.split(' ').filter(|it| !it.is_empty()) {
            if !heads.contains(&it) {
                heads.push(it);
            }
        }
        let sql = match heads.is_empty() {
            true => {
                "DELETE FROM outside_code
                     WHERE session_id = ?1 AND repo = ?2 AND number = ?3 AND head <> ?4"
            }
            false => {
                "UPDATE outside_code SET head = ?4
                      WHERE session_id = ?1 AND repo = ?2 AND number = ?3"
            }
        };
        exec(
            db,
            sql,
            params![session, one.repo, one.number, heads.join(" ")],
        )?;
    }
    Ok(())
}

/// Takes in what another device knows of commits. What is settled on one of the two stays so.
pub fn take_commits(
    db: &Connection,
    commits: &[Known],
    undecided: Option<&[Undecided]>,
) -> anyhow::Result<()> {
    let Some(undecided) = undecided else {
        return keep_commits(db, commits);
    };
    let ids: Vec<String> = commits.iter().map(|it| it.id.clone()).collect();
    let open: HashSet<String> = undecided_among(db, &ids)?
        .into_iter()
        .map(|it| it.id)
        .collect();
    let sql = "SELECT id FROM outside_commits WHERE id IN (SELECT value FROM json_each(?1))";
    let known = rows(db, sql, [serde_json::to_string(&ids)?], |row| row.get(0))?;
    let known: HashSet<String> = known.into_iter().collect();
    keep_commits(db, commits)?;
    for one in undecided {
        if open.contains(&one.id) || !known.contains(&one.id) {
            keep_undecided(db, one)?;
        }
    }
    for Known { id, whose, .. } in commits {
        if let Some(whose) = whose
            && !undecided.iter().any(|it| it.id == *id)
        {
            is_theirs(db, id, whose)?;
        }
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_that_names_nothing_or_the_owners_code_is_none() {
        let mut db = Connection::open_in_memory().unwrap();
        super::super::migrations::migrate(&mut db).unwrap();
        db.execute_batch(
            r"INSERT INTO projects (id, name, path, path_key, is_git, created_ms)
                VALUES ('p', 'app', 'C:\app', 'c:\app', 1, 0);
              INSERT INTO sessions (id, project_id, title, workdir, created_ms, updated_ms)
                VALUES ('a', 'p', 'First', 'C:\app', 0, 0);
              INSERT INTO outside_readers (session_id) VALUES ('a');",
        )
        .unwrap();
        let id = SessionId("a".into());
        assert_eq!(was_read(&db, &id).unwrap(), [] as [&str; 0]);
        has_read(&db, &id, &["issue #5 in o/app, by Mika".into()]).unwrap();
        assert_eq!(was_read(&db, &id).unwrap(), ["issue #5 in o/app, by Mika"]);

        let pull = Pull {
            repo: "o/app".into(),
            number: 7,
            author: String::new(),
            head: String::new(),
            files: None,
            changes: None,
            here: true,
            allowed: false,
        };
        take_code(&db, &id, &pull).unwrap();
        assert_eq!(was_read(&db, &id).unwrap().len(), 2);
        forget_code(&db, &id, &pull).unwrap();
        assert_eq!(was_read(&db, &id).unwrap(), ["issue #5 in o/app, by Mika"]);
    }
}
