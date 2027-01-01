//! Clears from the projects' own folders what nothing has used for a week: old build folders, and
//! the worktrees that Claude Code's subagents left behind.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use tokio::time::{Instant, MissedTickBehavior};

use crate::store::projects;
use crate::{Core, build_files, made};

/// The start of the core has enough to do.
const FIRST_AFTER: Duration = Duration::from_secs(10 * 60);
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
const UNUSED_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);

pub async fn keep_clearing(core: Arc<Core>) {
    // A test run on one of the owner's projects knows nothing of their sessions.
    if !core.config.owns_temps() {
        return;
    }
    let mut every = tokio::time::interval_at(Instant::now() + FIRST_AFTER, EVERY);
    every.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        if let Err(err) = clear(&core, SystemTime::now() - UNUSED_FOR).await {
            tracing::error!("clearing what nothing uses any more failed: {err:#}");
        }
    }
}

/// Clears what was last used before `since`.
pub async fn clear(core: &Core, since: SystemTime) -> anyhow::Result<()> {
    for project in core.store.call(|db| projects::list(db)).await? {
        let folder = Path::new(&project.path);
        if project.chats || !project.is_git || !folder.is_dir() {
            continue;
        }
        if let Err(err) = build_files::clear_unused(core, folder, since).await {
            tracing::warn!("old build folders in {} stay: {err:#}", project.path);
        }
        if let Err(err) = made::agents::clear_unused(core, folder, since).await {
            tracing::warn!("subagents' worktrees in {} stay: {err:#}", project.path);
        }
    }
    Ok(())
}

/// Whether the folder or anything in it was made or changed after `since`.
pub(crate) async fn is_used(folder: &Path, since: SystemTime) -> anyhow::Result<bool> {
    let folder = folder.to_path_buf();
    apart("find-unused", move || any_newer(folder, since)).await
}

fn any_newer(folder: PathBuf, since: SystemTime) -> io::Result<bool> {
    // A file that was copied keeps the time it was changed.
    let is_newer = |about: &std::fs::Metadata| -> io::Result<bool> {
        Ok(about.modified()? > since || about.created().is_ok_and(|made| made > since))
    };
    if is_newer(&std::fs::symlink_metadata(&folder)?)? {
        return Ok(true);
    }
    let mut left = vec![folder];
    while let Some(folder) = left.pop() {
        for entry in std::fs::read_dir(&folder)? {
            let entry = entry?;
            let about = entry.metadata()?;
            if is_newer(&about)? {
                return Ok(true);
            }
            if about.is_dir() {
                left.push(entry.path());
            }
        }
    }
    Ok(false)
}

/// Not `spawn_blocking`: the runtime waits for those before the core can exit.
pub(crate) async fn apart<T: Send + 'static>(
    name: &str,
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    let (done, answer) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let _ = done.send(work());
        })?;
    Ok(answer.await??)
}
