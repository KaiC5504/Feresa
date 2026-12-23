//! The files a local page was made from, and whether one has changed on the disk since.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// A page can ask for files without end.
const MOST: usize = 500;

/// When it was written last, and its size.
pub type Stamp = (SystemTime, u64);

pub fn stamp(path: &Path) -> Option<Stamp> {
    let file = fs::metadata(path).ok()?;
    Some((file.modified().ok()?, file.len()))
}

#[derive(Default)]
pub struct Files {
    read: HashMap<PathBuf, Option<Stamp>>,
    /// What had changed when last looked, which may still be half written.
    before: Vec<(PathBuf, Option<Stamp>)>,
}

impl Files {
    pub fn read(&mut self, path: PathBuf, stamp: Option<Stamp>) {
        if self.read.len() < MOST || self.read.contains_key(&path) {
            self.read.insert(path, stamp);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.read.is_empty()
    }

    pub fn paths(&self) -> Vec<PathBuf> {
        self.read.keys().cloned().collect()
    }

    pub fn forget(&mut self) {
        *self = Self::default();
    }

    /// Once for each change, when the file stood still between two looks. While the page `waits`
    /// the change is kept for later.
    pub fn have_changed(&mut self, found: &[(PathBuf, Option<Stamp>)], waits: bool) -> bool {
        let changed: Vec<_> = found
            .iter()
            .filter(|(path, stamp)| self.read.get(path).is_some_and(|read| read != stamp))
            .cloned()
            .collect();
        // An editor can take a file away for a moment before it puts the new one there.
        let is_whole = changed
            .iter()
            .all(|(path, stamp)| stamp.is_some() || self.read[path].is_none());
        let stands = !changed.is_empty() && is_whole && changed == self.before;
        self.before = changed;
        if !stands || waits {
            return false;
        }
        self.read.extend(std::mem::take(&mut self.before));
        true
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_change_counts_once_when_the_file_stands_still() {
        let at = |seconds: u64, size: u64| {
            Some((
                SystemTime::UNIX_EPOCH + Duration::from_secs(seconds),
                size,
            ))
        };
        let look = |stamp| [(PathBuf::from("a.css"), stamp)];
        let mut files = Files::default();
        files.read("a.css".into(), at(1, 10));
        assert!(!files.have_changed(&look(at(1, 10)), false));

        assert!(!files.have_changed(&look(at(2, 0)), false), "half written");
        assert!(!files.have_changed(&look(at(2, 12)), false));
        assert!(!files.have_changed(&look(at(2, 12)), true), "the page waits");
        assert!(files.have_changed(&look(at(2, 12)), false));
        assert!(!files.have_changed(&look(at(2, 12)), false), "only once");

        assert!(!files.have_changed(&look(None), false));
        assert!(!files.have_changed(&look(None), false), "taken away");
        assert!(!files.have_changed(&look(at(3, 12)), false));
        assert!(files.have_changed(&look(at(3, 12)), false));
    }
}
