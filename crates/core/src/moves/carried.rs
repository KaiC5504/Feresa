//! Carrying files between devices: a list of paths and one file with all their bytes, so that
//! nothing named by another device reaches the disk before its path was checked.
//!
//! An install first writes every file into a folder of its own under the root, then renames each
//! into place, and an undo renames them out again. So at any moment a file still in that folder
//! is one that is not in place, which is how an undo knows what the install put there.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, BufReader, ErrorKind, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

/// A virus scanner or an indexer opens a file for a moment after it is written.
const ATTEMPTS: u32 = 10;
const RETRY_PAUSE: Duration = Duration::from_millis(100);

/// In the folder set aside: the install has changed something and is not undone.
const BEGUN: &str = "begun";
/// In the folder set aside: every file was written, so one no longer waiting is in place.
const PLACING: &str = "placing";
/// What `PLACING` becomes once an undo has taken every file out again.
const TAKEN_OUT: &str = "taken-out";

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
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FilesUndone {
    /// Files changed since the install, which stay as they are.
    pub left: Vec<String>,
    /// The older versions of those, in the folder set aside, which must then not be deleted.
    pub kept: Vec<PathBuf>,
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
    fs::write(
        into.join(format!("{name}.json")),
        serde_json::to_vec(&entries)?,
    )?;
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
    let list = from.join(format!("{name}.json"));
    let list = fs::read(&list).with_context(|| format!("reading {}", list.display()))?;
    serde_json::from_slice(&list).context("the list of files cannot be read")
}

/// Puts packed files in place, or everything back as it was if that fails. `may_land` is asked
/// for each path; `record` gets the way back before the first change.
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
        Ok(undone) if undone.left.is_empty() => err,
        Ok(undone) => err.context(format!(
            "the files were taken out again, except for {}",
            undone.left.join(", ")
        )),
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

impl FilesUndo {
    /// Puts everything back as it was, except for what was changed since. After an install that
    /// never began, or a second time, it does nothing; after an error it can be run again.
    pub fn undo(&self) -> anyhow::Result<FilesUndone> {
        let mut undone = FilesUndone::default();
        let begun = self.aside.join(BEGUN);
        if !begun.exists() {
            return Ok(undone);
        }
        let (placing, taken_out) = (self.aside.join(PLACING), self.aside.join(TAKEN_OUT));
        if placing.exists() {
            for at in 0..self.files.len() {
                self.take_out(at, &mut undone)
                    .with_context(|| format!("taking {} out again", self.files[at].path))?;
            }
            patiently(|| fs::rename(&placing, &taken_out))?;
            step()?;
        }
        self.clear_waiting(taken_out.exists(), &mut undone)?;
        step()?;
        for folder in self.new_folders.iter().rev() {
            // One that holds something by now stays.
            let _ = fs::remove_dir(folder);
        }
        step()?;
        patiently(|| fs::remove_file(&begun))?;
        if !undone.left.is_empty() {
            tracing::warn!("undoing an install left {}", undone.left.join(", "));
        }
        Ok(undone)
    }

    /// The way back from how the files are now, for after a program that may write to them was
    /// run on purpose while the session was still locked.
    pub fn as_they_are_now(&self) -> anyhow::Result<FilesUndo> {
        let mut now = self.clone();
        for placed in &mut now.files {
            no_link_on_the_way(&self.root, &placed.path)?;
            if let There::File(hash) = state(&self.root.join(&placed.path))? {
                placed.sha256 = hash;
            }
        }
        Ok(now)
    }

    /// Where files are before they are in place, on the same drive as that.
    fn waiting(&self) -> PathBuf {
        self.root.join(format!(".feresa-{}", self.id))
    }

    fn older(&self, at: usize) -> PathBuf {
        self.aside.join(at.to_string())
    }

    fn lands_as(&self, under: &str, entry: &Entry, placed: &Placed) -> bool {
        match under {
            "" => placed.path == entry.path,
            under => placed
                .path
                .strip_prefix(under)
                .and_then(|path| path.strip_prefix('/'))
                .is_some_and(|path| path == entry.path),
        }
    }

    /// Deletes the files that are not in place, and nothing else that may be in their folder.
    /// Those of an install cut off while writing them need not be whole.
    fn clear_waiting(&self, whole: bool, undone: &mut FilesUndone) -> anyhow::Result<()> {
        let waiting = self.waiting();
        if !waiting.exists() {
            return Ok(());
        }
        for (at, placed) in self.files.iter().enumerate() {
            let ours = waiting.join(at.to_string());
            let mut changed = false;
            retrying(|| {
                // A program that had it open while it was taken out can still write to it.
                changed = whole
                    && !matches!(state(&ours)?, There::File(hash) if hash == placed.sha256)
                    && ours.exists();
                Ok(if changed {
                    Ok(())
                } else {
                    gone(fs::remove_file(&ours))
                })
            })
            .with_context(|| format!("deleting {}", ours.display()))?;
            if changed {
                self.keep_changed(at, &ours, undone)?;
            }
            // A copy of what is set aside.
            patiently(|| gone(fs::remove_file(waiting.join(format!("{at}.older")))))?;
            step()?;
        }
        match patiently(|| gone(fs::remove_dir(&waiting))) {
            Err(err) if err.kind() == ErrorKind::DirectoryNotEmpty => {
                undone.left.push(waiting.display().to_string());
                Ok(())
            }
            done => done.with_context(|| format!("deleting {}", waiting.display())),
        }
    }

    fn take_out(&self, at: usize, undone: &mut FilesUndone) -> anyhow::Result<()> {
        let placed = &self.files[at];
        let file = self.root.join(&placed.path);
        let waiting = self.waiting();
        let ours = waiting.join(at.to_string());
        let older = waiting.join(format!("{at}.older"));
        let is_ours = |there: &There| matches!(there, There::File(hash) if *hash == placed.sha256);
        if no_link_on_the_way(&self.root, &placed.path).is_err() {
            self.leave(at, undone);
            return Ok(());
        }
        if ours.exists() {
            // Not in place. An older file still waiting was on its way back.
            if older.exists() {
                self.put_back(at, &older, &file, undone)?;
            }
            if !is_ours(&state(&ours)?) {
                self.keep_changed(at, &ours, undone)?;
            }
            return Ok(());
        }
        match (state(&file)?, &placed.was) {
            (there, _) if is_ours(&there) => {}
            (There::File(hash), Some(was)) if hash == *was => return Ok(()),
            (There::Nothing, None) => return Ok(()),
            _ => {
                self.leave(at, undone);
                return Ok(());
            }
        }
        fs::create_dir_all(&waiting)?;
        if let Some(was) = &placed.was {
            anyhow::ensure!(
                copy_file(&self.older(at), &older)? == *was,
                "the older version set aside is damaged"
            );
        }
        step()?;
        if !rename_while(&file, &ours, || Ok(is_ours(&state(&file)?)))? {
            self.leave(at, undone);
            return Ok(());
        }
        step()?;
        // Looked at once more where nobody else can change it.
        if !is_ours(&state(&ours)?) {
            self.keep_changed(at, &ours, undone)?;
        } else if placed.was.is_some() {
            self.put_back(at, &older, &file, undone)?;
            step()?;
        }
        Ok(())
    }

    fn is_free(&self, at: usize) -> anyhow::Result<bool> {
        let path = &self.files[at].path;
        Ok(no_link_on_the_way(&self.root, path).is_ok()
            && matches!(state(&self.root.join(path))?, There::Nothing))
    }

    fn leave(&self, at: usize, undone: &mut FilesUndone) {
        undone.left.push(self.files[at].path.clone());
        if self.files[at].was.is_some() {
            undone.kept.push(self.older(at));
        }
    }

    fn put_back(
        &self,
        at: usize,
        older: &Path,
        file: &Path,
        undone: &mut FilesUndone,
    ) -> anyhow::Result<()> {
        if !rename_while(older, file, || self.is_free(at))? {
            self.leave(at, undone);
        }
        Ok(())
    }

    /// Puts back a file that was changed at the very moment it was taken out, or keeps it aside
    /// when its place is taken by now.
    fn keep_changed(&self, at: usize, ours: &Path, undone: &mut FilesUndone) -> anyhow::Result<()> {
        let file = self.root.join(&self.files[at].path);
        if !rename_while(ours, &file, || self.is_free(at))? {
            let kept = self.aside.join(format!("{at}.changed"));
            copy_file(ours, &kept)?;
            patiently(|| gone(fs::remove_file(ours)))?;
            undone.kept.push(kept);
        }
        self.leave(at, undone);
        Ok(())
    }
}

enum There {
    Nothing,
    /// With its hash.
    File(String),
    /// A folder or a link.
    Other,
}

fn state(file: &Path) -> anyhow::Result<There> {
    let about = match file.symlink_metadata() {
        Ok(about) => about,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(There::Nothing),
        Err(err) => return Err(err).with_context(|| format!("reading {}", file.display())),
    };
    if !about.is_file() {
        return Ok(There::Other);
    }
    let (_, hash) = File::open(file)
        .map_err(Stuck::Reading)
        .and_then(|mut file| copy(&mut file, &mut io::sink()))
        .with_context(|| format!("reading {}", file.display()))?;
    Ok(There::File(hash))
}

/// The hash of what was copied.
fn copy_file(from: &Path, to: &Path) -> anyhow::Result<String> {
    let mut to = File::create(to)?;
    let (_, hash) = copy(&mut File::open(from)?, &mut to)?;
    to.sync_all()?;
    Ok(hash)
}

#[derive(Debug)]
enum Stuck {
    Reading(io::Error),
    Writing(io::Error),
}

impl std::fmt::Display for Stuck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Stuck::Reading(err) => write!(f, "cannot read it: {err}"),
            Stuck::Writing(err) => write!(f, "cannot write it: {err}"),
        }
    }
}

impl std::error::Error for Stuck {}

/// How many bytes were copied, and their hash.
fn copy(from: &mut dyn Read, to: &mut dyn Write) -> Result<(u64, String), Stuck> {
    let mut hash = Sha256::new();
    let mut bytes = 0;
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let read = match from.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => return Err(Stuck::Reading(err)),
        };
        to.write_all(&buffer[..read]).map_err(Stuck::Writing)?;
        hash.update(&buffer[..read]);
        bytes += read as u64;
    }
    let hash = hash.finalize();
    Ok((
        bytes,
        hash.iter().map(|byte| format!("{byte:02x}")).collect(),
    ))
}

fn mark(file: &Path) -> anyhow::Result<()> {
    File::create(file)?.sync_all()?;
    Ok(())
}

fn gone(removed: io::Result<()>) -> io::Result<()> {
    match removed {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        removed => removed,
    }
}

/// Renames a file while `still` holds, which is asked again before every try. `false` when it
/// no longer does.
fn rename_while(
    from: &Path,
    to: &Path,
    still: impl Fn() -> anyhow::Result<bool>,
) -> anyhow::Result<bool> {
    let mut holds = true;
    retrying(|| {
        holds = still()?;
        Ok(if holds { fs::rename(from, to) } else { Ok(()) })
    })?;
    Ok(holds)
}

fn patiently(mut attempt: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    for _ in 1..ATTEMPTS {
        match attempt() {
            Err(err) if err.kind() != ErrorKind::NotFound => std::thread::sleep(RETRY_PAUSE),
            done => return done,
        }
    }
    attempt()
}

/// `patiently` for a try that first looks again whether it still should; that failing ends it.
fn retrying(mut attempt: impl FnMut() -> anyhow::Result<io::Result<()>>) -> anyhow::Result<()> {
    let mut stopped = None;
    let done = patiently(|| {
        attempt().unwrap_or_else(|err| {
            stopped = Some(err);
            Ok(())
        })
    });
    match stopped {
        Some(err) => Err(err),
        None => Ok(done?),
    }
}

fn folders_above(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(end, _)| &path[..end])
}

/// Fails when a folder between the root and the file is a link or a junction, which would lead
/// out of the root, or no folder at all.
pub(super) fn no_link_on_the_way(root: &Path, path: &str) -> anyhow::Result<()> {
    for folder in folders_above(path) {
        match root.join(folder).symlink_metadata() {
            Ok(about) => anyhow::ensure!(about.is_dir(), "{folder} is a link or a file here"),
            Err(err) if err.kind() == ErrorKind::NotFound => break,
            Err(err) => return Err(err).with_context(|| format!("reading {folder}")),
        }
    }
    Ok(())
}

fn make_folders(root: &Path, path: &str) -> anyhow::Result<()> {
    for folder in folders_above(path) {
        no_link_on_the_way(root, folder)?;
        match fs::create_dir(root.join(folder)) {
            Err(err) if err.kind() != ErrorKind::AlreadyExists => {
                return Err(err).with_context(|| format!("making the folder {folder}"));
            }
            _ => {}
        }
    }
    no_link_on_the_way(root, path)
}

/// A name that is one plain part of a path, such as the ids Feresa and Claude Code make.
pub(super) fn is_plain(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// Fails for a path that could mean anything but a file below the folder it is joined to.
fn check_path(path: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        path.split('/').all(is_a_name),
        "{path:?} is not a path a file can be put at"
    );
    Ok(())
}

fn is_a_name(name: &str) -> bool {
    let bad = |c: char| c < ' ' || r#"\:*?"<>|"#.contains(c);
    // Windows drops a dot or space at the end, which also covers `.` and `..`.
    if name.is_empty() || name.contains(bad) || name.ends_with(['.', ' ']) {
        return false;
    }
    let lower = name.to_lowercase();
    // Git's own folder, also by the short name Windows gives it.
    if lower == ".git" || lower.starts_with("git~") {
        return false;
    }
    // With an extension, too, these are devices to Windows and not files.
    let stem = lower.split('.').next().unwrap_or_default().trim_end();
    let numbered = |device: &str| {
        stem.strip_prefix(device).is_some_and(|n| {
            matches!(n, "0" | "¹" | "²" | "³") || matches!(n.as_bytes(), [b'1'..=b'9'])
        })
    };
    !(matches!(stem, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
        || numbered("com")
        || numbered("lpt"))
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
