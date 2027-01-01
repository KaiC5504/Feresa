//! Passing a new version of Feresa from the owner's PC to their laptops. The PC offers its newest
//! build, installed or only staged, to each paired laptop with an older one, sends the files that
//! are not there yet, and the laptop stages them for its window to put in once nothing runs.

mod build;
mod receive;
mod send;
pub mod wire;

use std::sync::Arc;
use std::time::Duration;

use feresa_protocol::{AtWork, DeviceKind, Session, SessionStatus};
use tokio::sync::Notify;

use crate::Core;
use crate::devices::versions;
use crate::store::{moves, sessions};
use build::{Build, Found};

pub(crate) use build::installed_ms;
pub(crate) use receive::take;

#[derive(Debug, Clone)]
pub struct UpdateTimes {
    /// How often a new build is looked for, and a laptop asked whether the one sent is in.
    pub look_every: Duration,
    /// How long a laptop that did not get one is left alone, unless it connects anew.
    pub again_after: Duration,
}

impl Default for UpdateTimes {
    fn default() -> Self {
        UpdateTimes {
            look_every: Duration::from_secs(60),
            again_after: Duration::from_secs(10 * 60),
        }
    }
}

#[derive(Default)]
pub(crate) struct Updates {
    /// Woken when a device has said which version it runs.
    pub(crate) wake: Notify,
    /// Held while a version is taken in.
    receiving: tokio::sync::Mutex<()>,
}

fn is_at_work(session: &Session) -> bool {
    session.place.is_here()
        && matches!(
            session.status,
            SessionStatus::Running | SessionStatus::NeedsYou
        )
}

/// What a version that puts itself in here waits for.
pub(crate) async fn at_work(core: &Core) -> anyhow::Result<AtWork> {
    let (agents, moves) = core
        .store
        .call(|db| {
            let sessions = sessions::list(db, None)?;
            let working = sessions.iter().filter(|it| is_at_work(it)).count();
            Ok((working as u32, moves::unfinished(db)?.len() as u32))
        })
        .await?;
    Ok(AtWork {
        agents,
        moves,
        commands: core.runs.tasks.under_way() + core.landings.under_way(),
        files: core.devices.files.under_way() + core.ssh.transfers.under_way(),
        screens: core.devices.screens_shown(),
        arriving: core.updates.receiving.try_lock().is_err(),
    })
}

/// Says which version this device runs, and as a PC keeps the paired laptops on its newest.
pub(crate) async fn keep_sending(core: Arc<Core>) {
    let Some(install_dir) = core.config.install_dir.clone() else {
        return;
    };
    let data_dir = core.config.data_dir.clone();
    let left = data_dir.clone();
    let _ = tokio::task::spawn_blocking(move || receive::remove_unfinished(&left)).await;

    let sends = core.config.device_kind == DeviceKind::Desktop;
    let mut read: Option<(Found, Arc<Build>)> = None;
    loop {
        let (own, found) = {
            let (install_dir, data_dir) = (install_dir.clone(), data_dir.clone());
            let looking = tokio::task::spawn_blocking(move || {
                let newest = sends.then(|| build::newest(&data_dir, &install_dir));
                (installed_ms(&install_dir), newest.flatten())
            });
            looking.await.unwrap_or_default()
        };
        versions::here(&core, own, found.as_ref().map(Found::built_ms)).await;
        if let Some(found) = found {
            for to in versions::behind(&core, found.built_ms()) {
                let known = read.take().filter(|(of, _)| *of == found);
                let build = match known {
                    Some((_, build)) => build,
                    None => match read_build(&found, &data_dir).await {
                        Ok(build) => Arc::new(build),
                        // One that is still being staged is whole by a later look.
                        Err(err) => {
                            tracing::info!("the newest version cannot be sent yet: {err:#}");
                            break;
                        }
                    },
                };
                // One that changed on the disk is looked at anew.
                read = send::offer(&core, &to, &build)
                    .await
                    .then(|| (found.clone(), build));
            }
        }
        tokio::select! {
            () = tokio::time::sleep(core.config.update_times.look_every) => {}
            () = core.updates.wake.notified() => {}
        }
    }
}

async fn read_build(found: &Found, data_dir: &std::path::Path) -> anyhow::Result<Build> {
    let (found, data_dir, dev) = (found.clone(), data_dir.to_owned(), cfg!(debug_assertions));
    tokio::task::spawn_blocking(move || Build::read(&found, &data_dir, dev)).await?
}
