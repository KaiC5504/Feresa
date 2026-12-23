//! What downloads need done outside of their list, on threads that may wait for a disk or a server.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{fs, io, slice, thread};

use super::kept::{Known, Record};
use super::{Found, MEASURED_OVER, NotMoved, names, work};
use crate::browser::fetch::{self, Cookies, Ready, Request, Unfinished};

pub const TOO_MANY: &str = "This page started too many downloads, so Feresa stopped the last ones.";
pub const GONE: &str = "What was downloaded so far is gone.";
pub const NOT_FINISHED: &str = "This download is not finished.";
pub const NO_FILE: &str = "The file is not there any more.";
pub const FORGOTTEN: &str = "This download is not there any more.";

const MOVE_AGAIN_AFTER: Duration = Duration::from_secs(5);

/// Gives a download its name in `folder`, and the folder it is written in until it is whole.
pub fn name(
    folder: &Path,
    called: &str,
    note: &mut work::Note,
    taken: &[PathBuf],
) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    note.path = names::free_name(folder, called, taken);
    work::make(folder, note)
}

pub fn no_folder(err: &io::Error) -> String {
    format!("Your downloads folder could not be used: {err}")
}

pub fn not_cleared(err: &io::Error) -> String {
    format!("The list of downloads could not be cleared: {err}")
}

/// Moves the browser's finished file to its name, after a moment when it is tried `again`.
pub fn move_to_name(work: &Path, path: &Path, again: bool) -> Result<PathBuf, NotMoved> {
    if again {
        thread::sleep(MOVE_AGAIN_AFTER);
    }
    work::finish(work, path).map_err(|err| NotMoved {
        why: if work::file_in(work, path).exists() {
            work::still_whole(work, &err.to_string())
        } else {
            "Another program took the file away.".into()
        },
        is_held: fetch::held(&err),
    })
}

/// What the server lets the fast downloader have, by the first of `requests` that does.
pub fn probe(requests: &[Request], cookies: &dyn Cookies) -> Option<Ready> {
    let begun = Instant::now();
    let ready = requests.iter().find_map(|it| fetch::probe(it, cookies))?;
    // Until then the browser's own is alone, which shows how fast it is by itself.
    thread::sleep(MEASURED_OVER.saturating_sub(begun.elapsed()));
    Some(ready)
}

/// What an ended Feresa left.
pub struct Leftovers {
    pub found: Vec<Found>,
    pub known: Vec<Known>,
    pub folders: HashSet<PathBuf>,
}

pub fn find_left(record: &Record, usual: PathBuf) -> Leftovers {
    let known = record.read();
    let left = known.iter().filter(|it| !it.finished);
    let folders = left.filter_map(|it| it.path.parent().map(Path::to_owned));
    let folders: HashSet<PathBuf> = folders.chain([usual]).collect();
    let all = folders.iter().flat_map(|folder| fetch::unfinished(folder));
    let found = all
        .map(|left| Found {
            path: left.target,
            url: left.url,
            received: left.received,
            total: left.total,
        })
        .collect();
    Leftovers {
        found,
        known,
        folders,
    }
}

/// Finishes the whole files in these folders. A scan of a big one takes a while.
pub fn take_left(folders: &HashSet<PathBuf>) -> Vec<work::Left> {
    let take = |folder: &PathBuf| work::take_left(folder, fetch::mark);
    folders.iter().flat_map(take).collect()
}

pub fn left_at(path: &Path) -> Option<Unfinished> {
    let all = fetch::unfinished(path.parent()?);
    let is_its = |left: &Unfinished| names::is_among(path, slice::from_ref(&left.target));
    all.into_iter().find(is_its)
}

/// Where a finished one is, by its record when the list no longer has it.
pub fn finished(record: &Record, id: &str) -> Option<PathBuf> {
    let all = record.read();
    let known = all.into_iter().rfind(|it| it.id == id && it.finished);
    known.map(|it| it.path)
}
