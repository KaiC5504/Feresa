//! Looking through folders and deleting them without reaching anything unknown.

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::Path;

use anyhow::Context;

use crate::moves::exchange::patiently;

/// What `.git` is: a folder in a project's own folder, a file in a worktree.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Git {
    Folder,
    File,
}

const GIT: &str = ".git";

/// Every file in the folder, ignored ones and other repositories' included. Only its own `.git`
/// is left out, when `git` is what that is.
pub(super) fn files_in(folder: &Path, git: Git) -> anyhow::Result<Vec<String>> {
    fn walk(folder: &Path, above: &str, git: Git, into: &mut Vec<String>) -> anyhow::Result<()> {
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            let is_dir = entry.file_type()?.is_dir();
            let name = entry.file_name();
            if above.is_empty() && name == OsStr::new(GIT) && is_dir == (git == Git::Folder) {
                continue;
            }
            let name = name.to_str().context("a file name is not valid text")?;
            let path = format!("{above}{name}");
            if is_dir {
                walk(&entry.path(), &format!("{path}/"), git, into)?;
            } else {
                into.push(path);
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    if folder.exists() {
        walk(folder, "", git, &mut files)?;
    }
    Ok(files)
}

/// Deletes a folder by the files known to be in it. `false` when something else turns up, which
/// stays, and the folder with it.
pub(super) async fn delete(folder: &Path, files: &[String], git: Git) -> anyhow::Result<bool> {
    for path in files {
        let file = folder.join(path);
        patiently(|| Ok(()), || std::fs::remove_file(&file))
            .await
            .with_context(|| format!("deleting {}", file.display()))?;
    }
    let empty = || match only_git(folder)? {
        true => Ok(()),
        false => Err(ErrorKind::DirectoryNotEmpty.into()),
    };
    if patiently(|| Ok(()), empty).await.is_err() {
        return Ok(false);
    }
    let own = folder.join(GIT);
    if own.exists() {
        let remove = || match git {
            Git::Folder => std::fs::remove_dir_all(&own),
            Git::File => std::fs::remove_file(&own),
        };
        patiently(|| Ok(()), remove)
            .await
            .with_context(|| format!("deleting {}", own.display()))?;
    }
    Ok(patiently(|| Ok(()), || std::fs::remove_dir(folder))
        .await
        .is_ok())
}

/// Whether nothing is left but `.git`, once the empty folders are gone.
fn only_git(folder: &Path) -> std::io::Result<bool> {
    let mut only = true;
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_name() == GIT {
            continue;
        }
        if entry.file_type()?.is_dir() {
            remove_empty(&entry.path());
        }
        only &= entry.path().symlink_metadata().is_err();
    }
    Ok(only)
}

fn remove_empty(folder: &Path) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            remove_empty(&entry.path());
        }
    }
    let _ = std::fs::remove_dir(folder);
}

pub(super) fn remove_empty_parents(folder: &Path, path: &str) {
    for (end, _) in path.rmatch_indices('/') {
        if std::fs::remove_dir(folder.join(&path[..end])).is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_the_known_files_of_a_folder_are_deleted() {
        for unknown in [None, Some("deep/er/theirs.txt"), Some("theirs.txt")] {
            let dir = tempfile::tempdir().unwrap();
            let folder = dir.path().join("it");
            std::fs::create_dir_all(folder.join("deep/er")).unwrap();
            std::fs::create_dir(folder.join("empty")).unwrap();
            for path in ["a.txt", "deep/er/b.txt", GIT].into_iter().chain(unknown) {
                std::fs::write(folder.join(path), "x").unwrap();
            }
            let known = ["a.txt", "deep/er/b.txt"].map(String::from);
            let gone = delete(&folder, &known, Git::File).await.unwrap();
            assert_eq!(gone, unknown.is_none());
            match unknown {
                None => assert!(!folder.exists()),
                Some(path) => {
                    assert!(folder.join(path).exists());
                    assert!(folder.join(GIT).exists());
                    assert!(!folder.join("a.txt").exists());
                }
            }
        }
    }
}
