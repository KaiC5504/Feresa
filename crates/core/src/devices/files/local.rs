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
use super::{Compare, MOST, are_same, last_same, no_answer};
use crate::Core;
use crate::moves::wire::{Answer, Ask, one_line};
use crate::moves::{
    Hashes, find_project, history_bytes, ignored, is_waiting, link_on_the_way, marks, never_sent,
    suggested_folder,
};
use crate::router::{conflict, internal, not_found};
use crate::store::projects;
use crate::{git, moves, worktrees};

const LIST_TIMEOUT: Duration = Duration::from_secs(60);

struct Local {
    files: BTreeMap<String, u64>,
    folders: Vec<String>,
    left_out: Vec<String>,
}

/// The files of the folder that git ignores or does not know yet.
async fn local(folder: &Path) -> anyhow::Result<Local> {
    let picked = ignored::pick_all(folder).await?;
    let mut paths: Vec<String> = picked
        .files
        .iter()
        .filter_map(|path| path.to_str().map(str::to_owned))
        .collect();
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
    let said = git::output_within(folder, &args, LIST_TIMEOUT).await?;
    git::succeeded(folder, &args, said.status, &said.stderr)?;
    let listed = String::from_utf8_lossy(&said.stdout).into_owned();
    paths.extend(listed.split_terminator('\0').map(str::to_owned));

    let (folder, mut left_out) = (folder.to_owned(), picked.left_out);
    let (files, left_out) = tokio::task::spawn_blocking(move || {
        let mut files = BTreeMap::new();
        for path in paths {
            if path.split('/').next().is_some_and(is_waiting) {
                continue;
            }
            // Git names a repository of its own as a folder.
            let why_not = if path.ends_with('/') {
                "a repository of its own"
            } else if let Some(what) = never_sent(&folder.join(&path)) {
                what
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
                        files.insert(path, about.len());
                        continue;
                    }
                    Ok(_) => continue,
                    Err(err) if err.kind() == ErrorKind::NotFound => continue,
                    Err(_) => "could not be read",
                }
            };
            left_out.push(format!("{path} ({why_not})"));
        }
        (files, left_out)
    })
    .await?;
    Ok(Local {
        files,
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
    } = params;
    let device = core.devices.paired(&device_id)?;
    if !device.online {
        return Err(conflict(format!("{} is off.", device.name)));
    }
    let of = project_id.clone();
    let project = core.store.call(move |db| projects::get(db, &of)).await;
    let project = project
        .map_err(internal)?
        .ok_or_else(|| not_found("That project is not in Feresa any more."))?;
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
    let Local {
        files,
        folders,
        left_out,
    } = match local(&folder).await {
        Ok(local) => local,
        Err(err) => return unread(err),
    };
    // Whether the project is there at all is asked with none of them.
    let too_many = (files.len() > MOST).then_some(files.len());
    let files = match too_many {
        Some(_) => BTreeMap::new(),
        None => files,
    };
    let nothing = LocalFiles {
        folders,
        left_out,
        ..LocalFiles::default()
    };
    match worktrees::commit_exists(&folder, "HEAD").await {
        Ok(true) => {}
        // Nothing tells it apart on another device.
        Ok(false) => {
            return because(
                "This project has no commits yet. Make the first one, then send it.".into(),
            );
        }
        Err(err) => return unread(err),
    }
    let marks = match marks(&project).await {
        Ok(marks) => marks,
        Err(err) => return unread(err),
    };
    let hashing = {
        let (core, folder, files) = (core.clone(), folder.clone(), files.clone());
        tokio::task::spawn_blocking(move || hashes(&core, &folder, files.into_keys()))
    };
    let here = hashing.await.map_err(|err| internal(err.into()))?;
    let asked = Compare {
        called: device.name.clone(),
        project: marks,
        files: here.clone(),
        knows_not_there: true,
    };
    let there = match core.devices.ask(&device_id, Ask::Compare(asked)).await {
        Ok(Answer::Compared(_)) if let Some(count) = too_many => {
            return because(format!(
                "Git leaves out {count} files here, too many to compare. Send them with Other files."
            ));
        }
        Ok(Answer::Compared(there)) => there,
        Ok(Answer::NotThere { folder: to }) => {
            return match history_bytes(&folder).await {
                Ok(bytes) => Ok(LocalFiles {
                    missing_project: Some(MissingProject { bytes, folder: to }),
                    ..nothing
                }),
                Err(err) => unread(err),
            };
        }
        Ok(Answer::Refused(why)) => return because(why),
        Ok(_) => {
            return because(format!(
                "{} gave an answer that makes no sense.",
                device.name
            ));
        }
        Err(err) => {
            tracing::warn!("a comparison of files got no answer: {err}");
            return because(no_answer(&device.name, &err));
        }
    };
    let same = here.clone().into_iter();
    let same: Hashes = same
        .filter(|(path, hash)| there.get(path) == Some(hash))
        .collect();
    let last = core.store.call(move |db| {
        let last = last_same(db, &device_id, &project_id)?;
        are_same(db, &device_id, &project_id, same)?;
        Ok(last)
    });
    let last = last.await.map_err(internal)?;
    let differs = here.iter().filter_map(|(path, hash)| {
        Some(LocalFile {
            state: state(hash, there.get(path), last.get(path))?,
            bytes: *files.get(path)?,
            there: there.get(path).cloned(),
            path: path.clone(),
        })
    });
    Ok(LocalFiles {
        files: differs.collect(),
        ..nothing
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
    let hashing = {
        let (core, folder) = (core.clone(), PathBuf::from(&project.path));
        let paths: Vec<String> = sent.keys().cloned().collect();
        tokio::task::spawn_blocking(move || {
            let inside = |path: &String| {
                let file = folder.join(path);
                never_sent(&file).is_none() && matches!(link_on_the_way(&folder, path), Ok(None))
            };
            hashes(&core, &folder, paths.into_iter().filter(inside))
        })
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
    let noted = core
        .store
        .call(move |db| are_same(db, &from, &project.id, same));
    if let Err(err) = noted.await {
        tracing::error!("cannot note which files are the same: {err:#}");
    }
    Answer::Compared(there)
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
