//! Reading, comparing and renaming single files where other programs may be at them too.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context;
use sha2::{Digest, Sha256};

/// A virus scanner or an indexer opens a file for a moment after it is written.
pub(super) const ATTEMPTS: u32 = 10;
pub(super) const RETRY_PAUSE: Duration = Duration::from_millis(100);

pub(super) enum There {
    Nothing,
    /// With its hash.
    File(String),
    /// A folder or a link.
    Other,
}

pub(super) fn state(file: &Path) -> anyhow::Result<There> {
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

/// The hash of what was copied. The copy keeps the modified time, by which the newest of several
/// copies of a conversation is told.
pub(super) fn copy_file(from: &Path, to: &Path) -> anyhow::Result<String> {
    let mut from = File::open(from)?;
    let mut to = File::create(to)?;
    let (_, hash) = copy(&mut from, &mut to)?;
    to.set_modified(from.metadata()?.modified()?)?;
    to.sync_all()?;
    Ok(hash)
}

/// Reads a list another device sent, which could be of any length.
pub(in crate::moves) fn read_list(file: &Path, longest: u64) -> anyhow::Result<Vec<u8>> {
    let reading = || format!("reading {}", file.display());
    let bytes = fs::metadata(file).with_context(reading)?.len();
    anyhow::ensure!(bytes <= longest, "{} is too long", file.display());
    fs::read(file).with_context(reading)
}

#[derive(Debug)]
pub(super) enum Stuck {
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
pub(super) fn copy(from: &mut dyn Read, to: &mut dyn Write) -> Result<(u64, String), Stuck> {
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

pub(super) fn mark(file: &Path) -> anyhow::Result<()> {
    File::create(file)?.sync_all()?;
    Ok(())
}

pub(super) fn gone(removed: io::Result<()>) -> io::Result<()> {
    match removed {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        removed => removed,
    }
}

/// Renames a file while `still` holds, which is asked again before every try. `false` when it
/// no longer does.
pub(super) fn rename_while(
    from: &Path,
    to: &Path,
    still: impl Fn() -> anyhow::Result<bool>,
) -> anyhow::Result<bool> {
    change_while(still, || fs::rename(from, to))
}

/// Deletes a file while `still` holds, which is asked again before every try. `false` when it
/// no longer does.
pub(super) fn remove_while(
    file: &Path,
    still: impl Fn() -> anyhow::Result<bool>,
) -> anyhow::Result<bool> {
    change_while(still, || gone(fs::remove_file(file)))
}

fn change_while(
    still: impl Fn() -> anyhow::Result<bool>,
    change: impl Fn() -> io::Result<()>,
) -> anyhow::Result<bool> {
    let mut holds = true;
    retrying(|| {
        holds = still()?;
        Ok(if holds { change() } else { Ok(()) })
    })?;
    Ok(holds)
}

pub(super) fn patiently(mut attempt: impl FnMut() -> io::Result<()>) -> io::Result<()> {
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

/// The first folder between the root and the file that is a link or a junction, which would lead
/// out of the root, or no folder at all.
pub(in crate::moves) fn link_on_the_way<'a>(
    root: &Path,
    path: &'a str,
) -> anyhow::Result<Option<&'a str>> {
    for folder in folders_above(path) {
        match root.join(folder).symlink_metadata() {
            Ok(about) if about.is_dir() => {}
            Ok(_) => return Ok(Some(folder)),
            Err(err) if err.kind() == ErrorKind::NotFound => break,
            Err(err) => return Err(err).with_context(|| format!("reading {folder}")),
        }
    }
    Ok(None)
}

pub(super) fn no_link_on_the_way(root: &Path, path: &str) -> anyhow::Result<()> {
    match link_on_the_way(root, path)? {
        Some(folder) => anyhow::bail!("{folder} is a link or a file here"),
        None => Ok(()),
    }
}

/// Whether this is a folder itself and not a link to one.
pub(in crate::moves) fn is_real_folder(folder: &Path) -> bool {
    folder.symlink_metadata().is_ok_and(|about| about.is_dir())
}

pub(super) fn make_folders(root: &Path, path: &str) -> anyhow::Result<()> {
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

/// The files in a folder named `before` and a number, in the order of those.
pub(super) fn numbered(folder: &Path, before: &str) -> anyhow::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for name in names_in(folder)? {
        let number = name.to_str().and_then(|name| name.strip_prefix(before));
        if let Some(n) = number.and_then(|n| n.parse::<u32>().ok()) {
            found.push((n, folder.join(name)));
        }
    }
    found.sort();
    Ok(found.into_iter().map(|(_, file)| file).collect())
}

/// What is in a folder; nothing when it is not there.
pub(super) fn names_in(folder: &Path) -> anyhow::Result<Vec<OsString>> {
    let reading = || format!("reading {}", folder.display());
    let entries = match fs::read_dir(folder) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.with_context(reading)?,
    };
    entries
        .map(|entry| Ok(entry.with_context(reading)?.file_name()))
        .collect()
}

/// Fails for a path that could mean anything but a file below the folder it is joined to.
pub(super) fn check_path(path: &str) -> anyhow::Result<()> {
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
