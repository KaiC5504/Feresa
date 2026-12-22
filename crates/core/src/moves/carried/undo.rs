//! Taking installed files out again.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::Context;

use super::disk::{
    There, copy_file, gone, no_link_on_the_way, patiently, rename_while, retrying, state,
};
use super::{BEGUN, Entry, FilesUndo, FilesUndone, PLACING, Placed, TAKEN_OUT, step};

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
