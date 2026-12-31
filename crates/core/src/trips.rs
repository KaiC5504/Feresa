//! What Claude's commands keep failing on for a cause that can be fixed once, such as a library
//! that is not installed. Only the cause and how often is kept, nothing of what a command printed.

mod causes;
mod install;

use std::path::{Path, PathBuf};

use feresa_agents::driver::{HookAsk, HookPoint};
use feresa_protocol::{
    ProjectId, RpcError, SessionId, ThreadId, Trip, TripId, TripInstalled, TripKind,
};
use serde_json::Value;

pub use self::causes::Cause;
pub use self::install::{Installer, Missing, Package, SystemInstaller};
use crate::Core;
use crate::commands::Shell;
use crate::router::{bad_request, internal, not_found, unavailable};
use crate::store::trips::{self as store, Kept};
use crate::store::{now_ms, outside};

/// The most that is read of what a command printed, from its end, where a failure stands.
const MAX_READ: usize = 64 * 1024;

/// One install at a time, as two of pip or winget get in each other's way.
#[derive(Default)]
pub struct Installs(tokio::sync::Mutex<()>);

/// Counts what a command that has ended failed on.
pub(crate) async fn count(
    core: &Core,
    project: &ProjectId,
    session: &SessionId,
    thread: &ThreadId,
    workdir: &str,
    ask: &HookAsk,
) {
    if !matches!(ask.tool.as_str(), "Bash" | "PowerShell") {
        return;
    }
    let command = ask.input["command"].as_str().unwrap_or_default().to_owned();
    let (shell, printed) = (Shell::of(&ask.tool), printed(ask));
    let (cwd, workdir) = (ask.cwd.clone(), PathBuf::from(workdir));
    // It can look for the project's own modules on the disk.
    let causes = tokio::task::spawn_blocking(move || {
        causes::of(&causes::Ran {
            shell,
            command: &command,
            printed: &printed,
            cwd: &cwd,
            workdir: &workdir,
        })
    });
    let causes = causes.await.unwrap_or_default();
    if causes.is_empty() {
        return;
    }
    let (project, session, thread) = (project.clone(), session.clone(), thread.clone());
    let counted = core.store.call(move |db| {
        // What fails there can be a name that a stranger chose.
        if !outside::was_read(db, &session)?.is_empty()
            || !outside::code_of(db, &session)?.is_empty()
        {
            return Ok(());
        }
        let tx = db.transaction()?;
        for cause in &causes {
            store::add(&tx, cause, &project, &thread, now_ms())?;
        }
        Ok(tx.commit()?)
    });
    if let Err(err) = counted.await {
        tracing::error!("what a command failed on is not counted: {err:#}");
    }
}

fn printed(ask: &HookAsk) -> String {
    let whole = match (&ask.output, ask.point) {
        (Value::String(error), HookPoint::AfterFailure) => error.clone(),
        (output, _) => ["stdout", "stderr"]
            .iter()
            .filter_map(|part| output[*part].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    };
    let from = whole.ceil_char_boundary(whole.len().saturating_sub(MAX_READ));
    whole[from..].to_owned()
}

/// What Feresa can install for it. A project's own libraries are the project's to install.
fn package(trip: &Kept) -> Option<&'static Package> {
    if trip.project.is_some() {
        return None;
    }
    install::package(trip.kind, &trip.name)
}

/// What can be looked for on the device: a library or program that no project has to itself.
fn on_device(trip: &Kept) -> Option<Missing> {
    let is_one = matches!(trip.kind, TripKind::PythonLibrary | TripKind::Program);
    (is_one && trip.project.is_none()).then(|| (trip.kind, trip.name.clone()))
}

/// The most frequent first, without those that are fixed by now.
pub(crate) async fn list(core: &Core) -> Result<Vec<Trip>, RpcError> {
    let kept = core.db(|db| store::listed(db, now_ms())).await?;
    let missing: Vec<Missing> = kept.iter().filter_map(on_device).collect();
    let installer = core.config.installer.clone();
    let here = match &installer {
        Some(installer) if !missing.is_empty() => installer.here(missing).await,
        _ => Vec::new(),
    };
    let (kept, fixed) = tokio::task::spawn_blocking(move || {
        let is_fixed = |trip: &Kept| match on_device(trip) {
            Some(missing) => here.contains(&missing),
            None => trip.kind == TripKind::Path && is_there(trip),
        };
        kept.into_iter()
            .partition::<Vec<_>, _>(|trip| !is_fixed(trip))
    })
    .await
    .map_err(|err| internal(err.into()))?;
    if !fixed.is_empty() {
        core.db(move |db| fixed.iter().try_for_each(|trip| store::clear(db, &trip.id)))
            .await?;
    }
    let trips = kept.into_iter().map(|trip| {
        let package = package(&trip);
        Trip {
            install: package
                .filter(|_| installer.is_some())
                .map(Package::command_line),
            name: package.map_or(trip.name, |it| it.shown.to_owned()),
            id: trip.id,
            kind: trip.kind,
            project: trip.project.map(|(name, _)| name),
            times: trip.times,
            chats: trip.chats,
            since_ms: trip.since_ms,
        }
    });
    Ok(trips.collect())
}

fn is_there(trip: &Kept) -> bool {
    match &trip.project {
        Some((_, folder)) => Path::new(folder).join(&trip.name).exists(),
        None => Path::new(&trip.name).exists(),
    }
}

pub(crate) async fn install(core: &Core, id: TripId) -> Result<TripInstalled, RpcError> {
    let _one = core.installs.0.lock().await;
    let found = {
        let id = id.clone();
        core.db(move |db| store::get(db, &id, now_ms())).await?
    };
    let trip = found.ok_or_else(|| not_found("That is no longer on the list."))?;
    let package =
        package(&trip).ok_or_else(|| bad_request("Feresa has nothing to install for that."))?;
    let installer = core.config.installer.clone();
    let installer = installer.ok_or_else(|| unavailable("This Feresa installs nothing."))?;
    let after_restart = installer.install(package).await.map_err(|why| {
        tracing::warn!("{} was not installed: {why}", package.shown);
        bad_request(format!("{} was not installed. {why}", package.shown))
    })?;
    clear(core, id).await?;
    Ok(TripInstalled { after_restart })
}

pub(crate) async fn clear(core: &Core, id: TripId) -> Result<(), RpcError> {
    core.db(move |db| store::clear(db, &id)).await
}
