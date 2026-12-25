//! The files a local page was made from, and whether one has changed on the disk since.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

/// A page can ask for files without end.
const MOST: usize = 500;

/// When it was written last, and its size.
pub type Stamp = (SystemTime, u64);

pub fn stamp(path: &Path) -> Option<Stamp> {
    let file = fs::metadata(path).ok()?;
    Some((file.modified().ok()?, file.len()))
}

#[derive(Default, Serialize, Deserialize)]
pub struct Files {
    read: HashMap<PathBuf, Option<Stamp>>,
    /// What had changed when last looked, which may still be half written.
    before: Vec<(PathBuf, Option<Stamp>)>,
    /// Of the document that is being left, until the next one is there.
    left: Option<HashMap<PathBuf, Option<Stamp>>>,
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

    pub fn leave(&mut self) {
        let read = std::mem::take(&mut self.read);
        self.before.clear();
        self.left.get_or_insert(read);
    }

    pub fn arrive(&mut self) {
        self.left = None;
    }

    /// The way elsewhere ended, and when nothing took the page over, as with a download, it stayed.
    pub fn stay(&mut self) {
        if let Some(left) = self.left.take() {
            self.read = left;
        }
    }

    /// Whether a file changed and stood still between two looks: until `take_changes`.
    pub fn have_changed(&mut self, found: &[(PathBuf, Option<Stamp>)]) -> bool {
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
        stands
    }

    /// The page is about to show them. False when it did already.
    pub fn take_changes(&mut self) -> bool {
        let changes = std::mem::take(&mut self.before);
        let is_new = !changes.is_empty();
        self.read.extend(changes);
        is_new
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_change_counts_once_when_the_file_stands_still() {
        let at = |seconds: u64, size: u64| {
            Some((SystemTime::UNIX_EPOCH + Duration::from_secs(seconds), size))
        };
        let look = |stamp| [(PathBuf::from("a.css"), stamp)];
        let mut files = Files::default();
        files.read("a.css".into(), at(1, 10));
        assert!(!files.have_changed(&look(at(1, 10))));

        assert!(!files.have_changed(&look(at(2, 0))), "half written");
        assert!(!files.have_changed(&look(at(2, 12))));
        assert!(files.have_changed(&look(at(2, 12))));
        assert!(files.have_changed(&look(at(2, 12))), "the page waits");
        assert!(files.take_changes() && !files.take_changes(), "only once");
        assert!(!files.have_changed(&look(at(2, 12))));

        assert!(!files.have_changed(&look(None)));
        assert!(!files.have_changed(&look(None)), "taken away");
        assert!(!files.have_changed(&look(at(3, 12))));
        assert!(files.have_changed(&look(at(3, 12))));
    }

    #[test]
    fn a_way_elsewhere_that_ends_in_a_download_keeps_the_pages_files() {
        let mut files = Files::default();
        files.read("a.html".into(), None);
        files.leave();
        files.leave();
        assert!(files.is_empty());
        files.stay();
        assert_eq!(files.paths(), [PathBuf::from("a.html")]);

        files.leave();
        files.read("b.html".into(), None);
        files.arrive();
        files.stay();
        assert_eq!(files.paths(), [PathBuf::from("b.html")]);
    }
}
