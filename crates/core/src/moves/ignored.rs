//! Carrying the single files git ignores, such as `.env`, which the session's work leaves out.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context;

use super::carried::{
    self, FilesUndo, Hashes, Install, Limits, MB, Packed, Replaces, is_waiting, link_on_the_way,
};
use super::never_sent;
use crate::git;

const LIMITS: Limits = Limits {
    each: 5 * MB,
    in_all: 50 * MB,
};
const NAME: &str = "ignored";
const LIST_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picked {
    /// Relative to the folder.
    pub files: Vec<PathBuf>,
    /// Each with why, such as `cert.pem (a key or certificate)`.
    pub left_out: Vec<String>,
    /// The keys and sign-in files, where they are asked for apart from what is left out.
    pub keys: Vec<String>,
    /// The wholly ignored folders, such as `node_modules`, which stay behind and can be made
    /// again there.
    pub folders: Vec<String>,
}

/// The ignored files that go along, and what does not.
pub async fn pick(folder: &Path) -> anyhow::Result<Picked> {
    pick_within(folder, &LIMITS, false).await
}

/// As `pick`, however large the files are, and with the keys apart.
pub(crate) async fn pick_all(folder: &Path) -> anyhow::Result<Picked> {
    pick_within(folder, &Limits::NONE, true).await
}

async fn pick_within(folder: &Path, limits: &Limits, keys_apart: bool) -> anyhow::Result<Picked> {
    let args = [
        "-c",
        "core.longpaths=true",
        "-c",
        "core.fsmonitor=false",
        "ls-files",
        "-oi",
        "--exclude-standard",
        "--directory",
        "-z",
    ];
    let listed = git::run_within(folder, &args, LIST_TIMEOUT).await?;
    let mut picked = Picked {
        files: Vec::new(),
        left_out: Vec::new(),
        keys: Vec::new(),
        folders: Vec::new(),
    };
    let mut room = limits.room();
    let listed = String::from_utf8_lossy(&listed);
    let listed: Vec<_> = listed.split('\0').filter(|path| !path.is_empty()).collect();
    for path in &listed {
        // What an install or an undo is doing here, or had to leave.
        if path.split('/').next().is_some_and(is_waiting) {
            continue;
        }
        if let Some(name) = path.strip_suffix('/') {
            // Git also lists a folder that merely has nothing but ignored files in it, and then
            // those one by one.
            let one_by_one = listed
                .iter()
                .any(|other| other != path && other.starts_with(path));
            let link = folder
                .join(name)
                .symlink_metadata()
                .is_ok_and(|about| about.is_symlink());
            if !one_by_one && !link {
                picked.folders.push(name.to_owned());
            }
            continue;
        }
        let about = match folder.join(path).symlink_metadata() {
            Ok(about) => about,
            Err(err) if err.kind() == ErrorKind::NotFound => continue,
            Err(err) => {
                tracing::warn!("cannot read {path}: {err}");
                picked.left_out.push(unreadable(path));
                continue;
            }
        };
        let why_not = if about.is_symlink() || link_on_the_way(folder, path)?.is_some() {
            "a link".to_owned()
        } else if !about.is_file() {
            continue;
        } else if let Some(what) = never_sent(&folder.join(path)) {
            if keys_apart {
                picked.keys.push((*path).to_owned());
                continue;
            }
            what.to_owned()
        } else if let Err(over) = room.take(about.len()) {
            over
        } else {
            picked.files.push(PathBuf::from(path));
            continue;
        };
        picked.left_out.push(format!("{path} ({why_not})"));
    }
    picked.folders.sort();
    Ok(picked)
}

fn unreadable(path: &str) -> String {
    format!("{path} (could not be read)")
}

/// Packs the picked files into a folder. What it answers names everything left out, by `pick`
/// too; the hashes are for the sender to keep, for the day the session comes back. Blocks.
pub fn pack(folder: &Path, picked: &Picked, into: &Path) -> anyhow::Result<Packed> {
    let files = picked
        .files
        .iter()
        .map(|path| {
            let name = path.to_str().context("a file's name is not valid text")?;
            Ok((name.to_owned(), folder.join(path)))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let mut packed = carried::pack(&files, Some(folder), &LIMITS, into, NAME)?;
    packed.left_out.splice(..0, picked.left_out.iter().cloned());
    Ok(packed)
}

/// Puts packed files into the folder the work landed in, keeping the ones they replace under
/// `aside`. `last_sent` are the hashes of what this device sent when the session left it, or
/// nothing: a file here that is neither as it was sent then nor as it arrives now was changed
/// here, so it stays and `FilesUndo::stayed` names it. `record` gets the way back before the
/// first change. Blocks.
pub fn install(
    from: &Path,
    folder: &Path,
    aside: &Path,
    last_sent: &Hashes,
    record: impl FnOnce(&FilesUndo) -> anyhow::Result<()>,
) -> anyhow::Result<FilesUndo> {
    let install = Install {
        from,
        name: NAME,
        root: folder,
        under: "",
        aside,
        replaces: Replaces::Only(last_sent),
        keeps_unless_continued: false,
    };
    // The other device keeps these rules too, but what it sent is not to be relied on.
    let mut room = LIMITS.room();
    let allowed = |path: &str, bytes| {
        if let Some(what) = never_sent(&folder.join(path)) {
            anyhow::bail!("{path} is {what}, which is never sent");
        }
        room.take(bytes)
            .map_err(|over| anyhow::anyhow!("{path} is {over}"))
    };
    carried::install(&install, allowed, record)
}
