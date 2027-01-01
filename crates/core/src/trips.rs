//! What Claude's commands keep failing on for a cause that can be fixed once, such as a library
//! that is not installed. Only the cause and how often is kept, nothing of what a command printed.

mod causes;
mod disk;
pub(crate) mod fix;
mod install;
mod left;
mod places;

use std::collections::BTreeSet;
use std::path::PathBuf;

use feresa_agents::driver::{HookAsk, HookPoint};
use feresa_protocol::{
    Empty, OnTripsChanged, ProjectId, RpcError, SessionId, ThreadId, Trip, TripId, TripInstalled,
    TripKind,
};
use serde_json::Value;
use tokio::sync::Notify;

pub use self::causes::Cause;
pub(crate) use self::fix::{is_fixing, keep_going};
pub use self::install::{Installer, Missing, Package, SystemInstaller};
pub(crate) use self::left::LeftRunning;
use crate::Core;
use crate::commands::Shell;
use crate::router::{bad_request, internal, not_found, unavailable};
use crate::store::trips::{self as store, Kept};
use crate::store::{now_ms, outside};

/// The most that is read of what a command printed, from its end, where a failure stands.
const MAX_READ: usize = 64 * 1024;

#[derive(Default)]
pub struct Trips {
    /// One install at a time, as two of pip or winget get in each other's way.
    installing: tokio::sync::Mutex<()>,
    /// Held while a session is made for a cause, so that it gets only one.
    starting: tokio::sync::Mutex<()>,
    /// Woken when there can be something for Feresa to have fixed by itself.
    changed: Notify,
    slow: disk::Slow,
}

/// The chat whose commands ran.
pub(crate) struct Chat<'a> {
    pub project: &'a ProjectId,
    pub session: &'a SessionId,
    pub thread: &'a ThreadId,
    pub workdir: &'a str,
}

#[derive(Clone, Copy, PartialEq)]
enum When {
    /// The chat is told of an earlier fix as its call is answered.
    Answered,
    /// The call was over before the command was, so nobody is told. With when that was.
    InBackground(i64),
    /// It was counted in the background, and the chat is told with its next call.
    Told,
}

/// Counts what a command that has ended failed on. Answers what its Claude is to know of it from
/// an earlier fix.
pub(crate) async fn count(
    core: &Core,
    chat: &Chat<'_>,
    left: &mut LeftRunning,
    ask: &HookAsk,
) -> Option<String> {
    let agent = ask.agent_id.as_deref();
    let mut told = record(core, chat, agent, left.take_untold(agent), When::Told).await;
    if matches!(ask.tool.as_str(), "Bash" | "PowerShell") && !left.keep(ask) {
        let causes = causes_of(ask.clone(), chat.workdir).await;
        told.extend(record(core, chat, agent, causes, When::Answered).await);
    }
    let told: Vec<String> = told
        .into_iter()
        .map(|(cause, answer)| {
            let what = words(cause.kind, &cause.name);
            format!("Feresa knows this failure, {what}: {answer}")
        })
        .collect();
    (!told.is_empty()).then(|| told.join("\n"))
}

/// Counts what a command in the background failed on, now that it has ended.
pub(crate) async fn ended(core: &Core, chat: &Chat<'_>, left: &mut LeftRunning, call: &str) {
    let Some((left_ms, ask)) = left.take(call) else {
        return;
    };
    let agent = ask.agent_id.clone();
    let read = tokio::task::spawn_blocking(move || left::ended(ask)).await;
    let Ok(ask) = read else {
        return;
    };
    let causes = causes_of(ask, chat.workdir).await;
    let when = When::InBackground(left_ms);
    let known = record(core, chat, agent.as_deref(), causes, when).await;
    let causes = known.into_iter().map(|(cause, _)| cause).collect();
    left.tell_later(agent.as_deref(), causes);
}

async fn causes_of(ask: HookAsk, workdir: &str) -> Vec<Cause> {
    let workdir = PathBuf::from(workdir);
    // It can look for the project's own modules on the disk.
    let causes = tokio::task::spawn_blocking(move || {
        causes::of(&causes::Ran {
            shell: Shell::of(&ask.tool),
            command: ask.input["command"].as_str().unwrap_or_default(),
            printed: &printed(&ask),
            cwd: &ask.cwd,
            workdir: &workdir,
        })
    });
    let causes: BTreeSet<Cause> = causes.await.unwrap_or_default();
    causes.into_iter().collect()
}

/// Counts them, and returns those that have an answer from an earlier fix with it. `agent` is the
/// subagent that failed.
async fn record(
    core: &Core,
    chat: &Chat<'_>,
    agent: Option<&str>,
    causes: Vec<Cause>,
    when: When,
) -> Vec<(Cause, String)> {
    if causes.is_empty() {
        return Vec::new();
    }
    let reader = match agent {
        Some(agent) => format!("{}/{agent}", chat.thread.0),
        None => chat.thread.0.clone(),
    };
    let (project, session) = (chat.project.clone(), chat.session.clone());
    let thread = chat.thread.clone();
    let counted = core.store.call(move |db| {
        // What fails there can be a name that a stranger chose.
        let is_ours = !outside::has_any(db, &session)?;
        let tx = db.transaction()?;
        let asked_ms = match when {
            When::InBackground(left_ms) => left_ms,
            When::Answered | When::Told => now_ms(),
        };
        let mut answered = Vec::new();
        for cause in causes {
            let reader = store::Reader {
                session: &session,
                name: &reader,
                hears: !matches!(when, When::InBackground(_)),
                asked_ms,
            };
            let known = store::known(&tx, &cause, &project, &reader, now_ms())?;
            if known.counts && is_ours && when != When::Told {
                store::add(&tx, &cause, &project, &thread, now_ms())?;
            }
            if let Some(answer) = known.answer {
                answered.push((cause, answer));
            }
        }
        tx.commit()?;
        Ok(answered)
    });
    match counted.await {
        Ok(answered) => {
            core.trips.changed.notify_one();
            answered
        }
        Err(err) => {
            tracing::error!("what a command failed on is not counted: {err:#}");
            Vec::new()
        }
    }
}

/// As the owner reads it on the list.
fn words(kind: TripKind, name: &str) -> String {
    let fails = match kind {
        TripKind::PythonLibrary | TripKind::NodePackage | TripKind::Program => "is not installed",
        TripKind::Path => "is not there",
        TripKind::NotBash => "does not work in Bash",
        TripKind::NotPowershell => "does not work in PowerShell",
    };
    format!("{name} {fails}")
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
    (is_one && trip.project.is_none()).then(|| Missing {
        kind: trip.kind,
        name: trip.name.clone(),
        python: trip.python.clone(),
    })
}

/// The most frequent first, without those that are fixed by now.
pub(crate) async fn list(core: &Core) -> Result<Vec<Trip>, RpcError> {
    let kept = core.db(|db| store::listed(db, now_ms())).await?;
    let missing: Vec<Missing> = kept.iter().filter_map(on_device).collect();
    let installer = core.config.installer.clone();
    let here = async {
        match &installer {
            Some(installer) if !missing.is_empty() => installer.here(missing).await,
            _ => Vec::new(),
        }
    };
    let (here, there) = tokio::join!(here, core.trips.slow.there(&kept));
    // One with a fix leaves once its Claude says so, or the owner takes it off.
    let is_fixed = |trip: &Kept| match on_device(trip) {
        _ if trip.fix.as_ref().is_some_and(|fix| !fix.came_back) => false,
        Some(missing) => here.contains(&missing),
        None => there.contains(&trip.id),
    };
    let (fixed, kept) = kept.into_iter().partition::<Vec<_>, _>(is_fixed);
    let mut places = core.trips.slow.places(&kept).await;
    if !fixed.is_empty() {
        core.db(move |db| fixed.iter().try_for_each(|trip| store::clear(db, &trip.id)))
            .await?;
    }
    let mut trips = Vec::new();
    for trip in kept {
        let package = package(&trip);
        trips.push(Trip {
            found_in: places.remove(&trip.id),
            fix: match &trip.fix {
                Some(fix) => Some(fix::shown(core, fix).await.map_err(internal)?),
                None => None,
            },
            install: package
                .filter(|_| installer.is_some())
                .map(|package| package.command_line(trip.python.as_deref())),
            name: package.map_or(trip.name, |it| it.shown.to_owned()),
            id: trip.id,
            kind: trip.kind,
            project: trip.project.map(|project| project.name),
            times: trip.times,
            chats: trip.chats,
            since_ms: trip.since_ms,
        });
    }
    Ok(trips)
}

pub(crate) async fn install(core: &Core, id: TripId) -> Result<TripInstalled, RpcError> {
    let _one = core.trips.installing.lock().await;
    let found = {
        let id = id.clone();
        core.db(move |db| store::get(db, &id, now_ms())).await?
    };
    let trip = found.ok_or_else(|| not_found("That is no longer on the list."))?;
    let package =
        package(&trip).ok_or_else(|| bad_request("Feresa has nothing to install for that."))?;
    let installer = core.config.installer.clone();
    let installer = installer.ok_or_else(|| unavailable("This Feresa installs nothing."))?;
    let after_restart = installer.install(package, trip.python).await;
    let after_restart = after_restart.map_err(|why| {
        tracing::warn!("{} was not installed: {why}", package.shown);
        bad_request(format!("{} was not installed. {why}", package.shown))
    })?;
    clear(core, id).await?;
    Ok(TripInstalled { after_restart })
}

pub(crate) async fn clear(core: &Core, id: TripId) -> Result<(), RpcError> {
    core.change(move |db, out| {
        store::clear(db, &id)?;
        out.broadcast::<OnTripsChanged>(&Empty {});
        Ok(())
    })
    .await?;
    core.trips.changed.notify_one();
    Ok(())
}
