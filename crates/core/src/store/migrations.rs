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
    // 13: the paired devices, every attempt to move a session between them, and which device
    // each session runs on; an arriving session has a move before it has a row
    "
    CREATE TABLE devices (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        addresses_json TEXT NOT NULL,
        last_seen_ms INTEGER,
        paired_ms INTEGER NOT NULL,
        kind TEXT NOT NULL DEFAULT 'desktop',
        renamed INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE moves (
        id TEXT PRIMARY KEY,
        session_id TEXT NOT NULL,
        outgoing INTEGER NOT NULL,
        device_id TEXT NOT NULL,
        state TEXT NOT NULL,
        json TEXT NOT NULL,
        created_ms INTEGER NOT NULL,
        updated_ms INTEGER NOT NULL
    );
    ALTER TABLE sessions ADD COLUMN place_json TEXT;
    ALTER TABLE sessions ADD COLUMN epoch INTEGER NOT NULL DEFAULT 0;
    ",
    // 14: the folders a session's Claude was stopped from deleting, or asked the owner about
    "
    CREATE TABLE session_refused (
        session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
        path TEXT NOT NULL,
        PRIMARY KEY (session_id, path)
    );
    ",
    // 15: each project's run through its open issues, and the sessions Claude works in by itself
    "
    CREATE TABLE work_throughs (
        project_id TEXT PRIMARY KEY REFERENCES projects (id) ON DELETE CASCADE,
        json TEXT NOT NULL
    );
    ALTER TABLE sessions ADD COLUMN by_itself INTEGER NOT NULL DEFAULT 0;
    ",
    // 16: the worktree a session in the project's folder works in, and what stays of the ones it
    // left
    "
    ALTER TABLE sessions ADD COLUMN works_in TEXT;
    ALTER TABLE sessions ADD COLUMN left_json TEXT;
    ",
    // 17: what a chat can be taken back to at each message, and the way back from doing so
    "
    CREATE TABLE points (
        thread_id TEXT NOT NULL REFERENCES threads (id) ON DELETE CASCADE,
        item_id TEXT NOT NULL,
        uuid TEXT,
        before_tree TEXT,
        before_head TEXT,
        after_tree TEXT,
        after_head TEXT,
        at_ms INTEGER NOT NULL,
        PRIMARY KEY (thread_id, item_id)
    );
    CREATE TABLE rewinds (
        thread_id TEXT PRIMARY KEY REFERENCES threads (id) ON DELETE CASCADE,
        json TEXT NOT NULL
    );
    ",
    // 18: the SSH host a terminal is on
    "
    ALTER TABLE terminals ADD COLUMN host TEXT;
    ",
    // 19: how far the owner has read each chat, which starts at all of it
    "
    ALTER TABLE threads ADD COLUMN read_ms INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE threads ADD COLUMN read_after TEXT NOT NULL DEFAULT '[]';
    UPDATE threads SET read_ms = CAST(strftime('%s', 'now') AS INTEGER) * 1000;
    ",
    // 20: requests that are done a single time; one without an answer was begun
    "
    CREATE TABLE once (
        id TEXT PRIMARY KEY,
        at_ms INTEGER NOT NULL,
        answer TEXT
    );
    ",
    // 21: issues of projects without a GitHub remote, by the project's folder
    "
    CREATE TABLE local_issues (
        path_key TEXT NOT NULL,
        number INTEGER NOT NULL,
        json TEXT NOT NULL,
        PRIMARY KEY (path_key, number)
    );
    ",
    // 22: what agents may read of others' texts on GitHub, by the repository and the text as it
    // was, what Claude said of one, and the sessions that read one
    "
    CREATE TABLE outside_texts (
        repo TEXT NOT NULL,
        text_id TEXT NOT NULL,
        print TEXT NOT NULL,
        PRIMARY KEY (repo, text_id)
    );
    CREATE TABLE outside_people (
        repo TEXT NOT NULL,
        login TEXT NOT NULL,
        PRIMARY KEY (repo, login)
    );
    CREATE TABLE outside_opinions (
        repo TEXT NOT NULL,
        text_id TEXT NOT NULL,
        print TEXT NOT NULL,
        json TEXT NOT NULL,
        PRIMARY KEY (repo, text_id)
    );
    CREATE TABLE outside_readers (
        session_id TEXT PRIMARY KEY REFERENCES sessions (id) ON DELETE CASCADE
    );
    ",
    // 23: the project that holds the chats without one, what such a chat became, and what its
    // Claude proposed
    "
    ALTER TABLE projects ADD COLUMN chats INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE sessions ADD COLUMN became TEXT;
    ALTER TABLE sessions ADD COLUMN became_ms INTEGER;
    ALTER TABLE sessions ADD COLUMN became_path TEXT;
    CREATE TABLE project_proposals (
        id TEXT PRIMARY KEY,
        thread_id TEXT NOT NULL,
        json TEXT NOT NULL
    );
    ",
    // 24: the code of others' pull requests that a session took in
    "
    CREATE TABLE outside_code (
        session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
        repo TEXT NOT NULL,
        number INTEGER NOT NULL,
        author TEXT NOT NULL,
        head TEXT NOT NULL,
        files TEXT,
        here INTEGER NOT NULL,
        allowed INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (session_id, repo, number)
    );
    ",
    // 25: whose the commits are that no default branch has, `author` being null for the owner's,
    // and the code that a command is about to bring
    "
    CREATE TABLE outside_commits (
        id TEXT PRIMARY KEY,
        repo TEXT NOT NULL,
        number INTEGER NOT NULL,
        author TEXT,
        written TEXT NOT NULL
    ) WITHOUT ROWID;
    CREATE INDEX outside_commits_written ON outside_commits (written);
    CREATE TABLE outside_coming (
        session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
        repo TEXT NOT NULL,
        number INTEGER NOT NULL,
        call TEXT NOT NULL,
        json TEXT NOT NULL,
        PRIMARY KEY (session_id, repo, number)
    );
    ",
    // 26: when the code of others came, in seconds, and what of it was only printed
    "
    ALTER TABLE outside_code ADD COLUMN came_at INTEGER;
    CREATE TABLE outside_printed (
        session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
        repo TEXT NOT NULL,
        number INTEGER NOT NULL,
        json TEXT NOT NULL,
        PRIMARY KEY (session_id, repo, number)
    );
    ",
    // 27: whether a chat was saved with work running in the background. The lists of chats saved
    // before can hold work that ended long ago.
    "
    ALTER TABLE thread_state ADD COLUMN in_background INTEGER NOT NULL DEFAULT 0;
    ",
    // 28: what commands failed on, `project_id` being empty for what is missing on the whole
    // device, and the chats each happened in, which it goes on counting once they are deleted
    "
    CREATE TABLE trips (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        kind TEXT NOT NULL,
        name TEXT NOT NULL,
        project_id TEXT NOT NULL,
        times INTEGER NOT NULL,
        since_ms INTEGER NOT NULL,
        last_ms INTEGER NOT NULL,
        was_listed INTEGER NOT NULL DEFAULT 0,
        UNIQUE (kind, name, project_id)
    );
    CREATE TABLE trip_chats (
        trip_id INTEGER NOT NULL REFERENCES trips (id) ON DELETE CASCADE,
        thread_id TEXT NOT NULL,
        PRIMARY KEY (trip_id, thread_id)
    ) WITHOUT ROWID;
    ",
    // 29: what a session read of others' texts, a line for each. A mark from before has none, and
    // counts for nothing.
    "
    ALTER TABLE outside_readers ADD COLUMN what TEXT;
    ",
    // 30: the commits kept as a stranger's only while GitHub cannot say that they are the owner's,
    // with each pull request that can be in one
    "
    CREATE TABLE outside_undecided (
        id TEXT NOT NULL,
        repo TEXT NOT NULL,
        number INTEGER NOT NULL,
        json TEXT NOT NULL,
        PRIMARY KEY (id, repo, number)
    ) WITHOUT ROWID;
    ",
    // 31: the pull requests Feresa merges by itself, and the commands chats suggested to run after
    // a merge
    "
    CREATE TABLE landings (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        project_id TEXT NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
        json TEXT NOT NULL
    );
    CREATE TABLE after_merge_suggestions (
        id TEXT PRIMARY KEY,
        project_id TEXT NOT NULL REFERENCES projects (id) ON DELETE CASCADE,
        json TEXT NOT NULL
    );
    ",
    // 32: the sessions that fix what commands keep failing on, and what chats are told when one
    // fails on it again
    "
    ALTER TABLE trips ADD COLUMN answer TEXT;
    ALTER TABLE trips ADD COLUMN tried INTEGER NOT NULL DEFAULT 0;
    CREATE TABLE trip_fixes (
        trip_id INTEGER PRIMARY KEY REFERENCES trips (id) ON DELETE CASCADE,
        session_id TEXT NOT NULL,
        fixed_ms INTEGER,
        done TEXT,
        answer TEXT,
        shown INTEGER NOT NULL DEFAULT 1
    );
    CREATE TABLE trip_told (
        trip_id INTEGER NOT NULL REFERENCES trips (id) ON DELETE CASCADE,
        reader TEXT NOT NULL,
        told_ms INTEGER NOT NULL,
        PRIMARY KEY (trip_id, reader)
    ) WITHOUT ROWID;
    ",
    // 33: which Python a library is missing for, `NULL` being `python`, and whether a file was
    // missing in a worktree, which has less than the project's folder
    "
    ALTER TABLE trips ADD COLUMN python TEXT;
    ALTER TABLE trips ADD COLUMN in_worktree INTEGER NOT NULL DEFAULT 0;
    ",
    // 34: what the commands still at work print of others' texts, and the files that hold some
    "
    CREATE TABLE outside_printing (
        session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
        call TEXT NOT NULL,
        json TEXT NOT NULL,
        PRIMARY KEY (session_id, call)
    );
    CREATE TABLE outside_files (
        path TEXT PRIMARY KEY,
        what TEXT NOT NULL,
        at INTEGER NOT NULL
    ) WITHOUT ROWID;
    ",
    // 35: each project's own icon: what names it to phones, the picture for them, and the small one
    // for the window
    "
    CREATE TABLE project_icons (
        project_id TEXT PRIMARY KEY REFERENCES projects (id) ON DELETE CASCADE,
        id TEXT NOT NULL,
        picture BLOB NOT NULL,
        small TEXT NOT NULL
    ) WITHOUT ROWID;
    ",
    // 36: the calls that gave a session's agents what strangers wrote, and the commands of a chat
    // that wait for the owner, with all that is known of them
    "
    CREATE TABLE outside_calls (
        session_id TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
        call TEXT NOT NULL,
        PRIMARY KEY (session_id, call)
    );
    CREATE TABLE outside_held (
        thread_id TEXT PRIMARY KEY REFERENCES threads (id) ON DELETE CASCADE,
        json TEXT NOT NULL
    );
    ",
];

/// The steps after this many only add, so a core that knows at least these can go on with the
/// database as a later one left it: the one before an update does when the new one fails. The
/// database says so itself, in its `application_id`, as that core cannot know the later steps.
const ONLY_ADDED_SINCE: usize = 20;

pub(crate) fn is_current(db: &Connection) -> rusqlite::Result<bool> {
    let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    Ok(version >= MIGRATIONS.len() as i64)
}

/// Brings the database up to the latest schema; returns how many migrations ran.
pub(crate) fn migrate(db: &mut Connection) -> anyhow::Result<usize> {
    let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let current = usize::try_from(version).context("the schema version is negative")?;
    let since: i64 = db.query_row("PRAGMA application_id", [], |row| row.get(0))?;
    if current > MIGRATIONS.len() && (1..=MIGRATIONS.len() as i64).contains(&since) {
        return Ok(0);
    }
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
    if since != ONLY_ADDED_SINCE as i64 {
        db.pragma_update(None, "application_id", ONLY_ADDED_SINCE as i64)?;
    }
    Ok(MIGRATIONS.len() - current)
}

#[cfg(test)]
mod tests {
    use feresa_protocol::{SessionId, SessionPlace, ThreadId};

    use super::*;
    use crate::store::{Store, drafts, sessions, threads};

    #[test]
    fn a_migration_only_adds_so_the_core_before_can_go_on() {
        for script in &MIGRATIONS[ONLY_ADDED_SINCE..] {
            // What goes with its session takes nothing an earlier core knows.
            let script = script.to_uppercase().replace("ON DELETE CASCADE", "");
            for word in [
                "DROP ",
                "RENAME ",
                "DELETE ",
                "UPDATE ",
                "UNIQUE INDEX",
                "TRIGGER",
            ] {
                assert!(!script.contains(word), "{word} in {script}");
            }
        }
    }

    #[test]
    fn a_later_database_opens_only_when_it_says_what_came_after_was_added() {
        let known = MIGRATIONS.len() as i64;
        let mut db = Connection::open_in_memory().unwrap();
        migrate(&mut db).unwrap();
        db.pragma_update(None, "user_version", known + 1).unwrap();
        assert_eq!(migrate(&mut db).unwrap(), 0);
        let schema = |db: &Connection| -> i64 {
            db.query_row("PRAGMA user_version", [], |row| row.get(0))
                .unwrap()
        };
        assert_eq!(schema(&db), known + 1);
        for since in [0, known + 1] {
            db.pragma_update(None, "application_id", since).unwrap();
            let refused = migrate(&mut db).unwrap_err().to_string();
            assert!(refused.contains("newer Feresa"), "{refused}");
        }
    }

    #[tokio::test]
    async fn an_older_database_moves_up_with_every_session_here() {
        for schema in [
            9, 11, 12, 13, 16, 18, 20, 21, 22, 23, 24, 25, 27, 28, 29, 30, 31, 34,
        ] {
            moves_up_from(schema).await;
        }
    }

    async fn moves_up_from(older: usize) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("feresa.db");
        {
            let db = Connection::open(&path).unwrap();
            for (index, script) in MIGRATIONS[..older].iter().enumerate() {
                db.execute_batch(script).unwrap();
                db.pragma_update(None, "user_version", index as i64 + 1)
                    .unwrap();
            }
            db.execute_batch(
                r#"INSERT INTO projects (id, name, path, path_key, is_git, created_ms)
                     VALUES ('p', 'app', 'C:\app', 'c:\app', 1, 0);
                 INSERT INTO sessions (id, project_id, title, workdir, created_ms, updated_ms)
                     VALUES ('a', 'p', 'First', 'C:\app', 0, 0), ('b', 'p', 'Second', 'C:\app', 0, 0);
                 INSERT INTO threads (id, session_id, agent, title, status, created_ms, updated_ms)
                     VALUES ('t', 'a', 'claude', 'Chat', 'running', 0, 0);
                 INSERT INTO drafts VALUES ('d-aaaaaa', 'p', 't',
                     '{"id":"d-aaaaaa","project_id":"p","thread_id":"t","title":"Tick","body":"","labels":[],"assignees":[],"state":"draft","created_ms":0,"updated_ms":0}',
                     0, 0);"#,
            )
            .unwrap();
        }
        let store = Store::open(&path, None).unwrap();
        store
            .call(move |db| {
                let schema: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
                assert_eq!(schema, MIGRATIONS.len() as i64);
                let sessions = sessions::list(db, None)?;
                assert_eq!(
                    sessions.iter().map(|s| &s.title).collect::<Vec<_>>(),
                    ["First", "Second"]
                );
                for session in &sessions {
                    assert_eq!(session.place, SessionPlace::Here);
                    assert_eq!(
                        sessions::place(db, &session.id)?,
                        Some((SessionPlace::Here, 0))
                    );
                    assert!(sessions::runs_here(db, &session.id)?);
                }
                assert!(!sessions::runs_here(db, &SessionId("gone".into()))?);
                assert_eq!(threads::under_way(db)?, [ThreadId("t".into())]);
                let read = threads::get(db, &ThreadId("t".into()))?.and_then(|t| t.read);
                // Step 19 marks the chats that were there as read.
                let marked = read.is_some_and(|read| read.to_ms > 1_700_000_000_000);
                assert_eq!(marked, older < 19);
                assert_eq!(drafts::list(db, &sessions[0].project_id)?.len(), 1);
                Ok(())
            })
            .await
            .unwrap();
    }
}
