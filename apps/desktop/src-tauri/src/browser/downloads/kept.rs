//! Which file belongs to which download, for after a restart: the interface keeps the list itself
//! and asks by id.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{fs, io};

use serde::{Deserialize, Serialize};

/// As long as the list itself is kept.
const KEEP_SECONDS: u64 = 90 * 24 * 60 * 60;
const MOST: usize = 1000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Known {
    pub id: String,
    pub page: String,
    pub path: PathBuf,
    /// The site it was started from, only until it is finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub finished: bool,
    #[serde(default)]
    pub at: u64,
}

/// `None` forgets it.
type Change = (String, Option<Known>);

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

    pub fn add(&self, id: String, known: Option<Known>) {
        lock(&self.changes).push((id, known));
    }

    pub fn save(&self) {
        let _one = lock(&self.saving);
        let changes = std::mem::take(&mut *lock(&self.changes));
        if !changes.is_empty()
            && let Err(err) = write(&self.file, changes)
        {
            eprintln!("the list of downloads could not be saved: {err}");
        }
    }

    pub fn read(&self) -> Vec<Known> {
        self.save();
        read(&self.file)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn read(file: &Path) -> Vec<Known> {
    let text = fs::read(file).unwrap_or_default();
    serde_json::from_slice(&text).unwrap_or_default()
}

fn write(file: &Path, changes: Vec<Change>) -> io::Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_or(0, |since| since.as_secs());
    let mut all = read(file);
    let before = all.clone();
    all.retain(|other| now.saturating_sub(other.at) < KEEP_SECONDS);
    for (id, known) in changes {
        all.retain(|other| other.id != id);
        all.extend(known.map(|known| Known { at: now, ..known }));
    }
    if all == before {
        return Ok(());
    }
    let extra = all.len().saturating_sub(MOST);
    all.drain(..extra);
    let temp = file.with_extension("tmp");
    fs::write(&temp, serde_json::to_vec(&all)?)?;
    fs::rename(&temp, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_is_known_until_it_is_forgotten() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("downloads.json");
        let known = |id: &str, finished| Known {
            id: id.into(),
            page: "p".into(),
            path: format!(r"C:\{id}.zip").into(),
            from: None,
            finished,
            at: 0,
        };
        let record = Record::new(file.clone());
        let add = |id: &str, known| record.add(id.into(), known);
        assert_eq!(record.read(), []);
        add("a", Some(known("a", false)));
        add("b", Some(known("b", false)));
        add("a", Some(known("a", true)));
        let ids = |all: &[Known]| -> Vec<(String, bool)> {
            all.iter().map(|it| (it.id.clone(), it.finished)).collect()
        };
        assert_eq!(
            ids(&record.read()),
            [("b".into(), false), ("a".into(), true)]
        );
        add("b", None);
        assert_eq!(ids(&record.read()), [("a".into(), true)]);
        fs::write(&file, "damaged").unwrap();
        assert_eq!(record.read(), []);
    }
}
