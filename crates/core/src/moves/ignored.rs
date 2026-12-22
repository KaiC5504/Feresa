//! Carrying the single files git ignores, such as `.env`, which the session's work leaves out.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context;

use super::carried::{self, FilesUndo, Install, no_link_on_the_way};
use super::is_signing_key;
use crate::git;

const MB: u64 = 1024 * 1024;
const LARGEST_MB: u64 = 5;
const IN_ALL_MB: u64 = 50;
const NAME: &str = "ignored";
const LIST_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picked {
    /// Relative to the folder.
    pub files: Vec<PathBuf>,
    /// Each with why, such as `cert.pem (a key or certificate)`.
    pub left_out: Vec<String>,
    /// The wholly ignored folders, such as `node_modules`, which stay behind and can be made
    /// again there.
    pub folders: Vec<String>,
}

/// The ignored files that go along, and what does not.
pub async fn pick(folder: &Path) -> anyhow::Result<Picked> {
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
    let said = git::output_within(folder, &args, LIST_TIMEOUT).await?;
    git::succeeded(folder, &args, said.status, &said.stderr)?;
    let mut picked = Picked {
        files: Vec::new(),
        left_out: Vec::new(),
        folders: Vec::new(),
    };
    let mut in_all = 0;
    let listed = String::from_utf8_lossy(&said.stdout);
    let listed: Vec<_> = listed.split('\0').filter(|path| !path.is_empty()).collect();
    for path in &listed {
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
        let why_not = if about.is_symlink() || no_link_on_the_way(folder, path).is_err() {
            "a link".to_owned()
        } else if !about.is_file() {
            continue;
        } else if is_signing_key(Path::new(path)) {
            "a key or certificate".to_owned()
        } else if about.len() > LARGEST_MB * MB {
            format!("over {LARGEST_MB} MB")
        } else if in_all + about.len() > IN_ALL_MB * MB {
            format!("over {IN_ALL_MB} MB in all")
        } else {
            in_all += about.len();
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

/// Packs the picked files into a folder, and answers everything left out, with why. Blocks.
pub fn pack(folder: &Path, picked: &Picked, into: &Path) -> anyhow::Result<Vec<String>> {
    let files = picked
        .files
        .iter()
        .map(|path| {
            let name = path.to_str().context("a file's name is not valid text")?;
            Ok((name.to_owned(), folder.join(path)))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let unread = carried::pack(&files, into, NAME)?;
    let mut left_out = picked.left_out.clone();
    left_out.extend(unread.iter().map(|path| unreadable(path)));
    Ok(left_out)
}

/// Puts packed files into the folder the work landed in, keeping the ones they replace under
/// `aside`. `record` gets the way back before the first change. Blocks.
pub fn install(
    from: &Path,
    folder: &Path,
    aside: &Path,
    record: impl FnOnce(&FilesUndo) -> anyhow::Result<()>,
) -> anyhow::Result<FilesUndo> {
    let install = Install {
        from,
        name: NAME,
        root: folder,
        under: "",
        aside,
    };
    carried::install(&install, |_| true, record)
}
