//! Temp folders for tests that start a core. What such a test leaves running keeps files open until
//! after its folder is dropped, and Windows deletes no open file.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, Once, PoisonError};
use std::time::{Duration, Instant};

/// Folders that a file in use kept from being deleted.
static LEFT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// Folders the whole test program uses.
static SHARED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// How long the end of the program may wait for them.
const AT_EXIT: Duration = Duration::from_secs(5);

/// A folder that goes when it is dropped, or else once nothing uses it, at the latest when the
/// test program ends.
#[derive(Debug)]
pub struct TempDir(PathBuf);

pub fn tempdir() -> io::Result<TempDir> {
    sweep();
    Ok(TempDir(tempfile::tempdir()?.keep()))
}

impl TempDir {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TempDir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if !is_deleted(&self.0) {
            sweep_at_exit();
            locked(&LEFT).push(std::mem::take(&mut self.0));
        }
    }
}

/// Has a folder that the whole test program uses deleted when it ends.
pub fn delete_at_exit(folder: PathBuf) {
    sweep_at_exit();
    locked(&SHARED).push(folder);
}

fn sweep_at_exit() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: the handler has the type C asks for, and uses only statics.
        let refused = unsafe { atexit(at_exit) };
        assert_eq!(refused, 0, "nothing runs at the end of this program");
    });
}

unsafe extern "C" {
    fn atexit(handler: extern "C" fn()) -> i32;
}

extern "C" fn at_exit() {
    let shared = std::mem::take(&mut *locked(&SHARED));
    locked(&LEFT).extend(shared);
    let started = Instant::now();
    while !sweep() && started.elapsed() < AT_EXIT {
        crate::look_again_blocking();
    }
}

fn locked(folders: &Mutex<Vec<PathBuf>>) -> MutexGuard<'_, Vec<PathBuf>> {
    folders.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Deletes those nothing uses any more, and says whether none is left.
fn sweep() -> bool {
    let mut left = locked(&LEFT);
    left.retain(|folder| !is_deleted(folder));
    left.is_empty()
}

fn is_deleted(folder: &Path) -> bool {
    match std::fs::remove_dir_all(folder) {
        Ok(()) => true,
        Err(err) => err.kind() == io::ErrorKind::NotFound,
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::os::windows::fs::OpenOptionsExt;

    use super::*;

    #[test]
    fn a_folder_with_a_file_in_use_goes_once_nothing_uses_it() {
        let folder = tempdir().unwrap();
        let path = folder.path().to_path_buf();
        let mut alone = std::fs::OpenOptions::new();
        alone.write(true).create_new(true).share_mode(0);
        let file = alone.open(path.join("feresa.db")).unwrap();
        drop(folder);
        assert!(path.exists());
        drop(file);
        tempdir().unwrap();
        assert!(!path.exists());
    }
}
