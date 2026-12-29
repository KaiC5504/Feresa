//! Folders of deleted sessions, and what else sessions no longer need, whose files are still
//! there, kept in the database until they are gone: deleted at once, or once no program holds them.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::Connection;
use tokio::time::MissedTickBehavior;

use crate::store::{made, prefs, projects, sessions};
use crate::{Core, worktrees};

const KEY: &str = "worktrees.leftover";
/// The temp folders whose session may only be missing from the database.
const UNSURE: &str = "temps.unsure";
const SWEEP_EVERY: Duration = Duration::from_secs(5 * 60);

fn all(db: &Connection) -> anyhow::Result<Vec<String>> {
    Ok(prefs::get(db, KEY)?.unwrap_or_default())
}

pub fn add(db: &Connection, folder: String) -> anyhow::Result<()> {
    let mut folders = all(db)?;
    if !folders.contains(&folder) {
        folders.push(folder);
        prefs::set(db, KEY, &folders)?;
    }
    Ok(())
}

fn settle(db: &Connection, folder: &str) -> anyhow::Result<()> {
    let mut folders = all(db)?;
    folders.retain(|left| left != folder);
    if folders.is_empty() {
        prefs::remove(db, KEY)
    } else {
        prefs::set(db, KEY, &folders)
    }
}

pub async fn keep_sweeping(core: Arc<Core>) {
    if let Err(err) = drop_forgotten(&core).await {
        tracing::error!("deleting the temp folders left behind failed: {err:#}");
    }
    let mut every = tokio::time::interval(SWEEP_EVERY);
    every.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = every.tick() => {}
            () = core.leftover_added.notified() => {}
        }
        if let Err(err) = sweep(&core).await {
            tracing::error!("deleting the worktree folders left behind failed: {err:#}");
        }
    }
}

/// Deletes the temp folders whose session is gone without having taken them along, apart from the
/// repositories in them that hold unsaved work.
async fn drop_forgotten(core: &Core) -> anyhow::Result<()> {
    if !core.config.owns_temps() {
        return Ok(());
    }
    let sessions = core.store.call(|db| sessions::list(db, None)).await?;
    let mut unsure: Vec<String> = core
        .store
        .call(|db| Ok(prefs::get(db, UNSURE)?.unwrap_or_default()))
        .await?;
    // A backup lacks the newest sessions, and an empty database can be one that lost them all.
    let lost_some = sessions.is_empty() || core.restored_from_ms.is_some();
    let kept: Vec<_> = sessions
        .iter()
        .map(|session| crate::made::temp_dir(core, &session.id))
        .collect();
    for entry in std::fs::read_dir(&core.config.session_temps)
        .into_iter()
        .flatten()
        .flatten()
    {
        let (folder, name) = (entry.path(), entry.file_name());
        let name = name.to_string_lossy();
        let is_a_sessions = name.len() == 12 && name.chars().all(|c| c.is_ascii_hexdigit());
        if !is_a_sessions || kept.contains(&folder) || unsure.iter().any(|one| *one == name) {
            continue;
        }
        if lost_some {
            unsure.push(name.into_owned());
        } else {
            crate::made::drop_temp(core, &folder, worktrees::Agreed::Nothing).await?;
        }
    }
    if lost_some && !unsure.is_empty() {
        core.store
            .call(move |db| prefs::set(db, UNSURE, &unsure))
            .await?;
    }
    Ok(())
}

async fn sweep(core: &Core) -> anyhow::Result<()> {
    let (mut folders, projects) = core
        .store
        .call(|db| Ok((all(db)?, projects::list(db)?)))
        .await?;
    let chats = projects.iter().find(|project| project.chats);
    let mut ours = vec![core.config.session_temps.as_path()];
    ours.extend(chats.map(|project| Path::new(&project.path)));
    // A core that ended in the middle of a delete had not written down the folder it set aside.
    let aside = projects
        .iter()
        .flat_map(|project| worktrees::set_aside_for(Path::new(&project.path)))
        .chain(
            ours.iter()
                .flat_map(|folder| worktrees::set_aside_in(folder)),
        );
    for folder in aside {
        let folder = folder.to_string_lossy().into_owned();
        if !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    for folder in folders {
        let path = folder.clone();
        // A database put back from a backup can have the session again.
        let (in_use, recorded) = core
            .store
            .call(move |db| {
                Ok((
                    sessions::has_workdir(db, &path, None)?,
                    made::is_recorded(db, &path)?,
                ))
            })
            .await?;
        // Its session is still being deleted.
        if recorded {
            continue;
        }
        let settled = in_use
            || worktrees::delete_leftover(Path::new(&folder), &ours)
                .await
                .unwrap_or_else(|err| {
                    tracing::warn!("{folder} stays for now: {err:#}");
                    false
                });
        if settled {
            core.store.call(move |db| settle(db, &folder)).await?;
        }
    }
    Ok(())
}
