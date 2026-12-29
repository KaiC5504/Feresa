//! Carrying files between devices: a list of paths and one file with all their bytes, so that
//! nothing named by another device reaches the disk before its path was checked.
//!
//! An install first writes every file into a folder of its own under the root. For each it then
//! moves the older one in there too, puts the new one in place without ever writing over
//! another, and only then deletes the older one; an undo does the same the other way round. So
//! at any moment a new file still in that folder is one that is not in place, unless both names
//! lead to the same file. That is how an undo knows what the install put there.

mod disk;
mod finish;
mod undo;
mod waiting;

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufReader, ErrorKind, Read, Seek};
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub(crate) use self::disk::link_on_the_way;
use self::disk::{
    Stuck, There, check_path, copy, copy_file, delete, is, look, make_folders, mark,
    no_link_on_the_way, patiently, state,
};
pub(super) use self::disk::{is_real_folder, read_list};
pub(crate) use self::waiting::is_waiting;
use self::waiting::{clear_leftovers, close};
use super::exchange::{has_links, patiently_blocking, put};

pub(super) const MB: u64 = 1024 * 1024;

/// Far more than a session has, and little enough to hold in memory.
const MOST_FILES: usize = 50_000;
const LONGEST_LIST: u64 = 32 * MB;

/// In the folder set aside: the install has changed something and is not undone.
const BEGUN: &str = "begun";
/// In the folder set aside: every file was written, so one no longer waiting is in place.
const PLACING: &str = "placing";
/// In the folder set aside: the root's drive has hard links.
const LINKS: &str = "links";
/// What `PLACING` becomes once an undo has taken every file out again.
const TAKEN_OUT: &str = "taken-out";
/// What `BEGUN` becomes once the install is there to stay, so that no undo follows.
const FINISHED: &str = "finished";
/// What an undo did not put back, for its later runs to answer too.
const OUTCOME: &str = "outcome.json";

#[derive(Serialize, Deserialize)]
struct Entry {
    /// With `/` between folders.
    path: String,
    bytes: u64,
    sha256: String,
}

/// What an install writes, and how it was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesUndo {
    id: String,
    root: PathBuf,
    /// Holds the older files and how far the install came.
    aside: PathBuf,
    files: Vec<Placed>,
    /// The folders not there yet, the outermost first.
    new_folders: Vec<PathBuf>,
    /// What was changed here and therefore not replaced.
    stayed: Vec<String>,
    /// Folders of earlier moves in the root with something in them that may be the owner's.
    leftovers: Vec<PathBuf>,
    keeps_unless_continued: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Placed {
    path: String,
    sha256: String,
    /// The hash of the file it replaces.
    was: Option<String>,
}

/// What an undo did not put back, for the owner to know.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesUndone {
    /// Files changed since the install, which stay as they are.
    pub left: Vec<String>,
    /// The older versions of those, in the folder set aside until `FilesUndo::finish` moves
    /// them to where they stay.
    pub kept: Vec<PathBuf>,
}

impl std::fmt::Display for FilesUndone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the files were taken out again, except for {}",
            self.left.join(", ")
        )
    }
}

pub(super) struct Install<'a> {
    pub from: &'a Path,
    /// What the files were packed as.
    pub name: &'a str,
    pub root: &'a Path,
    /// The folder under `root` they go into; empty for `root` itself.
    pub under: &'a str,
    /// A folder of the move's own, where older files are kept until it is over.
    pub aside: &'a Path,
    pub replaces: Replaces<'a>,
    /// Whether `finish` keeps an older file that the one in its place does not begin with.
    pub keeps_unless_continued: bool,
}

impl Install<'_> {
    /// Where a file goes under the root.
    fn path_of(&self, entry: &Entry) -> String {
        match self.under {
            "" => entry.path.clone(),
            under => format!("{under}/{}", entry.path),
        }
    }
}

/// Which files that are here already an install may replace.
pub(super) enum Replaces<'a> {
    Anything,
    /// Only those that are still as in this list. Any other stays.
    Only(&'a Hashes),
}

/// How much may be sent, in bytes.
pub(super) struct Limits {
    pub each: u64,
    pub in_all: u64,
}

impl Limits {
    pub const NONE: Limits = Limits {
        each: u64::MAX,
        in_all: u64::MAX,
    };

    pub fn room(&self) -> Room<'_> {
        Room {
            limits: self,
            taken: 0,
        }
    }
}

pub(super) struct Room<'a> {
    limits: &'a Limits,
    taken: u64,
}

impl Room<'_> {
    /// Fails with what the file is over, such as `over 5 MB`.
    pub fn take(&mut self, bytes: u64) -> Result<(), String> {
        let Limits { each, in_all } = self.limits;
        if bytes > *each {
            return Err(format!("over {} MB", each / MB));
        }
        let taken = self.taken.saturating_add(bytes);
        if taken > *in_all {
            return Err(format!("over {} MB in all", in_all / MB));
        }
        self.taken = taken;
        Ok(())
    }
}

/// The SHA-256 of files, by the path they travel under.
pub type Hashes = BTreeMap<String, String>;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Packed {
    pub sent: Hashes,
    /// Each with why, such as `a.bin (over 5 MB)`.
    pub left_out: Vec<String>,
}

/// Writes files, each with the path it travels under, to `<name>.json` and `<name>.data`. One
/// that is gone is left out silently. With a `root`, the paths are the files' own below it, and
/// a link on the way counts too.
pub(super) fn pack(
    files: &[(String, PathBuf)],
    root: Option<&Path>,
    limits: &Limits,
    into: &Path,
    name: &str,
) -> anyhow::Result<Packed> {
    anyhow::ensure!(
        files.len() <= MOST_FILES,
        "there are too many files to send"
    );
    let mut data = File::create(into.join(format!("{name}.data")))?;
    let mut entries = Vec::new();
    let mut left_out = Vec::new();
    let mut room = limits.room();
    for (path, file) in files {
        let start = data.stream_position()?;
        let linked = match root {
            Some(root) => link_on_the_way(root, path)?.is_some(),
            None => false,
        };
        let why_not = if linked || file.is_symlink() {
            Some("a link".to_owned())
        } else {
            // One byte over the limit is enough to tell.
            let copied = File::open(file)
                .map_err(Stuck::Reading)
                .and_then(|file| copy(&mut file.take(limits.each.saturating_add(1)), &mut data));
            match copied {
                Ok((bytes, sha256)) => match room.take(bytes) {
                    Ok(()) => {
                        entries.push(Entry {
                            path: path.clone(),
                            bytes,
                            sha256,
                        });
                        continue;
                    }
                    Err(over) => Some(over),
                },
                Err(Stuck::Reading(err)) if err.kind() == ErrorKind::NotFound => None,
                Err(Stuck::Reading(err)) => {
                    tracing::warn!("cannot read {}: {err}", file.display());
                    Some("could not be read".to_owned())
                }
                Err(Stuck::Writing(err)) => {
                    return Err(err).context("writing what is to be sent");
                }
            }
        };
        left_out.extend(why_not.map(|why_not| format!("{path} ({why_not})")));
        data.set_len(start)?;
        data.seek(io::SeekFrom::Start(start))?;
    }
    data.sync_all()?;
    let list = serde_json::to_vec(&entries)?;
    anyhow::ensure!(
        list.len() as u64 <= LONGEST_LIST,
        "there are too many files to send"
    );
    fs::write(into.join(format!("{name}.json")), list)?;
    Ok(Packed {
        sent: entries
            .into_iter()
            .map(|entry| (entry.path, entry.sha256))
            .collect(),
        left_out,
    })
}

/// The paths of what was packed.
pub(super) fn packed(from: &Path, name: &str) -> anyhow::Result<Vec<String>> {
    Ok(entries(from, name)?
        .into_iter()
        .map(|entry| entry.path)
        .collect())
}

fn entries(from: &Path, name: &str) -> anyhow::Result<Vec<Entry>> {
    let list = read_list(&from.join(format!("{name}.json")), LONGEST_LIST)?;
    let entries: Vec<_> =
        serde_json::from_slice(&list).context("the list of files cannot be read")?;
    anyhow::ensure!(entries.len() <= MOST_FILES, "too many files were sent");
    Ok(entries)
}

/// Puts packed files in place, or everything back as it was if that fails; the error then has a
/// `FilesUndone` in it when something could not be put back. `allowed` is asked for each path and
/// how many bytes it has; `record` gets the way back before the first change.
pub(super) fn install(
    install: &Install<'_>,
    allowed: impl FnMut(&str, u64) -> anyhow::Result<()>,
    record: impl FnOnce(&FilesUndo) -> anyhow::Result<()>,
) -> anyhow::Result<FilesUndo> {
    let entries = entries(install.from, install.name)?;
    let mut way_back = plan(install, &entries, allowed)?;
    way_back.leftovers = clear_leftovers(install.root)?;
    record(&way_back)?;
    let Err(err) = place(install, &entries, &way_back) else {
        return Ok(way_back);
    };
    Err(match way_back.undo() {
        Ok(undone) if undone == FilesUndone::default() => err,
        Ok(undone) => err.context(undone),
        Err(left) => err.context(format!("the files could not be taken out again ({left:#})")),
    })
}

/// Checks every path and copies aside what is to be replaced, changing nothing under the root.
fn plan(
    install: &Install<'_>,
    entries: &[Entry],
    mut allowed: impl FnMut(&str, u64) -> anyhow::Result<()>,
) -> anyhow::Result<FilesUndo> {
    let mut names = HashSet::new();
    let mut bytes = 0u64;
    for entry in entries {
        check_path(&entry.path)?;
        allowed(&entry.path, entry.bytes)?;
        anyhow::ensure!(
            names.insert(entry.path.to_lowercase()),
            "{:?} was sent twice",
            entry.path
        );
        bytes = bytes.saturating_add(entry.bytes);
    }
    let data = install.from.join(format!("{}.data", install.name));
    anyhow::ensure!(
        fs::metadata(&data)?.len() == bytes,
        "the files did not arrive whole"
    );
    let id = Uuid::now_v7().to_string();
    let aside = install.aside.join(format!("{}-{id}", install.name));
    fs::create_dir_all(&aside)?;
    let mut undo = FilesUndo {
        id,
        root: install.root.to_path_buf(),
        aside,
        files: Vec::new(),
        new_folders: Vec::new(),
        stayed: Vec::new(),
        leftovers: Vec::new(),
        keeps_unless_continued: install.keeps_unless_continued,
    };
    for entry in entries {
        let path = install.path_of(entry);
        let file = undo.root.join(&path);
        let in_the_way = link_on_the_way(&undo.root, &path)?;
        let there = match in_the_way {
            Some(_) => There::Other,
            None => state(&file)?,
        };
        let was = match (there, &install.replaces) {
            (There::Nothing, _) => None,
            (There::File(hash), _) if hash == entry.sha256 => continue,
            (There::File(hash), Replaces::Anything) => Some(hash),
            (There::File(hash), Replaces::Only(known)) if known.get(&entry.path) == Some(&hash) => {
                Some(hash)
            }
            (_, Replaces::Only(_)) => {
                undo.stayed.push(path);
                continue;
            }
            (There::Other, Replaces::Anything) => match in_the_way {
                Some(folder) => anyhow::bail!("{folder} is a link or a file here"),
                None => anyhow::bail!("{path} is a folder or a link here"),
            },
        };
        if let Some(was) = &was {
            anyhow::ensure!(
                !cfg!(windows) || !file.metadata()?.permissions().readonly(),
                "{path} is read-only here, so it cannot be replaced"
            );
            let copied = copy_file(&file, &undo.older(undo.files.len()))
                .with_context(|| format!("setting {path} aside"))?;
            anyhow::ensure!(copied == *was, "{path} was changed at the same moment");
        }
        let missing: Vec<_> = file
            .ancestors()
            .skip(1)
            .take_while(|folder| !folder.exists() && !undo.new_folders.iter().any(|f| f == folder))
            .map(Path::to_path_buf)
            .collect();
        undo.new_folders.extend(missing.into_iter().rev());
        undo.files.push(Placed {
            path,
            sha256: entry.sha256.clone(),
            was,
        });
    }
    Ok(undo)
}

fn place(install: &Install<'_>, entries: &[Entry], undo: &FilesUndo) -> anyhow::Result<()> {
    if undo.files.is_empty() {
        return Ok(());
    }
    mark(&undo.aside.join(BEGUN))?;
    step()?;
    let waiting = undo.waiting();
    let trial = undo.trial();
    undo.open_waiting()?;
    fs::create_dir(&trial)?;
    step()?;
    if has_links(&trial)? {
        mark(&undo.aside.join(LINKS))?;
    }
    patiently(|| fs::remove_dir(&trial))?;
    step()?;
    let data = install.from.join(format!("{}.data", install.name));
    let mut data = BufReader::new(File::open(data)?);
    let mut files = undo.files.iter().enumerate().peekable();
    for entry in entries {
        let mut bytes = data.by_ref().take(entry.bytes);
        // The others are there already, with the same bytes.
        let next = files.next_if(|(_, file)| file.path == install.path_of(entry));
        let written = match next {
            Some((at, _)) => {
                let mut file = File::create_new(waiting.join(at.to_string()))?;
                let written = copy(&mut bytes, &mut file)?;
                file.sync_all()?;
                step()?;
                written
            }
            None => copy(&mut bytes, &mut io::sink())?,
        };
        anyhow::ensure!(
            written == (entry.bytes, entry.sha256.clone()),
            "{} did not arrive whole",
            entry.path
        );
    }
    mark(&undo.aside.join(PLACING))?;
    step()?;
    for (at, placed) in undo.files.iter().enumerate() {
        make_folders(&undo.root, &placed.path)?;
        step()?;
        place_one(undo, at).with_context(|| format!("writing {}", placed.path))?;
    }
    let closed = close(&waiting)?;
    anyhow::ensure!(closed, "something else is in {}", waiting.display());
    Ok(())
}

/// Leaves what it did when it fails, for the undo.
fn place_one(undo: &FilesUndo, at: usize) -> anyhow::Result<()> {
    let placed = &undo.files[at];
    let path = &placed.path;
    let changed = || format!("{path} was changed at the same moment");
    let in_use = || format!("{path} is open in another program");
    let mut older = None;
    if let Some(was) = &placed.was {
        match undo.move_out(at, &undo.replaced(at), was)? {
            MovedOut::Yes => {}
            MovedOut::Changed => anyhow::bail!(changed()),
            MovedOut::InUse => anyhow::bail!(in_use()),
        }
        step()?;
        // What was moved may have been put there since it was looked at.
        let held = look(&undo.replaced(at))?.with_context(in_use)?;
        anyhow::ensure!(
            matches!(&held.there, There::File(hash) if hash == was),
            changed()
        );
        // Until it is deleted, so no program can still write to it by then.
        older = Some(held);
        step()?;
    }
    let (new, links) = (undo.incoming(at), undo.has_links());
    let done = patiently_blocking(
        || no_link_on_the_way(&undo.root, path),
        || put(&new, &undo.root.join(path), links),
    );
    match done {
        Err(err) if is(&err, ErrorKind::AlreadyExists) => anyhow::bail!(changed()),
        done => done?,
    }
    step()?;
    if links {
        delete(&new)?;
        step()?;
    }
    if let Some(older) = older {
        older.delete()?;
        step()?;
    }
    Ok(())
}

/// Whether a file was moved out of its place.
enum MovedOut {
    Yes,
    /// It is not as it was expected to be.
    Changed,
    InUse,
}

impl FilesUndo {
    /// The files that did not land because the owner changed the ones here, and folders of
    /// earlier moves that could not be cleared away, in words for them.
    pub fn stayed(&self) -> Vec<String> {
        let words = |path| format!("{path} was changed here, so it was left as it is");
        let leftover = |folder: &PathBuf| {
            format!(
                "{} is left from an earlier move and holds files that may be yours",
                folder.display()
            )
        };
        let files = self.stayed.iter().map(words);
        files.chain(self.leftovers.iter().map(leftover)).collect()
    }
}

/// Where a test can cut the work off, as a crash would.
#[cfg(not(test))]
fn step() -> anyhow::Result<()> {
    Ok(())
}

#[cfg(test)]
use tests::step;

#[cfg(test)]
mod tests;
