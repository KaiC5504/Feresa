//! The commands between this device and the others, as the windows show them. Nothing of it is
//! saved, and nothing is asked of another device for it: what a run says on its stream is all.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use feresa_protocol::{
    BusyDevice, Device, DeviceId, DeviceTask, DeviceTaskId, DeviceTaskState, DeviceTasks, Load,
    OnDeviceTasks, ProgressUnit, RpcError, SessionId, TaskProgress,
};
use tokio::sync::Notify;
use tokio::time::{Instant, sleep, sleep_until};

use super::printed::Printed;
use crate::Core;
use crate::events::{Conn, ConnId};
use crate::router::conflict;
use crate::store::now_ms;

/// A command can print thousands of lines a second.
const EVERY: Duration = Duration::from_millis(500);

#[derive(Default)]
pub(crate) struct Tasks {
    state: Mutex<State>,
    changed: Notify,
}

#[derive(Default)]
struct State {
    watchers: HashMap<ConnId, Conn>,
    tasks: Vec<Entry>,
    loads: HashMap<DeviceId, Load>,
    /// One name for each command that runs here.
    helping: Vec<String>,
    /// `None` when a window may have been told something else.
    sent: Option<DeviceTasks>,
}

struct Entry {
    device: Device,
    task: DeviceTask,
    printed: Printed,
    ended: Option<Instant>,
    /// The windows were told that it ended.
    end_told: bool,
    stop: Arc<Notify>,
}

impl State {
    fn entry(&mut self, id: &DeviceTaskId) -> Option<&mut Entry> {
        self.tasks.iter_mut().find(|it| it.task.id == *id)
    }

    fn at_work(&self, device: &DeviceId) -> bool {
        let of_device = |it: &&Entry| it.device.id == *device;
        let mut of_device = self.tasks.iter().filter(of_device);
        of_device.any(|it| it.ended.is_none())
    }

    fn shown(&self) -> DeviceTasks {
        let mut devices: Vec<BusyDevice> = Vec::new();
        for entry in &self.tasks {
            let mut task = entry.task.clone();
            task.lines = entry.printed.lines();
            if task.state == DeviceTaskState::Running {
                task.progress = entry.printed.progress();
            }
            match devices.iter_mut().find(|it| it.id == entry.device.id) {
                Some(device) => device.tasks.push(task),
                None => devices.push(BusyDevice {
                    id: entry.device.id.clone(),
                    name: entry.device.name.clone(),
                    kind: entry.device.kind,
                    load: self.loads.get(&entry.device.id).cloned(),
                    tasks: vec![task],
                }),
            }
        }
        let mut helping = self.helping.clone();
        helping.sort();
        helping.dedup();
        DeviceTasks { devices, helping }
    }
}

impl Tasks {
    /// How many commands run between this device and the others.
    pub fn under_way(&self) -> u32 {
        let state = self.state();
        let elsewhere = state.tasks.iter().filter(|it| it.ended.is_none());
        (elsewhere.count() + state.helping.len()) as u32
    }

    pub fn watch(&self, conn: Conn, on: bool) -> DeviceTasks {
        let mut state = self.state();
        if on {
            state.watchers.insert(conn.id(), conn);
            state.sent = None;
            self.changed.notify_one();
        } else {
            state.watchers.remove(&conn.id());
        }
        state.shown()
    }

    pub fn left(&self, conn: ConnId) {
        self.state().watchers.remove(&conn);
    }

    pub fn begin(
        self: &Arc<Self>,
        device: &Device,
        session_id: Option<SessionId>,
        command: &str,
    ) -> Shown {
        let id = DeviceTaskId(uuid::Uuid::now_v7().to_string());
        let stop = Arc::new(Notify::new());
        self.state().tasks.push(Entry {
            device: device.clone(),
            task: DeviceTask {
                id: id.clone(),
                session_id,
                command: command.to_owned(),
                state: DeviceTaskState::Sending,
                silent: false,
                started_ms: now_ms(),
                ended_ms: None,
                progress: None,
                lines: Vec::new(),
            },
            printed: Printed::default(),
            ended: None,
            end_told: false,
            stop: stop.clone(),
        });
        self.changed.notify_one();
        Shown {
            tasks: self.clone(),
            id,
            stop,
        }
    }

    pub fn stop(&self, id: &DeviceTaskId) -> Result<(), RpcError> {
        let mut state = self.state();
        let entry = state.entry(id).filter(|it| it.ended.is_none());
        let entry = entry.ok_or_else(|| conflict("That command has ended already."))?;
        entry.stop.notify_one();
        Ok(())
    }

    /// Shows that a command of the device called `name` runs here, until the guard is dropped.
    pub fn help(self: &Arc<Self>, name: String) -> Helping {
        self.state().helping.push(name.clone());
        self.changed.notify_one();
        Helping {
            tasks: self.clone(),
            name,
        }
    }

    /// Drops what ended `kept_for` ago and tells the windows what changed. Returns when the next
    /// one is due to go.
    fn publish(&self, kept_for: Duration) -> Option<Instant> {
        let mut state = self.state();
        let gone = |it: &Entry| it.end_told && it.ended.is_some_and(|at| at.elapsed() >= kept_for);
        state.tasks.retain(|it| !gone(it));
        let now = state.shown();
        if state.sent.as_ref() != Some(&now) {
            for conn in state.watchers.values() {
                conn.send::<OnDeviceTasks>(&now);
            }
            state.sent = Some(now);
        }
        for entry in &mut state.tasks {
            entry.end_told = entry.ended.is_some();
        }
        let ended = state.tasks.iter().filter_map(|it| it.ended).min();
        ended.map(|at| at + kept_for)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Keeps the windows up to date; never returns.
pub(crate) async fn show(core: Arc<Core>) {
    let of_tasks = Arc::downgrade(&core.runs.tasks);
    core.events.on_disconnect(move |conn| {
        if let Some(tasks) = of_tasks.upgrade() {
            tasks.left(conn);
        }
    });
    let tasks = core.runs.tasks.clone();
    let kept_for = core.config.run_limits.shown_for;
    drop(core);
    loop {
        let next = tasks.publish(kept_for);
        sleep(EVERY).await;
        tokio::select! {
            () = tasks.changed.notified() => {}
            () = sleep_until(next.unwrap_or_else(Instant::now)), if next.is_some() => {}
        }
    }
}

/// One command, until it has ended. Dropped before that, it counts as stopped.
pub(crate) struct Shown {
    tasks: Arc<Tasks>,
    id: DeviceTaskId,
    stop: Arc<Notify>,
}

impl Shown {
    /// Completes once the owner stops it.
    pub async fn stopped(&self) {
        self.stop.notified().await;
    }

    pub fn state(&self, now: DeviceTaskState) {
        self.change(|entry| {
            entry.task.state = now;
            entry.task.progress = None;
        });
    }

    pub fn sent(&self, done: u64, total: u64) {
        let unit = ProgressUnit::Bytes;
        self.change(|entry| entry.task.progress = Some(TaskProgress { done, total, unit }));
    }

    pub fn printed(&self, err: bool, data: &[u8]) {
        self.change(|entry| entry.printed.add(err, data));
    }

    pub fn silent(&self, silent: bool) {
        self.change(|entry| entry.task.silent = silent);
        if silent {
            self.no_load();
        }
    }

    /// Shows no load until the device says it again, on this command's stream or another's.
    pub fn no_load(&self) {
        let mut state = self.tasks.state();
        if let Some(device) = state.entry(&self.id).map(|it| it.device.id.clone()) {
            state.loads.remove(&device);
        }
        self.tasks.changed.notify_one();
    }

    pub fn load(&self, load: Load) {
        let mut state = self.tasks.state();
        let Some(device) = state.entry(&self.id).map(|it| it.device.id.clone()) else {
            return;
        };
        state.loads.insert(device, load);
        self.tasks.changed.notify_one();
    }

    /// Only the first end counts.
    pub fn end(&self, how: DeviceTaskState) {
        let mut state = self.tasks.state();
        let Some(entry) = state.entry(&self.id).filter(|it| it.ended.is_none()) else {
            return;
        };
        entry.ended = Some(Instant::now());
        // Kept, as it says how far the command came.
        if entry.task.state == DeviceTaskState::Running {
            entry.task.progress = entry.printed.progress();
        }
        entry.task.state = how;
        entry.task.silent = false;
        entry.task.ended_ms = Some(now_ms());
        let device = entry.device.id.clone();
        if !state.at_work(&device) {
            state.loads.remove(&device);
        }
        self.tasks.changed.notify_one();
    }

    fn change(&self, change: impl FnOnce(&mut Entry)) {
        if let Some(entry) = self.tasks.state().entry(&self.id) {
            change(entry);
        }
        self.tasks.changed.notify_one();
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        self.end(DeviceTaskState::Stopped);
    }
}

pub(crate) struct Helping {
    tasks: Arc<Tasks>,
    name: String,
}

impl Drop for Helping {
    fn drop(&mut self) {
        let mut state = self.tasks.state();
        if let Some(at) = state.helping.iter().position(|it| *it == self.name) {
            state.helping.swap_remove(at);
        }
        self.tasks.changed.notify_one();
    }
}
