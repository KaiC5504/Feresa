//! The iPhones paired with this PC and what became of the answers and sessions they sent. Their keys are in
//! `phone.keys`, never here.

use anyhow::Context;
use feresa_phone_protocol::{AppInfo, PushSetup};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

const KEEP_SENDS_MS: i64 = 30 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq)]
pub struct Phone {
    /// The phone's public key.
    pub id: String,
    pub name: String,
    pub app: AppInfo,
    pub push: PushSetup,
    pub paired_ms: i64,
    pub last_seen_ms: Option<i64>,
}

/// Oldest first.
pub fn list(db: &Connection) -> anyhow::Result<Vec<Phone>> {
    let mut statement = db.prepare_cached(
        "SELECT id, name, app_json, push_json, paired_ms, last_seen_ms FROM phones
         ORDER BY paired_ms, id",
    )?;
    let mut rows = statement.query([])?;
    let mut phones = Vec::new();
    while let Some(row) = rows.next()? {
        let (app, push): (String, String) = (row.get(2)?, row.get(3)?);
        phones.push(Phone {
            id: row.get(0)?,
            name: row.get(1)?,
            app: serde_json::from_str(&app).context("reading a phone's app")?,
            push: serde_json::from_str(&push).context("reading a phone's push setup")?,
            paired_ms: row.get(4)?,
            last_seen_ms: row.get(5)?,
        });
    }
    Ok(phones)
}

/// Keeps the phone, or what is new about it.
pub fn save(db: &Connection, phone: &Phone) -> anyhow::Result<()> {
    db.execute(
        "INSERT INTO phones (id, name, app_json, push_json, paired_ms, last_seen_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (id) DO UPDATE SET
             name = excluded.name,
             app_json = excluded.app_json,
             push_json = excluded.push_json,
             paired_ms = excluded.paired_ms,
             last_seen_ms = excluded.last_seen_ms",
        params![
            phone.id,
            phone.name,
            serde_json::to_string(&phone.app)?,
            serde_json::to_string(&phone.push)?,
            phone.paired_ms,
            phone.last_seen_ms
        ],
    )?;
    Ok(())
}

pub fn remove(db: &mut Connection, id: &str) -> anyhow::Result<()> {
    let tx = db.transaction()?;
    tx.execute("DELETE FROM phones WHERE id = ?1", [id])?;
    tx.execute(
        "DELETE FROM phone_sends WHERE substr(id, 1, length(?1) + 1) = ?1 || '/'",
        [id],
    )?;
    tx.commit()?;
    Ok(())
}

/// What a phone has been told, as `keep_plan` was given it.
pub fn plan(db: &Connection, id: &str) -> anyhow::Result<Option<String>> {
    let kept = db
        .prepare_cached("SELECT told_json FROM phones WHERE id = ?1")?
        .query_row([id], |row| row.get(0))
        .optional()?;
    Ok(kept.flatten())
}

/// A phone removed meanwhile stays removed.
pub fn keep_plan(db: &Connection, id: &str, json: &str) -> anyhow::Result<()> {
    db.execute(
        "UPDATE phones SET told_json = ?2 WHERE id = ?1",
        params![id, json],
    )?;
    Ok(())
}

/// What was kept under `id`: a phone's id and the one of what it sent, with `/` between.
pub fn sent<T: DeserializeOwned>(db: &Connection, id: &str) -> anyhow::Result<Option<T>> {
    let json: Option<String> = db
        .prepare_cached("SELECT result_json FROM phone_sends WHERE id = ?1")?
        .query_row([id], |row| row.get(0))
        .optional()?;
    json.map(|json| serde_json::from_str(&json).context("reading a kept result"))
        .transpose()
}

/// Keeps a result, and lets go of those older than 30 days.
pub fn keep_sent(
    db: &Connection,
    id: &str,
    result: &impl Serialize,
    now_ms: i64,
) -> anyhow::Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO phone_sends (id, result_json, at_ms) VALUES (?1, ?2, ?3)",
        params![id, serde_json::to_string(result)?, now_ms],
    )?;
    db.execute(
        "DELETE FROM phone_sends WHERE at_ms < ?1",
        [now_ms - KEEP_SENDS_MS],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use feresa_phone_protocol::{Answered, AppleService, AskState};

    use super::*;
    use crate::store::migrations::migrate;

    #[test]
    fn results_are_kept_30_days_and_go_with_their_phone() {
        let mut db = Connection::open_in_memory().unwrap();
        migrate(&mut db).unwrap();
        let phone = Phone {
            id: "one".into(),
            name: "iPhone".into(),
            app: AppInfo {
                bundle_id: "app".into(),
                team_id: "team".into(),
                apple: AppleService::Test,
                version: "1".into(),
            },
            push: PushSetup::default(),
            paired_ms: 1,
            last_seen_ms: None,
        };
        save(&db, &phone).unwrap();
        keep_plan(&db, "one", "told").unwrap();
        let renamed = Phone {
            name: "Mine".into(),
            last_seen_ms: Some(2),
            ..phone
        };
        save(&db, &renamed).unwrap();
        assert_eq!(list(&db).unwrap(), [renamed]);
        assert_eq!(plan(&db, "one").unwrap().as_deref(), Some("told"));
        let result = Answered {
            state: AskState::Allowed,
            yours: true,
        };
        keep_sent(&db, "one/a", &result, 0).unwrap();
        keep_sent(&db, "one/b", &result, KEEP_SENDS_MS).unwrap();
        assert_eq!(sent(&db, "one/a").unwrap(), Some(result.clone()));
        keep_sent(&db, "oneother/c", &result, KEEP_SENDS_MS + 1).unwrap();
        assert_eq!(sent::<Answered>(&db, "one/a").unwrap(), None);
        remove(&mut db, "one").unwrap();
        keep_plan(&db, "one", "late").unwrap();
        assert_eq!(plan(&db, "one").unwrap(), None);
        assert!(list(&db).unwrap().is_empty());
        assert_eq!(sent::<Answered>(&db, "one/b").unwrap(), None);
        assert_eq!(sent(&db, "oneother/c").unwrap(), Some(result));
    }
}
