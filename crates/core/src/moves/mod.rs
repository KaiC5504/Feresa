//! Moving a session to another of the owner's devices.

mod arrival;
mod carried;
mod check;
pub mod conversations;
mod exchange;
pub mod ignored;
mod plan;
mod receive;
pub mod records;
mod send;
pub mod wire;
pub mod work;

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use feresa_protocol::{DeviceId, Move, MoveId, MovePhase, OnMoveChanged};
use tokio::sync::Notify;
use tokio::task::JoinSet;
use tokio::time::Instant;

pub use self::carried::{FilesUndo, FilesUndone, Hashes, Packed};
pub(crate) use self::check::check;
pub(crate) use self::receive::{arriving_in, expects};
pub(crate) use self::send::{call_off, cancel, forget_work, is_as_sent, start, turn_ended};
use self::wire::{Answer, Ask};
use crate::Core;
use crate::events::Outbox;
use crate::store::moves as store;

/// At most one `move.changed` per move this often while its parts are on their way.
const TELL_EVERY: Duration = Duration::from_millis(250);

/// Answers what the paired device `from` asks about a move.
pub(crate) async fn answer(core: Arc<Core>, from: DeviceId, ask: Ask) -> Answer {
    match ask {
        Ask::Check(check) => check::answer(&core, check).await,
        Ask::Prepare(prepare) => receive::prepare(&core, from, prepare).await,
        Ask::Install { move_id } => receive::install(&core, &from, &move_id).await,
        Ask::Go { move_id } => receive::go(&core, &from, &move_id).await,
        Ask::Cancel { move_id } => receive::cancel(&core, &from, &move_id).await,
        Ask::WhatOf { move_id } => what_of(&core, &from, move_id).await,
        Ask::Hello(_) | Ask::Epochs(_) => {
            Answer::Refused("The other device cannot answer that.".into())
        }
    }
}

/// How far a move from here to that device has come. One this device does not know is as good as
/// cancelled: it is saved before the other device hears of it.
async fn what_of(core: &Core, from: &DeviceId, id: MoveId) -> Answer {
    let row = core.store.call(move |db| store::get(db, &id)).await;
    match row {
        Ok(row) => {
            let row = row.filter(|row| row.outgoing && row.device_id == *from);
            Answer::MoveIs(row.map_or(store::MoveState::Cancelled, |row| row.state))
        }
        Err(err) => {
            tracing::error!("cannot look up a move: {err:#}");
            Answer::Refused("The other device could not look up the move.".into())
        }
    }
}

/// The latest move of each session that is here or on its way here.
pub(crate) async fn list(core: &Core) -> anyhow::Result<Vec<Move>> {
    let rows = core.store.call(|db| store::latest(db)).await?;
    let mut moves: Vec<Move> = rows.into_iter().map(plan::show).collect::<Result<_, _>>()?;
    let under_way = lock(&core.moving.under_way);
    for shown in &mut moves {
        if let MovePhase::Sending { sent, total } = &mut shown.phase
            && let Some(parts) = under_way.get(&shown.id)
        {
            (*sent, *total) = parts.bytes();
        }
    }
    Ok(moves)
}

/// Clears what moves that are over left in the data folder of a core that did not end by itself.
/// Before anything moves again.
pub(crate) async fn clean_up(core: &Arc<Core>) {
    delete_folder(&core.config.data_dir.join(send::OUTGOING_DIR)).await;
    if let Err(err) = receive::tidy(core).await {
        tracing::error!("cannot clear what is left of earlier moves: {err:#}");
    }
}

/// The moves this core has under way.
#[derive(Default)]
pub(crate) struct Moving {
    /// Something in a session came to rest, or a move was called off.
    quiet: Notify,
    tasks: Mutex<JoinSet<()>>,
    stopped: AtomicBool,
    /// Those whose parts are on their way.
    under_way: Mutex<HashMap<MoveId, UnderWay>>,
    arriving: Mutex<HashMap<MoveId, Arc<Arriving>>>,
}

struct UnderWay {
    shown: Move,
    parts: HashMap<String, u64>,
    told: Instant,
}

impl UnderWay {
    /// Those that are over, of how many.
    fn bytes(&self) -> (u64, u64) {
        let total = match self.shown.phase {
            MovePhase::Sending { total, .. } => total,
            _ => 0,
        };
        (self.parts.values().sum::<u64>().min(total), total)
    }
}

/// What a device that takes a session in does for one move, one thing at a time.
#[derive(Default)]
struct Arriving {
    cancelled: AtomicBool,
    held: tokio::sync::Mutex<()>,
}

impl Arriving {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

impl Moving {
    fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) {
        let mut tasks = lock(&self.tasks);
        // Under the lock, so none starts behind the back of a stop.
        if self.stopped.load(Ordering::SeqCst) {
            return;
        }
        while let Some(ended) = tasks.try_join_next() {
            if let Err(err) = ended {
                tracing::error!("a move broke off: {err}");
            }
        }
        tasks.spawn(work);
    }

    /// Leaves every move as it is saved, for the next core.
    pub(crate) async fn stop(&self) {
        let mut tasks = {
            let mut tasks = lock(&self.tasks);
            self.stopped.store(true, Ordering::SeqCst);
            std::mem::take(&mut *tasks)
        };
        tasks.shutdown().await;
    }

    /// Kept after the move, so what comes too late for a cancelled one still finds it so.
    fn arriving(&self, id: &MoveId) -> Arc<Arriving> {
        lock(&self.arriving).entry(id.clone()).or_default().clone()
    }

    /// Counts the bytes of the move from now on.
    fn track(&self, shown: Move) {
        let under_way = UnderWay {
            shown,
            parts: HashMap::new(),
            told: Instant::now(),
        };
        lock(&self.under_way).insert(under_way.shown.id.clone(), under_way);
    }

    fn untrack(&self, id: &MoveId) {
        lock(&self.under_way).remove(id);
    }

    /// Notes how much of a part is over, and tells the windows now and then.
    pub(crate) fn progress(&self, core: &Core, id: &MoveId, part: &str, bytes: u64) {
        let mut all = lock(&self.under_way);
        let Some(under_way) = all.get_mut(id) else {
            return;
        };
        under_way.parts.insert(part.to_owned(), bytes);
        if under_way.told.elapsed() < TELL_EVERY {
            return;
        }
        under_way.told = Instant::now();
        let (sent, total) = under_way.bytes();
        let mut out = Outbox::default();
        out.broadcast::<OnMoveChanged>(&Move {
            phase: MovePhase::Sending { sent, total },
            ..under_way.shown.clone()
        });
        // With `all` held, so it cannot follow what a later phase says.
        core.events.publish(out);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Why a move ended before the session was handed over: one plain sentence for the owner.
struct Stopped(String);

fn stopped<T>(why: impl Into<String>) -> Result<T, Stopped> {
    Err(Stopped(why.into()))
}

/// For an error whose own words are for the log.
fn broke(why: impl Into<String>) -> impl FnOnce(anyhow::Error) -> Stopped {
    let why = why.into();
    move |err| {
        tracing::error!("a move failed: {err:#}");
        Stopped(why)
    }
}

/// Deletes a folder that a program such as a virus scanner may still look into.
async fn delete_folder(folder: &Path) {
    let folder = folder.to_owned();
    let deleted = tokio::task::spawn_blocking(move || {
        for _ in 0..10 {
            match std::fs::remove_dir_all(&folder) {
                Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                    tracing::warn!("cannot delete {} yet: {err}", folder.display());
                    std::thread::sleep(Duration::from_millis(200));
                }
                _ => return,
            }
        }
        tracing::error!("{} could not be deleted", folder.display());
    });
    if let Err(err) = deleted.await {
        tracing::error!("deleting a staging folder failed: {err}");
    }
}

/// Kinds of file that hold a signing key or a certificate, which never leave the device.
const KEY_KINDS: [&str; 7] = ["p8", "p12", "pfx", "jks", "keystore", "pem", "key"];

/// Goes by what follows the last dot, so that a file named just `.pem` counts too, which
/// `Path::extension` does not see.
pub(crate) fn is_signing_key(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.rsplit_once('.'))
        .is_some_and(|(_, kind)| KEY_KINDS.contains(&kind.to_ascii_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_known_by_what_follows_the_last_dot() {
        for key in [
            "a.pem", "a.b.KEY", "x/.key", ".pem", ".p8", "a/.PFX", "..jks",
        ] {
            assert!(is_signing_key(Path::new(key)), "{key}");
        }
        for other in [
            "key",
            "pem",
            "a.key/readme",
            "a.keys",
            ".env",
            ".key.txt",
            "key.",
        ] {
            assert!(!is_signing_key(Path::new(other)), "{other}");
        }
    }
}
