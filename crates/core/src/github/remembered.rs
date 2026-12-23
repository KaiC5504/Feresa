//! The last fresh answer for each list's first page, each issue or pull request and each pull
//! request's changed files, kept as files under `<data>\cache\github\` so a page opened again
//! shows at once while GitHub is asked. A copy that cannot be read is treated as none: it is
//! only ever a head start.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use feresa_protocol::{GithubKind, ProjectId};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::Core;
use crate::router::blocking;

/// Items kept across every project; the least recently fetched go first.
const MAX_ITEMS: usize = 300;
/// Changed files run to megabytes each, so they are kept by size: the least recently fetched go
/// first.
const MAX_FILES_BYTES: u64 = 64 * 1024 * 1024;
const LIST_PREFIX: &str = "list-";
const FILES_SUFFIX: &str = "-files.json";

pub(super) enum Key<'a> {
    List {
        project: &'a ProjectId,
        kind: GithubKind,
        closed: bool,
    },
    Item {
        project: &'a ProjectId,
        kind: GithubKind,
        number: u32,
    },
    Files {
        project: &'a ProjectId,
        number: u32,
    },
}

impl Key<'_> {
    fn file_name(&self) -> String {
        let kind = |kind: GithubKind| match kind {
            GithubKind::Issue => "issue",
            GithubKind::Pull => "pull",
        };
        match self {
            Key::List {
                project,
                kind: k,
                closed,
            } => {
                let state = if *closed { "closed" } else { "open" };
                format!(
                    "{LIST_PREFIX}{}-{}-{state}.json",
                    safe(&project.0),
                    kind(*k)
                )
            }
            Key::Item {
                project,
                kind: k,
                number,
            } => format!("{}-{}-{number}.json", safe(&project.0), kind(*k)),
            Key::Files { project, number } => {
                format!("{}-pull-{number}{FILES_SUFFIX}", safe(&project.0))
            }
        }
    }
}

/// Project ids are uuids; anything else is kept to a plain file name all the same.
fn safe(id: &str) -> String {
    id.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

fn dir(core: &Core) -> PathBuf {
    core.config.data_dir.join("cache").join("github")
}

pub(super) async fn read<T: DeserializeOwned + Send + 'static>(
    core: &Core,
    key: Key<'_>,
) -> Option<T> {
    let path = dir(core).join(key.file_name());
    blocking(move || {
        let bytes = fs::read(&path).ok()?;
        serde_json::from_slice(&bytes)
            .inspect_err(|err| tracing::debug!("{} is unreadable: {err}", path.display()))
            .ok()
    })
    .await
    .ok()
    .flatten()
}

/// Replaces the kept copy. A failure is logged and otherwise ignored: the answer itself was
/// fine.
pub(super) async fn write<T: Serialize>(core: &Core, key: Key<'_>, value: &T) {
    let bytes = match serde_json::to_vec(value) {
        Ok(bytes) => bytes,
        Err(err) => {
            tracing::warn!("a GitHub answer could not be kept: {err}");
            return;
        }
    };
    let dir = dir(core);
    let name = key.file_name();
    let written = blocking(move || {
        put(&dir, &name, &bytes)?;
        if name.ends_with(FILES_SUFFIX) {
            prune_files(&dir, MAX_FILES_BYTES)?;
        } else if !name.starts_with(LIST_PREFIX) {
            prune(&dir, MAX_ITEMS)?;
        }
        Ok::<_, io::Error>(())
    })
    .await;
    match written {
        Ok(Ok(())) => {}
        Ok(Err(err)) => tracing::warn!("a GitHub answer could not be kept: {err}"),
        Err(err) => tracing::warn!("a GitHub answer could not be kept: {}", err.message),
    }
}

/// Writes beside the file and renames over it, so a reader never sees half a copy and two
/// answers for the same key never mix.
fn put(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    fs::create_dir_all(dir)?;
    let temp = dir.join(format!(
        "{name}.{}.{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::write(&temp, bytes)?;
    fs::rename(&temp, dir.join(name)).inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })
}

/// The kept files `wanted` picks, oldest first, with their sizes.
fn oldest_first(
    dir: &Path,
    wanted: impl Fn(&str) -> bool,
) -> io::Result<Vec<(SystemTime, u64, PathBuf)>> {
    let mut kept = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if !wanted(&name.to_string_lossy()) {
            continue;
        }
        let meta = entry.metadata()?;
        kept.push((meta.modified()?, meta.len(), entry.path()));
    }
    kept.sort();
    Ok(kept)
}

fn prune(dir: &Path, keep: usize) -> io::Result<()> {
    let items = oldest_first(dir, |name| {
        !name.starts_with(LIST_PREFIX) && !name.ends_with(FILES_SUFFIX) && name.ends_with(".json")
    })?;
    if items.len() <= keep {
        return Ok(());
    }
    for (_, _, path) in &items[..items.len() - keep] {
        fs::remove_file(path)?;
    }
    Ok(())
}

/// Drops the oldest changed files until the rest fit in `max` bytes; the newest always stays.
fn prune_files(dir: &Path, max: u64) -> io::Result<()> {
    let files = oldest_first(dir, |name| name.ends_with(FILES_SUFFIX))?;
    let mut total: u64 = files.iter().map(|(_, len, _)| len).sum();
    for (_, len, path) in &files[..files.len().saturating_sub(1)] {
        if total <= max {
            break;
        }
        fs::remove_file(path)?;
        total -= len;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_plain_file_names() {
        let project = ProjectId("0193-ab/..\\c".into());
        let list = Key::List {
            project: &project,
            kind: GithubKind::Pull,
            closed: true,
        };
        assert_eq!(list.file_name(), "list-0193_ab____c-pull-closed.json");
        let item = Key::Item {
            project: &project,
            kind: GithubKind::Issue,
            number: 24,
        };
        assert_eq!(item.file_name(), "0193_ab____c-issue-24.json");
        let files = Key::Files {
            project: &project,
            number: 24,
        };
        assert_eq!(files.file_name(), "0193_ab____c-pull-24-files.json");
    }

    #[test]
    fn a_write_replaces_the_copy_and_old_items_are_pruned() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "p-issue-1.json", b"1").unwrap();
        put(dir.path(), "p-issue-1.json", b"2").unwrap();
        assert_eq!(fs::read(dir.path().join("p-issue-1.json")).unwrap(), b"2");

        put(dir.path(), "list-p-issue-open.json", b"[]").unwrap();
        put(dir.path(), "p-pull-9-files.json", b"[]").unwrap();
        for number in 2..=4 {
            feresa_testing::pause_blocking(
                std::time::Duration::from_millis(20),
                "each file gets a later time",
            );
            put(dir.path(), &format!("p-issue-{number}.json"), b"{}").unwrap();
        }
        prune(dir.path(), 2).unwrap();
        let mut left: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "list-p-issue-open.json",
                "p-issue-3.json",
                "p-issue-4.json",
                "p-pull-9-files.json"
            ]
        );
    }

    #[test]
    fn changed_files_are_pruned_by_size_oldest_first() {
        let dir = tempfile::tempdir().unwrap();
        put(dir.path(), "p-issue-1.json", &[b'x'; 100]).unwrap();
        for number in 1..=4 {
            feresa_testing::pause_blocking(
                std::time::Duration::from_millis(20),
                "each file gets a later time",
            );
            put(
                dir.path(),
                &format!("p-pull-{number}-files.json"),
                &[b'x'; 100],
            )
            .unwrap();
        }
        prune_files(dir.path(), 250).unwrap();
        let mut left: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                "p-issue-1.json",
                "p-pull-3-files.json",
                "p-pull-4-files.json"
            ]
        );

        // One copy larger than the cap is still kept.
        put(dir.path(), "p-pull-5-files.json", &[b'x'; 400]).unwrap();
        prune_files(dir.path(), 250).unwrap();
        assert!(dir.path().join("p-pull-5-files.json").exists());
        assert!(!dir.path().join("p-pull-4-files.json").exists());
    }
}
