//! Carrying files between devices: a list of paths and one file with all their bytes, so that
//! nothing named by another device reaches the disk before its path was checked.
//!
//! An install first writes every file into a folder of its own under the root, then renames each
//! into place, and an undo renames them out again. So at any moment a file still in that folder
//! is one that is not in place, which is how an undo knows what the install put there.

mod disk;
mod undo;

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, BufReader, ErrorKind, Read, Seek};
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use self::disk::{
    Stuck, There, check_path, copy, copy_file, make_folders, mark, no_link_on_the_way, patiently,
    rename_while, state,
};
pub(super) use self::disk::{is_plain, link_on_the_way, read_list};

/// Far more than a session has, and little enough to hold in memory.
const MOST_FILES: usize = 50_000;
const LONGEST_LIST: u64 = 32 * 1024 * 1024;

/// In the folder set aside: the install has changed something and is not undone.
const BEGUN: &str = "begun";
/// In the folder set aside: every file was written, so one no longer waiting is in place.
const PLACING: &str = "placing";
/// What `PLACING` becomes once an undo has taken every file out again.
const TAKEN_OUT: &str = "taken-out";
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
    /// The older versions of those, in the folder set aside, which must then not be deleted.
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
}

/// Writes files, each with the path it travels under, to `<name>.json` and `<name>.data`.
/// Answers which could not be read; one that is gone is left out silently.
pub(super) fn pack(
    files: &[(String, PathBuf)],
    into: &Path,
    name: &str,
) -> anyhow::Result<Vec<String>> {
    anyhow::ensure!(
        files.len() <= MOST_FILES,
        "there are too many files to send"
    );
    let mut data = File::create(into.join(format!("{name}.data")))?;
    let mut entries = Vec::new();
    let mut unread = Vec::new();
    for (path, file) in files {
        let start = data.stream_position()?;
        let copied = File::open(file)
            .map_err(Stuck::Reading)
            .and_then(|mut file| copy(&mut file, &mut data));
        match copied {
            Ok((bytes, sha256)) => entries.push(Entry {
                path: path.clone(),
                bytes,
                sha256,
            }),
            Err(Stuck::Reading(err)) => {
                if err.kind() != ErrorKind::NotFound {
                    tracing::warn!("cannot read {}: {err}", file.display());
                    unread.push(path.clone());
                }
                data.set_len(start)?;
                data.seek(io::SeekFrom::Start(start))?;
            }
            Err(Stuck::Writing(err)) => return Err(err).context("writing what is to be sent"),
        }
    }
    data.sync_all()?;
    let list = serde_json::to_vec(&entries)?;
    anyhow::ensure!(
        list.len() as u64 <= LONGEST_LIST,
        "there are too many files to send"
    );
    fs::write(into.join(format!("{name}.json")), list)?;
    Ok(unread)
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
/// `FilesUndone` in it when something could not be put back. `may_land` is asked for each path;
/// `record` gets the way back before the first change.
pub(super) fn install(
    install: &Install<'_>,
    may_land: impl Fn(&str) -> bool,
    record: impl FnOnce(&FilesUndo) -> anyhow::Result<()>,
) -> anyhow::Result<FilesUndo> {
    let entries = entries(install.from, install.name)?;
    let way_back = plan(install, &entries, may_land)?;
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
    may_land: impl Fn(&str) -> bool,
) -> anyhow::Result<FilesUndo> {
    let mut names = HashSet::new();
    let mut bytes = 0u64;
    for entry in entries {
        check_path(&entry.path)?;
        anyhow::ensure!(
            may_land(&entry.path),
            "{:?} does not belong to this session",
            entry.path
        );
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
    };
    for entry in entries {
        let path = match install.under {
            "" => entry.path.clone(),
            under => format!("{under}/{}", entry.path),
        };
        no_link_on_the_way(&undo.root, &path)?;
        let file = undo.root.join(&path);
        let was = match state(&file)? {
            There::Nothing => None,
            There::File(hash) if hash == entry.sha256 => continue,
            There::File(hash) => Some(hash),
            There::Other => anyhow::bail!("{path} is a folder or a link here"),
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
    fs::create_dir_all(&waiting)?;
    step()?;
    let data = install.from.join(format!("{}.data", install.name));
    let mut data = BufReader::new(File::open(data)?);
    let mut files = undo.files.iter().enumerate().peekable();
    for entry in entries {
        let mut bytes = data.by_ref().take(entry.bytes);
        // The others are there already, with the same bytes.
        let next = files.next_if(|(_, file)| undo.lands_as(install.under, entry, file));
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
        let file = undo.root.join(&placed.path);
        let as_planned = || {
            no_link_on_the_way(&undo.root, &placed.path)?;
            Ok(match (state(&file)?, &placed.was) {
                (There::Nothing, None) => true,
                (There::File(hash), Some(was)) => hash == *was,
                _ => false,
            })
        };
        let put = rename_while(&waiting.join(at.to_string()), &file, as_planned)
            .with_context(|| format!("writing {}", placed.path))?;
        anyhow::ensure!(put, "{} was changed at the same moment", placed.path);
        step()?;
    }
    patiently(|| fs::remove_dir(&waiting))
        .with_context(|| format!("deleting {}", waiting.display()))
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
