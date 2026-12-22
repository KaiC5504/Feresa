//! Which file belongs to which download, for after a restart: the interface keeps the list itself
//! and asks by id.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{fs, io, process};

use serde::{Deserialize, Serialize};

use crate::browser::fetch::patiently;

/// As long as the list itself is kept.
const KEEP_SECONDS: u64 = 90 * 24 * 60 * 60;
const MOST: usize = 1000;
/// Someone who only looks at the file is soon done.
const PATIENCE: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Known {
    pub id: String,
    pub page: String,
    pub path: PathBuf,
    /// The site it was started from, only until it is finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// It was the page itself that went there, and no frame in it.
    #[serde(default)]
    pub is_top: bool,
    /// What there is of it waits in the folder, also for the next start.
    #[serde(default)]
    pub goes_on: bool,
    pub finished: bool,
    #[serde(default)]
    pub at: u64,
}

#[derive(Debug, PartialEq)]
pub enum Change {
    Keep(Known),
    Forget(String),
    /// All but those that go on, and these.
    ForgetEnded(Vec<String>),
}

/// The file, and what is still to be written to it in the order it happened.
pub struct Record {
    file: PathBuf,
    changes: Mutex<Vec<Change>>,
    saving: Mutex<()>,
}

impl Record {
    pub fn new(file: PathBuf) -> Self {
        Self {
            file,
            changes: Mutex::default(),
            saving: Mutex::default(),
        }
    }

    pub fn add(&self, change: Change) {
        lock(&self.changes).push(change);
    }

    /// What could not be written is tried again with the next one.
    pub fn save(&self) -> io::Result<()> {
        let _one = lock(&self.saving);
        let changes = std::mem::take(&mut *lock(&self.changes));
        if changes.is_empty() {
            return Ok(());
        }
        write(&self.file, &changes).inspect_err(|err| {
            eprintln!("the list of downloads could not be saved: {err}");
            lock(&self.changes).splice(0..0, changes);
        })
    }

    pub fn read(&self) -> Vec<Known> {
        let _ = self.save();
        read(&self.file).unwrap_or_default()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An error is not an empty list: the next write would make it one.
fn read(file: &Path) -> io::Result<Vec<Known>> {
    match patiently(PATIENCE, || fs::read(file)) {
        Ok(text) => Ok(serde_json::from_slice(&text).unwrap_or_default()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(err),
    }
}

fn write(file: &Path, changes: &[Change]) -> io::Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_or(0, |since| since.as_secs());
    let mut all = read(file)?;
    let before = all.clone();
    all.retain(|other| now.saturating_sub(other.at) < KEEP_SECONDS);
    for change in changes {
        match change {
            Change::Keep(known) => {
                all.retain(|other| other.id != known.id);
                let mut known = known.clone();
                known.at = now;
                all.push(known);
            }
            Change::Forget(id) => all.retain(|other| other.id != *id),
            Change::ForgetEnded(open) => {
                all.retain(|it| !it.finished && (it.goes_on || open.contains(&it.id)));
            }
        }
    }
    if all == before {
        return Ok(());
    }
    let extra = all.len().saturating_sub(MOST);
    all.drain(..extra);
    // During an update two of them write.
    let temp = file.with_extension(format!("{}.tmp", process::id()));
    fs::write(&temp, serde_json::to_vec(&all)?)?;
    patiently(PATIENCE, || fs::rename(&temp, file)).inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })
}

#[cfg(test)]
mod tests {
    use std::os::windows::fs::OpenOptionsExt;

    use super::*;

    fn known(id: &str, finished: bool) -> Known {
        Known {
            id: id.into(),
            page: "p".into(),
            path: format!(r"C:\{id}.zip").into(),
            from: None,
            is_top: false,
            goes_on: false,
            finished,
            at: 0,
        }
    }

    fn ids(record: &Record) -> Vec<(String, bool)> {
        let all = record.read().into_iter();
        all.map(|it| (it.id, it.finished)).collect()
    }

    #[test]
    fn a_download_is_known_until_it_is_forgotten() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("downloads.json");
        let record = Record::new(file.clone());
        assert_eq!(record.read(), []);
        record.add(Change::Keep(known("a", false)));
        record.add(Change::Keep(known("b", false)));
        record.add(Change::Keep(known("a", true)));
        assert_eq!(ids(&record), [("b".into(), false), ("a".into(), true)]);
        record.add(Change::ForgetEnded(vec!["b".into()]));
        assert_eq!(ids(&record), [("b".into(), false)]);
        record.add(Change::Forget("b".into()));
        assert_eq!(record.read(), []);
        record.add(Change::Keep(known("c", true)));
        record.save().unwrap();
        fs::write(&file, "damaged").unwrap();
        assert_eq!(record.read(), []);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn one_that_cannot_go_on_is_forgotten_with_the_ended_ones() {
        let folder = tempfile::tempdir().unwrap();
        let record = Record::new(folder.path().join("downloads.json"));
        let mut goes_on = known("paused", false);
        goes_on.goes_on = true;
        for known in [known("killed", false), goes_on, known("running", false)] {
            record.add(Change::Keep(known));
        }
        record.add(Change::ForgetEnded(vec!["running".into()]));
        let left = [("paused".into(), false), ("running".into(), false)];
        assert_eq!(ids(&record), left);
    }

    #[test]
    fn a_list_that_cannot_be_read_is_not_written_over() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("downloads.json");
        let record = Record::new(file.clone());
        record.add(Change::Keep(known("a", true)));
        record.save().unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&file)
            .unwrap();
        record.add(Change::Keep(known("b", true)));
        assert!(record.save().is_err(), "whoever cleared it must hear");
        drop(held);
        assert_eq!(ids(&record), [("a".into(), true), ("b".into(), true)]);
    }
}
