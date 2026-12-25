//! Which core may write. Each core that starts takes the next number, and every commit is checked
//! against it, so one that has handed over can never write beside the one after it.

use std::path::Path;
use std::time::Duration;

use anyhow::Context;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

const NUMBER: &str = "SELECT number FROM core_turn";

/// Not a migration: the cores from before it can still open the database.
pub(crate) fn create_table(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS core_turn (
             one INTEGER PRIMARY KEY CHECK (one = 1),
             number INTEGER NOT NULL,
             next_pid INTEGER
         );
         INSERT OR IGNORE INTO core_turn (one, number) VALUES (1, 0);",
    )
}

/// From here on the database is this core's, until another one takes its turn.
pub(super) fn take(db: &mut Connection, path: &Path) -> anyhow::Result<i64> {
    let number: i64 = db.query_row(
        "UPDATE core_turn SET number = number + 1, next_pid = NULL RETURNING number",
        [],
        |row| row.get(0),
    )?;
    let looks = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .context("opening the database a second time")?;
    looks.busy_timeout(Duration::from_secs(5))?;
    // The hook runs with the database's one write lock held, so the number cannot change between
    // the look and the commit. The connection that commits cannot be asked from its own hook.
    db.commit_hook(Some(move || {
        let now = looks
            .prepare_cached(NUMBER)
            .and_then(|mut number_now| number_now.query_row([], |row| row.get::<_, i64>(0)));
        let refused = !matches!(now, Ok(now) if now == number);
        if refused {
            tracing::error!(mine = number, ?now, "this core may not write any more");
        }
        refused
    }))?;
    Ok(number)
}

/// The last thing a core writes: from here on only `next_pid` may take the turn.
pub(super) fn hand_to(db: &Connection, next_pid: u32) -> rusqlite::Result<i64> {
    db.query_row(
        "UPDATE core_turn SET number = number + 1, next_pid = ?1 RETURNING number",
        params![next_pid],
        |row| row.get(0),
    )
}

/// Whom the turn was handed to, if nobody has taken it since.
pub(crate) fn handed_to(path: &Path) -> anyhow::Result<Option<u32>> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(Duration::from_secs(5))?;
    let next = db
        .query_row("SELECT next_pid FROM core_turn", [], |row| row.get(0))
        .optional()?;
    Ok(next.flatten())
}

#[cfg(test)]
mod tests {
    use crate::store::Store;
    use crate::store::turn::handed_to;

    async fn write(store: &Store, what: &'static str) -> anyhow::Result<()> {
        store
            .call(move |db| {
                db.execute("INSERT INTO notes VALUES (?1)", [what])?;
                Ok(())
            })
            .await
    }

    async fn notes(store: &Store) -> Vec<String> {
        store
            .call(|db| {
                let mut all = db.prepare("SELECT what FROM notes ORDER BY rowid")?;
                let all = all.query_map([], |row| row.get(0))?;
                Ok(all.collect::<Result<_, _>>()?)
            })
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_core_whose_turn_is_over_can_write_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let old = Store::open(&path, None).unwrap();
        old.call(|db| Ok(db.execute_batch("CREATE TABLE notes (what TEXT)")?))
            .await
            .unwrap();
        old.take_turn(&path).await.unwrap();
        write(&old, "mine").await.unwrap();

        // Without a turn taken by another, a second connection that writes takes nothing away.
        let next = Store::open(&path, None).unwrap();
        write(&old, "still mine").await.unwrap();

        next.take_turn(&path).await.unwrap();
        write(&next, "theirs").await.unwrap();
        assert!(write(&old, "too late").await.is_err());
        let in_transaction = old.call(|db| {
            let tx = db.transaction()?;
            tx.execute("DELETE FROM notes", [])?;
            Ok(tx.commit()?)
        });
        assert!(in_transaction.await.is_err());
        assert_eq!(notes(&old).await, ["mine", "still mine", "theirs"]);
        write(&next, "theirs again").await.unwrap();
    }

    #[tokio::test]
    async fn one_that_handed_over_writes_nothing_even_before_the_next_begins() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let old = Store::open(&path, None).unwrap();
        old.call(|db| Ok(db.execute_batch("CREATE TABLE notes (what TEXT)")?))
            .await
            .unwrap();
        old.take_turn(&path).await.unwrap();
        assert_eq!(handed_to(&path).unwrap(), None);
        old.hand_to(4242).await.unwrap();
        assert_eq!(handed_to(&path).unwrap(), Some(4242));
        assert!(write(&old, "too late").await.is_err());

        // The one that handed over may take its turn again, when the next one failed.
        old.take_turn(&path).await.unwrap();
        assert_eq!(handed_to(&path).unwrap(), None);
        write(&old, "back").await.unwrap();
        assert_eq!(notes(&old).await, ["back"]);
    }
}
