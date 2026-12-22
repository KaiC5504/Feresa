//! The folder where files are while they are exchanged. It lies in the project, so git is told to
//! see nothing in it for as long as it holds anything: it can have what is in a `.env`.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::Context;

use super::disk::{There, delete, gone, is, is_real_folder, look, names_in, patiently, read_list};
use super::{FilesUndo, LONGEST_LIST, Placed, step};
use crate::moves::exchange::there;
use crate::store::is_id;

const PREFIX: &str = ".feresa-";
/// Hides itself too.
const IGNORE: &str = ".gitignore";
const EVERYTHING: &str = "*\n";
/// Begins the line that an undo adds when it is over and the folder has to stay. The files that
/// were exchanged follow, by which a later run knows the copies in there.
const OVER: &str = "# ";

/// Whether a folder has the name of one of these.
pub(in crate::moves) fn is_waiting(name: &str) -> bool {
    name.strip_prefix(PREFIX).is_some_and(is_id)
}

impl FilesUndo {
    /// Where files are before they are in place, on the same drive as that.
    pub(super) fn waiting(&self) -> PathBuf {
        self.root.join(format!("{PREFIX}{}", self.id))
    }

    pub(super) fn open_waiting(&self) -> anyhow::Result<()> {
        let folder = self.waiting();
        fs::create_dir_all(&folder)?;
        // One cut off while it was written is not whole.
        if !fs::read(folder.join(IGNORE)).is_ok_and(|it| it.starts_with(EVERYTHING.as_bytes())) {
            write_ignore(&folder, EVERYTHING)?;
        }
        step()
    }

    /// Lets a later run clear the folder away, now that this move no longer needs it.
    pub(super) fn leave_waiting(&self) -> anyhow::Result<()> {
        let files = serde_json::to_string(&self.files)?;
        write_ignore(&self.waiting(), &format!("{EVERYTHING}{OVER}{files}\n"))?;
        step()
    }
}

fn write_ignore(folder: &Path, text: &str) -> anyhow::Result<()> {
    let ignore = folder.join(IGNORE);
    let new = if there(&ignore) {
        folder.join(format!("{IGNORE}.new"))
    } else {
        ignore.clone()
    };
    let mut file = File::create(&new)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    if new != ignore {
        step()?;
        patiently(|| fs::rename(&new, &ignore))?;
    }
    Ok(())
}

/// Deletes the folder. `false` when anything is still in it, which git then goes on ignoring.
pub(super) fn close(folder: &Path) -> anyhow::Result<bool> {
    delete(&folder.join(format!("{IGNORE}.new")))?;
    if names_in(folder)?.iter().any(|name| name != IGNORE) {
        return Ok(false);
    }
    let ignore = folder.join(IGNORE);
    let text = fs::read_to_string(&ignore)
        .ok()
        .filter(|text| text.starts_with(EVERYTHING))
        .unwrap_or_else(|| EVERYTHING.to_owned());
    delete(&ignore)?;
    step()?;
    match patiently(|| gone(fs::remove_dir(folder))) {
        Err(err) if is(&err, ErrorKind::DirectoryNotEmpty) => {
            write_ignore(folder, &text)?;
            Ok(false)
        }
        done => done
            .map(|()| true)
            .with_context(|| format!("deleting {}", folder.display())),
    }
}

/// Clears away the folders that undos which are over had to leave in the root, and answers those
/// that hold anything not known to be a copy.
pub(super) fn clear_leftovers(root: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut stay = Vec::new();
    for name in names_in(root)? {
        let folder = root.join(&name);
        if !name.to_str().is_some_and(is_waiting) || !is_real_folder(&folder) {
            continue;
        }
        // The others are at work, or their own undo is still to come.
        let Some(files) = files_of_one_over(&folder) else {
            continue;
        };
        let cleared = clear_leftover(&folder, &files).unwrap_or_else(|err| {
            tracing::warn!("cannot clear {}: {err:#}", folder.display());
            false
        });
        if !cleared {
            stay.push(folder);
        }
    }
    Ok(stay)
}

fn files_of_one_over(folder: &Path) -> Option<Vec<Placed>> {
    let text = String::from_utf8(read_list(&folder.join(IGNORE), LONGEST_LIST).ok()?).ok()?;
    let files = text.strip_prefix(EVERYTHING)?.strip_prefix(OVER)?;
    serde_json::from_str(files).ok()
}

fn clear_leftover(folder: &Path, files: &[Placed]) -> anyhow::Result<bool> {
    // By name what each file here has to be a copy of. The same bytes under another name can be
    // the owner's.
    let mut ours = HashMap::new();
    for (n, placed) in files.iter().enumerate() {
        ours.insert(n.to_string(), Some(&placed.sha256));
        for older in ["was", "older"] {
            ours.insert(format!("{n}.{older}"), placed.was.as_ref());
        }
    }
    let mut copies = Vec::new();
    for name in names_in(folder)? {
        if name == IGNORE {
            continue;
        }
        let Some(expected) = name.to_str().and_then(|name| ours.get(name)) else {
            return Ok(false);
        };
        let file = folder.join(&name);
        let Some(held) = look(&file)? else {
            return Ok(false);
        };
        let There::File(hash) = &held.there else {
            return Ok(false);
        };
        if *expected != Some(hash) {
            return Ok(false);
        }
        copies.push(held);
    }
    for copy in copies {
        copy.delete()?;
    }
    close(folder)
}
