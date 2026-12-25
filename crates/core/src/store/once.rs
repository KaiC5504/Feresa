//! The requests that must not be done twice, by the id their asker gave them.

use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};

use super::now_ms;

/// Longer than a command on another device runs, whose asker may come back at its end.
const KEPT_FOR: Duration = Duration::from_secs(2 * 24 * 60 * 60);

#[derive(Debug, PartialEq, Eq)]
pub enum Before {
    Never,
    /// Nobody knows how far it came.
    Begun,
    Answered(String),
}

/// What became of the request before. One that is new counts as begun from here on.
pub fn begin(db: &mut Connection, id: &str) -> anyhow::Result<Before> {
    let tx = db.transaction()?;
    let known: Option<Option<String>> = tx
        .query_row("SELECT answer FROM once WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .optional()?;
    let before = match known {
        Some(Some(answer)) => Before::Answered(answer),
        Some(None) => Before::Begun,
        None => {
            let now = now_ms();
            tx.execute(
                "DELETE FROM once WHERE at_ms < ?1",
                [now - KEPT_FOR.as_millis() as i64],
            )?;
            tx.execute(
                "INSERT INTO once (id, at_ms) VALUES (?1, ?2)",
                params![id, now],
            )?;
            Before::Never
        }
    };
    tx.commit()?;
    Ok(before)
}

pub fn answered(db: &Connection, id: &str, answer: &str) -> anyhow::Result<()> {
    db.execute(
        "UPDATE once SET answer = ?2, at_ms = ?3 WHERE id = ?1",
        params![id, answer, now_ms()],
    )?;
    Ok(())
}

/// It was not done after all, and may be asked again.
pub fn forget(db: &Connection, id: &str) -> anyhow::Result<()> {
    db.execute("DELETE FROM once WHERE id = ?1", [id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    #[tokio::test]
    async fn an_old_request_is_forgotten_and_a_late_answer_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("t.db"), None).unwrap();
        store
            .call(|db| {
                for id in ["old", "long"] {
                    assert_eq!(begin(db, id)?, Before::Never);
                }
                let kept = KEPT_FOR.as_millis() as i64;
                db.execute("UPDATE once SET at_ms = at_ms - ?1", [kept + 1])?;
                answered(db, "long", "7")?;
                assert_eq!(begin(db, "new")?, Before::Never);
                assert_eq!(begin(db, "new")?, Before::Begun);
                assert_eq!(begin(db, "long")?, Before::Answered("7".into()));
                assert_eq!(begin(db, "old")?, Before::Never);
                Ok(())
            })
            .await
            .unwrap();
    }
}
