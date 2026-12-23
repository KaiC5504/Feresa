//! Which version of Feresa each device runs, and how a newer one is on its way there.

use std::collections::HashMap;
use std::sync::Arc;

use feresa_protocol::{DeviceId, DeviceKind, DeviceUpdate, DeviceUpdateState};
use rusqlite::Connection;
use tokio::time::Instant;

use super::{Devices, State, note, say_hello};
use crate::Core;
use crate::store::devices::PairedDevice;
use crate::store::prefs;

/// By when each was built.
#[derive(Default)]
pub(super) struct Versions {
    pub(super) own: Option<i64>,
    /// The newest this device has to send, installed or staged; `None` when it sends none.
    newest: Option<i64>,
    theirs: HashMap<DeviceId, i64>,
    updates: HashMap<DeviceId, DeviceUpdate>,
    /// The version that did not get there, and when.
    failed: HashMap<DeviceId, (i64, Instant)>,
}

fn key(id: &DeviceId) -> String {
    format!("device.built.{}", id.0)
}

pub(super) fn forget(db: &Connection, id: &DeviceId) -> anyhow::Result<()> {
    prefs::remove(db, &key(id))
}

impl Versions {
    pub(super) fn load(db: &Connection, paired: &[PairedDevice]) -> anyhow::Result<Versions> {
        let mut theirs = HashMap::new();
        for device in paired {
            if let Some(built) = prefs::get(db, &key(&device.id))? {
                theirs.insert(device.id.clone(), built);
            }
        }
        Ok(Versions {
            theirs,
            ..Versions::default()
        })
    }

    pub(super) fn says(
        &mut self,
        db: &Connection,
        id: &DeviceId,
        built_ms: i64,
    ) -> anyhow::Result<()> {
        if self.theirs.insert(id.clone(), built_ms) != Some(built_ms) {
            prefs::set(db, &key(id), &built_ms)?;
        }
        let gets = self.updates.get(id).map(|it| it.built_ms);
        if gets.is_some_and(|gets| gets <= built_ms) {
            self.updates.remove(id);
        }
        Ok(())
    }

    /// The device came or went, so what was under way is not any more, and is tried anew.
    pub(super) fn start_over(&mut self, id: &DeviceId) {
        self.updates.remove(id);
        self.failed.remove(id);
    }

    pub(super) fn unpaired(&mut self, id: &DeviceId) {
        self.start_over(id);
        self.theirs.remove(id);
    }

    pub(super) fn of(&self, id: &DeviceId) -> Option<i64> {
        self.theirs.get(id).copied()
    }

    pub(super) fn update_of(&self, device: &PairedDevice, online: bool) -> Option<DeviceUpdate> {
        let newest = self.newest.filter(|_| self.is_behind(device))?;
        if online {
            return self.updates.get(&device.id).cloned();
        }
        Some(DeviceUpdate {
            built_ms: newest,
            state: DeviceUpdateState::Off,
        })
    }

    /// Only a device that has said its version knows how to take one in.
    fn is_behind(&self, device: &PairedDevice) -> bool {
        let theirs = self.theirs.get(&device.id);
        device.kind == DeviceKind::Laptop
            && theirs
                .zip(self.newest)
                .is_some_and(|(theirs, newest)| *theirs < newest)
    }
}

/// Notes what is installed here, and tells the other devices when it changed.
pub(crate) async fn here(core: &Arc<Core>, own: Option<i64>, newest: Option<i64>) {
    let to = {
        let state = core.devices.state();
        if state.versions.own == own && state.versions.newest == newest {
            return;
        }
        let changed = state.versions.own != own;
        state.online.iter().filter(|_| changed).cloned().collect()
    };
    note(core, move |_, state| {
        state.versions.own = own;
        state.versions.newest = newest;
        Ok(())
    })
    .await;
    let to: Vec<DeviceId> = to;
    for id in to {
        core.devices.state().serve(say_hello(core.clone(), id));
    }
}

/// The devices to offer the version to now.
pub(crate) fn behind(core: &Core, built_ms: i64) -> Vec<DeviceId> {
    let state = core.devices.state();
    let versions = &state.versions;
    let left_alone = |id: &DeviceId| {
        let again_after = core.config.update_times.again_after;
        let failed = versions.failed.get(id);
        failed.is_some_and(|(of, when)| *of == built_ms && when.elapsed() < again_after)
    };
    let paired = state.paired.iter();
    paired
        .filter(|it| state.online.contains(&it.id) && versions.is_behind(it))
        .filter(|it| !left_alone(&it.id))
        .map(|it| it.id.clone())
        .collect()
}

pub(crate) async fn on_its_way(
    core: &Arc<Core>,
    to: &DeviceId,
    built_ms: i64,
    state: DeviceUpdateState,
) {
    let to = to.clone();
    note(core, move |_, all| {
        // Its last word can come after the device went.
        if all.online.contains(&to) {
            let versions = &mut all.versions;
            match state {
                DeviceUpdateState::Failed { .. } => {
                    versions
                        .failed
                        .insert(to.clone(), (built_ms, Instant::now()));
                }
                _ => {
                    versions.failed.remove(&to);
                }
            }
            versions
                .updates
                .insert(to, DeviceUpdate { built_ms, state });
        }
        Ok(())
    })
    .await;
}

pub(crate) async fn has(core: &Arc<Core>, id: &DeviceId, built_ms: i64) {
    let id = id.clone();
    note(core, move |db, state| {
        let State { versions, .. } = state;
        versions.says(db, &id, built_ms)
    })
    .await;
}

impl Devices {
    pub(super) fn own_version(&self) -> Option<i64> {
        self.state().versions.own
    }
}
