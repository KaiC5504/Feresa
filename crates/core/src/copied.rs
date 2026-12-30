//! The files of a project that git does not track and its new worktrees get all the same, such as
//! a `CLAUDE.md` kept out of git. What was copied is noted beside the worktree's own git files, so
//! a copy nobody changed is told from work.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

use anyhow::Context;
use feresa_protocol::UntrackedEntry;
use sha2::{Digest, Sha256};

use crate::git;
use crate::moves::wire::hex;
use crate::starts::Start;

/// In the worktree's git folder, which goes with the worktree.
const RECORD: &str = "feresa-copied.json";
/// A project can hold a build folder of hundreds of thousands of files.
const LIST_TIMEOUT: Duration = Duration::from_secs(60);
/// More at a time were slower on an SSD.
const COPIERS: usize = 8;

/// Copies what git does not track of `wanted`, files and folders named from the project's folder,
/// into its new worktree. A file the branch has stays as it is, and a repository inside a folder
/// is left out, which another worktree is too.
pub async fn into_worktree(
    project: &Path,
    worktree: &Path,
    wanted: &[String],
    start: &Start,
) -> anyhow::Result<()> {
    if wanted.is_empty() {
        return Ok(());
    }
    let mut args = vec!["--others", "--"];
    args.extend(wanted.iter().map(String::as_str));
    let mut names = listed(project, &args).await?;
    // Git names a repository of its own as a folder.
    names.retain(|name| !name.ends_with('/'));
    if names.is_empty() {
        return Ok(());
    }
    let _turn = start.copying(names.len()).await;
    let (from, to) = (project.to_path_buf(), worktree.to_path_buf());
    let copied = tokio::task::spawn_blocking(move || copy_all(&from, &to, names)).await??;
    if copied.is_empty() {
        return Ok(());
    }
    fs::write(record_of(worktree).await?, serde_json::to_vec(&copied)?)?;
    Ok(())
}

/// Of files git does not track in `folder`, those that are still as they were copied into it.
pub async fn untouched(folder: &Path, untracked: Vec<String>) -> HashSet<String> {
    if untracked.is_empty() {
        return HashSet::new();
    }
    let same = async {
        let record = match fs::read(record_of(folder).await?) {
            Ok(record) => record,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(HashSet::new()),
            Err(err) => return Err(err.into()),
        };
        let copied: HashMap<String, String> = serde_json::from_slice(&record)?;
        let folder = folder.to_path_buf();
        let same = tokio::task::spawn_blocking(move || {
            let as_copied = |name: &String| {
                copied.get(name).is_some_and(|hash| {
                    File::open(folder.join(name))
                        .and_then(|file| pass_on(file, io::sink()))
                        .is_ok_and(|now| now == *hash)
                })
            };
            untracked.into_iter().filter(as_copied).collect()
        });
        anyhow::Ok(same.await?)
    };
    same.await.unwrap_or_else(|err| {
        tracing::warn!(
            "what was copied into {} cannot be told: {err:#}",
            folder.display()
        );
        HashSet::new()
    })
}

/// What `folder` of the project, `""` for the project's own, holds that git does not track, and
/// the tracked folders on the way to more.
pub async fn untracked_in(project: &Path, folder: &str) -> anyhow::Result<Vec<UntrackedEntry>> {
    let at = if folder.is_empty() { "." } else { folder };
    let tracked = listed(project, &["--", at]).await?;
    let others = listed(project, &["--others", "--directory", "--", at]).await?;
    let (path, inside) = (project.join(folder), folder.to_owned());
    tokio::task::spawn_blocking(move || {
        let within = if inside.is_empty() {
            String::new()
        } else {
            format!("{inside}/")
        };
        let tracked = first_parts(&tracked, &within);
        let others = first_parts(&others, &within);
        let mut found = Vec::new();
        for entry in fs::read_dir(&path)? {
            let entry = entry?;
            // One that is gone again, or a link to nothing.
            let Ok(about) = fs::metadata(entry.path()) else {
                continue;
            };
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let folder = about.is_dir();
            let linked = folder && !entry.file_type()?.is_dir();
            if name.eq_ignore_ascii_case(".git") || linked || entry.path().join(".git").exists() {
                continue;
            }
            let key = name.to_lowercase();
            let copyable = !tracked.contains(&key);
            if !copyable && !(folder && others.contains(&key)) {
                continue;
            }
            let modified = about.modified().ok();
            found.push(UntrackedEntry {
                name,
                folder,
                copyable,
                modified_ms: modified
                    .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                    .and_then(|since| i64::try_from(since.as_millis()).ok()),
                size: (!folder).then_some(about.len()),
            });
        }
        Ok(found)
    })
    .await?
}

/// The first part of each name after `within`, in lower case, as Windows may spell it otherwise.
fn first_parts(names: &[String], within: &str) -> HashSet<String> {
    names
        .iter()
        .filter_map(|name| name.strip_prefix(within))
        .filter_map(|rest| rest.split('/').next())
        .map(str::to_lowercase)
        .collect()
}

async fn listed(project: &Path, wanted: &[&str]) -> anyhow::Result<Vec<String>> {
    // Literal, as a name can hold what git takes for a pattern.
    let args = [&["--literal-pathspecs", "ls-files", "-z"], wanted].concat();
    let listed = git::run_within(project, &args, LIST_TIMEOUT).await?;
    Ok(String::from_utf8_lossy(&listed)
        .split_terminator('\0')
        .map(str::to_owned)
        .collect())
}

async fn record_of(worktree: &Path) -> anyhow::Result<PathBuf> {
    let dir = git::run(worktree, &["rev-parse", "--absolute-git-dir"]).await?;
    Ok(Path::new(String::from_utf8_lossy(&dir).trim()).join(RECORD))
}

/// The fingerprint of each file copied, by its name. Several are copied at a time: a folder can
/// hold tens of thousands of small files, and each one waits for the virus scanner.
fn copy_all(from: &Path, to: &Path, names: Vec<String>) -> anyhow::Result<HashMap<String, String>> {
    let mut folders = HashMap::new();
    let mut files = Vec::new();
    for name in names {
        let folder = name.rsplit_once('/').map_or("", |(folder, _)| folder);
        if !folders.contains_key(folder) {
            let made = make_folder(to, folder).with_context(|| name.clone())?;
            folders.insert(folder.to_owned(), made);
        }
        if folders[folder] {
            files.push(name);
        }
    }
    let next = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let copy_some = || {
        let mut copied = Vec::new();
        while !failed.load(Relaxed)
            && let Some(name) = files.get(next.fetch_add(1, Relaxed))
        {
            match copy(&from.join(name), &to.join(name)) {
                Ok(Some(hash)) => copied.push((name.clone(), hash)),
                Ok(None) => {}
                Err(err) => {
                    failed.store(true, Relaxed);
                    return Err(err).with_context(|| name.clone());
                }
            }
        }
        Ok(copied)
    };
    thread::scope(|scope| {
        let copiers = 0..COPIERS.min(files.len());
        let copiers: Vec<_> = copiers.map(|_| scope.spawn(copy_some)).collect();
        let mut all = HashMap::with_capacity(files.len());
        for copier in copiers {
            all.extend(copier.join().expect("a copier does not panic")?);
        }
        Ok(all)
    })
}

/// `None` when there is nothing to copy, or something in its place.
fn copy(source: &Path, target: &Path) -> io::Result<Option<String>> {
    let about = match fs::metadata(source) {
        Ok(about) if about.is_file() => about,
        Ok(_) => return Ok(None),
        // Gone since git listed it, or a link to nothing.
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    let input = File::open(source)?;
    let output = match OpenOptions::new().write(true).create_new(true).open(target) {
        Ok(output) => output,
        Err(err) if err.kind() == ErrorKind::AlreadyExists => return Ok(None),
        // A folder of that name.
        Err(_) if target.exists() => return Ok(None),
        Err(err) => return Err(err),
    };
    let hash = pass_on(input, &output)?;
    #[cfg(unix)]
    fs::set_permissions(target, about.permissions())?;
    #[cfg(not(unix))]
    let _ = about;
    Ok(Some(hash))
}

/// Makes `folder` in the worktree, `""` being the worktree itself. `false` where the branch has a
/// file or a link in place of a part of it: writing through a link would leave the worktree.
fn make_folder(worktree: &Path, folder: &str) -> io::Result<bool> {
    let mut at = worktree.to_path_buf();
    for part in folder.split('/').filter(|part| !part.is_empty()) {
        at.push(part);
        match fs::symlink_metadata(&at) {
            Ok(there) if there.is_dir() => {}
            Ok(_) => return Ok(false),
            Err(err) if err.kind() == ErrorKind::NotFound => fs::create_dir(&at)?,
            Err(err) => return Err(err),
        }
    }
    Ok(true)
}

/// Writes all of `input` to `output`; answers with its fingerprint.
fn pass_on(mut input: File, mut output: impl Write) -> io::Result<String> {
    let mut hash = Sha256::new();
    let mut part = vec![0; 64 * 1024];
    loop {
        let read = input.read(&mut part)?;
        if read == 0 {
            return Ok(hex(&hash.finalize()));
        }
        hash.update(&part[..read]);
        output.write_all(&part[..read])?;
    }
}
