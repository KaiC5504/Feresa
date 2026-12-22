use std::net::SocketAddr;

use feresa_protocol::DeviceId;
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::from_sql_json;

const SELECT: &str = "SELECT id, name, addresses_json, last_seen_ms, paired_ms FROM devices";

#[derive(Debug, Clone, PartialEq)]
pub struct PairedDevice {
    pub id: DeviceId,
    pub name: String,
    /// Where it was last reached.
    pub addresses: Vec<SocketAddr>,
    pub last_seen_ms: Option<i64>,
    pub paired_ms: i64,
}

/// In the order they were paired.
pub fn list(db: &Connection) -> anyhow::Result<Vec<PairedDevice>> {
    let mut statement = db.prepare_cached(&format!("{SELECT} ORDER BY paired_ms, id"))?;
    let devices = statement
        .query_map([], from_row)?
        .collect::<Result<_, _>>()?;
    Ok(devices)
}

pub fn get(db: &Connection, id: &DeviceId) -> anyhow::Result<Option<PairedDevice>> {
    let mut statement = db.prepare_cached(&format!("{SELECT} WHERE id = ?1"))?;
    Ok(statement.query_row([&id.0], from_row).optional()?)
}

pub fn upsert(db: &Connection, device: &PairedDevice) -> anyhow::Result<()> {
    db.execute(
        "INSERT INTO devices (id, name, addresses_json, last_seen_ms, paired_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (id) DO UPDATE SET name = excluded.name,
             addresses_json = excluded.addresses_json, last_seen_ms = excluded.last_seen_ms,
             paired_ms = excluded.paired_ms",
        params![
            device.id.0,
            device.name,
            serde_json::to_string(&device.addresses)?,
            device.last_seen_ms,
            device.paired_ms
        ],
    )?;
    Ok(())
}

/// `None` when there is no such device.
pub fn rename(db: &Connection, id: &DeviceId, name: &str) -> anyhow::Result<Option<PairedDevice>> {
    db.execute(
        "UPDATE devices SET name = ?2 WHERE id = ?1",
        params![id.0, name],
    )?;
    get(db, id)
}

/// `false` when there is no such device.
pub fn remove(db: &Connection, id: &DeviceId) -> anyhow::Result<bool> {
    Ok(db.execute("DELETE FROM devices WHERE id = ?1", [&id.0])? == 1)
}

/// Records when and where the device was reached; with no address given, the last known ones
/// stay. `false` when there is no such device.
pub fn seen(
    db: &Connection,
    id: &DeviceId,
    addresses: &[SocketAddr],
    at_ms: i64,
) -> anyhow::Result<bool> {
    let addresses = if addresses.is_empty() {
        None
    } else {
        Some(serde_json::to_string(addresses)?)
    };
    let changed = db.execute(
        "UPDATE devices SET addresses_json = coalesce(?2, addresses_json), last_seen_ms = ?3
         WHERE id = ?1",
        params![id.0, addresses, at_ms],
    )?;
    Ok(changed == 1)
}

fn from_row(row: &Row) -> rusqlite::Result<PairedDevice> {
    let addresses: String = row.get(2)?;
    Ok(PairedDevice {
        id: DeviceId(row.get(0)?),
        name: row.get(1)?,
        addresses: from_sql_json(2, &addresses)?,
        last_seen_ms: row.get(3)?,
        paired_ms: row.get(4)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing;

    fn laptop() -> PairedDevice {
        PairedDevice {
            id: DeviceId("ab12".into()),
            name: "Laptop".into(),
            addresses: vec!["192.168.1.20:4433".parse().unwrap()],
            last_seen_ms: None,
            paired_ms: 5,
        }
    }

    #[test]
    fn a_paired_device_is_kept_renamed_seen_and_removed() {
        let db = testing::db();
        let mut laptop = laptop();
        upsert(&db, &laptop).unwrap();
        assert_eq!(list(&db).unwrap(), [laptop.clone()]);

        laptop.name = "Travel".into();
        assert_eq!(
            rename(&db, &laptop.id, "Travel").unwrap(),
            Some(laptop.clone())
        );
        laptop.addresses = vec!["[fe80::1]:9".parse().unwrap()];
        laptop.last_seen_ms = Some(70);
        assert!(seen(&db, &laptop.id, &laptop.addresses, 70).unwrap());
        assert_eq!(get(&db, &laptop.id).unwrap(), Some(laptop.clone()));

        assert!(remove(&db, &laptop.id).unwrap());
        assert_eq!(get(&db, &laptop.id).unwrap(), None);
        assert!(!remove(&db, &laptop.id).unwrap());
        assert!(!seen(&db, &laptop.id, &[], 80).unwrap());
        assert_eq!(rename(&db, &laptop.id, "Gone").unwrap(), None);
    }

    #[test]
    fn pairing_again_replaces_what_was_known() {
        let db = testing::db();
        upsert(&db, &laptop()).unwrap();
        let again = PairedDevice {
            name: "Laptop 2".into(),
            addresses: Vec::new(),
            last_seen_ms: Some(9),
            paired_ms: 9,
            ..laptop()
        };
        upsert(&db, &again).unwrap();
        assert_eq!(list(&db).unwrap(), [again]);
    }

    #[test]
    fn a_device_seen_at_no_address_keeps_its_last_known_ones() {
        let db = testing::db();
        upsert(&db, &laptop()).unwrap();
        assert!(seen(&db, &laptop().id, &[], 70).unwrap());
        let known = get(&db, &laptop().id).unwrap().unwrap();
        assert_eq!(known.addresses, laptop().addresses);
        assert_eq!(known.last_seen_ms, Some(70));
    }
}
