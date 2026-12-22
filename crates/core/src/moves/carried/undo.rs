//! Taking installed files out again.

use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::Context;

use super::disk::{
    There, copy_file, gone, is_real_folder, link_on_the_way, no_link_on_the_way, numbered,
    patiently, remove_while, rename_while, state,
};
use super::{BEGUN, Entry, FilesUndo, FilesUndone, OUTCOME, PLACING, Placed, TAKEN_OUT, step};

impl FilesUndo {
    /// Puts everything back as it was, except for what was changed since. After an install that
    /// never began it does nothing, and a second time it only answers the same again; after an
    /// error it can be run again.
    pub fn undo(&self) -> anyhow::Result<FilesUndone> {
        let mut undone = self.outcome()?;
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
            if self.is_real_below_root(folder) {
                // One that holds something by now stays.
                let _ = fs::remove_dir(folder);
            }
        }
        step()?;
        patiently(|| gone(fs::remove_file(&begun)))?;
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
    pub(super) fn waiting(&self) -> PathBuf {
        self.root.join(format!(".feresa-{}", self.id))
    }

    pub(super) fn older(&self, at: usize) -> PathBuf {
        self.aside.join(at.to_string())
    }

    pub(super) fn lands_as(&self, under: &str, entry: &Entry, placed: &Placed) -> bool {
        match under {
            "" => placed.path == entry.path,
            under => placed
                .path
                .strip_prefix(under)
                .and_then(|path| path.strip_prefix('/'))
                .is_some_and(|path| path == entry.path),
        }
    }

    /// Whether neither the folder nor one above it below the root is a link by now.
    fn is_real_below_root(&self, folder: &Path) -> bool {
        is_real_folder(folder)
            && folder
                .ancestors()
                .take_while(|above| *above != self.root && above.starts_with(&self.root))
                .all(is_real_folder)
    }

    /// What earlier runs did not put back.
    pub(super) fn outcome(&self) -> anyhow::Result<FilesUndone> {
        let saved = self.aside.join(OUTCOME);
        let mut undone = match fs::read(&saved) {
            Ok(found) => serde_json::from_slice(&found)
                .with_context(|| format!("reading {}", saved.display()))?,
            Err(err) if err.kind() == ErrorKind::NotFound => FilesUndone::default(),
            Err(err) => return Err(err).with_context(|| format!("reading {}", saved.display())),
        };
        // One kept just before a crash is there without having been written down.
        for at in 0..self.files.len() {
            for kept in self.changed(at)? {
                add(&mut undone.left, self.files[at].path.clone());
                add(&mut undone.kept, kept);
            }
        }
        Ok(undone)
    }

    /// Written before anything is changed on account of it.
    fn save(&self, undone: &FilesUndone) -> anyhow::Result<()> {
        let new = self.aside.join(format!("{OUTCOME}.new"));
        let mut file = File::create(&new)?;
        file.write_all(&serde_json::to_vec(undone)?)?;
        file.sync_all()?;
        drop(file);
        patiently(|| fs::rename(&new, self.aside.join(OUTCOME)))?;
        step()
    }

    /// Deletes the files that are not in place, and nothing else that may be in their folder.
    /// Those of an install cut off while writing them need not be whole.
    fn clear_waiting(&self, whole: bool, undone: &mut FilesUndone) -> anyhow::Result<()> {
        let waiting = self.waiting();
        if !waiting.exists() {
            return Ok(());
        }
        for at in 0..self.files.len() {
            let ours = waiting.join(at.to_string());
            // A program that had it open while it was taken out can still write to it.
            let as_expected = || {
                Ok(!whole
                    || match state(&ours)? {
                        There::Nothing => true,
                        there => self.is_ours(at, &there),
                    })
            };
            if !remove_while(&ours, as_expected)
                .with_context(|| format!("deleting {}", ours.display()))?
            {
                self.keep_changed(at, &ours, undone)?;
            }
            // A copy of what is set aside.
            patiently(|| gone(fs::remove_file(waiting.join(format!("{at}.older")))))?;
            step()?;
        }
        match patiently(|| gone(fs::remove_dir(&waiting))) {
            Err(err) if err.kind() == ErrorKind::DirectoryNotEmpty => {
                add(&mut undone.left, waiting.display().to_string());
                self.save(undone)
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
        if link_on_the_way(&self.root, &placed.path)?.is_some() {
            return self.leave(at, undone);
        }
        if ours.exists() {
            // Not in place. An older file still waiting was on its way back.
            if older.exists() {
                self.put_back(at, &older, &file, undone)?;
            }
            if !self.is_ours(at, &state(&ours)?) {
                self.keep_changed(at, &ours, undone)?;
            }
            return Ok(());
        }
        match (state(&file)?, &placed.was) {
            (there, _) if self.is_ours(at, &there) => {}
            (There::File(hash), Some(was)) if hash == *was => return Ok(()),
            (There::Nothing, None) => return Ok(()),
            _ => return self.leave(at, undone),
        }
        fs::create_dir_all(&waiting)?;
        if let Some(was) = &placed.was {
            anyhow::ensure!(
                copy_file(&self.older(at), &older)? == *was,
                "the older version set aside is damaged"
            );
        }
        step()?;
        let still_ours = || {
            Ok(link_on_the_way(&self.root, &placed.path)?.is_none()
                && self.is_ours(at, &state(&file)?))
        };
        if !rename_while(&file, &ours, still_ours)? {
            return self.leave(at, undone);
        }
        step()?;
        // Looked at once more where nobody else can change it.
        if !self.is_ours(at, &state(&ours)?) {
            self.keep_changed(at, &ours, undone)?;
        } else if placed.was.is_some() {
            self.put_back(at, &older, &file, undone)?;
            step()?;
        }
        Ok(())
    }

    fn is_ours(&self, at: usize, there: &There) -> bool {
        matches!(there, There::File(hash) if *hash == self.files[at].sha256)
    }

    /// Whether a file can go back to its place: the folder is still there, and nothing in it has
    /// the name.
    fn is_free(&self, at: usize) -> anyhow::Result<bool> {
        let path = &self.files[at].path;
        let file = self.root.join(path);
        Ok(link_on_the_way(&self.root, path)?.is_none()
            && file.parent().is_some_and(is_real_folder)
            && matches!(state(&file)?, There::Nothing))
    }

    fn leave(&self, at: usize, undone: &mut FilesUndone) -> anyhow::Result<()> {
        let placed = &self.files[at];
        add(&mut undone.left, placed.path.clone());
        let is_back = link_on_the_way(&self.root, &placed.path)?.is_none()
            && matches!(
                (state(&self.root.join(&placed.path))?, &placed.was),
                (There::File(hash), Some(was)) if hash == *was
            );
        if placed.was.is_some() && !is_back {
            add(&mut undone.kept, self.older(at));
        }
        self.save(undone)
    }

    fn put_back(
        &self,
        at: usize,
        older: &Path,
        file: &Path,
        undone: &mut FilesUndone,
    ) -> anyhow::Result<()> {
        if !rename_while(older, file, || self.is_free(at))? {
            self.leave(at, undone)?;
        }
        Ok(())
    }

    /// Puts back a file that was changed at the very moment it was taken out, or keeps it aside
    /// when its place is taken by now.
    fn keep_changed(&self, at: usize, ours: &Path, undone: &mut FilesUndone) -> anyhow::Result<()> {
        let path = &self.files[at].path;
        if !rename_while(ours, &self.root.join(path), || self.is_free(at))? {
            let copy = self.aside.join(format!("{at}.copying"));
            let hash = copy_file(ours, &copy)?;
            let is_copy = |there: There| matches!(there, There::File(now) if now == hash);
            // A run cut off right here has copied it before.
            let mut kept = None;
            for changed in self.changed(at)? {
                if is_copy(state(&changed)?) {
                    kept = Some(changed);
                }
            }
            let kept = match kept {
                Some(kept) => kept,
                None => {
                    let mut n = 1;
                    let mut kept = self.aside.join(format!("{at}.changed-{n}"));
                    while kept.exists() {
                        n += 1;
                        kept = self.aside.join(format!("{at}.changed-{n}"));
                    }
                    patiently(|| fs::rename(&copy, &kept))?;
                    kept
                }
            };
            step()?;
            add(&mut undone.kept, kept);
            self.leave(at, undone)?;
            let as_copied = || {
                Ok(match state(ours)? {
                    There::Nothing => true,
                    there => is_copy(there),
                })
            };
            anyhow::ensure!(
                remove_while(ours, as_copied)?,
                "{path} is still being written to"
            );
            return Ok(());
        }
        self.leave(at, undone)
    }

    /// The versions of a file kept because they were changed while it was taken out.
    pub(super) fn changed(&self, at: usize) -> anyhow::Result<Vec<PathBuf>> {
        numbered(&self.aside, &format!("{at}.changed-"))
    }
}

/// Lists what a run cut off before finds again only once.
fn add<T: PartialEq>(list: &mut Vec<T>, one: T) {
    if !list.contains(&one) {
        list.push(one);
    }
}
