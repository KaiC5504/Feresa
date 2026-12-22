//! The folder WebView2 writes a download in, and what a Feresa that ended left there. Each has a
//! note beside it: one without is no longer wanted.

use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use std::{fs, io, process};

use serde::{Deserialize, Serialize};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_HIDDEN, FILE_SHARE_DELETE, FILE_SHARE_READ, SetFileAttributesW,
};

use crate::browser::fetch::{self, Mark, Marked, PATIENCE, patiently};

/// WebView2 writes straight into the file's name, so what is not whole yet stays in here.
const WORK: &str = ".feresa-downloads";
/// Long enough for `WORK`, its folder and a number in the name.
pub const ROOM: usize = 45;

/// What is needed to finish a download without its page or WebView2.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    pub page: String,
    pub url: String,
    /// Where the finished file goes.
    pub path: PathBuf,
    pub total: Option<u64>,
    /// WebView2 is done with it: Windows has checked and marked the file.
    #[serde(default)]
    pub whole: bool,
}

/// A folder of its own for one download of WebView2's.
pub fn make(folder: &Path, note: &Note) -> io::Result<PathBuf> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let all = folder.join(WORK);
    fs::create_dir_all(&all)?;
    let path: Vec<u16> = all.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the path ends with a zero and outlives the call.
    unsafe { SetFileAttributesW(path.as_ptr(), FILE_ATTRIBUTE_HIDDEN) };
    loop {
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let own = all.join(format!("{}-{number}", process::id()));
        match fs::create_dir(&own) {
            // One of an ended Feresa that had this process's number.
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            made => made?,
        }
        write(&own, note)?;
        return Ok(own);
    }
}

pub fn file_in(own: &Path, target: &Path) -> PathBuf {
    own.join(target.file_name().unwrap_or_default())
}

fn note_of(own: &Path) -> PathBuf {
    own.with_extension("json")
}

/// How long the file is, unless somebody can still write to it.
pub fn size_if_closed(own: &Path, target: &Path) -> io::Result<u64> {
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .open(file_in(own, target))?;
    Ok(file.metadata()?.len())
}

fn spare_of(own: &Path) -> PathBuf {
    own.with_extension("spare")
}

/// WebView2 deletes a whole file it still holds when it exits. This other name of the same file
/// keeps it for the next start.
pub fn keep_whole(own: &Path, target: &Path) -> io::Result<()> {
    fs::hard_link(file_in(own, target), spare_of(own))
}

/// Its file, or the spare one in its place.
fn there(own: &Path, target: &Path) -> PathBuf {
    let (file, spare) = (file_in(own, target), spare_of(own));
    if !file.exists() && spare.exists() {
        spare
    } else {
        file
    }
}

fn write(own: &Path, note: &Note) -> io::Result<()> {
    let temp = own.with_extension("tmp");
    fs::write(&temp, serde_json::to_vec(note)?)?;
    patiently(PATIENCE, || fs::rename(&temp, note_of(own)))
}

fn read(own: &Path) -> io::Result<Note> {
    let text = patiently(PATIENCE, || fs::read(note_of(own)))?;
    Ok(serde_json::from_slice(&text)?)
}

/// For a size WebView2 told only later.
pub fn write_total(own: &Path, total: u64) -> io::Result<()> {
    let mut note = read(own)?;
    note.total = Some(total);
    write(own, &note)
}

/// Takes the folder away with everything in it, and `WORK` with the last one.
pub fn remove(own: &Path) {
    let gone = |removed: io::Result<()>| match removed {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    };
    // First, so that a Feresa that ends in here does not bring the file back.
    if patiently(PATIENCE, || gone(fs::remove_file(note_of(own)))).is_err() {
        return;
    }
    let _ = fs::remove_file(own.with_extension("tmp"));
    let _ = patiently(PATIENCE, || gone(fs::remove_file(spare_of(own))));
    let _ = patiently(PATIENCE, || gone(fs::remove_dir_all(own)));
    if let Some(all) = own.parent() {
        let _ = fs::remove_dir(all);
    }
}

/// Moves a file WebView2 is done with to its name.
pub fn finish(own: &Path, target: &Path) -> io::Result<PathBuf> {
    if let Ok(note) = read(own)
        && !note.whole
    {
        let _ = write(
            own,
            &Note {
                whole: true,
                ..note
            },
        );
    }
    let path = fetch::move_into_place(&there(own, target), target)?;
    remove(own);
    Ok(path)
}

/// A whole file from an ended Feresa, and where it is now.
#[derive(Debug)]
pub struct Left {
    pub note: Note,
    pub path: Result<PathBuf, String>,
}

/// Finishes the whole files an ended Feresa left in this folder and clears away the rest.
pub fn take_left(folder: &Path, mark: Mark) -> Vec<Left> {
    let entries = fs::read_dir(folder.join(WORK)).into_iter().flatten();
    let paths = entries.flatten().map(|entry| entry.path());
    let mut all: Vec<PathBuf> = paths.map(|path| path.with_extension("")).collect();
    all.sort();
    all.dedup();
    all.retain(|own| is_ended(own));
    all.iter().filter_map(|own| take(own, mark)).collect()
}

fn is_ended(own: &Path) -> bool {
    let name = own.file_name().and_then(|name| name.to_str());
    let process = name.and_then(|name| name.split_once('-'));
    let process = process.and_then(|(process, _)| process.parse().ok());
    process.is_some_and(|process| {
        process != process::id() && crate::update::wait_for_exit(process, Duration::ZERO)
    })
}

fn take(own: &Path, mark: Mark) -> Option<Left> {
    let note = match read(own) {
        Ok(note) => note,
        Err(err) => {
            if err.kind() == io::ErrorKind::NotFound {
                remove(own);
            }
            return None;
        }
    };
    let file = there(own, &note.path);
    let size = fs::metadata(&file).ok().map(|file| file.len());
    if size.is_none() || !(note.whole || size == note.total) {
        remove(own);
        return None;
    }
    if !note.whole {
        let name = note.path.file_name().unwrap_or_default();
        // The address that answered may be another one, so it counts as any on the internet.
        match mark(&file, &name.to_string_lossy(), &[]) {
            Marked::Fine if file.exists() => {}
            Marked::Unchecked => return Some(kept(note, own, "Windows could not check it")),
            _ => {
                remove(own);
                let path = Err("Windows blocked this file.".into());
                return Some(Left { note, path });
            }
        }
    }
    match finish(own, &note.path) {
        Ok(path) => Some(Left {
            note,
            path: Ok(path),
        }),
        Err(err) => Some(kept(note, own, &err.to_string())),
    }
}

fn kept(note: Note, own: &Path, why: &str) -> Left {
    Left {
        note,
        path: Err(still_whole(own, why)),
    }
}

/// For a whole file that has not got its name.
pub fn still_whole(own: &Path, why: &str) -> String {
    format!(
        "It is whole, but could not be moved out of {}: {why}. Feresa tries again when it starts.",
        own.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(folder: &Path, total: Option<u64>, whole: bool) -> Note {
        Note {
            id: "d".into(),
            page: "p".into(),
            url: "https://a.com/a.zip".into(),
            path: folder.join("a.zip"),
            total,
            whole,
        }
    }

    /// A folder as an ended Feresa left it. Process numbers are multiples of four.
    fn left(folder: &Path, note: Option<&Note>, text: &str) -> PathBuf {
        let own = folder.join(WORK).join("4294967291-0");
        fs::create_dir_all(&own).unwrap();
        fs::write(own.join("a.zip"), text).unwrap();
        if let Some(note) = note {
            write(&own, note).unwrap();
        }
        own
    }

    fn taken(folder: &Path) -> Vec<Left> {
        take_left(folder, |_, _, sources| {
            assert!(sources.is_empty());
            Marked::Fine
        })
    }

    #[test]
    fn a_finished_file_never_replaces_another() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let target = folder.join("a.zip");
        let work = make(folder, &note(folder, None, false)).unwrap();
        fs::write(file_in(&work, &target), "new").unwrap();
        fs::write(&target, "old").unwrap();
        let there = finish(&work, &target).unwrap();
        assert_eq!(there, folder.join("a (1).zip"));
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert_eq!(fs::read(&there).unwrap(), b"new");
        assert!(!folder.join(WORK).exists());
    }

    #[test]
    fn a_whole_file_an_ended_feresa_left_gets_its_name() {
        for (total, whole) in [(None, true), (Some(4), false)] {
            let folder = tempfile::tempdir().unwrap();
            let folder = folder.path();
            left(folder, Some(&note(folder, total, whole)), "file");
            let left = taken(folder);
            assert_eq!(left[0].path, Ok(folder.join("a.zip")));
            assert_eq!(fs::read(folder.join("a.zip")).unwrap(), b"file");
            assert!(!folder.join(WORK).exists());
        }
    }

    #[test]
    fn a_file_webview2_deletes_at_its_exit_is_still_there() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let own = left(folder, Some(&note(folder, Some(4), false)), "file");
        keep_whole(&own, &folder.join("a.zip")).unwrap();
        fs::remove_file(own.join("a.zip")).unwrap();
        assert_eq!(taken(folder)[0].path, Ok(folder.join("a.zip")));
        assert_eq!(fs::read(folder.join("a.zip")).unwrap(), b"file");
        assert!(!folder.join(WORK).exists());
    }

    #[test]
    fn what_is_not_whole_or_not_wanted_is_cleared() {
        for (total, has_note) in [(Some(9), true), (None, true), (Some(4), false)] {
            let folder = tempfile::tempdir().unwrap();
            let folder = folder.path();
            let note = note(folder, total, false);
            left(folder, has_note.then_some(&note), "file");
            assert!(taken(folder).is_empty());
            assert_eq!(fs::read_dir(folder).unwrap().count(), 0);
        }
    }

    #[test]
    fn a_whole_file_that_cannot_be_moved_stays_for_the_next_start() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let mut note = note(folder, None, true);
        note.path = folder.join("gone").join("a.zip");
        let own = left(folder, Some(&note), "file");
        assert!(taken(folder)[0].path.is_err());
        assert_eq!(fs::read(own.join("a.zip")).unwrap(), b"file");
        fs::create_dir(folder.join("gone")).unwrap();
        assert_eq!(taken(folder)[0].path, Ok(note.path));
    }

    #[test]
    fn only_what_an_ended_feresa_left_is_touched() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let own = make(folder, &note(folder, None, false)).unwrap();
        let other = own.with_file_name("holiday");
        fs::create_dir(&other).unwrap();
        assert!(taken(folder).is_empty());
        assert!(own.exists() && other.exists());
    }

    #[test]
    fn a_file_somebody_writes_to_has_no_size_yet() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let target = folder.join("a.zip");
        let own = make(folder, &note(folder, None, false)).unwrap();
        let file = fs::File::create(file_in(&own, &target)).unwrap();
        assert!(size_if_closed(&own, &target).is_err());
        file.set_len(7).unwrap();
        drop(file);
        assert_eq!(size_if_closed(&own, &target).unwrap(), 7);
    }

    #[test]
    fn a_removed_one_leaves_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path();
        let own = make(folder, &note(folder, None, false)).unwrap();
        write_total(&own, 5).unwrap();
        assert_eq!(read(&own).unwrap().total, Some(5));
        remove(&own);
        assert_eq!(fs::read_dir(folder).unwrap().count(), 0);
    }
}
