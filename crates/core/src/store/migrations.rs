use anyhow::Context;
use rusqlite::Connection;

/// One SQL script per schema version: the script at index `i` takes the database from schema `i`
/// to `i + 1`. The schema reached is kept in `PRAGMA user_version`.
pub const MIGRATIONS: &[&str] = &[
    // 1: projects, sessions and threads
    "
    CREATE TABLE projects (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        path TEXT NOT NULL,
        path_key TEXT NOT NULL UNIQUE,
        is_git INTEGER NOT NULL,
        github_owner TEXT,
        github_repo TEXT,
        created_ms INTEGER NOT NULL
    );
    CREATE TABLE sessions (
        id TEXT PRIMARY KEY,
        project_id TEXT NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
        title TEXT NOT NULL,
        workdir TEXT NOT NULL,
        wt_branch TEXT,
        wt_base TEXT,
        wt_made_by_feresa INTEGER NOT NULL DEFAULT 0,
        pinned INTEGER NOT NULL DEFAULT 0,
        archived INTEGER NOT NULL DEFAULT 0,
        created_ms INTEGER NOT NULL,
        updated_ms INTEGER NOT NULL
    );
    CREATE INDEX sessions_by_project ON sessions (project_id);
    CREATE TABLE threads (
        id TEXT PRIMARY KEY,
        session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
        agent TEXT NOT NULL,
        title TEXT NOT NULL,
        status TEXT NOT NULL,
        unread INTEGER NOT NULL DEFAULT 0,
        agent_session_id TEXT,
        created_ms INTEGER NOT NULL,
        updated_ms INTEGER NOT NULL
    );
    CREATE INDEX threads_by_session ON threads (session_id);
    ",
    // 2: each thread's items, and the seq they are current at
    "
    CREATE TABLE items (
        thread_id TEXT NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
        item_id TEXT NOT NULL,
        pos INTEGER NOT NULL,
        json TEXT NOT NULL,
        PRIMARY KEY (thread_id, item_id)
    );
    CREATE INDEX items_by_pos ON items (thread_id, pos);
    CREATE TABLE thread_state (
        thread_id TEXT PRIMARY KEY REFERENCES threads (id) ON DELETE CASCADE,
        seq INTEGER NOT NULL,
        meta_json TEXT NOT NULL
    );
    ",
    // 3: whether the turn a failed thread gave up on can be carried on
    "
    ALTER TABLE threads ADD COLUMN resumable INTEGER NOT NULL DEFAULT 0;
    ",
    // 4: the owner's settings, and each session's terminals
    "
    CREATE TABLE prefs (
        key TEXT PRIMARY KEY,
        json TEXT NOT NULL
    );
    CREATE TABLE terminals (
        id TEXT PRIMARY KEY,
        session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
        title TEXT NOT NULL,
        shell TEXT NOT NULL,
        created_ms INTEGER NOT NULL
    );
    ",
    // 5: Remote Control's on and off notices leave the chats, and the items after them close up,
    // since a new item is saved at the index after the last one loaded
    "
    DELETE FROM items
    WHERE instr(json, 'Remote Control is o') > 0
        AND json_extract(json, '$.body.type') = 'notice'
        AND json_extract(json, '$.body.kind') = 'info'
        AND (json_extract(json, '$.body.text') IN ('Remote Control is on.', 'Remote Control is off.')
            OR json_extract(json, '$.body.text')
                LIKE 'Remote Control is on. Open it in the Claude app on your phone: %');
    UPDATE items SET pos = renumbered.pos
    FROM (
        SELECT thread_id, item_id, row_number() OVER (PARTITION BY thread_id ORDER BY pos) - 1 AS pos
        FROM items
    ) AS renumbered
    WHERE items.thread_id = renumbered.thread_id
        AND items.item_id = renumbered.item_id
        AND items.pos != renumbered.pos;
    ",
    // 6: the sidebar's own order, which the owner sets by dragging, and which projects it shows
    // folded; the order starts as it was shown, sessions by their latest activity and projects
    // oldest first
    "
    ALTER TABLE projects ADD COLUMN position INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE projects ADD COLUMN collapsed INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE sessions ADD COLUMN position INTEGER NOT NULL DEFAULT 0;
    UPDATE projects SET position = ordered.position
    FROM (SELECT id, row_number() OVER (ORDER BY created_ms, id) - 1 AS position FROM projects)
        AS ordered
    WHERE projects.id = ordered.id;
    UPDATE sessions SET position = ordered.position
    FROM (
        SELECT id, row_number() OVER (ORDER BY updated_ms DESC, id DESC) - 1 AS position
        FROM sessions
    ) AS ordered
    WHERE sessions.id = ordered.id;
    ",
    // 7: the issue and pull request a session is linked to, the issues Claude drafts, whether a
    // session's worktree is on a branch the owner already had, which deleting it must keep, and
    // the Pinned list's own order, which starts as it showed
    "
    ALTER TABLE sessions ADD COLUMN issue_json TEXT;
    ALTER TABLE sessions ADD COLUMN pull_json TEXT;
    ALTER TABLE sessions ADD COLUMN wt_branch_reused INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE sessions ADD COLUMN pinned_position INTEGER;
    UPDATE sessions SET pinned_position = position WHERE pinned;
    CREATE TABLE drafts (
        id TEXT PRIMARY KEY,
        project_id TEXT NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
        thread_id TEXT,
        json TEXT NOT NULL,
        created_ms INTEGER NOT NULL,
        updated_ms INTEGER NOT NULL
    );
    CREATE INDEX drafts_by_project ON drafts (project_id);
    ",
    // 8: where each chat's agent stands in its child's records when the chat was saved, so a
    // later core rebuilds the chat from the records after that point
    "
    ALTER TABLE thread_state ADD COLUMN agent_key TEXT;
    ALTER TABLE thread_state ADD COLUMN tape_seq INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE thread_state ADD COLUMN tape_out INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE thread_state ADD COLUMN tape_writes INTEGER NOT NULL DEFAULT 0;
    ",
    // 9: the issues a session works on after the first, which stays in `issue_json`
    "
    ALTER TABLE sessions ADD COLUMN more_issues_json TEXT;
    ",
    // 10: the iPhones paired with this PC, whose keys are kept in `phone.keys`, and what each
    // answer sent from one came to, so one that arrives twice is given once
    "
    CREATE TABLE phones (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        app_json TEXT NOT NULL,
        push_json TEXT NOT NULL,
        paired_ms INTEGER NOT NULL,
        last_seen_ms INTEGER,
        told_json TEXT
    );
    CREATE TABLE phone_sends (
        id TEXT PRIMARY KEY,
        result_json TEXT NOT NULL,
        at_ms INTEGER NOT NULL
    );
    ",
    // 11: the browser's history, one row per page, its bookmarks, and the downloads that ended
    "
    CREATE TABLE page_visits (
        url TEXT PRIMARY KEY,
        title TEXT NOT NULL,
        visits INTEGER NOT NULL,
        visited_ms INTEGER NOT NULL
    );
    CREATE INDEX page_visits_by_time ON page_visits (visited_ms);
    CREATE TABLE bookmarks (
        url TEXT PRIMARY KEY,
        title TEXT NOT NULL,
        created_ms INTEGER NOT NULL
    );
    CREATE TABLE downloads (
        id TEXT PRIMARY KEY,
        url TEXT NOT NULL,
        path TEXT NOT NULL,
        started_ms INTEGER NOT NULL,
        state TEXT NOT NULL
    );
    ",
    // 12: the folders a session made, which go with it, and whether it was found safe to remove
    "
    CREATE TABLE session_made (
        session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
        kind TEXT NOT NULL,
        path TEXT NOT NULL,
        made_ms INTEGER NOT NULL,
        PRIMARY KEY (session_id, path)
    );
    ALTER TABLE sessions ADD COLUMN safe_to_remove INTEGER NOT NULL DEFAULT 0;
    ",
];

/// Brings the database up to the latest schema; returns how many migrations ran.
pub(crate) fn migrate(db: &mut Connection) -> anyhow::Result<usize> {
    let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let current = usize::try_from(version).context("the schema version is negative")?;
    anyhow::ensure!(
        current <= MIGRATIONS.len(),
        "the database was written by a newer Feresa (schema {current}; this build knows up to {})",
        MIGRATIONS.len()
    );
    for (index, script) in MIGRATIONS.iter().enumerate().skip(current) {
        let next = index + 1;
        let tx = db.transaction()?;
        tx.execute_batch(script)
            .with_context(|| format!("migrating the database to schema {next}"))?;
        tx.pragma_update(None, "user_version", next as i64)?;
        tx.commit()?;
    }
    Ok(MIGRATIONS.len() - current)
}
