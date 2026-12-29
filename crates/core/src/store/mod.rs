pub mod browser;
pub mod devices;
pub mod drafts;
pub mod items;
pub mod local_issues;
pub mod made;
pub mod migrations;
pub mod moves;
pub mod once;
pub mod phones;
pub mod prefs;
pub mod projects;
pub mod refused;
pub mod sessions;
pub mod terminals;
pub mod threads;
pub(crate) mod turn;
pub mod work_through;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use rusqlite::types::Type;
use rusqlite::{Connection, OpenFlags, OptionalExtension, Params, Row, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::worktrees::path_key;
use crate::{backup, lock};

/// The SQLite database, `feresa.db` in the data folder.
pub struct Store {
    db: Arc<Mutex<Connection>>,
    backups: Option<Arc<Backups>>,
}

struct Backups {
    dir: PathBuf,
    /// The database once more, for snapshots alone and one at a time. Open from the start: should
    /// the data folder vanish, its path leads nowhere or to another database.
    source: Mutex<Connection>,
    /// The connection's change count at the last snapshot, or `UNSAVED`.
    saved_at: AtomicU64,
}

const UNSAVED: u64 = u64::MAX;

impl Backups {
    /// `None` when nothing changed since the last snapshot.
    fn make(&self, db: &Mutex<Connection>) -> anyhow::Result<Option<PathBuf>> {
        let source = lock(&self.source);
        // Counted before the copy: what changes meanwhile may not be in it.
        let changes = lock(db).total_changes();
        if self.saved_at.load(Ordering::Relaxed) == changes {
            return Ok(None);
        }
        let path = backup::snapshot(&source, &self.dir)?;
        self.saved_at.store(changes, Ordering::Relaxed);
        Ok(Some(path))
    }
}

fn open_again(db_path: &Path) -> anyhow::Result<Connection> {
    let db = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .context("opening the database once more for its backups")?;
    db.busy_timeout(Duration::from_secs(5))?;
    // SQLite opens the files beside the database only with the first read.
    db.query_row("SELECT count(*) FROM sqlite_schema", [], |_| Ok(()))?;
    Ok(db)
}

impl Store {
    /// With a backup folder, a database that already existed is snapshotted before any
    /// migration touches it, so a migration can always be undone. With nothing to migrate the
    /// first `back_up` makes the snapshot, and nobody waits for it.
    pub fn open(db_path: &Path, backup_dir: Option<PathBuf>) -> anyhow::Result<Store> {
        let existed = db_path.exists();
        let mut db =
            Connection::open(db_path).with_context(|| format!("opening {}", db_path.display()))?;
        db.busy_timeout(Duration::from_secs(5))?;
        let mode: String = db.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        anyhow::ensure!(
            mode.eq_ignore_ascii_case("wal"),
            "the database stayed in {mode} mode instead of WAL"
        );
        db.pragma_update(None, "foreign_keys", true)?;
        let backed_up = match &backup_dir {
            Some(dir) if existed && !migrations::is_current(&db)? => {
                match backup::snapshot(&db, dir) {
                    Ok(path) => {
                        tracing::info!(path = %path.display(), "backed up the database");
                        true
                    }
                    Err(err) => {
                        tracing::error!("cannot back up the database before migrating it: {err:#}");
                        false
                    }
                }
            }
            _ => false,
        };
        let migrated = migrations::migrate(&mut db)?;
        create_own_tables(&db)?;
        turn::create_table(&db)?;
        // A new database holds nothing worth a copy yet.
        let saved = !existed || (backed_up && migrated == 0);
        let backups = match backup_dir {
            Some(dir) => Some(Arc::new(Backups {
                dir,
                source: Mutex::new(open_again(db_path)?),
                saved_at: AtomicU64::new(if saved { db.total_changes() } else { UNSAVED }),
            })),
            None => None,
        };
        Ok(Store {
            db: Arc::new(Mutex::new(db)),
            backups,
        })
    }

    /// Whether the database it opened holds something that no snapshot has yet.
    pub(crate) fn opened_unsaved(&self) -> bool {
        let saved_at = |backups: &Arc<Backups>| backups.saved_at.load(Ordering::Relaxed);
        self.backups.as_ref().map(saved_at) == Some(UNSAVED)
    }

    /// Snapshots the database into the backup folder unless nothing changed since the last
    /// snapshot. It reads through a connection of its own, so everything else goes on meanwhile.
    /// Returns the snapshot made; a backup that fails is logged, never passed on, so the core
    /// carries on without it.
    pub async fn back_up(&self) -> Option<PathBuf> {
        let backups = self.backups.as_ref()?;
        let (backups, db) = (backups.clone(), self.db.clone());
        let made = tokio::task::spawn_blocking(move || backups.make(&db))
            .await
            .context("the backup task failed")
            .flatten();
        match made {
            Ok(Some(path)) => {
                tracing::info!(path = %path.display(), "backed up the database");
                Some(path)
            }
            Ok(None) => None,
            Err(err) => {
                tracing::error!("backing up the database failed: {err:#}");
                None
            }
        }
    }

    /// Makes this the one core that writes; whoever wrote before is refused from here on.
    pub(crate) async fn take_turn(&self, db_path: &Path) -> anyhow::Result<()> {
        let path = db_path.to_owned();
        self.call(move |db| {
            db.commit_hook(None::<fn() -> bool>)?;
            turn::take(db, &path)?;
            Ok(())
        })
        .await
    }

    /// Leaves the database to the core `next_pid`: this one writes nothing after it.
    pub(crate) async fn hand_to(&self, next_pid: u32) -> anyhow::Result<()> {
        self.call(move |db| Ok(turn::hand_to(db, next_pid).map(drop)?))
            .await
    }

    /// Runs `f` on the database off the async threads.
    pub async fn call<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Connection) -> anyhow::Result<T> + Send + 'static,
    ) -> anyhow::Result<T> {
        let db = self.db.clone();
        tokio::task::spawn_blocking(move || {
            // A closure that panicked mid-transaction rolled it back as it unwound, so the
            // connection behind a poisoned lock is still sound.
            f(&mut lock(&db))
        })
        .await
        .context("the database task failed")?
    }
}

/// What a core knows beside the database, in tables that only its own connection sees.
pub(crate) fn create_own_tables(db: &Connection) -> rusqlite::Result<()> {
    sessions::create_branch_table(db)?;
    sessions::create_left_active_table(db)?;
    threads::create_background_table(db)
}

/// All that a query finds.
pub(crate) fn rows<T>(
    db: &Connection,
    sql: &str,
    params: impl Params,
    read: impl FnMut(&Row) -> rusqlite::Result<T>,
) -> anyhow::Result<Vec<T>> {
    let mut statement = db.prepare_cached(sql)?;
    let rows = statement.query_map(params, read)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The first row a query finds.
pub(crate) fn row<T>(
    db: &Connection,
    sql: &str,
    params: impl Params,
    read: impl FnOnce(&Row) -> rusqlite::Result<T>,
) -> anyhow::Result<Option<T>> {
    let mut statement = db.prepare_cached(sql)?;
    Ok(statement.query_row(params, read).optional()?)
}

/// A change that nobody asks the number of rows of.
pub(crate) fn exec(db: &Connection, sql: &str, params: impl Params) -> anyhow::Result<()> {
    db.execute(sql, params)?;
    Ok(())
}

/// `rows` where each is one folder.
fn folders(db: &Connection, sql: &str, params: impl Params) -> anyhow::Result<Vec<PathBuf>> {
    rows(db, sql, params, |row| Ok(row.get::<_, String>(0)?.into()))
}

/// Takes a folder out of a table that has it under one spelling or another.
fn forget_folder(db: &Connection, table: &str, folder: &Path) -> anyhow::Result<()> {
    let key = path_key(folder);
    let sql = format!("SELECT DISTINCT path FROM {table}");
    let paths: Vec<String> = rows(db, &sql, [], |row| row.get(0))?;
    for path in paths.iter().filter(|path| path_key(Path::new(path)) == key) {
        db.execute(&format!("DELETE FROM {table} WHERE path = ?1"), [path])?;
    }
    Ok(())
}

/// `rows` of one column with JSON.
fn jsons<T: DeserializeOwned>(
    db: &Connection,
    sql: &str,
    params: impl Params,
) -> anyhow::Result<Vec<T>> {
    let rows = rows(db, sql, params, |row| row.get::<_, String>(0))?;
    rows.iter()
        .map(|json| Ok(serde_json::from_str(json)?))
        .collect()
}

/// `row` of one column with JSON.
fn json<T: DeserializeOwned>(
    db: &Connection,
    sql: &str,
    params: impl Params,
) -> anyhow::Result<Option<T>> {
    let json = row(db, sql, params, |row| row.get::<_, String>(0))?;
    Ok(json.map(|json| serde_json::from_str(&json)).transpose()?)
}

pub(crate) fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

/// Whether `new_id` could have made this. In upper case it would name the same file on Windows
/// while being another id to the database.
pub(crate) fn is_id(id: &str) -> bool {
    uuid::Uuid::try_parse(id).is_ok_and(|uuid| uuid.hyphenated().to_string() == id)
}

/// The lists the sidebar orders, each by a position column of its own.
#[derive(Clone, Copy)]
pub(crate) enum Ordered {
    Projects,
    /// Every project's list of sessions.
    Sessions,
    /// The pinned sessions, which keep an order apart from their projects' lists.
    Pinned,
}

impl Ordered {
    fn table(self) -> &'static str {
        match self {
            Ordered::Projects => "projects",
            Ordered::Sessions | Ordered::Pinned => "sessions",
        }
    }

    fn column(self) -> &'static str {
        match self {
            Ordered::Projects | Ordered::Sessions => "position",
            Ordered::Pinned => "pinned_position",
        }
    }
}

/// The position that puts a new row before every other.
pub(crate) fn first_position(db: &Connection, ordered: Ordered) -> anyhow::Result<i64> {
    let (table, column) = (ordered.table(), ordered.column());
    Ok(db.query_row(
        &format!("SELECT coalesce(min({column}) - 1, 0) FROM {table}"),
        [],
        |row| row.get(0),
    )?)
}

/// Gives `ids` that order in the places they hold among all the rows: the positions they hold,
/// lowest first, go to them in the order given, and every other row keeps its own. Returns the
/// ids whose position changed. Ids not in the table are left out; each id is given once.
pub(crate) fn reorder(
    db: &Connection,
    ordered: Ordered,
    ids: &[String],
) -> anyhow::Result<Vec<String>> {
    let (table, column) = (ordered.table(), ordered.column());
    let mut held: Vec<(String, i64)> = Vec::with_capacity(ids.len());
    let mut select = db.prepare(&format!(
        "SELECT {column} FROM {table} WHERE id = ?1 AND {column} IS NOT NULL"
    ))?;
    for id in ids {
        if let Some(position) = select.query_row([id], |row| row.get(0)).optional()? {
            held.push((id.clone(), position));
        }
    }
    let mut positions: Vec<i64> = held.iter().map(|(_, at)| *at).collect();
    positions.sort_unstable();
    let mut update = db.prepare(&format!("UPDATE {table} SET {column} = ?2 WHERE id = ?1"))?;
    let mut changed = Vec::new();
    for ((id, was), position) in held.into_iter().zip(positions) {
        if was != position {
            update.execute(params![id, position])?;
            changed.push(id);
        }
    }
    Ok(changed)
}

const ID_ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";

/// `prefix` and six lowercase base32 characters, easy for Claude to repeat back.
pub(crate) fn random_id(prefix: &str) -> anyhow::Result<String> {
    let mut bytes = [0u8; 6];
    getrandom::fill(&mut bytes)
        .map_err(|err| anyhow::anyhow!("the system gave no random bytes: {err}"))?;
    let chars = bytes
        .iter()
        .map(|byte| char::from(ID_ALPHABET[usize::from(byte % 32)]));
    Ok(format!("{prefix}{}", chars.collect::<String>()))
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

/// The name an enum has on the wire, which is also how it is stored.
pub(crate) fn sql_name<T: Serialize>(value: &T) -> anyhow::Result<String> {
    match serde_json::to_value(value)? {
        serde_json::Value::String(name) => Ok(name),
        other => anyhow::bail!("{other} is not a plain name"),
    }
}

pub(crate) fn from_sql_name<T: DeserializeOwned>(column: usize, name: &str) -> rusqlite::Result<T> {
    serde_json::from_value(serde_json::Value::String(name.to_owned()))
        .map_err(|err| rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(err)))
}

pub(crate) fn from_sql_json<T: DeserializeOwned>(column: usize, json: &str) -> rusqlite::Result<T> {
    serde_json::from_str(json)
        .map_err(|err| rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(err)))
}

#[cfg(test)]
pub(crate) mod testing {
    use feresa_protocol::Session;
    use rusqlite::Connection;

    use super::sessions::{self, Place};
    use super::{migrations, projects};

    /// An empty database at the latest schema.
    pub fn db() -> Connection {
        let mut db = Connection::open_in_memory().unwrap();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        migrations::migrate(&mut db).unwrap();
        super::create_own_tables(&db).unwrap();
        db
    }

    /// A session in the folder of a project of its own.
    pub fn session(db: &Connection) -> Session {
        let path = format!(r"C:\nowhere\{}", super::new_id());
        let project = projects::insert(
            db,
            projects::NewProject {
                name: "app".into(),
                path_key: path.to_lowercase(),
                path,
                is_git: true,
                github: None,
            },
        )
        .unwrap()
        .unwrap();
        sessions::create(db, &project.id, None, Place::Folder { branch: None })
            .unwrap()
            .unwrap()
    }
}
