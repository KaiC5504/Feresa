use rusqlite::Connection;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// `None` when nothing is stored under `key`.
pub fn get<T: DeserializeOwned>(db: &Connection, key: &str) -> anyhow::Result<Option<T>> {
    super::json(db, "SELECT json FROM prefs WHERE key = ?1", [key])
}

pub fn set<T: Serialize>(db: &Connection, key: &str, value: &T) -> anyhow::Result<()> {
    let json = serde_json::to_string(value)?;
    db.prepare_cached(
        "INSERT INTO prefs (key, json) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET json = excluded.json",
    )?
    .execute([key, &json])?;
    Ok(())
}

/// Removes every key that begins with `prefix`.
pub fn remove_all(db: &Connection, prefix: &str) -> anyhow::Result<()> {
    db.execute(
        "DELETE FROM prefs WHERE substr(key, 1, length(?1)) = ?1",
        [prefix],
    )?;
    Ok(())
}

pub fn remove(db: &Connection, key: &str) -> anyhow::Result<()> {
    db.execute("DELETE FROM prefs WHERE key = ?1", [key])?;
    Ok(())
}
