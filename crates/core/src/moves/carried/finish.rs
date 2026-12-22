//! Ending an install for good, once the session is this device's.

use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use anyhow::Context;
use feresa_protocol::MoveId;

use super::disk::{
    There, gone, link_on_the_way, names_in, numbered, patiently, remove_while, rename_while, state,
};
use super::{BEGUN, FINISHED, FilesUndo, FilesUndone, OUTCOME, PLACING, TAKEN_OUT, step};
use crate::store::is_id;

/// Under the data folder, with a folder for each move.
const KEPT_DIR: &str = "kept";

impl FilesUndo {
    /// Deletes what was set aside, after the go or after an undo, and answers where the files
    /// are now that must not go: under `<data_dir>\kept\<move>`. Those are, after the go, an
    /// older conversation that the one in its place does not go on from, and after an undo what
    /// that named as kept. A file in the folder set aside that none of this put there stays
    /// where it is and is named too. Nothing can be undone from then on. After an error it can
    /// be run again, and a second time it only answers the same again. Blocks.
    pub fn finish(&self, data_dir: &Path, id: &MoveId) -> anyhow::Result<Vec<PathBuf>> {
        anyhow::ensure!(is_id(&id.0), "the move's id is not one Feresa made");
        let kept = data_dir.join(KEPT_DIR).join(&id.0);
        let mut not_ours = Vec::new();
        if self.aside.exists() {
            for (at, file) in self.must_stay()? {
                self.keep(at, &file, &kept)?;
                step()?;
            }
            not_ours = self.clear_aside()?;
        }
        let mut all = Vec::new();
        for placed in &self.files {
            let first = kept.join(&placed.path);
            let (Some(folder), Some(name)) = (first.parent(), first.file_name()) else {
                continue;
            };
            let others = numbered(folder, &format!("{}-", name.to_string_lossy()))?;
            if first.exists() {
                all.push(first);
            }
            all.extend(others);
        }
        all.extend(not_ours);
        Ok(all)
    }

    /// The files set aside that must not go, each with which one it is a version of.
    fn must_stay(&self) -> anyhow::Result<Vec<(usize, PathBuf)>> {
        let (begun, finished) = (self.aside.join(BEGUN), self.aside.join(FINISHED));
        let undone = self.outcome()?;
        if begun.exists() {
            anyhow::ensure!(
                self.aside.join(PLACING).exists()
                    && !self.waiting().exists()
                    && undone == FilesUndone::default(),
                "the files are neither all in place nor all taken out again"
            );
            patiently(|| fs::rename(&begun, &finished))?;
            step()?;
        }
        let mut stay = Vec::new();
        for (at, placed) in self.files.iter().enumerate() {
            let older = self.older(at);
            if finished.exists() {
                if self.keeps_unless_continued
                    && placed.was.is_some()
                    && older.exists()
                    && !self.goes_on_from(&placed.path, &older)?
                {
                    stay.push((at, older));
                }
                continue;
            }
            stay.extend(
                self.changed(at)?
                    .into_iter()
                    .chain([older])
                    .filter(|file| undone.kept.contains(file) && file.exists())
                    .map(|file| (at, file)),
            );
        }
        Ok(stay)
    }

    /// Whether the file in place begins with every byte of the older one.
    fn goes_on_from(&self, path: &str, older: &Path) -> anyhow::Result<bool> {
        let file = self.root.join(path);
        if link_on_the_way(&self.root, path)?.is_some() || file.is_symlink() {
            return Ok(false);
        }
        // One that cannot be read now is not known to have it all.
        let Ok(file) = File::open(&file) else {
            return Ok(false);
        };
        let mut older = BufReader::new(File::open(older)?);
        let mut file = BufReader::new(file);
        let (mut was, mut is) = (vec![0; 64 * 1024], vec![0; 64 * 1024]);
        loop {
            let read = older.read(&mut was).context("reading an older version")?;
            if read == 0 {
                return Ok(true);
            }
            if file.read_exact(&mut is[..read]).is_err() || is[..read] != was[..read] {
                return Ok(false);
            }
        }
    }

    /// Moves a file set aside to where it stays, beside any other version of it.
    fn keep(&self, at: usize, file: &Path, kept: &Path) -> anyhow::Result<()> {
        let path = &self.files[at].path;
        let There::File(hash) = state(file)? else {
            anyhow::bail!("{} is not a file any more", file.display());
        };
        for place in places(kept, path) {
            match state(&place)? {
                There::Nothing => {
                    if let Some(folder) = place.parent() {
                        fs::create_dir_all(folder)?;
                    }
                    let is_free = || Ok(matches!(state(&place)?, There::Nothing));
                    let moved = rename_while(file, &place, is_free)
                        .with_context(|| format!("keeping an older {path}"))?;
                    anyhow::ensure!(moved, "{} was made just now", place.display());
                    return Ok(());
                }
                There::File(there) if there == hash => {
                    let is_there =
                        || Ok(matches!(state(&place)?, There::File(there) if there == hash));
                    anyhow::ensure!(
                        remove_while(file, is_there)?,
                        "{} was changed just now",
                        place.display()
                    );
                    return Ok(());
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Deletes what install and undo put aside, by name, and answers what else is there. While
    /// there is something, the marks and the outcome stay, by which a later run knows its way.
    fn clear_aside(&self) -> anyhow::Result<Vec<PathBuf>> {
        for at in 0..self.files.len() {
            self.delete_aside(&at.to_string())?;
            self.delete_aside(&format!("{at}.copying"))?;
        }
        self.delete_aside(&format!("{OUTCOME}.new"))?;
        let marks = [PLACING, TAKEN_OUT, OUTCOME, FINISHED];
        let mut others = names_in(&self.aside)?;
        others.retain(|name| !marks.iter().any(|mark| name == mark));
        if !others.is_empty() {
            return Ok(others.iter().map(|name| self.aside.join(name)).collect());
        }
        for mark in marks {
            self.delete_aside(mark)?;
        }
        patiently(|| gone(fs::remove_dir(&self.aside)))
            .with_context(|| format!("deleting {}", self.aside.display()))?;
        Ok(Vec::new())
    }

    fn delete_aside(&self, name: &str) -> anyhow::Result<()> {
        let file = self.aside.join(name);
        patiently(|| gone(fs::remove_file(&file)))
            .with_context(|| format!("deleting {}", file.display()))?;
        step()
    }
}

/// Where versions of a file are kept: under its own path, then with a number after it.
fn places(kept: &Path, path: &str) -> impl Iterator<Item = PathBuf> {
    (1..).map(move |n| match n {
        1 => kept.join(path),
        n => kept.join(format!("{path}-{n}")),
    })
}
