//! Steps for changing files in a folder the owner may be working in, none of which can take a
//! file away from them.

use std::fs::File;
use std::io::ErrorKind;
use std::path::Path;
use std::time::Duration;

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
    }
    unreachable!("the last attempt is always done")
}

/// `patiently` for a thread that may block.
pub(super) fn patiently_blocking(
    check: impl Fn() -> anyhow::Result<()>,
    mut attempt: impl FnMut() -> std::io::Result<()>,
) -> anyhow::Result<()> {
    for left in (0..ATTEMPTS).rev() {
        if let Some(done) = attempt_once(&check, &mut attempt, left) {
            return done;
        }
        std::thread::sleep(RETRY_PAUSE);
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

/// Puts a file where there is none, and fails when there is one. With `links`, as `has_links`
/// tells, not even one made at the same instant is written over; `from` then stays as well.
pub(super) fn put(from: &Path, to: &Path, links: bool) -> std::io::Result<()> {
    if links {
        return std::fs::hard_link(from, to);
    }
    if there(to) {
        return Err(ErrorKind::AlreadyExists.into());
    }
    std::fs::rename(from, to)
}

/// Whether anything has this name, a link that leads nowhere included.
pub(super) fn there(file: &Path) -> bool {
    file.symlink_metadata().is_ok()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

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
