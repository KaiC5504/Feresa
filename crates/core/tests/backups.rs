use std::path::Path;

use feresa_core::store::Store;
use feresa_core::store::migrations::MIGRATIONS;
use feresa_core::{CoreConfig, Stop, backup, base_router, start};
use rusqlite::Connection;

fn notice(id: &str, kind: &str, text: &str) -> String {
    serde_json::json!({"id": id, "at_ms": 1, "body": {"type": "notice", "kind": kind, "text": text}})
        .to_string()
}

fn said(id: &str, text: &str) -> String {
    serde_json::json!({"id": id, "at_ms": 1, "body": {"type": "assistant_text", "text": text, "streaming": false}})
        .to_string()
}

/// A database as the build before Remote Control's notices left the chat wrote it: schema 4,
/// with one chat holding those notices among its other items.
fn schema_4_database(path: &Path) {
    let db = Connection::open(path).unwrap();
    db.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))
        .unwrap();
    for (index, script) in MIGRATIONS[..4].iter().enumerate() {
        db.execute_batch(script).unwrap();
        db.pragma_update(None, "user_version", index as i64 + 1)
            .unwrap();
    }
    db.execute_batch(
        "INSERT INTO projects VALUES ('p', 'app', 'C:\\app', 'c:\\app', 0, NULL, NULL, 0);
         INSERT INTO sessions (id, project_id, title, workdir, created_ms, updated_ms)
             VALUES ('s', 'p', 'Session', 'C:\\app', 0, 0);
         INSERT INTO threads (id, session_id, agent, title, status, created_ms, updated_ms)
             VALUES ('t', 's', 'claude', 'Chat', 'idle', 0, 0);",
    )
    .unwrap();
    let items = [
        said("a", "first"),
        notice(
            "rc-on",
            "info",
            "Remote Control is on. Open it in the Claude app on your phone: https://claude.ai/code/session_x",
        ),
        said("b", "Remote Control is on."),
        notice("rc-off", "info", "Remote Control is off."),
        notice("other", "info", "Something else happened."),
        notice("rc-bare", "info", "Remote Control is on."),
        notice(
            "refused",
            "error",
            "Remote Control cannot be enabled from inside a remote session",
        ),
        said("c", "last"),
    ];
    for (pos, json) in items.iter().enumerate() {
        let id: serde_json::Value = serde_json::from_str(json).unwrap();
        db.execute(
            "INSERT INTO items (thread_id, item_id, pos, json) VALUES ('t', ?1, ?2, ?3)",
            rusqlite::params![id["id"].as_str().unwrap(), pos as i64, json],
        )
        .unwrap();
    }
}

fn schema_and_items(path: &Path) -> (i64, Vec<(String, i64)>) {
    let db = Connection::open(path).unwrap();
    let schema = db
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    let items = db
        .prepare("SELECT item_id, pos FROM items WHERE thread_id = 't' ORDER BY pos")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    (schema, items)
}

fn ids(items: &[(String, i64)]) -> Vec<&str> {
    items.iter().map(|(id, _)| id.as_str()).collect()
}

#[tokio::test]
async fn a_migration_runs_only_after_the_database_is_backed_up() {
    let data = feresa_testing::tempdir().unwrap();
    let backups = feresa_testing::tempdir().unwrap();
    let db_path = data.path().join("feresa.db");
    schema_4_database(&db_path);

    let store = Store::open(&db_path, Some(backups.path().to_path_buf())).unwrap();
    drop(store);

    let snapshots = backup::list(backups.path()).unwrap();
    assert_eq!(snapshots.len(), 1);
    let (schema, items) = schema_and_items(&snapshots[0].path);
    assert_eq!(
        schema, 4,
        "the backup holds the database as it was before the migration"
    );
    assert_eq!(items.len(), 8);

    let (schema, items) = schema_and_items(&db_path);
    assert_eq!(schema, MIGRATIONS.len() as i64);
    // Remote Control's on and off notices are gone; every other item stays, in order, numbered
    // from 0 again so the next item saved lands after them.
    assert_eq!(ids(&items), ["a", "b", "other", "refused", "c"]);
    assert_eq!(
        items.iter().map(|(_, pos)| *pos).collect::<Vec<_>>(),
        [0, 1, 2, 3, 4]
    );
}

#[tokio::test]
async fn a_database_opened_without_a_backup_folder_makes_no_backups() {
    let data = feresa_testing::tempdir().unwrap();
    let db_path = data.path().join("feresa.db");
    schema_4_database(&db_path);
    let store = Store::open(&db_path, None).unwrap();
    assert_eq!(store.back_up().await, None);
    let (schema, _) = schema_and_items(&db_path);
    assert_eq!(schema, MIGRATIONS.len() as i64);
}

#[tokio::test]
async fn an_unchanged_database_is_not_backed_up_again() {
    let data = feresa_testing::tempdir().unwrap();
    let backups = feresa_testing::tempdir().unwrap();
    let store = Store::open(
        &data.path().join("feresa.db"),
        Some(backups.path().to_path_buf()),
    )
    .unwrap();
    // A new database holds nothing worth a copy.
    assert!(backup::list(backups.path()).unwrap().is_empty());
    assert_eq!(store.back_up().await, None);

    store
        .call(|db| Ok(db.execute("INSERT INTO prefs (key, json) VALUES ('k', '1')", [])?))
        .await
        .unwrap();
    let made = store
        .back_up()
        .await
        .expect("a changed database is backed up");
    assert_eq!(backup::list(backups.path()).unwrap()[0].path, made);
    assert_eq!(store.back_up().await, None);
}

#[tokio::test]
async fn two_backups_asked_for_at_once_make_one() {
    let data = feresa_testing::tempdir().unwrap();
    let backups = feresa_testing::tempdir().unwrap();
    let store = Store::open(
        &data.path().join("feresa.db"),
        Some(backups.path().to_path_buf()),
    )
    .unwrap();
    store
        .call(|db| Ok(db.execute("INSERT INTO prefs (key, json) VALUES ('k', '1')", [])?))
        .await
        .unwrap();
    let made = tokio::join!(store.back_up(), store.back_up());
    assert!(
        matches!(made, (Some(_), None) | (None, Some(_))),
        "{made:?}"
    );
    assert_eq!(backup::list(backups.path()).unwrap().len(), 1);
}

fn junction(link: &Path, target: &Path) {
    let mut mklink = std::process::Command::new("cmd");
    mklink.args(["/c", "mklink", "/J"]).args([link, target]);
    mklink.stdout(std::process::Stdio::null());
    let made = feresa_agents::spawn_alone_std(&mut mklink).unwrap().wait();
    assert!(made.unwrap().success());
}

fn prefs(database: &Path) -> Vec<String> {
    let db = Connection::open(database).unwrap();
    let mut keys = db.prepare("SELECT key FROM prefs ORDER BY key").unwrap();
    let keys = keys.query_map([], |row| row.get(0)).unwrap();
    keys.collect::<Result<_, _>>().unwrap()
}

#[tokio::test]
async fn a_database_whose_folder_went_missing_is_still_backed_up() {
    let real = feresa_testing::tempdir().unwrap();
    let other = feresa_testing::tempdir().unwrap();
    let links = feresa_testing::tempdir().unwrap();
    let backups = feresa_testing::tempdir().unwrap();
    let link = links.path().join("data");
    junction(&link, real.path());
    drop(Store::open(&other.path().join("feresa.db"), None).unwrap());
    let store = Store::open(&link.join("feresa.db"), Some(backups.path().to_path_buf())).unwrap();
    store
        .call(|db| Ok(db.execute("INSERT INTO prefs (key, json) VALUES ('k', '1')", [])?))
        .await
        .unwrap();
    std::fs::remove_dir(&link).unwrap();
    assert_eq!(prefs(&store.back_up().await.unwrap()), ["k"]);

    // Another database where this one was.
    junction(&link, other.path());
    store
        .call(|db| {
            db.execute("INSERT INTO prefs (key, json) VALUES ('l', '1')", [])?;
            // With an empty WAL the other database opens without an error.
            Ok(db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?)
        })
        .await
        .unwrap();
    assert_eq!(prefs(&store.back_up().await.unwrap()), ["k", "l"]);
    std::fs::remove_dir(&link).unwrap();
}

#[tokio::test]
async fn a_start_with_nothing_to_migrate_backs_up_once_it_serves() {
    let data = feresa_testing::tempdir().unwrap();
    let backups = feresa_testing::tempdir().unwrap();
    let db_path = data.path().join("feresa.db");
    drop(Store::open(&db_path, None).unwrap());
    drop(Store::open(&db_path, Some(backups.path().to_path_buf())).unwrap());
    assert!(backup::list(backups.path()).unwrap().is_empty());
    let mut config = CoreConfig::new(data.path().to_path_buf(), true);
    config.backup_dir = Some(backups.path().to_path_buf());
    let running = start(config, base_router()).await.unwrap();
    feresa_testing::until("the backup of the start", || {
        !backup::list(backups.path()).unwrap().is_empty()
    })
    .await;
    running.stop(Stop::Quit).await;
}

#[tokio::test]
async fn a_backup_folder_that_is_a_junction_takes_backups_and_gives_them_back() {
    let root = feresa_testing::tempdir().unwrap();
    let elsewhere = feresa_testing::tempdir().unwrap();
    let (data, backups) = (root.path().join("data"), root.path().join("backups"));
    junction(&backups, elsewhere.path());
    let config = || {
        let mut config = CoreConfig::new(data.clone(), true);
        config.backup_dir = Some(backups.clone());
        config
    };
    let running = start(config(), base_router()).await.unwrap();
    let store = &running.core.store;
    store
        .call(|db| Ok(db.execute("INSERT INTO prefs (key, json) VALUES ('k', '1')", [])?))
        .await
        .unwrap();
    running.stop(Stop::Quit).await;
    let kept = backup::list(elsewhere.path()).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(prefs(&kept[0].path), ["k"]);

    // Windows refuses while the stopped core's last handles are still closing.
    feresa_testing::until("the database deleted", || {
        std::fs::remove_file(data.join("feresa.db")).is_ok()
    })
    .await;
    let running = start(config(), base_router()).await.unwrap();
    assert!(running.core.restored_from_ms.is_some());
    running.stop(Stop::Quit).await;
    std::fs::remove_dir(&backups).unwrap();
}

#[tokio::test]
async fn a_first_run_starts_empty_and_a_clean_stop_backs_up_what_changed() {
    let data = feresa_testing::tempdir().unwrap();
    let backups = feresa_testing::tempdir().unwrap();
    let mut config = CoreConfig::new(data.path().to_path_buf(), true);
    config.backup_dir = Some(backups.path().to_path_buf());
    let running = start(config, base_router()).await.unwrap();
    assert_eq!(running.core.restored_from_ms, None);
    assert!(backup::list(backups.path()).unwrap().is_empty());

    running
        .core
        .store
        .call(|db| Ok(db.execute("INSERT INTO prefs (key, json) VALUES ('k', '1')", [])?))
        .await
        .unwrap();
    running.stop(Stop::Quit).await;

    let snapshots = backup::list(backups.path()).unwrap();
    assert_eq!(snapshots.len(), 1);
    let copy = Connection::open(&snapshots[0].path).unwrap();
    let json: String = copy
        .query_row("SELECT json FROM prefs WHERE key = 'k'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(json, "1");
}
