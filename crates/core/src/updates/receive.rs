//! The laptop's side: taking in a newer build and staging it for the window, whole or not at all.

use std::collections::HashSet;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use feresa_link::Stream;
use feresa_protocol::{DeviceId, PROTOCOL_VERSION};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::timeout;

use super::at_work;
use super::build::{
    MANIFEST, Manifest, PROGRAMS, WHOLE, WINDOW, installed, installed_ms, staged, update_dir,
    windows,
};
use super::wire::{Entry, Offer, Said, system};
use crate::Core;
use crate::devices::SILENCE;
use crate::moves::exchange::patiently_blocking;
use crate::moves::wire::{self, hash_of, is_plain_name};
use crate::store::migrations::MIGRATIONS;

const INCOMING: &str = "update.incoming";
const MAX_FILES: usize = 5_000;
const MAX_BYTES: u64 = 4 << 30;
/// What the drive keeps free beside the version itself, for the backup before it goes in and the
/// copies that takes.
const SPARE: u64 = 1 << 30;

/// Answers the offer of a paired device on its stream, and takes in what is offered if it is newer.
pub(crate) async fn take(core: &Arc<Core>, from: DeviceId, offer: Offer, mut stream: Stream) {
    let name = core.devices.name_of(&from);
    let taken = taking(core, &name, offer, &mut stream).await;
    let end = taken.unwrap_or_else(|why| {
        tracing::warn!("a version from {name} was not taken in: {why}");
        Said::Refused(why)
    });
    let _ = timeout(SILENCE, wire::write(&mut stream, &end)).await;
}

/// The error is a sentence for the owner of the device that sends it.
async fn taking(
    core: &Arc<Core>,
    from: &str,
    offer: Offer,
    stream: &mut Stream,
) -> Result<Said, String> {
    let install_dir = core.config.install_dir.clone();
    let install_dir = install_dir.ok_or("It takes no versions from other devices.")?;
    let data_dir = core.config.data_dir.clone();
    let coming = Coming::of(offer, from)?;

    let ends = {
        let (data_dir, install_dir) = (data_dir.clone(), install_dir.clone());
        move || (installed_ms(&install_dir), staged(&data_dir))
    };
    let (own, staged) = tokio::task::spawn_blocking(ends).await.map_err(broke)?;
    if let Some(built_ms) = own.filter(|it| *it >= coming.manifest.built_ms) {
        return Ok(Said::Has { built_ms });
    }
    if let Some(staged) = staged.filter(|it| it.built_ms() >= coming.manifest.built_ms) {
        return waits(core, staged.built_ms()).await;
    }
    // Its window would refuse it, and it would wait for ever.
    if coming.manifest.protocol_version < PROTOCOL_VERSION
        || (coming.manifest.schema_version as usize) < MIGRATIONS.len()
    {
        return Err("It was built from older code than the one that runs there.".into());
    }
    let Ok(_only) = core.updates.receiving.try_lock() else {
        return Err("Another version is arriving there.".into());
    };

    let coming = Arc::new(coming);
    let incoming = Incoming(data_dir.join(INCOMING));
    let preparing = {
        let (coming, to) = (coming.clone(), incoming.0.clone());
        let (data_dir, install_dir) = (data_dir.clone(), install_dir.clone());
        tokio::task::spawn_blocking(move || coming.prepare(&to, &data_dir, &install_dir))
    };
    let missing = wire::while_working(stream, preparing).await;
    let missing = missing.map_err(broke)?.map_err(not_saved)?;

    let bytes: u64 = missing.iter().map(|it| it.bytes).sum();
    let free = (core.config.free_space)(&data_dir).map_err(not_saved)?;
    if free < bytes + SPARE {
        return Err("There is not enough room on the other device.".into());
    }
    let files = missing.iter().map(|it| it.path.clone()).collect();
    let asking = timeout(SILENCE, wire::write(stream, &Said::Want { files })).await;
    asking.map_err(io::Error::from).flatten().map_err(|err| {
        tracing::warn!("the device that offered a version is gone: {err}");
        "What was sent did not arrive.".to_owned()
    })?;
    for file in &missing {
        let to = incoming.0.join(&file.path);
        wire::receive_file(stream, file.bytes, &file.sha256, &to, |_| ()).await?;
    }

    let built_ms = coming.manifest.built_ms;
    let staging = tokio::task::spawn_blocking(move || {
        let staged = coming.stage(&incoming.0, &data_dir, &install_dir);
        drop(incoming);
        staged
    });
    let staged = wire::while_working(stream, staging).await.map_err(broke)?;
    staged.map_err(not_saved)?;
    tracing::info!(built_ms, "staged a version from {from}");
    waits(core, built_ms).await
}

async fn waits(core: &Core, built_ms: i64) -> Result<Said, String> {
    let work = at_work(core).await.map_err(broke)?;
    Ok(Said::Waits { built_ms, work })
}

fn broke(err: impl std::fmt::Display) -> String {
    tracing::error!("taking in a version failed: {err}");
    "Something went wrong inside Feresa on the other device.".into()
}

fn not_saved(err: impl std::fmt::Display) -> String {
    tracing::error!("cannot save a version: {err}");
    "What was sent could not be saved on the other device.".into()
}

/// What an earlier core was taking in when it ended.
pub(super) fn remove_unfinished(data_dir: &Path) {
    drop(Incoming(data_dir.join(INCOMING)));
}

/// The folder a version is put together in, which goes whatever becomes of it.
struct Incoming(PathBuf);

impl Drop for Incoming {
    fn drop(&mut self) {
        if let Err(err) = fs::remove_dir_all(&self.0)
            && err.kind() != ErrorKind::NotFound
        {
            tracing::warn!("cannot delete {}: {err}", self.0.display());
        }
    }
}

/// An offer whose paths stay in their folder and whose files fit its manifest.
struct Coming {
    manifest: Manifest,
    raw: Value,
    files: Vec<Entry>,
}

impl Coming {
    fn of(offer: Offer, from: &str) -> Result<Coming, String> {
        if offer.system != system(cfg!(debug_assertions)) {
            return Err("It is for another kind of device.".into());
        }
        let odd = || "It is not put together as this device expects.".to_owned();
        let mut raw = offer.manifest;
        let manifest = Manifest::deserialize(&raw).map_err(|_| odd())?;
        raw["sent_from"] = json!(from);

        let mut seen = HashSet::new();
        let fits = |file: &Entry| {
            let within = file.path.strip_prefix(WINDOW);
            let program = || {
                let name = file.path.strip_prefix(PROGRAMS)?;
                let programs = manifest.programs();
                programs.into_iter().find(|(known, _)| *known == name)
            };
            let known = match within {
                Some(path) => path != WHOLE && path.split('/').all(is_plain_name),
                None => program()
                    .is_some_and(|(_, it)| it.size == file.bytes && it.sha256 == file.sha256),
            };
            known && seen.insert(file.path.to_ascii_lowercase())
        };
        let all_fit = offer.files.len() <= MAX_FILES && offer.files.iter().all(fits);
        let bytes = offer.files.iter().map(|it| it.bytes);
        let bytes = bytes.fold(0u64, u64::saturating_add);
        let programs = manifest.programs().map(|(name, _)| name);
        let whole = programs
            .iter()
            .all(|it| seen.contains(&format!("{PROGRAMS}{it}")))
            && seen.contains(&format!("{WINDOW}{}", programs[0]));
        if !all_fit || !whole || bytes > MAX_BYTES || !is_plain_name(&manifest.window) {
            return Err(odd());
        }
        Ok(Coming {
            manifest,
            raw,
            files: offer.files,
        })
    }

    fn window_is_here(&self, data_dir: &Path) -> bool {
        let window = windows(data_dir).join(&self.manifest.window);
        window.join(WHOLE).is_file()
    }

    /// Puts what this device already has into `to`, and answers what it lacks.
    fn prepare(&self, to: &Path, data_dir: &Path, install_dir: &Path) -> io::Result<Vec<Entry>> {
        if to.exists() {
            fs::remove_dir_all(to)?;
        }
        let whole = self.window_is_here(data_dir);
        let others: Vec<PathBuf> = match fs::read_dir(windows(data_dir)) {
            Ok(all) => all.flatten().map(|it| it.path()).collect(),
            Err(_) => Vec::new(),
        };
        let mut missing = Vec::new();
        for file in &self.files {
            let at = to.join(&file.path);
            fs::create_dir_all(at.parent().unwrap_or(to))?;
            if let Some(name) = file.path.strip_prefix(PROGRAMS) {
                let own = install_dir.join(name);
                if is_file(&own, file) {
                    fs::copy(own, at)?;
                    continue;
                }
            } else if let Some(path) = file.path.strip_prefix(WINDOW) {
                if whole {
                    continue;
                }
                // Electron's own files are 300 MB and seldom change; a link takes no room.
                let same = others.iter().filter(|it| it.join(WHOLE).is_file());
                let same = same.map(|it| it.join(path)).find(|it| is_file(it, file));
                if same.is_some_and(|same| fs::hard_link(same, &at).is_ok()) {
                    continue;
                }
            }
            missing.push(file.clone());
        }
        Ok(missing)
    }

    /// Moves what is put together in `from` to where the window looks for it. The manifest goes
    /// last, and without it nothing is offered.
    fn stage(&self, from: &Path, data_dir: &Path, install_dir: &Path) -> anyhow::Result<()> {
        let update = update_dir(data_dir);
        let before = staged(data_dir);
        if !self.window_is_here(data_dir) {
            let window = windows(data_dir).join(&self.manifest.window);
            if window.exists() {
                fs::remove_dir_all(&window)?;
            }
            fs::create_dir_all(windows(data_dir))?;
            fs::write(from.join(WINDOW).join(WHOLE), "")?;
            rename(&from.join(WINDOW), &window)?;
        }
        fs::create_dir_all(&update)?;
        let manifest = update.join(MANIFEST);
        if manifest.exists() {
            patiently_blocking(|| Ok(()), || fs::remove_file(&manifest))?;
        }
        for (name, _) in self.manifest.programs() {
            rename(&from.join(PROGRAMS).join(name), &update.join(name))?;
        }
        let unfinished = update.join(format!("{MANIFEST}.tmp"));
        fs::write(&unfinished, serde_json::to_vec_pretty(&self.raw)?)?;
        rename(&unfinished, &manifest)?;
        if let Some(before) = before {
            self.remove_window_of(&before.manifest, data_dir, install_dir);
        }
        Ok(())
    }

    /// Deletes the window of a version that never went in. Only where the installed one is known
    /// to have another window, as that one is what Feresa starts next.
    fn remove_window_of(&self, before: &Manifest, data_dir: &Path, install_dir: &Path) {
        let Some(installed) = installed(install_dir) else {
            return;
        };
        let needed = [&installed.manifest.window, &self.manifest.window];
        if needed.contains(&&before.window) || !is_plain_name(&before.window) {
            return;
        }
        let window = windows(data_dir).join(&before.window);
        // The window's program clears away folders of that name too, should one stay.
        let going = windows(data_dir).join(format!("{}.old", before.window));
        if fs::rename(&window, &going).is_ok() {
            let _ = fs::remove_dir_all(going);
        }
    }
}

fn is_file(path: &Path, file: &Entry) -> bool {
    fs::metadata(path).is_ok_and(|it| it.len() == file.bytes)
        && hash_of(path).is_ok_and(|(_, sha256)| sha256 == file.sha256)
}

/// A virus scanner may hold a fresh file for a moment.
fn rename(from: &Path, to: &Path) -> anyhow::Result<()> {
    patiently_blocking(|| Ok(()), || fs::rename(from, to))
}
