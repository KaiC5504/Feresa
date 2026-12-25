//! Snapshots of `feresa.db` in a folder beside the data folder, and putting the newest good one
//! back when the database is gone.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, bail, ensure};
use rusqlite::backup::{Backup, StepResult};
use rusqlite::{Connection, OpenFlags};

/// The newest snapshots are always kept, however close together.
const KEEP_NEWEST: usize = 20;
/// Beyond those, the newest snapshot of each of this many days, today included.
const KEEP_DAYS: i64 = 14;
const DAY: i64 = 24 * 60 * 60;
/// A temp file this old was left by a snapshot that never finished.
const STALE_TEMP: Duration = Duration::from_secs(60 * 60);
const PREFIX: &str = "feresa-";
/// Names carry UTC time, so they sort by time whatever the clock's zone or summer time does.
const SUFFIX: &str = "Z.db";

/// A snapshot in the backup folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub path: PathBuf,
    /// Seconds since 1970, UTC, from its name.
    pub made: i64,
}

/// The snapshot put in place of a missing database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restored {
    pub from: PathBuf,
    pub made_ms: i64,
}

/// Copies the database `db` holds into `dir` with SQLite's online backup, under a temp name that
/// is renamed only once the copy is whole, then deletes what retention no longer keeps.
pub fn snapshot(db: &Connection, dir: &Path) -> anyhow::Result<PathBuf> {
    snapshot_at(db, dir, unix_secs(SystemTime::now()))
}

fn snapshot_at(db: &Connection, dir: &Path, now: i64) -> anyhow::Result<PathBuf> {
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    // A name taken this second moves on to the next free one: a rename would replace it, and
    // the one it replaced may be the copy from before a migration.
    let mut made = now;
    while dir.join(name_of(made)).try_exists()? {
        made += 1;
    }
    let name = name_of(made);
    let path = dir.join(&name);
    let temp = dir.join(format!("{name}.{}.tmp", std::process::id()));
    let written = copy_into(db, &temp).and_then(|()| {
        fs::rename(&temp, &path).with_context(|| format!("renaming {} into place", temp.display()))
    });
    if let Err(err) = written {
        let _ = fs::remove_file(&temp);
        return Err(err);
    }
    if let Err(err) = prune(dir, now) {
        tracing::warn!("cannot clear old backups from {}: {err}", dir.display());
    }
    Ok(path)
}

/// Snapshots the database file at `db_path` through a connection of its own, which never
/// creates the file: a missing database is an error.
pub fn snapshot_file(db_path: &Path, dir: &Path) -> anyhow::Result<PathBuf> {
    let db = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(Duration::from_secs(5))?;
    snapshot(&db, dir)
}

pub(crate) fn copy_into(db: &Connection, temp: &Path) -> anyhow::Result<()> {
    let mut copy =
        Connection::open(temp).with_context(|| format!("creating {}", temp.display()))?;
    // The whole file is synced once at the end instead.
    copy.pragma_update(None, "synchronous", "OFF")?;
    {
        let backup = Backup::new(db, &mut copy)?;
        let mut waits = 0;
        loop {
            match backup.step(-1)? {
                StepResult::Done => break,
                // Another connection holds the database for a moment.
                _ if waits < 50 => {
                    waits += 1;
                    thread::sleep(Duration::from_millis(100));
                }
                other => bail!("the database stayed busy ({other:?})"),
            }
        }
    }
    // The pages copied carry the live database's WAL mode; a snapshot stands alone as one file.
    let mode: String = copy.query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))?;
    ensure!(
        mode.eq_ignore_ascii_case("delete"),
        "the snapshot stayed in {mode} mode"
    );
    copy.close().map_err(|(_, err)| err)?;
    sync(temp)
}

fn sync(path: &Path) -> anyhow::Result<()> {
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|file| file.sync_all())
        .with_context(|| format!("writing {} to disk", path.display()))
}

/// The snapshots in `dir`, newest first; none when the folder does not exist.
pub fn list(dir: &Path) -> io::Result<Vec<Snapshot>> {
    let entries = match fs::read_dir(dir) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        other => other?,
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry?;
        if let Some(made) = entry.file_name().to_str().and_then(made_at) {
            found.push(Snapshot {
                path: entry.path(),
                made,
            });
        }
    }
    found.sort_by(|a, b| b.made.cmp(&a.made).then_with(|| b.path.cmp(&a.path)));
    Ok(found)
}

/// Puts the newest snapshot in `dir` that passes the check in place as `db_path`, trying older
/// ones when it does not. `None` when no snapshot could be used.
pub fn restore(db_path: &Path, dir: &Path) -> anyhow::Result<Option<Restored>> {
    let snapshots =
        list(dir).with_context(|| format!("reading the backups in {}", dir.display()))?;
    for snapshot in snapshots {
        match put_back(&snapshot.path, db_path) {
            Ok(()) => {
                return Ok(Some(Restored {
                    from: snapshot.path,
                    made_ms: snapshot.made * 1000,
                }));
            }
            Err(err) => tracing::error!(
                "the backup {} cannot be used: {err:#}",
                snapshot.path.display()
            ),
        }
    }
    Ok(None)
}

fn put_back(snapshot: &Path, db_path: &Path) -> anyhow::Result<()> {
    let temp = beside(db_path, ".restoring");
    let placed = (|| {
        fs::copy(snapshot, &temp).with_context(|| format!("copying to {}", temp.display()))?;
        check(&temp)?;
        sync(&temp)?;
        // The log and index of the database that went would be read into this one and spoil it.
        for leftover in ["-wal", "-shm"] {
            let path = beside(db_path, leftover);
            if path.try_exists()? {
                fs::rename(&path, beside(&path, ".orphaned"))
                    .with_context(|| format!("moving {} aside", path.display()))?;
            }
        }
        // A rename would replace a database that appeared meanwhile.
        ensure!(!db_path.try_exists()?, "{} is back", db_path.display());
        fs::rename(&temp, db_path)
            .with_context(|| format!("renaming {} into place", temp.display()))
    })();
    if placed.is_err() {
        let _ = fs::remove_file(&temp);
    }
    placed
}

/// Opens and passes SQLite's quick check, and holds a Feresa schema. Opened for writing, so a
/// snapshot in WAL mode opens too; this is a throwaway copy.
fn check(path: &Path) -> anyhow::Result<()> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let verdict: String = db.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
    ensure!(verdict == "ok", "it fails SQLite's quick check: {verdict}");
    let schema: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    ensure!(schema > 0, "it holds no Feresa data");
    Ok(())
}

fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(suffix);
    PathBuf::from(name)
}

fn unix_secs(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}

/// `feresa-20261220-155615Z.db`.
fn name_of(secs: i64) -> String {
    let (year, month, day) = civil_from_days(secs.div_euclid(DAY));
    let time = secs.rem_euclid(DAY);
    format!(
        "{PREFIX}{year:04}{month:02}{day:02}-{:02}{:02}{:02}{SUFFIX}",
        time / 3600,
        time / 60 % 60,
        time % 60
    )
}

fn made_at(name: &str) -> Option<i64> {
    let (date, time) = name
        .strip_prefix(PREFIX)?
        .strip_suffix(SUFFIX)?
        .split_once('-')?;
    let digits = |text: &str, len: usize| {
        (text.len() == len && text.bytes().all(|b| b.is_ascii_digit())).then_some(())
    };
    digits(date, 8)?;
    digits(time, 6)?;
    let number = |text: &str| text.parse::<i64>().ok();
    let (year, month, day) = (
        number(&date[..4])?,
        number(&date[4..6])?,
        number(&date[6..])?,
    );
    let (hour, minute, second) = (
        number(&time[..2])?,
        number(&time[2..4])?,
        number(&time[4..])?,
    );
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    Some(days_from_civil(year, month, day) * DAY + hour * 3600 + minute * 60 + second)
}

/// Days since 1970-01-01 of a date in the proleptic Gregorian calendar (Howard Hinnant's
/// `days_from_civil`).
pub(crate) fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The inverse of `days_from_civil`.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Which of the snapshots made at `made` (newest first) retention keeps.
fn kept(made: &[i64], now: i64) -> Vec<bool> {
    let today = now.div_euclid(DAY);
    let mut days = HashSet::new();
    made.iter()
        .enumerate()
        .map(|(index, made)| {
            let day = made.div_euclid(DAY);
            // Worked out for every snapshot, so a day's newest is found even among the newest few.
            let newest_of_its_day = (0..KEEP_DAYS).contains(&(today - day)) && days.insert(day);
            index < KEEP_NEWEST || newest_of_its_day
        })
        .collect()
}

fn prune(dir: &Path, now: i64) -> io::Result<()> {
    let snapshots = list(dir)?;
    let made: Vec<i64> = snapshots.iter().map(|s| s.made).collect();
    for (snapshot, keep) in snapshots.iter().zip(kept(&made, now)) {
        if !keep {
            fs::remove_file(&snapshot.path)?;
        }
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(PREFIX) || !name.ends_with(".tmp") {
            continue;
        }
        let age = entry.metadata()?.modified()?.elapsed();
        if age.is_ok_and(|age| age > STALE_TEMP) {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    const DAY: i64 = 24 * 60 * 60;
    /// 2026-12-20 15:56:15 UTC.
    const NOW: i64 = 1_797_782_175;

    fn database(path: &Path, projects: &[&str]) {
        let db = Connection::open(path).unwrap();
        db.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))
            .unwrap();
        db.execute_batch("CREATE TABLE projects (name TEXT); PRAGMA user_version = 1;")
            .unwrap();
        for name in projects {
            db.execute("INSERT INTO projects (name) VALUES (?1)", [name])
                .unwrap();
        }
    }

    fn projects(path: &Path) -> Vec<String> {
        let db = Connection::open(path).unwrap();
        db.prepare("SELECT name FROM projects ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn names_sort_by_time_and_read_back() {
        assert_eq!(name_of(NOW), "feresa-20261220-155615Z.db");
        assert_eq!(made_at("feresa-20261220-155615Z.db"), Some(NOW));
        assert_eq!(name_of(0), "feresa-19700101-000000Z.db");
        assert_eq!(made_at(&name_of(NOW - 400 * DAY)), Some(NOW - 400 * DAY));
        assert!(name_of(NOW - 1) < name_of(NOW));
        assert!(name_of(NOW - DAY) < name_of(NOW - 1));
        for other in [
            "feresa.db",
            "feresa-20261220-155615Z.db.1234.tmp",
            "feresa-20261220-155615.db",
            "feresa-2026122-155615Z.db",
            "feresa-20261320-155615Z.db",
            "feresa-20261220-15561xZ.db",
            "notes.txt",
        ] {
            assert_eq!(made_at(other), None, "{other}");
        }
    }

    #[test]
    fn retention_keeps_the_newest_twenty_and_the_newest_of_each_of_the_last_fourteen_days() {
        // Newest first: 25 snapshots a minute apart today, then two a day for the 20 days before.
        let mut made: Vec<i64> = (0..25).map(|m| NOW - m * 60).collect();
        for day in 1..=20 {
            made.push(NOW - day * DAY - 60);
            made.push(NOW - day * DAY - 120);
        }
        let keep = kept(&made, NOW);
        assert!(keep[..20].iter().all(|&k| k), "the newest twenty stay");
        assert!(
            !keep[20..25].iter().any(|&k| k),
            "today already has one kept"
        );
        for day in 1..=20usize {
            let (newest, older) = (keep[25 + 2 * (day - 1)], keep[26 + 2 * (day - 1)]);
            assert_eq!(newest, day < 14, "day {day}");
            assert!(!older, "day {day}: only the newest of a day stays");
        }
    }

    #[test]
    fn a_few_snapshots_are_all_kept() {
        assert_eq!(kept(&[NOW, NOW - 30 * DAY], NOW), [true, true]);
        assert_eq!(kept(&[], NOW), Vec::<bool>::new());
    }

    #[test]
    fn pruning_deletes_only_snapshots_retention_does_not_keep() {
        let dir = tempfile::tempdir().unwrap();
        let mut expected = Vec::new();
        for n in 0..22 {
            let name = name_of(NOW - n * 60);
            fs::write(dir.path().join(&name), "db").unwrap();
            if n < 20 {
                expected.push(name);
            }
        }
        let old = name_of(NOW - 40 * DAY);
        fs::write(dir.path().join(&old), "db").unwrap();
        for other in ["notes.txt", "feresa.db"] {
            fs::write(dir.path().join(other), "keep").unwrap();
            expected.push(other.into());
        }
        expected.sort();

        prune(dir.path(), NOW).unwrap();
        assert_eq!(names(dir.path()), expected);
    }

    #[test]
    fn a_snapshot_is_one_complete_file_that_opens_on_its_own() {
        let data = tempfile::tempdir().unwrap();
        let backups = tempfile::tempdir().unwrap();
        let db_path = data.path().join("feresa.db");
        database(&db_path, &["a", "b"]);
        let live = Connection::open(&db_path).unwrap();

        let path = snapshot(&live, backups.path()).unwrap();
        assert_eq!(
            names(backups.path()),
            [path.file_name().unwrap().to_string_lossy()]
        );
        assert!(made_at(&path.file_name().unwrap().to_string_lossy()).is_some());
        let copy =
            Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let mode: String = copy
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode, "delete");
        drop(copy);
        assert_eq!(projects(&path), ["a", "b"]);
    }

    #[test]
    fn snapshots_in_the_same_second_never_replace_each_other() {
        let data = tempfile::tempdir().unwrap();
        let backups = tempfile::tempdir().unwrap();
        let db_path = data.path().join("feresa.db");
        database(&db_path, &["before"]);
        let live = Connection::open(&db_path).unwrap();
        let first = snapshot_at(&live, backups.path(), NOW).unwrap();
        live.execute("INSERT INTO projects (name) VALUES ('after')", [])
            .unwrap();
        let second = snapshot_at(&live, backups.path(), NOW).unwrap();

        assert_eq!(first, backups.path().join(name_of(NOW)));
        assert_eq!(second, backups.path().join(name_of(NOW + 1)));
        assert_eq!(projects(&first), ["before"]);
        assert_eq!(projects(&second), ["after", "before"]);
    }

    #[test]
    fn a_file_snapshot_never_makes_a_missing_database() {
        let data = tempfile::tempdir().unwrap();
        let backups = tempfile::tempdir().unwrap();
        let db_path = data.path().join("feresa.db");
        assert!(snapshot_file(&db_path, backups.path()).is_err());
        assert!(!db_path.exists());
        assert!(names(backups.path()).is_empty());

        database(&db_path, &["kept"]);
        let path = snapshot_file(&db_path, backups.path()).unwrap();
        assert_eq!(projects(&path), ["kept"]);
    }

    #[test]
    fn restore_puts_back_the_newest_snapshot_that_passes_the_check() {
        let data = tempfile::tempdir().unwrap();
        let backups = tempfile::tempdir().unwrap();
        let older = backups.path().join(name_of(NOW - DAY));
        database(&older, &["older"]);
        let newer = backups.path().join(name_of(NOW - 60));
        database(&newer, &["newer"]);
        fs::write(backups.path().join(name_of(NOW)), "not a database at all").unwrap();
        let db_path = data.path().join("feresa.db");
        // Left by the database that went; read into the restored one it would spoil it.
        fs::write(data.path().join("feresa.db-wal"), "stale").unwrap();

        let restored = restore(&db_path, backups.path()).unwrap().unwrap();
        assert_eq!(
            restored,
            Restored {
                from: newer.clone(),
                made_ms: (NOW - 60) * 1000,
            }
        );
        assert_eq!(projects(&db_path), ["newer"]);
        assert!(!data.path().join("feresa.db-wal").exists());
        assert!(newer.exists(), "the snapshot itself stays");
        assert!(!data.path().join("feresa.db.restoring").exists());
    }

    #[test]
    fn restore_with_no_usable_snapshot_puts_nothing_in_place() {
        let data = tempfile::tempdir().unwrap();
        let db_path = data.path().join("feresa.db");
        let missing = data.path().join("no backups here");
        assert_eq!(restore(&db_path, &missing).unwrap(), None);

        let backups = tempfile::tempdir().unwrap();
        fs::write(backups.path().join(name_of(NOW)), "").unwrap();
        assert_eq!(restore(&db_path, backups.path()).unwrap(), None);
        assert!(!db_path.exists());
    }
}
