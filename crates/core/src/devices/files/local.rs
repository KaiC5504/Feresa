//! What a project has here that git does not carry, and how it compares with another device's.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use feresa_protocol::{
    DeviceId, DeviceLocalFilesParams, LocalFile, LocalFileState, LocalFiles, MissingProject,
    RpcError,
};

use super::take::is_inside;
use super::{Compare, MOST, are_same, keep_same, no_answer, picked_keys, project_with, reachable};
use crate::Core;
use crate::moves::wire::{Answer, Ask, Reply, one_line};
use crate::moves::{
    Hashes, find_project, history_bytes, ignored, is_waiting, link_on_the_way, marks, never_sent,
    suggested_folder,
};
use crate::router::blocking;
use crate::{git, moves, worktrees};

const LIST_TIMEOUT: Duration = Duration::from_secs(60);

struct Local {
    files: BTreeMap<String, u64>,
    /// The keys and sign-in files, each with what it is.
    keys: BTreeMap<String, (u64, &'static str)>,
    folders: Vec<String>,
    left_out: Vec<String>,
}

/// The files of the folder that git ignores or does not know yet.
async fn local(folder: &Path) -> anyhow::Result<Local> {
    let args = [
        "-c",
        "core.longpaths=true",
        "-c",
        "core.fsmonitor=false",
        "ls-files",
        "-o",
        "--exclude-standard",
        "-z",
    ];
    let (picked, listed) = tokio::try_join!(
        ignored::pick_all(folder),
        git::run_within(folder, &args, LIST_TIMEOUT)
    )?;
    let mut paths: Vec<String> = picked
        .files
        .iter()
        .filter_map(|path| path.to_str().map(str::to_owned))
        .chain(picked.keys)
        .collect();
    let listed = String::from_utf8_lossy(&listed).into_owned();
    paths.extend(listed.split_terminator('\0').map(str::to_owned));

    let (folder, mut left_out) = (folder.to_owned(), picked.left_out);
    let (files, keys, left_out) = tokio::task::spawn_blocking(move || {
        let (mut files, mut keys) = (BTreeMap::new(), BTreeMap::new());
        for path in paths {
            if path.split('/').next().is_some_and(is_waiting) {
                continue;
            }
            // Git names a repository of its own as a folder.
            let why_not = if path.ends_with('/') {
                "a repository of its own"
            } else if !is_inside(&path) {
                "a name that does not work everywhere"
            } else {
                match folder.join(&path).symlink_metadata() {
                    Ok(about)
                        if about.is_symlink()
                            || !matches!(link_on_the_way(&folder, &path), Ok(None)) =>
                    {
                        "a link"
                    }
                    Ok(about) if about.is_file() => {
                        match never_sent(&folder.join(&path)) {
                            Some(what) => drop(keys.insert(path, (about.len(), what))),
                            None => drop(files.insert(path, about.len())),
                        }
                        continue;
                    }
                    Ok(_) => continue,
                    Err(err) if err.kind() == ErrorKind::NotFound => continue,
                    Err(_) => "could not be read",
                }
            };
            left_out.push(format!("{path} ({why_not})"));
        }
        (files, keys, left_out)
    })
    .await?;
    Ok(Local {
        files,
        keys,
        folders: picked.folders,
        left_out,
    })
}

/// `None` when both have the same. `last` is what both had when they last did.
fn state(here: &str, there: Option<&String>, last: Option<&String>) -> Option<LocalFileState> {
    let Some(there) = there else {
        return Some(LocalFileState::New);
    };
    if there == here {
        return None;
    }
    Some(match last {
        Some(last) if last == there => LocalFileState::Newer,
        Some(last) if last == here => LocalFileState::Older,
        Some(_) => LocalFileState::Both,
        None => LocalFileState::Different,
    })
}

pub(crate) async fn compare(
    core: &Arc<Core>,
    params: DeviceLocalFilesParams,
) -> Result<LocalFiles, RpcError> {
    let DeviceLocalFilesParams {
        device_id,
        project_id,
        pick,
    } = params;
    let device = reachable(core, &device_id)?;
    let project = project_with(core, project_id.clone()).await?;
    let because = |why: String| {
        Ok(LocalFiles {
            problem: Some(why),
            ..LocalFiles::default()
        })
    };
    let folder = PathBuf::from(&project.path);
    if !git::is_repo(&folder) {
        return because("Git does not track this project.".into());
    }
    let unread = |err: anyhow::Error| {
        tracing::warn!("cannot tell a project's local files: {err:#}");
        because("Its files could not be read.".into())
    };
    let (local, has_commits, marks) = tokio::join!(
        local(&folder),
        worktrees::commit_exists(&folder, "HEAD"),
        marks(&project)
    );
    let Local {
        files,
        keys,
        folders,
        left_out,
    } = match local {
        Ok(local) => local,
        Err(err) => return unread(err),
    };
    let too_many = files.len() > MOST;
    let nothing = LocalFiles {
        folders,
        left_out,
        ..LocalFiles::default()
    };
    match has_commits {
        Ok(true) => {}
        // Nothing tells it apart on another device.
        Ok(false) => {
            return because(
                "This project has no commits yet. Make the first one, then send it.".into(),
            );
        }
        Err(err) => return unread(err),
    }
    let marks = match marks {
        Ok(marks) => marks,
        Err(err) => return unread(err),
    };
    let pick = pick.filter(|path| keys.contains_key(path));
    let (to, project) = (device_id.clone(), project_id.clone());
    let picked = core.db(move |db| picked_keys(db, &to, &project, pick));
    let mut picked = picked.await?;
    picked.retain(|path| keys.contains_key(path));
    let hashing = {
        let (core, folder) = (core.clone(), folder.clone());
        // Whether the project is there at all is asked with none of them.
        let paths: Vec<_> = match too_many {
            true => Vec::new(),
            false => files.keys().chain(&picked).cloned().collect(),
        };
        blocking(move || hashes(&core, &folder, paths.into_iter()))
    };
    let here = hashing.await?;
    let asked = Compare {
        called: device.name.clone(),
        project: marks,
        files: here.clone(),
        knows_not_there: true,
        picked: Some(picked.clone()),
    };
    let (there, others) = match core.devices.ask(&device_id, Ask::Compare(asked)).await {
        Ok(Answer::Compared(_) | Answer::ComparedAll { .. }) if too_many => {
            let count = files.len();
            return because(format!(
                "Git leaves out {count} files here, too many to compare. Send them with Other files."
            ));
        }
        Ok(Answer::Compared(there)) => (there, None),
        Ok(Answer::ComparedAll { files, others }) => (files, Some(others)),
        Ok(Answer::NotThere { folder: to }) => {
            return match history_bytes(&folder).await {
                Ok(bytes) => Ok(LocalFiles {
                    missing_project: Some(MissingProject { bytes, folder: to }),
                    ..nothing
                }),
                Err(err) => unread(err),
            };
        }
        Ok(other) => return because(Reply::Answer(other).refusal(&device.name)),
        Err(err) => {
            tracing::warn!("a comparison of files got no answer: {err}");
            return because(no_answer(&device.name, &err));
        }
    };
    let same = here.clone().into_iter();
    let same: Hashes = same
        .filter(|(path, hash)| there.get(path) == Some(hash))
        .collect();
    let last = core.db(move |db| are_same(db, &device_id, &project_id, same));
    let last = last.await?;
    let compared = |path: &String| state(here.get(path)?, there.get(path), last.get(path));
    let differs = files.iter().filter_map(|(path, bytes)| {
        Some(LocalFile {
            state: compared(path)?,
            bytes: *bytes,
            there: there.get(path).cloned(),
            path: path.clone(),
            key: None,
        })
    });
    let secret = keys.iter().filter_map(|(path, (bytes, what))| {
        Some(LocalFile {
            state: if others.is_none() {
                LocalFileState::Refused
            } else if here.contains_key(path) {
                compared(path)?
            } else {
                LocalFileState::NotCompared
            },
            bytes: *bytes,
            there: there.get(path).cloned(),
            path: path.clone(),
            key: Some((*what).to_owned()),
        })
    });
    let differing = differs.chain(secret).collect();
    // Without a hash nothing says that both have the same.
    let unread = files.keys().filter(|path| !here.contains_key(*path));
    let unread = unread.map(|path| format!("{path} (could not be read)"));
    let mut left_out = nothing.left_out;
    left_out.extend(unread);
    let is_not_here = |path: &String| {
        let missing = |err: std::io::Error| err.kind() == ErrorKind::NotFound;
        is_inside(path) && folder.join(path).symlink_metadata().is_err_and(missing)
    };
    let others = others.unwrap_or_default().into_iter();
    Ok(LocalFiles {
        files: differing,
        only_there: others.filter(is_not_here).collect(),
        left_out,
        folders: nothing.folders,
        ..LocalFiles::default()
    })
}

/// Without those that cannot be read or are no files. Blocks.
fn hashes(core: &Core, folder: &Path, paths: impl Iterator<Item = String>) -> Hashes {
    let hash = |path: String| {
        let file = folder.join(&path);
        if !file.symlink_metadata().ok()?.is_file() {
            return None;
        }
        let hash = core.devices.files.hash(&file);
        let hash = hash.inspect_err(|err| tracing::warn!("cannot read {path}: {err}"));
        Some((path, hash.ok()?))
    };
    paths.filter_map(hash).collect()
}

/// What the project here has of the files another device asks about.
pub(crate) async fn answer(core: &Arc<Core>, from: DeviceId, asked: Compare) -> Answer {
    let called = one_line(&asked.called);
    let project = match find_project(core, &called, &asked.project).await {
        Ok(Some(project)) => project,
        Ok(None) if asked.knows_not_there => {
            return match suggested_folder(&asked.project).await {
                Ok(folder) => Answer::NotThere {
                    folder: folder.to_string_lossy().into_owned(),
                },
                Err(err) => {
                    tracing::error!("cannot suggest a folder for a project: {err:#}");
                    Answer::Refused(moves::WENT_WRONG.into())
                }
            };
        }
        Ok(None) => return Answer::Refused(format!("{called} does not have this project.")),
        Err(why) => return Answer::Refused(why),
    };
    let sent = asked.files;
    if sent.len() > MOST || !sent.keys().all(|path| is_inside(path)) {
        return Answer::Refused("These files cannot be compared.".into());
    }
    let folder = PathBuf::from(&project.path);
    let picked = asked.picked.clone().unwrap_or_default();
    let hashing = {
        let (core, folder) = (core.clone(), folder.clone());
        let paths: Vec<String> = sent.keys().cloned().collect();
        tokio::task::spawn_blocking(move || {
            let inside = |path: &String| {
                let file = folder.join(path);
                (never_sent(&file).is_none() || picked.contains(path))
                    && matches!(link_on_the_way(&folder, path), Ok(None))
            };
            hashes(&core, &folder, paths.into_iter().filter(inside))
        })
    };
    let others = match &asked.picked {
        None => None,
        Some(_) => match local(&folder).await {
            Ok(local) => {
                // Each with why it is left out, and a repository of its own as a folder.
                let left_out = local.left_out.into_iter().map(|said| {
                    let path = said.rsplit_once(" (").map_or(&*said, |(path, _)| path);
                    path.trim_end_matches('/').to_owned()
                });
                let all = local.files.into_keys().chain(local.keys.into_keys());
                let all = all.chain(left_out);
                let others = all.filter(|path| !sent.contains_key(path));
                Some(others.take(MOST).collect())
            }
            Err(err) => {
                tracing::warn!("cannot tell a project's local files: {err:#}");
                return Answer::Refused(format!("Its files on {called} could not be read."));
            }
        },
    };
    let there = match hashing.await {
        Ok(there) => there,
        Err(err) => {
            tracing::error!("comparing files for another device failed: {err}");
            return Answer::Refused(moves::WENT_WRONG.into());
        }
    };
    let same = there.clone().into_iter();
    let same = same
        .filter(|(path, hash)| sent.get(path) == Some(hash))
        .collect();
    keep_same(core, from, project.id, same).await;
    match others {
        Some(others) => Answer::ComparedAll {
            files: there,
            others,
        },
        None => Answer::Compared(there),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_newer_only_where_the_other_one_is_as_it_last_was() {
        use LocalFileState::{Both, Different, New, Newer, Older};
        let state = |there: Option<&str>, last: Option<&str>| {
            let [there, last] = [there, last].map(|it| it.map(str::to_owned));
            super::state("here", there.as_ref(), last.as_ref())
        };
        assert_eq!(state(None, None), Some(New));
        assert_eq!(state(None, Some("here")), Some(New));
        assert_eq!(state(Some("here"), None), None);
        assert_eq!(state(Some("old"), Some("old")), Some(Newer));
        assert_eq!(state(Some("new"), Some("here")), Some(Older));
        assert_eq!(state(Some("new"), Some("old")), Some(Both));
        assert_eq!(state(Some("new"), None), Some(Different));
    }
}
