//! Steps for changing files in a folder the owner may be working in, none of which can take a
//! file away from them.

use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::time::Duration;

use crate::meanwhile::{Moment, reached, reached_blocking};

/// A virus scanner or an indexer opens a file for a moment after it is written.
const ATTEMPTS: u32 = 10;
const RETRY_PAUSE: Duration = Duration::from_millis(100);

/// Tries for about a second, and only while `check` holds. Something missing or in the way fails
/// at once.
pub(super) async fn patiently(
    check: impl Fn() -> anyhow::Result<()>,
    mut attempt: impl FnMut() -> std::io::Result<()>,
) -> anyhow::Result<()> {
    for left in (0..ATTEMPTS).rev() {
        if let Some(done) = attempt_once(&check, &mut attempt, left) {
            return done;
        }
        tokio::time::sleep(RETRY_PAUSE).await;
        reached(Moment::Retry).await;
    }
    unreachable!("the last attempt is always done")
}

/// Something that was not there to remove is as good as removed.
pub(crate) fn gone(removed: std::io::Result<()>) -> std::io::Result<()> {
    match removed {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        removed => removed,
    }
}

/// The file is on the disk once this returns.
pub(crate) fn write_through(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = File::create(file)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// `patiently` for a thread that may block.
pub(crate) fn patiently_blocking(
    check: impl Fn() -> anyhow::Result<()>,
    mut attempt: impl FnMut() -> std::io::Result<()>,
) -> anyhow::Result<()> {
    for left in (0..ATTEMPTS).rev() {
        if let Some(done) = attempt_once(&check, &mut attempt, left) {
            return done;
        }
        std::thread::sleep(RETRY_PAUSE);
        reached_blocking(Moment::Retry);
    }
    unreachable!("the last attempt is always done")
}

/// `None` when it is worth another try.
fn attempt_once(
    check: &impl Fn() -> anyhow::Result<()>,
    attempt: &mut impl FnMut() -> std::io::Result<()>,
    left: u32,
) -> Option<anyhow::Result<()>> {
    if let Err(err) = check() {
        return Some(Err(err));
    }
    match attempt() {
        Err(err)
            if left > 0
                && !matches!(err.kind(), ErrorKind::NotFound | ErrorKind::AlreadyExists) =>
        {
            None
        }
        done => Some(done.map_err(Into::into)),
    }
}

/// Opens a file so that until this is dropped nobody else can read or write it, only move or
/// delete it. Fails while a program has it open. Other systems than Windows have no such thing,
/// and give `None`.
#[cfg(windows)]
pub(super) fn hold(file: &Path) -> std::io::Result<Option<File>> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_DELETE: u32 = 4;
    // The link itself, also when it leads to a folder.
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    File::options()
        .read(true)
        .share_mode(FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(file)
        .map(Some)
}

#[cfg(not(windows))]
pub(super) fn hold(_: &Path) -> std::io::Result<Option<File>> {
    Ok(None)
}

/// Whether the drive has hard links, tried out in `folder`, where this leaves nothing.
pub(super) fn has_links(folder: &Path) -> std::io::Result<bool> {
    let (file, link) = (folder.join("probe"), folder.join("probe-link"));
    File::create_new(&file)?;
    let has = patiently_blocking(|| Ok(()), || std::fs::hard_link(&file, &link)).is_ok();
    let _ = std::fs::remove_file(link);
    std::fs::remove_file(file)?;
    Ok(has)
}

/// Puts a file where there is none, and fails when there is one, also one made at the same
/// instant. With `links`, as `has_links` tells, `from` stays as well.
pub(crate) fn put(from: &Path, to: &Path, links: bool) -> std::io::Result<()> {
    if links {
        return std::fs::hard_link(from, to);
    }
    rename_to_free(from, to)
}

/// `std::fs::rename` replaces what is there.
#[cfg(windows)]
fn rename_to_free(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    // Without `\\?\` a path must not be longer than 260 characters.
    let wide = |path: &Path| -> std::io::Result<Vec<u16>> {
        let path = std::path::absolute(path)?.into_os_string();
        let text = path.to_string_lossy();
        let (before, left_out) = if text.starts_with(r"\\?\") || text.starts_with(r"\\.\") {
            ("", 0)
        } else if text.starts_with(r"\\") {
            (r"\\?\UNC", 1)
        } else {
            (r"\\?\", 0)
        };
        let path = path.encode_wide().skip(left_out);
        Ok(before.encode_utf16().chain(path).chain([0]).collect())
    };
    let (from, to) = (wide(from)?, wide(to)?);
    // SAFETY: both end in a zero and are there for as long as the call takes.
    match unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } {
        0 => Err(std::io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// `std::fs::rename` replaces what is there.
#[cfg(target_os = "macos")]
fn rename_to_free(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::ffi::{CString, c_char, c_int, c_uint};
    use std::os::unix::ffi::OsStrExt;

    const RENAME_EXCL: c_uint = 4;
    const ENOTSUP: i32 = 45;
    unsafe extern "C" {
        fn renamex_np(from: *const c_char, to: *const c_char, flags: c_uint) -> c_int;
    }

    let text = |path: &Path| CString::new(path.as_os_str().as_bytes());
    let (old, new) = (text(from)?, text(to)?);
    // SAFETY: both end in a zero and are there for as long as the call takes.
    if unsafe { renamex_np(old.as_ptr(), new.as_ptr(), RENAME_EXCL) } == 0 {
        return Ok(());
    }
    let err = std::io::Error::last_os_error();
    if err.raw_os_error() != Some(ENOTSUP) {
        return Err(err);
    }
    // Some drives have neither this nor hard links, and a file that was taken out still has to
    // get back into its place there.
    look_and_rename(from, to)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn rename_to_free(from: &Path, to: &Path) -> std::io::Result<()> {
    look_and_rename(from, to)
}

/// Replaces a file made between the two.
#[cfg(not(windows))]
fn look_and_rename(from: &Path, to: &Path) -> std::io::Result<()> {
    if there(to) {
        return Err(ErrorKind::AlreadyExists.into());
    }
    std::fs::rename(from, to)
}

/// Whether anything has this name, a link that leads nowhere included. What cannot be looked at
/// counts as there.
pub(crate) fn there(file: &Path) -> bool {
    !file
        .symlink_metadata()
        .is_err_and(|err| matches!(err.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::time::Instant;

    use super::*;

    #[test]
    fn a_file_is_never_put_over_another() {
        for links in [true, false] {
            let folder = tempfile::tempdir().unwrap();
            let (from, to) = (folder.path().join("from"), folder.path().join("to"));
            std::fs::write(&from, "ours").unwrap();
            std::fs::write(&to, "theirs").unwrap();
            assert!(put(&from, &to, links).is_err());
            assert_eq!(std::fs::read(&to).unwrap(), b"theirs");
            std::fs::remove_file(&to).unwrap();
            put(&from, &to, links).unwrap();
            assert_eq!(std::fs::read(&to).unwrap(), b"ours");
        }
    }

    #[test]
    fn a_file_is_put_at_a_path_of_any_length_and_with_slashes() {
        let folder = tempfile::tempdir().unwrap();
        let deep = folder.path().join(["long"; 80].join("/"));
        std::fs::create_dir_all(&deep).unwrap();
        for links in [true, false] {
            let (from, to) = (folder.path().join("from"), deep.join(format!("a/{links}")));
            std::fs::write(&from, "ours").unwrap();
            let missing = put(&from, &to, links).unwrap_err();
            assert_eq!(missing.kind(), ErrorKind::NotFound);
            std::fs::create_dir_all(deep.join("a")).unwrap();
            put(&from, &to, links).unwrap();
            assert_eq!(std::fs::read(&to).unwrap(), b"ours");
            std::fs::remove_dir_all(deep.join("a")).unwrap();
        }
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn a_file_made_at_the_same_instant_is_not_written_over() {
        let folder = tempfile::tempdir().unwrap();
        let (from, to) = (folder.path().join("from"), folder.path().join("to"));
        let start = std::sync::Barrier::new(2);
        let began = Instant::now();
        // By the clock, as a busy machine takes ten times as long over each try.
        while began.elapsed() < Duration::from_secs(5) {
            std::fs::write(&from, "ours").unwrap();
            let (made, put) = std::thread::scope(|scope| {
                let theirs = scope.spawn(|| {
                    start.wait();
                    File::create_new(&to).is_ok()
                });
                start.wait();
                let put = put(&from, &to, false).is_ok();
                (theirs.join().unwrap(), put)
            });
            assert!(!(made && put), "written over");
            std::fs::remove_file(&to).unwrap();
        }
    }

    #[test]
    fn looking_for_hard_links_leaves_nothing() {
        let folder = tempfile::tempdir().unwrap();
        has_links(folder.path()).unwrap();
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn only_what_may_pass_is_tried_again() {
        for (kind, fails, tries, works) in [
            (ErrorKind::PermissionDenied, 2, 3, true),
            (ErrorKind::PermissionDenied, u32::MAX, ATTEMPTS, false),
            (ErrorKind::NotFound, 2, 1, false),
            (ErrorKind::AlreadyExists, 2, 1, false),
        ] {
            let tried = Cell::new(0);
            let attempt = || {
                tried.set(tried.get() + 1);
                if tried.get() <= fails {
                    return Err(kind.into());
                }
                Ok(())
            };
            assert_eq!(patiently(|| Ok(()), attempt).await.is_ok(), works);
            assert_eq!(tried.replace(0), tries);
            assert_eq!(patiently_blocking(|| Ok(()), attempt).is_ok(), works);
            assert_eq!(tried.replace(0), tries);
            let changed = || anyhow::bail!("changed");
            assert!(patiently(changed, attempt).await.is_err());
            assert!(patiently_blocking(changed, attempt).is_err());
            assert_eq!(tried.get(), 0);
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_held_file_can_only_be_moved_and_deleted() {
        use std::os::windows::fs::OpenOptionsExt;
        const SHARE_ALL: u32 = 7;
        let folder = tempfile::tempdir().unwrap();
        let (file, moved) = (folder.path().join("a"), folder.path().join("b"));
        std::fs::write(&file, "a").unwrap();
        let open = |file: &Path| {
            File::options()
                .append(true)
                .share_mode(SHARE_ALL)
                .open(file)
        };
        let theirs = open(&file).unwrap();
        assert!(hold(&file).is_err());
        drop(theirs);
        let held = hold(&file).unwrap();
        assert!(open(&file).is_err());
        std::fs::rename(&file, &moved).unwrap();
        assert!(open(&moved).is_err());
        std::fs::remove_file(&moved).unwrap();
        drop(held);
        assert!(!there(&moved));
    }
}
