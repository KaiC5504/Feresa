//! Worktree folders of deleted sessions whose files are still there, kept in the database until
//! they are gone: deleted right after the session, or once no program holds them.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::Connection;
use tokio::time::MissedTickBehavior;

use crate::store::{prefs, projects, sessions};
use crate::{Core, worktrees};

const KEY: &str = "worktrees.leftover";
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

async fn sweep(core: &Core) -> anyhow::Result<()> {
    let (mut folders, projects) = core
        .store
        .call(|db| Ok((all(db)?, projects::list(db)?)))
        .await?;
    // A core that ended in the middle of a delete had not written down the folder it set aside.
    for project in projects {
        for folder in worktrees::set_aside_for(Path::new(&project.path)) {
            let folder = folder.to_string_lossy().into_owned();
            if !folders.contains(&folder) {
                folders.push(folder);
            }
        }
    }
    for folder in folders {
        let path = folder.clone();
        // A database put back from a backup can have the session again.
        let in_use = core
            .store
            .call(move |db| sessions::has_workdir(db, &path, None))
            .await?;
        let settled = in_use
            || worktrees::delete_leftover(Path::new(&folder))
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
