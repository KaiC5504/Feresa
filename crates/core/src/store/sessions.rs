use std::path::{Path, PathBuf};

use anyhow::Context;
use feresa_protocol::{
    GithubLink, Project, ProjectId, Session, SessionId, SessionPlace, SessionStatus, ThreadStatus,
    Waiting, Worktree,
};
use rusqlite::{Connection, OptionalExtension, Params, Row, params};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::threads::UNDER_WAY;
use super::{
    Ordered, drafts, exec, first_position, from_sql_json, from_sql_name, made, new_id, now_ms,
    projects, refused, row, rows,
};

pub const DEFAULT_TITLE: &str = "New session";

const SELECT: &str =
    "SELECT s.id, s.project_id, s.title, s.workdir, s.wt_branch, s.wt_base, s.wt_made_by_feresa,
        s.pinned, s.archived, s.created_ms, s.updated_ms,
        (SELECT group_concat(t.status || ':' || coalesce(tb.waits, 0)) FROM threads t
            LEFT JOIN temp.thread_background tb ON tb.thread_id = t.id WHERE t.session_id = s.id),
        b.branch,
        EXISTS (SELECT 1 FROM threads t WHERE t.session_id = s.id AND t.unread),
        s.position, s.issue_json, s.pull_json, s.pinned_position, s.more_issues_json,
        s.safe_to_remove, s.place_json, s.works_in, s.left_json, s.became, s.epoch,
        (SELECT tb.shown FROM threads t JOIN temp.thread_background tb ON tb.thread_id = t.id
            WHERE t.session_id = s.id AND tb.shown IS NOT NULL ORDER BY t.updated_ms DESC LIMIT 1),
        (SELECT json_extract(l.json, '$.pull') FROM landings l
            WHERE l.json ->> '$.session' = s.id AND l.json -> '$.step.checks' IS NOT NULL LIMIT 1)
    FROM sessions s LEFT JOIN temp.session_branches b ON b.session_id = s.id";

/// A folder session's branch is git's to know, so it lives only as long as the connection: every
/// session the store hands out, including the ones other changes broadcast, carries the branch
/// last read from git. Then where each session stood when it last stopped being active, for
/// [`BETWEEN_TURNS_MS`].
pub(super) const OWN_TABLES: &str = "
    CREATE TEMP TABLE session_branches (session_id TEXT PRIMARY KEY, branch TEXT NOT NULL);
    CREATE TEMP TABLE left_active (session_id TEXT PRIMARY KEY, position INTEGER NOT NULL, at_ms INTEGER NOT NULL)";

/// Records the branch git reported for a folder session; `false` when it is what was known.
pub fn set_branch(db: &Connection, id: &SessionId, branch: Option<&str>) -> anyhow::Result<bool> {
    let changed = match branch {
        Some(branch) => db.execute(
            "INSERT INTO temp.session_branches (session_id, branch) VALUES (?1, ?2)
             ON CONFLICT (session_id) DO UPDATE SET branch = ?2 WHERE branch IS NOT ?2",
            params![id.0, branch],
        )?,
        None => db.execute(
            "DELETE FROM temp.session_branches WHERE session_id = ?1",
            [&id.0],
        )?,
    };
    Ok(changed > 0)
}

/// In the sidebar's order; every project's when `project_id` is `None`.
pub fn list(db: &Connection, project_id: Option<&ProjectId>) -> anyhow::Result<Vec<Session>> {
    let sql = format!("{SELECT} WHERE ?1 IS NULL OR s.project_id = ?1 ORDER BY s.position, s.id");
    rows(db, &sql, [project_id.map(|id| &id.0)], from_row)
}

pub fn get(db: &Connection, id: &SessionId) -> anyhow::Result<Option<Session>> {
    row(db, &format!("{SELECT} WHERE s.id = ?1"), [&id.0], from_row)
}

/// The session as an update left it; `None` when that met no row.
fn write(
    db: &Connection,
    id: &SessionId,
    sql: &str,
    params: impl Params,
) -> anyhow::Result<Option<Session>> {
    if db.execute(sql, params)? == 0 {
        return Ok(None);
    }
    get(db, id)
}

/// Where a new session works.
pub enum Place {
    /// The project's own folder, on the branch git reported for it.
    Folder { branch: Option<String> },
    /// The folder of a chat without a project.
    Chat { workdir: String },
    /// A worktree Feresa made.
    Worktree {
        workdir: String,
        branch: String,
        base: String,
        /// `false` when the branch is one the owner already had.
        made_branch: bool,
    },
}

/// Puts the new session first. `None` when there is no such project.
pub fn create(
    db: &Connection,
    project_id: &ProjectId,
    title: Option<String>,
    place: Place,
) -> anyhow::Result<Option<Session>> {
    create_as(db, SessionId(new_id()), project_id, title, place)
}

/// `create` under an id made elsewhere.
pub fn create_as(
    db: &Connection,
    id: SessionId,
    project_id: &ProjectId,
    title: Option<String>,
    place: Place,
) -> anyhow::Result<Option<Session>> {
    let Some(project_folder) = projects::path(db, project_id)? else {
        return Ok(None);
    };
    let (workdir, worktree, branch, reused) = match place {
        Place::Folder { branch } => (project_folder, None, branch, false),
        Place::Chat { workdir } => (workdir, None, None, false),
        Place::Worktree {
            workdir,
            branch,
            base,
            made_branch,
        } => {
            // A chat's command that ran meanwhile can have been taken for what made it.
            made::forget(db, Path::new(&workdir))?;
            let worktree = Worktree {
                branch: branch.clone(),
                base,
                made_by_feresa: true,
            };
            (workdir, Some(worktree), Some(branch), !made_branch)
        }
    };
    let now = now_ms();
    let session = Session {
        id,
        project_id: project_id.clone(),
        title: title.unwrap_or_else(|| DEFAULT_TITLE.to_owned()),
        workdir,
        worktree,
        works_in: None,
        branch,
        pinned: false,
        archived: false,
        status: SessionStatus::Idle,
        waiting: None,
        unread: false,
        position: first_position(db, Ordered::Sessions)?,
        pinned_position: None,
        issue: None,
        safe_to_remove: false,
        more_issues: Vec::new(),
        pull: None,
        place: SessionPlace::Here,
        epoch: 0,
        became: None,
        created_ms: now,
        updated_ms: now,
    };
    insert(db, &session, reused)?;
    if session.worktree.is_none() {
        set_branch(db, &session.id, session.branch.as_deref())?;
    }
    Ok(Some(session))
}

fn insert(db: &Connection, session: &Session, branch_reused: bool) -> anyhow::Result<()> {
    let worktree = session.worktree.as_ref();
    db.execute(
        "INSERT INTO sessions (id, project_id, title, workdir, wt_branch, wt_base,
             wt_made_by_feresa, wt_branch_reused, pinned, archived, created_ms, updated_ms,
             position, pinned_position)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            session.id.0,
            session.project_id.0,
            session.title,
            session.workdir,
            worktree.map(|w| &w.branch),
            worktree.map(|w| &w.base),
            worktree.is_some_and(|w| w.made_by_feresa),
            branch_reused,
            session.pinned,
            session.archived,
            session.created_ms,
            session.updated_ms,
            session.position,
            session.pinned_position
        ],
    )?;
    Ok(())
}

/// Adds a session that has its id already, to run on this device, in place of the older copy of
/// it here, whose chats and terminals go. It keeps the older copy's place in the lists; a first
/// arrival comes first, and what the older copy made on this device stays the session's. The
/// session's own drafts must be gone before.
pub(crate) fn replace(
    db: &Connection,
    session: &Session,
    branch_reused: bool,
    epoch: u64,
) -> anyhow::Result<Session> {
    let older = get(db, &session.id)?;
    let position = match &older {
        Some(older) => older.position,
        None => first_position(db, Ordered::Sessions)?,
    };
    let pinned_position = match (
        session.pinned,
        older.and_then(|older| older.pinned_position),
    ) {
        (true, None) => Some(first_position(db, Ordered::Pinned)?),
        (true, was) => was,
        (false, _) => None,
    };
    let made = made::of(db, &session.id)?;
    let refused = refused::of(db, &session.id)?;
    db.execute("DELETE FROM sessions WHERE id = ?1", [&session.id.0])?;
    let session = &Session {
        position,
        pinned_position,
        ..session.clone()
    };
    insert(db, session, branch_reused)?;
    for folder in made {
        made::add(db, &session.id, &folder.path, folder.kind)?;
    }
    for folder in refused {
        refused::add(db, &session.id, &folder)?;
    }
    let mut branch = session.branch.as_deref();
    if session.worktree.is_some() {
        made::forget(db, Path::new(&session.workdir))?;
        branch = None;
    }
    set_branch(db, &session.id, branch)?;
    set_links(
        db,
        &session.id,
        session.issue.as_ref(),
        session.pull.as_ref(),
    )?;
    set_more_issues(db, &session.id, &session.more_issues)?;
    set_place(db, &session.id, &SessionPlace::Here, epoch)?.context("a session just added vanished")
}

/// Whether a session other than `except` works in `workdir`.
pub fn has_workdir(
    db: &Connection,
    workdir: &str,
    except: Option<&SessionId>,
) -> anyhow::Result<bool> {
    Ok(list(db, None)?.iter().any(|session| {
        Some(&session.id) != except && session.workdir.to_lowercase() == workdir.to_lowercase()
    }))
}

/// Whether the session's worktree is on a branch the owner had before the session, which is
/// theirs to keep: deleting the session removes the worktree but never that branch.
pub fn reuses_branch(db: &Connection, id: &SessionId) -> anyhow::Result<bool> {
    let sql = "SELECT wt_branch_reused FROM sessions WHERE id = ?1";
    Ok(row(db, sql, [&id.0], |row| row.get(0))?.unwrap_or(false))
}

/// Renames a worktree session's branch from `from` to `to`; `None` when it is no longer on `from`.
pub fn rename_worktree_branch(
    db: &Connection,
    id: &SessionId,
    from: &str,
    to: &str,
) -> anyhow::Result<Option<Session>> {
    let sql = "UPDATE sessions SET wt_branch = ?2 WHERE id = ?1 AND wt_branch = ?3";
    write(db, id, sql, params![id.0, to, from])
}

/// What stays with a session of the worktrees it left.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Left {
    /// The session's while it is in the project's folder and that has none of its own.
    pub pull: Option<GithubLink>,
    /// The branch of the last one, while GitHub has yet to say whether it has a pull request.
    pub ask: Option<String>,
}

impl Left {
    fn and(self, branch: Option<&str>, pull: Option<GithubLink>) -> Left {
        match pull {
            Some(pull) => Left {
                pull: Some(pull),
                ask: None,
            },
            None => Left {
                ask: branch.map(str::to_owned).or(self.ask),
                pull: self.pull,
            },
        }
    }
}

/// A session's own folder's pull request, and what stays of the worktrees it left.
pub fn pull_and_left(
    db: &Connection,
    id: &SessionId,
) -> anyhow::Result<(Option<GithubLink>, Left)> {
    Ok(db.query_row(
        "SELECT pull_json, left_json FROM sessions WHERE id = ?1",
        [&id.0],
        |row| Ok((from_json(row, 0)?, from_json(row, 1)?.unwrap_or_default())),
    )?)
}

pub fn set_left(db: &Connection, id: &SessionId, left: &Left) -> anyhow::Result<()> {
    let json = json_unless(*left == Left::default(), left)?;
    let sql = "UPDATE sessions SET left_json = ?2 WHERE id = ?1";
    exec(db, sql, params![id.0, json])
}

fn work_at(
    db: &Connection,
    id: &SessionId,
    folder: Option<&str>,
    branch: Option<&str>,
    pull: Option<&GithubLink>,
    left: &Left,
) -> anyhow::Result<Option<Session>> {
    db.execute(
        "UPDATE sessions SET works_in = ?2, pull_json = ?3 WHERE id = ?1",
        params![id.0, folder, pull.map(serde_json::to_string).transpose()?],
    )?;
    set_left(db, id, left)?;
    set_branch(db, id, branch)?;
    get(db, id)
}

/// Has a session in the project's own folder work in a worktree on `branch`; `None` when it does
/// already, or has a worktree of its own.
pub fn enter_worktree(
    db: &Connection,
    id: &SessionId,
    folder: &str,
    branch: Option<&str>,
) -> anyhow::Result<Option<Session>> {
    let session = get(db, id)?.filter(|session| session.worktree.is_none());
    let Some(session) = session.filter(|session| session.works_in.as_deref() != Some(folder))
    else {
        return Ok(None);
    };
    let (pull, mut left) = pull_and_left(db, id)?;
    if session.works_in.is_some() {
        left = left.and(session.branch.as_deref(), pull);
    }
    left.ask.take_if(|ask| Some(&**ask) == branch);
    let is_its = |pull: &mut GithubLink| branch.is_some() && pull.head.as_deref() == branch;
    let pull = left.pull.take_if(is_its);
    work_at(db, id, Some(folder), branch, pull.as_ref(), &left)
}

/// Has a session that works in the worktree at `folder` work in the project's own folder again,
/// which is on `branch`. `left` is the worktree's branch.
pub fn leave_worktree(
    db: &Connection,
    id: &SessionId,
    folder: &str,
    left: Option<&str>,
    branch: Option<&str>,
) -> anyhow::Result<Option<Session>> {
    if get(db, id)?.is_none_or(|session| session.works_in.as_deref() != Some(folder)) {
        return Ok(None);
    }
    let (pull, before) = pull_and_left(db, id)?;
    work_at(db, id, None, branch, None, &before.and(left, pull))
}

/// Sets the issue and the pull request the session is linked to; its more issues stay as they
/// are. `None` when there is no such session.
pub fn set_links(
    db: &Connection,
    id: &SessionId,
    issue: Option<&GithubLink>,
    pull: Option<&GithubLink>,
) -> anyhow::Result<Option<Session>> {
    let mut pull = pull;
    if let Some(shown) = get(db, id)?.filter(|session| session.works_in.is_none()) {
        let (own, mut left) = pull_and_left(db, id)?;
        let number = left.pull.as_ref().map(|pull| pull.number);
        // The one shown is of a worktree it left, not of the folder it is in.
        if own.is_none() && shown.pull.is_some() && number == pull.map(|pull| pull.number) {
            left.pull = pull.take().cloned();
            set_left(db, id, &left)?;
        }
    }
    write(
        db,
        id,
        "UPDATE sessions SET issue_json = ?2, pull_json = ?3 WHERE id = ?1",
        params![
            id.0,
            issue.map(serde_json::to_string).transpose()?,
            pull.map(serde_json::to_string).transpose()?
        ],
    )
}

/// `None` when it was so already, or there is no such session.
pub fn set_safe_to_remove(
    db: &Connection,
    id: &SessionId,
    safe: bool,
) -> anyhow::Result<Option<Session>> {
    let sql = "UPDATE sessions SET safe_to_remove = ?2 WHERE id = ?1 AND safe_to_remove != ?2";
    write(db, id, sql, params![id.0, safe])
}

/// Keeps the project a chat without one became, whose folder has a copy of the chat's files as they
/// were at `at_ms`.
pub fn set_became(
    db: &Connection,
    id: &SessionId,
    project: &Project,
    at_ms: i64,
) -> anyhow::Result<Option<Session>> {
    let sql = "UPDATE sessions SET became = ?2, became_path = ?3, became_ms = ?4,
        safe_to_remove = 1 WHERE id = ?1";
    write(
        db,
        id,
        sql,
        params![id.0, project.name, project.path, at_ms],
    )
}

/// Where the chat's files were last copied to, and when; `None` when they never were.
pub fn copied_to(db: &Connection, id: &SessionId) -> anyhow::Result<Option<(PathBuf, i64)>> {
    let sql = "SELECT became_path, became_ms FROM sessions
        WHERE id = ?1 AND became_path IS NOT NULL";
    row(db, sql, [&id.0], |row| {
        Ok((PathBuf::from(row.get::<_, String>(0)?), row.get(1)?))
    })
}

/// Puts these, the first one first, in the place of the issues it was started from.
pub fn set_issues(
    db: &Connection,
    id: &SessionId,
    issues: &[GithubLink],
) -> anyhow::Result<Option<Session>> {
    let first = issues.first().map(serde_json::to_string).transpose()?;
    db.execute(
        "UPDATE sessions SET issue_json = ?2 WHERE id = ?1",
        params![id.0, first],
    )?;
    set_more_issues(db, id, issues.get(1..).unwrap_or_default())
}

/// Sets the issues the session works on after `issue`, in their order. `None` when there is no
/// such session.
pub fn set_more_issues(
    db: &Connection,
    id: &SessionId,
    issues: &[GithubLink],
) -> anyhow::Result<Option<Session>> {
    let json = json_unless(issues.is_empty(), issues)?;
    let sql = "UPDATE sessions SET more_issues_json = ?2 WHERE id = ?1";
    write(db, id, sql, params![id.0, json])
}

/// Which device the session runs on, and its epoch: the number that goes up each time that
/// changes hands, so of two devices that both claim it the higher one keeps it.
pub fn place(db: &Connection, id: &SessionId) -> anyhow::Result<Option<(SessionPlace, u64)>> {
    let sql = "SELECT place_json, epoch FROM sessions WHERE id = ?1";
    let stored = row(db, sql, [&id.0], |row| {
        Ok((from_json(row, 0)?, row.get(1)?))
    })?;
    let Some((place, epoch)) = stored else {
        return Ok(None);
    };
    Ok(Some((place.unwrap_or_default(), as_epoch(epoch)?)))
}

/// Whether it is safe to remove was found of the work as it was here, so that is taken back.
/// `None` when there is no such session.
pub fn set_place(
    db: &Connection,
    id: &SessionId,
    place: &SessionPlace,
    epoch: u64,
) -> anyhow::Result<Option<Session>> {
    // Here is always stored as null, which queries for the sessions that run here rely on.
    let json = json_unless(place.is_here(), place)?;
    let Some(before) = get(db, id)? else {
        return Ok(None);
    };
    db.execute(
        "UPDATE sessions SET place_json = ?2, epoch = ?3, safe_to_remove = 0 WHERE id = ?1",
        params![id.0, json, i64::try_from(epoch)?],
    )?;
    let mut after = get(db, id)?.context("a session vanished while its place changed")?;
    lift_if_regrouped(db, &before, &mut after, now_ms())?;
    Ok(Some(after))
}

/// Every session that runs on this device, with its epoch.
pub fn running_here(db: &Connection) -> anyhow::Result<Vec<(SessionId, u64)>> {
    let sql = "SELECT id, epoch FROM sessions WHERE place_json IS NULL";
    let rows = rows(db, sql, [], |row| Ok((SessionId(row.get(0)?), row.get(1)?)))?;
    rows.into_iter()
        .map(|(id, epoch)| Ok((id, as_epoch(epoch)?)))
        .collect()
}

fn as_epoch(stored: i64) -> anyhow::Result<u64> {
    u64::try_from(stored).context("a stored epoch is negative")
}

/// Whether the session may run on this device; `false` when there is no such session.
pub fn runs_here(db: &Connection, id: &SessionId) -> anyhow::Result<bool> {
    Ok(place(db, id)?.is_some_and(|(place, _)| place.is_here()))
}

/// The session runs here, and the owner is not done with it.
pub fn is_wanted(session: &Session) -> bool {
    session.place.is_here() && !session.archived && !session.safe_to_remove
}

/// Changes the fields that are `Some`. `None` when there is no such session.
pub fn update(
    db: &Connection,
    id: &SessionId,
    title: Option<&str>,
    pinned: Option<bool>,
    archived: Option<bool>,
) -> anyhow::Result<Option<Session>> {
    let first_pinned = match pinned {
        Some(true) => Some(first_position(db, Ordered::Pinned)?),
        _ => None,
    };
    write(
        db,
        id,
        "UPDATE sessions
         SET title = coalesce(?2, title), pinned = coalesce(?3, pinned), archived = coalesce(?4, archived),
             updated_ms = ?5,
             pinned_position = CASE WHEN ?3 IS NULL OR ?3 = pinned THEN pinned_position ELSE ?6 END
         WHERE id = ?1",
        params![id.0, title, pinned, archived, now_ms(), first_pinned],
    )
}

/// Names a session still called `New session`; `None` when it has another name.
pub fn name_if_default(
    db: &Connection,
    id: &SessionId,
    title: &str,
) -> anyhow::Result<Option<Session>> {
    retitle_if(db, id, DEFAULT_TITLE, title)
}

/// Renames a session only while its title is still `expected`; `None` when it is not.
pub fn retitle_if(
    db: &Connection,
    id: &SessionId,
    expected: &str,
    title: &str,
) -> anyhow::Result<Option<Session>> {
    let sql = "UPDATE sessions SET title = ?2, updated_ms = ?3 WHERE id = ?1 AND title = ?4";
    write(db, id, sql, params![id.0, title, now_ms(), expected])
}

/// Puts the sessions in this order in the places they held: in the Pinned list when they are all
/// pinned, else among all sessions. Returns the ones that moved; `None` when pinned and unpinned
/// sessions are mixed, since their lists are ordered apart.
pub fn reorder(db: &mut Connection, ids: &[SessionId]) -> anyhow::Result<Option<Vec<Session>>> {
    let tx = db.transaction()?;
    let ids: Vec<String> = ids.iter().map(|id| id.0.clone()).collect();
    let (mut any_pinned, mut any_unpinned) = (false, false);
    {
        let mut pinned = tx.prepare("SELECT pinned FROM sessions WHERE id = ?1")?;
        for id in &ids {
            match pinned.query_row([id], |row| row.get(0)).optional()? {
                Some(true) => any_pinned = true,
                Some(false) => any_unpinned = true,
                None => {}
            }
        }
    }
    let ordered = match (any_pinned, any_unpinned) {
        (true, true) => return Ok(None),
        (true, false) => Ordered::Pinned,
        (false, _) => Ordered::Sessions,
    };
    let moved = super::reorder(&tx, ordered, &ids)?
        .into_iter()
        .map(|id| get(&tx, &SessionId(id))?.context("a reordered session vanished"))
        .collect::<anyhow::Result<_>>()?;
    tx.commit()?;
    Ok(Some(moved))
}

/// The groups a project's list shows its sessions in, in this order. The window sorts by the same
/// ones, in `state/order.ts`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    /// A turn under way, waiting on the owner included, or one that waits for something.
    Active,
    /// Finished or failed, and not yet seen.
    Done,
    Idle,
}

fn group(session: &Session) -> Group {
    let active = match session.place {
        SessionPlace::Here => {
            session.waiting.is_some()
                || matches!(
                    session.status,
                    SessionStatus::Running | SessionStatus::NeedsYou
                )
        }
        SessionPlace::Moving { .. } => true,
        // Its status can still be that of a turn the move cut off.
        SessionPlace::Moved { .. } | SessionPlace::Arriving { .. } => false,
    };
    if active {
        Group::Active
    } else if session.unread {
        Group::Done
    } else {
        Group::Idle
    }
}

/// An agent that holds a queued message goes idle for a moment between two turns. A session active
/// again this soon never stopped working.
const BETWEEN_TURNS_MS: i64 = 2_000;

/// Puts a session whose group is not what it was in `before` ahead of every other, which makes it
/// first in the group it joined; one only between two turns takes back the place it had. Its
/// place in the Pinned list stays.
pub(super) fn lift_if_regrouped(
    db: &Connection,
    before: &Session,
    after: &mut Session,
    now: i64,
) -> anyhow::Result<()> {
    let (was, is) = (group(before), group(after));
    if was == is {
        return Ok(());
    }
    let kept: Option<i64> = if is == Group::Active {
        let sql = "SELECT position FROM temp.left_active WHERE session_id = ?1 AND at_ms > ?2";
        let since = params![after.id.0, now - BETWEEN_TURNS_MS];
        row(db, sql, since, |row| row.get(0))?
    } else {
        None
    };
    if was == Group::Active {
        let sql = "INSERT OR REPLACE INTO temp.left_active (session_id, position, at_ms) VALUES (?1, ?2, ?3)";
        exec(db, sql, params![before.id.0, before.position, now])?;
    }
    after.position = match kept {
        Some(position) => position,
        None => first_position(db, Ordered::Sessions)?,
    };
    let sql = "UPDATE sessions SET position = ?2 WHERE id = ?1";
    exec(db, sql, params![after.id.0, after.position])
}

/// Runs `act`, which may start or end what Feresa waits for in the session. Gives the session when
/// it did, first among the ones it now belongs to.
pub fn with_waits<T>(
    db: &Connection,
    id: &SessionId,
    act: impl FnOnce() -> anyhow::Result<T>,
) -> anyhow::Result<(T, Option<Session>)> {
    let before = get(db, id)?;
    let done = act()?;
    let (Some(before), Some(mut after)) = (before, get(db, id)?) else {
        return Ok((done, None));
    };
    if before.waiting == after.waiting {
        return Ok((done, None));
    }
    lift_if_regrouped(db, &before, &mut after, now_ms())?;
    Ok((done, Some(after)))
}

/// `false` when there is no such session. Its threads go with it.
pub fn delete(db: &mut Connection, id: &SessionId) -> anyhow::Result<bool> {
    let tx = db.transaction()?;
    // Without their thread, drafts another device owns would be listed here again.
    drafts::remove_elsewhere(&tx, id)?;
    let deleted = tx.execute("DELETE FROM sessions WHERE id = ?1", [&id.0])? == 1;
    tx.commit()?;
    Ok(deleted)
}

/// A session's status is never stored; it follows from its threads: each one's status and how
/// much it waits for in the background, which counts as running.
pub fn derive_status(threads: impl IntoIterator<Item = (ThreadStatus, u32)>) -> SessionStatus {
    let (mut running, mut failed) = (false, false);
    for (status, background) in threads {
        match status {
            ThreadStatus::NeedsApproval | ThreadStatus::NeedsAnswer => {
                return SessionStatus::NeedsYou;
            }
            ThreadStatus::Starting | ThreadStatus::Running | ThreadStatus::Resuming => {
                running = true
            }
            _ if background > 0 => running = true,
            ThreadStatus::Failed => failed = true,
            ThreadStatus::Idle => {}
        }
    }
    match (running, failed) {
        (true, _) => SessionStatus::Running,
        (_, true) => SessionStatus::Failed,
        _ => SessionStatus::Idle,
    }
}

fn from_row(row: &Row) -> rusqlite::Result<Session> {
    let branch: Option<String> = row.get(4)?;
    let base: Option<String> = row.get(5)?;
    let made_by_feresa: bool = row.get(6)?;
    let statuses: Option<String> = row.get(11)?;
    let known_branch: Option<String> = row.get(12)?;
    let statuses = statuses
        .iter()
        .flat_map(|joined| joined.split(','))
        .map(|pair| {
            let (name, background) = pair.split_once(':').unwrap_or((pair, "0"));
            Ok((
                from_sql_name::<ThreadStatus>(11, name)?,
                background.parse().unwrap_or(0),
            ))
        })
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let in_a_turn = statuses.iter().any(|(it, _)| UNDER_WAY.contains(it));
    let status = derive_status(statuses);
    let waiting = match status {
        SessionStatus::Running if !in_a_turn => from_json(row, 25)?,
        SessionStatus::Idle => row.get::<_, Option<u32>>(26)?.map(|pull| Waiting {
            what: Some(format!("the checks of #{pull}")),
            until_ms: None,
        }),
        _ => None,
    };
    let place: SessionPlace = from_json(row, 20)?.unwrap_or_default();
    let waiting = waiting.filter(|_| place.is_here());
    let works_in: Option<String> = row.get(21)?;
    let mut pull = from_json(row, 16)?;
    if pull.is_none() && works_in.is_none() {
        pull = from_json::<Left>(row, 22)?.and_then(|left| left.pull);
    }
    Ok(Session {
        id: SessionId(row.get(0)?),
        project_id: ProjectId(row.get(1)?),
        title: row.get(2)?,
        workdir: row.get(3)?,
        branch: branch.clone().or(known_branch),
        worktree: branch.zip(base).map(|(branch, base)| Worktree {
            branch,
            base,
            made_by_feresa,
        }),
        works_in,
        pinned: row.get(7)?,
        archived: row.get(8)?,
        status,
        waiting,
        unread: row.get(13)?,
        position: row.get(14)?,
        pinned_position: row.get(17)?,
        safe_to_remove: row.get(19)?,
        issue: from_json(row, 15)?,
        more_issues: from_json(row, 18)?.unwrap_or_default(),
        pull,
        place,
        epoch: u64::try_from(row.get::<_, i64>(24)?).unwrap_or_default(),
        became: row.get(23)?,
        created_ms: row.get(9)?,
        updated_ms: row.get(10)?,
    })
}

/// What is stored for `value`, which is null for the usual one.
fn json_unless<T: Serialize + ?Sized>(usual: bool, value: &T) -> anyhow::Result<Option<String>> {
    Ok((!usual).then(|| serde_json::to_string(value)).transpose()?)
}

fn from_json<T: DeserializeOwned>(row: &Row, index: usize) -> rusqlite::Result<Option<T>> {
    let json: Option<String> = row.get(index)?;
    json.map(|json| from_sql_json(index, &json)).transpose()
}

#[cfg(test)]
mod tests {
    use feresa_protocol::AgentKind;

    use super::*;
    use crate::store::{sql_name, testing, threads};
    use ThreadStatus::*;

    #[test]
    fn a_session_goes_first_among_the_active_when_it_starts_to_move() {
        let db = testing::db();
        let (moving, other) = (testing::session(&db).id, testing::session(&db).id);
        let first = || list(&db, None).unwrap()[0].id.clone();
        assert_eq!(first(), other);
        let device = "Laptop".to_owned();
        set_place(&db, &moving, &SessionPlace::Moving { device }, 1).unwrap();
        assert_eq!(first(), moving);
    }

    /// The agent goes idle for a moment before it starts on a queued message.
    #[test]
    fn a_session_between_two_turns_keeps_its_place() {
        let mut db = testing::db();
        let [a, b] = [(); 2].map(|()| {
            let session = testing::session(&db).id;
            threads::create(&mut db, &session, AgentKind::Claude)
                .unwrap()
                .unwrap();
            session
        });
        let turn = |id: &SessionId, status: ThreadStatus, now: i64| {
            let before = get(&db, id).unwrap().unwrap();
            let sql = "UPDATE threads SET status = ?2, unread = ?3 WHERE session_id = ?1";
            let finished = status == Idle;
            db.execute(sql, params![id.0, sql_name(&status).unwrap(), finished])
                .unwrap();
            let mut after = get(&db, id).unwrap().unwrap();
            lift_if_regrouped(&db, &before, &mut after, now).unwrap();
        };
        let order = || {
            let sessions = list(&db, None).unwrap();
            sessions.into_iter().map(|s| s.id).collect::<Vec<_>>()
        };
        turn(&a, Running, 0);
        turn(&b, Running, 0);
        assert_eq!(order(), [b.clone(), a.clone()]);

        let ended = 10_000;
        turn(&a, Idle, ended);
        assert_eq!(order(), [a.clone(), b.clone()]);
        turn(&a, Running, ended + BETWEEN_TURNS_MS - 1);
        assert_eq!(order(), [b.clone(), a.clone()]);

        // A new turn after a rest starts at the top.
        let ended = 20_000;
        turn(&a, Idle, ended);
        turn(&a, Running, ended + BETWEEN_TURNS_MS);
        assert_eq!(order(), [a, b]);
    }

    #[test]
    fn session_status_is_derived_from_threads() {
        let cases: &[(&[ThreadStatus], SessionStatus)] = &[
            (&[], SessionStatus::Idle),
            (&[Idle, Idle], SessionStatus::Idle),
            (&[Idle, NeedsApproval], SessionStatus::NeedsYou),
            (&[NeedsAnswer], SessionStatus::NeedsYou),
            (&[Starting], SessionStatus::Running),
            (&[Idle, Running], SessionStatus::Running),
            (&[Resuming, Idle], SessionStatus::Running),
            (&[Failed, Idle], SessionStatus::Failed),
            // Precedence: needs you, then running, then failed.
            (&[Running, Failed, NeedsAnswer], SessionStatus::NeedsYou),
            (&[Failed, NeedsApproval], SessionStatus::NeedsYou),
            (&[Failed, Running], SessionStatus::Running),
            (&[Failed, Starting, Idle], SessionStatus::Running),
        ];
        for (threads, expected) in cases {
            assert_eq!(
                derive_status(threads.iter().map(|status| (*status, 0))),
                *expected,
                "threads {threads:?}"
            );
        }
    }

    /// A chat whose turn ended while agents it started in the background still work is working.
    #[test]
    fn background_agents_make_an_idle_chat_count_as_running() {
        let cases: &[(&[(ThreadStatus, u32)], SessionStatus)] = &[
            (&[(Idle, 1)], SessionStatus::Running),
            (&[(Idle, 0), (Idle, 2)], SessionStatus::Running),
            (&[(NeedsAnswer, 1)], SessionStatus::NeedsYou),
            (&[(Idle, 1), (NeedsApproval, 0)], SessionStatus::NeedsYou),
            (&[(Failed, 0), (Idle, 1)], SessionStatus::Running),
        ];
        for (threads, expected) in cases {
            assert_eq!(
                derive_status(threads.iter().copied()),
                *expected,
                "threads {threads:?}"
            );
        }
    }
}
