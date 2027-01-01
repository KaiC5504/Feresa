//! Moving a session to another of the owner's devices.

mod arrival;
mod carried;
mod check;
pub mod conversations;
pub(crate) mod exchange;
pub mod ignored;
pub(crate) mod latest;
mod plan;
mod receive;
pub mod records;
mod recover;
mod send;
mod undo;
pub mod videos;
pub mod wire;
pub mod work;

use std::collections::HashMap;
use std::ffi::OsStr;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feresa_protocol::{DeviceId, Move, MoveId, MovePhase, OnMoveChanged};
use tokio::sync::Notify;
use tokio::task::JoinSet;
use tokio::time::Instant;

pub use self::carried::{FilesUndo, FilesUndone, Hashes, Packed};
pub(crate) use self::carried::{is_waiting, link_on_the_way};
pub(crate) use self::check::{
    check, check_project, find_project, history_bytes, marks, project_like, room_for,
    suggested_folder, usable_new_folder,
};
pub(crate) use self::receive::{arriving_in, expects, new_project};
pub(crate) use self::recover::{meet, recover, take};
pub(crate) use self::send::{
    call_off, cancel, forget_work, is_as_sent, origin_of, start, turn_ended,
};
use self::wire::{Answer, Ask};
use crate::events::Outbox;
use crate::store::moves as store;
use crate::{Core, lock};

/// At most one `move.changed` per move this often while its parts are on their way.
const TELL_EVERY: Duration = Duration::from_millis(250);
/// For the owner of the device that asked, where the reason is only for the log here.
pub(crate) const WENT_WRONG: &str = "Something went wrong inside Feresa on the other device.";

/// Answers what the paired device `from` asks about a move.
pub(crate) async fn answer(core: Arc<Core>, from: DeviceId, ask: Ask) -> Answer {
    match ask {
        Ask::Check(check) => check::answer(&core, check).await,
        Ask::Prepare(prepare) => receive::prepare(&core, from, *prepare).await,
        Ask::Install { move_id } => receive::install(&core, &from, &move_id).await,
        Ask::Go { move_id } => receive::go(&core, &from, &move_id).await,
        Ask::Cancel { move_id } => undo::cancel(&core, &from, &move_id).await,
        Ask::WhatOf { move_id } => what_of(&core, &from, move_id).await,
        Ask::Epochs(theirs) => recover::compare(&core, &from, theirs).await,
        Ask::Hello(_)
        | Ask::Room
        | Ask::Compare(_)
        | Ask::DefaultBranch { .. }
        | Ask::Folders { .. }
        | Ask::CheckUp
        | Ask::Phones(_) => Answer::Refused("The other device cannot answer that.".into()),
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
    repos: Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>,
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
    /// Something repeats its undo until that worked.
    undoing: AtomicBool,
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

    /// Held while a move changes the branches of the project: a landing fails when one it looked
    /// at is moved by another session that arrives at the same time.
    pub(crate) fn repo(&self, path: &Path) -> Arc<tokio::sync::Mutex<()>> {
        lock(&self.repos)
            .entry(path.to_owned())
            .or_default()
            .clone()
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
pub(crate) async fn delete_folder(folder: &Path) {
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
const KEY_KINDS: [&str; 8] = ["p8", "p12", "pfx", "jks", "keystore", "pem", "key", "ppk"];

/// What ssh names the private keys it makes, which have no kind of their own.
const SSH_KEYS: [&str; 6] = [
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ecdsa_sk",
    "id_ed25519",
    "id_ed25519_sk",
];

/// Goes by what follows the last dot, so that a file named just `.pem` counts too, which
/// `Path::extension` does not see.
fn is_signing_key(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let name = name.to_ascii_lowercase();
    SSH_KEYS.contains(&name.as_str())
        || name
            .rsplit_once('.')
            .is_some_and(|(_, kind)| KEY_KINDS.contains(&kind))
}

/// Files that hold a sign-in, which never leave the device either: the name, and the folder it
/// must lie in where the name alone is an ordinary one.
const SIGN_IN_FILES: [(Option<&str>, &str); 7] = [
    (None, ".credentials.json"),
    (Some(".codex"), "auth.json"),
    (Some("gh"), "hosts.yml"),
    (Some(".aws"), "credentials"),
    (None, ".git-credentials"),
    (None, ".netrc"),
    (None, "_netrc"),
];

/// Wants the whole path: the project's own folder can be the one a program signs in from.
pub(crate) fn is_sign_in_file(path: &Path) -> bool {
    let is = |found: Option<&OsStr>, name: &str| {
        found.is_some_and(|found| found.eq_ignore_ascii_case(name))
    };
    SIGN_IN_FILES.iter().any(|(folder, name)| {
        is(path.file_name(), name)
            && folder.is_none_or(|folder| is(path.parent().and_then(Path::file_name), folder))
    })
}

/// What a file is that is never sent, going by its whole path; `None` for any other. Only from
/// one of the owner's computers to another can such a file go, and only one the owner has ticked
/// (`crate::devices::files`).
pub(crate) fn never_sent(path: &Path) -> Option<&'static str> {
    if is_signing_key(path) {
        Some("a key or certificate")
    } else if is_sign_in_file(path) {
        Some("a sign-in file")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_known_by_what_follows_the_last_dot() {
        for key in [
            "a.pem",
            "a.b.KEY",
            "x/.key",
            ".pem",
            ".p8",
            "a/.PFX",
            "..jks",
            "a.ppk",
            ".ssh/id_rsa",
            "ID_ED25519",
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
            ".ssh/id_rsa.pub",
            "id_rsa/readme",
        ] {
            assert!(!is_signing_key(Path::new(other)), "{other}");
        }
    }

    #[test]
    fn a_sign_in_file_is_known_by_its_name_and_folder() {
        for file in [
            "/home/.claude/.credentials.json",
            ".Credentials.JSON",
            "/home/.codex/auth.json",
            "/home/.CODEX/Auth.json",
            "/home/.config/gh/hosts.yml",
            "GH/HOSTS.YML",
            "/home/.aws/credentials",
            ".git-credentials",
            "/home/.netrc",
            "_NETRC",
        ] {
            assert!(is_sign_in_file(Path::new(file)), "{file}");
        }
        for other in [
            "auth.json",
            "/app/src/auth.json",
            "/home/.codex/sessions/auth.json",
            "/home/.codex/config.toml",
            "hosts.yml",
            "/ansible/hosts.yml",
            "/home/gh/config.yml",
            "credentials.json",
            "/app/credentials",
            "/home/.aws/config",
            ".netrc/readme",
            ".env",
        ] {
            assert!(!is_sign_in_file(Path::new(other)), "{other}");
        }
    }
}
