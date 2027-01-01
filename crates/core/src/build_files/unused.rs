//! Clears the build folders in a project's own folder that nothing has used for long, such as
//! `target\debug`. What a project wants to keep it names in the `Cargo.toml` beside `target`:
//!
//! ```toml
//! [workspace.metadata.feresa]
//! keep-builds = ["next"]
//! ```

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::Context;
use serde::Deserialize;

use super::{
    LOCKS, Outcome, TAG, apart, clear_folder, delete, folders, is_only_output, profiles, targets,
};
use crate::{Core, made, unused, worktrees};

#[derive(Deserialize)]
struct Manifest {
    workspace: Option<Table>,
    package: Option<Table>,
}

#[derive(Deserialize)]
struct Table {
    metadata: Option<Metadata>,
}

#[derive(Deserialize)]
struct Metadata {
    feresa: Option<Ours>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct Ours {
    #[serde(default)]
    keep_builds: Vec<String>,
}

pub async fn clear_unused(core: &Core, project: &Path, since: SystemTime) -> anyhow::Result<()> {
    for target in targets(project).await? {
        if !is_only_output(project, &target).await? {
            continue;
        }
        let keep = match kept(&target.with_file_name("Cargo.toml")) {
            Ok(keep) => keep,
            Err(err) => {
                let target = target.display();
                tracing::warn!("{target} stays, as what to keep of it cannot be read: {err:#}");
                continue;
            }
        };
        // A core that ended in the middle of this had not written down what it set aside.
        for aside in worktrees::set_aside_in(&target) {
            delete(core, aside).await?;
        }
        for folder in folders(&target) {
            let name = folder.file_name().unwrap_or_default().to_string_lossy();
            if keep.iter().any(|kept| kept.eq_ignore_ascii_case(&name))
                || worktrees::is_set_aside(&folder)
                || !is_build(&folder)
            {
                continue;
            }
            if let Err(err) = clear(core, project, &folder, since).await {
                tracing::warn!("{} stays for now: {err:#}", folder.display());
            }
        }
    }
    Ok(())
}

async fn clear(
    core: &Core,
    project: &Path,
    folder: &Path,
    since: SystemTime,
) -> anyhow::Result<()> {
    if unused::is_used(folder, since).await? {
        return Ok(());
    }
    let Outcome::Done(Some(aside)) = apart(project, folder, set_aside).await? else {
        return Ok(());
    };
    let bytes = made::size(&aside, made::LONG_SIZE_TIMEOUT).await;
    tracing::info!(folder = %folder.display(), bytes, "cleared a build folder nothing used any more");
    delete(core, aside).await
}

/// Within Cargo's own folder, as beside the project the owner would see it.
fn set_aside(project: &Path, folder: &Path) -> io::Result<Outcome> {
    let aside = worktrees::aside_of(folder).ok_or_else(|| io::Error::other("it has no name"))?;
    clear_folder(project, folder, &own_profiles(folder), aside)
}

/// Whether the folder is a profile, or has profiles and nothing that is not Cargo's: people put
/// files of their own under `target` too.
pub(crate) fn is_build(folder: &Path) -> bool {
    if folder.join(LOCKS[0]).exists() {
        return true;
    }
    !profiles(folder).is_empty()
        && fs::read_dir(folder).is_ok_and(|mut entries| {
            entries.all(|entry| entry.is_ok_and(|entry| is_cargos_own(&entry.path())))
        })
}

/// Whether Cargo put this into one of its folders.
pub(crate) fn is_cargos_own(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    match fs::symlink_metadata(path) {
        Ok(about) if about.is_dir() => name == "doc" || is_build(path),
        Ok(about) if about.is_file() => [
            TAG,
            ".rustc_info.json",
            ".rustdoc_fingerprint.json",
            ".future-incompat-report.json",
        ]
        .contains(&&*name),
        _ => false,
    }
}

/// The folders Cargo locks in this one, which can be one itself.
fn own_profiles(folder: &Path) -> Vec<PathBuf> {
    if folder.join(LOCKS[0]).exists() {
        vec![folder.to_path_buf()]
    } else {
        profiles(folder)
    }
}

fn kept(manifest: &Path) -> anyhow::Result<Vec<String>> {
    let manifest: Manifest = toml::from_str(&fs::read_to_string(manifest)?)
        .with_context(|| manifest.display().to_string())?;
    let tables = [manifest.workspace, manifest.package].into_iter().flatten();
    let ours = tables.filter_map(|table| table.metadata?.feresa);
    Ok(ours.flat_map(|ours| ours.keep_builds).collect())
}
