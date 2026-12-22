//! Taking installed files out again.

use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use anyhow::Context;

use super::disk::{
    There, copy_file, delete, gone, is, is_real_folder, is_same, link_on_the_way, look, names_in,
    no_link_on_the_way, numbered, patiently, state,
};
use super::waiting::{clear_leftovers, close, is_waiting};
use super::{
    BEGUN, Entry, FilesUndo, FilesUndone, LINKS, MovedOut, OUTCOME, PLACING, Placed, TAKEN_OUT,
    step,
};
use crate::moves::exchange::{patiently_blocking, put, there};

impl FilesUndo {
    /// Puts everything back as it was, except for what was changed since. After an install that
    /// never began it does nothing, and a second time it only answers the same again; after an
    /// error it can be run again. Like every run it first clears away folders that undos of
    /// earlier moves had to leave in the root, and names those it cannot.
    pub fn undo(&self) -> anyhow::Result<FilesUndone> {
        let leftovers = clear_leftovers(&self.root)?;
        let begun = self.aside.join(BEGUN);
        if !begun.exists() {
            // Empty when the run that cleared it was cut off right at the end.
            let _ = fs::remove_dir(self.waiting());
        }
        let mut undone = self.outcome()?;
        for folder in leftovers {
            add(&mut undone.left, folder.display().to_string());
        }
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

    /// Where a new file is until it is in place.
    pub(super) fn incoming(&self, at: usize) -> PathBuf {
        self.waiting().join(at.to_string())
    }

    /// Where the file that a new one replaces is until that is in place.
    pub(super) fn replaced(&self, at: usize) -> PathBuf {
        self.waiting().join(format!("{at}.was"))
    }

    /// Where the drive is tried out.
    pub(super) fn trial(&self) -> PathBuf {
        self.waiting().join("trial")
    }

    pub(super) fn has_links(&self) -> bool {
        self.aside.join(LINKS).exists()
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
        // Folders a later run cleared away.
        undone.left.retain(|left| {
            let left = Path::new(left);
            let name = left.file_name().and_then(|name| name.to_str());
            !left.is_absolute() || !name.is_some_and(is_waiting) || there(left)
        });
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
        for (at, placed) in self.files.iter().enumerate() {
            let ours = Some(&placed.sha256);
            for (file, expected) in [
                (self.incoming(at), ours),
                (self.replaced(at), placed.was.as_ref()),
            ] {
                match look(&file)? {
                    // It stays, and so does the folder, which is named for it.
                    None if whole => self.leave(at, undone)?,
                    None => {}
                    Some(held) => match &held.there {
                        There::Nothing => {}
                        There::File(hash) if !whole || Some(hash) == expected => held.delete()?,
                        _ => {
                            drop(held);
                            self.keep_changed(at, &file, undone)?;
                        }
                    },
                }
                step()?;
            }
            // A copy of what is set aside, or a second name of the file in place. If it cannot
            // go, the folder is named below.
            let _ = delete(&self.on_its_way_back(at));
            step()?;
        }
        let trial = self.trial();
        for name in names_in(&trial)? {
            let file = trial.join(name);
            let about = file.symlink_metadata()?;
            // What a try cut off leaves is empty.
            if about.is_file() && about.len() == 0 {
                delete(&file)?;
            }
        }
        let _ = fs::remove_dir(&trial);
        if !close(&waiting)? {
            add(&mut undone.left, waiting.display().to_string());
            self.save(undone)?;
            self.leave_waiting()?;
        }
        Ok(())
    }

    fn take_out(&self, at: usize, undone: &mut FilesUndone) -> anyhow::Result<()> {
        let placed = &self.files[at];
        let file = self.root.join(&placed.path);
        let ours = self.incoming(at);
        if link_on_the_way(&self.root, &placed.path)?.is_some() {
            return self.leave(at, undone);
        }
        if self.is_second_name(&ours, &file)? {
            // In place, only cut off before its first name was taken away.
            if delete(&ours).is_err() {
                return self.leave(at, undone);
            }
            step()?;
        }
        if !there(&ours) {
            match (look(&file)?.map(|held| held.there), &placed.was) {
                (Some(there), _) if self.is_ours(at, &there) => {}
                (Some(There::File(hash)), Some(was)) if hash == *was => return Ok(()),
                (Some(There::Nothing), None) => return Ok(()),
                _ => return self.leave(at, undone),
            }
            self.open_waiting()?;
            if let Some(was) = &placed.was
                && !there(&self.replaced(at))
            {
                let older = self.on_its_way_back(at);
                delete(&older)?;
                anyhow::ensure!(
                    copy_file(&self.older(at), &older)? == *was,
                    "the older version set aside is damaged"
                );
            }
            step()?;
            match self.move_out(at, &ours, &placed.sha256)? {
                MovedOut::Yes => step()?,
                MovedOut::Changed | MovedOut::InUse => return self.leave(at, undone),
            }
        }
        // Looked at once more where nobody else can change it.
        let taken = look(&ours)?;
        if !taken.is_some_and(|held| self.is_ours(at, &held.there)) {
            self.keep_changed(at, &ours, undone)?;
        }
        let replaced = self.replaced(at);
        if there(&replaced) {
            let held = look(&replaced)?.map(|held| held.there);
            if !matches!((&held, &placed.was), (Some(There::File(hash)), Some(was)) if hash == was)
            {
                return self.keep_changed(at, &replaced, undone);
            }
        }
        for older in [replaced, self.on_its_way_back(at)] {
            if there(&older) {
                if !self.put_back(at, &older)? {
                    self.leave(at, undone)?;
                }
                break;
            }
        }
        Ok(())
    }

    /// Moves a file out of its place to a free name, if it still has this hash. What was moved
    /// has to be looked at again: a program can put another file there in between.
    pub(super) fn move_out(&self, at: usize, to: &Path, hash: &str) -> anyhow::Result<MovedOut> {
        let path = &self.files[at].path;
        let file = self.root.join(path);
        anyhow::ensure!(!there(to), "{} is there already", to.display());
        no_link_on_the_way(&self.root, path)?;
        let Some(held) = look(&file)? else {
            return Ok(MovedOut::InUse);
        };
        if !matches!(&held.there, There::File(now) if now == hash) {
            return Ok(MovedOut::Changed);
        }
        step()?;
        let moved = patiently_blocking(
            || no_link_on_the_way(&self.root, path),
            || fs::rename(&file, to),
        );
        match moved {
            Err(err) if is(&err, ErrorKind::NotFound) => Ok(MovedOut::Changed),
            moved => moved.map(|()| MovedOut::Yes),
        }
    }

    fn is_second_name(&self, one: &Path, other: &Path) -> anyhow::Result<bool> {
        Ok(self.has_links() && is_same(one, other)?)
    }

    fn is_ours(&self, at: usize, there: &There) -> bool {
        matches!(there, There::File(hash) if *hash == self.files[at].sha256)
    }

    /// Where a copy of the older file is before it is back in place.
    fn on_its_way_back(&self, at: usize) -> PathBuf {
        self.waiting().join(format!("{at}.older"))
    }

    fn leave(&self, at: usize, undone: &mut FilesUndone) -> anyhow::Result<()> {
        let placed = &self.files[at];
        add(&mut undone.left, placed.path.clone());
        let is_back = link_on_the_way(&self.root, &placed.path)?.is_none()
            && matches!(
                (state(&self.root.join(&placed.path)), &placed.was),
                (Ok(There::File(hash)), Some(was)) if hash == *was
            );
        if placed.was.is_some() && !is_back {
            add(&mut undone.kept, self.older(at));
        }
        self.save(undone)
    }

    /// Puts a file into its place. `false` when that is taken by now, or its folder gone.
    fn put_back(&self, at: usize, from: &Path) -> anyhow::Result<bool> {
        let path = &self.files[at].path;
        let file = self.root.join(path);
        // A run cut off may have done it before.
        if !self.is_second_name(from, &file)? {
            if link_on_the_way(&self.root, path)?.is_some()
                || !file.parent().is_some_and(is_real_folder)
            {
                return Ok(false);
            }
            step()?;
            // A folder or a link to one has no hard links.
            let links = self.has_links() && from.symlink_metadata()?.is_file();
            let done = patiently_blocking(
                || no_link_on_the_way(&self.root, path),
                || put(from, &file, links),
            );
            match done {
                Err(err) if is(&err, ErrorKind::AlreadyExists) || is(&err, ErrorKind::NotFound) => {
                    return Ok(false);
                }
                done => done?,
            }
            step()?;
        }
        // Only a second name by now, which `clear_waiting` finds if a program is at the file.
        let _ = delete(from);
        step()?;
        Ok(true)
    }

    /// Puts back a file that was changed at the very moment it was taken out, or keeps it aside
    /// when its place is taken by now.
    fn keep_changed(&self, at: usize, from: &Path, undone: &mut FilesUndone) -> anyhow::Result<()> {
        if self.put_back(at, from)? {
            return self.leave(at, undone);
        }
        // One that a program has open, or that is no file, stays, and so does the folder it is
        // in, which `clear_waiting` names for it.
        let Some(mut held) = look(from)? else {
            return self.leave(at, undone);
        };
        let There::File(hash) = &held.there else {
            return self.leave(at, undone);
        };
        // A run cut off right here has copied it before.
        let mut kept = None;
        for changed in self.changed(at)? {
            if matches!(state(&changed)?, There::File(now) if now == *hash) {
                kept = Some(changed);
            }
        }
        let kept = match kept {
            Some(kept) => kept,
            None => {
                let copy = self.aside.join(format!("{at}.copying"));
                held.copy_to(&copy)?;
                let kept = (1..)
                    .map(|n| self.aside.join(format!("{at}.changed-{n}")))
                    .find(|kept| !there(kept))
                    .context("there is no name left")?;
                patiently(|| fs::rename(&copy, &kept))?;
                kept
            }
        };
        step()?;
        add(&mut undone.kept, kept);
        self.leave(at, undone)?;
        held.delete()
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
