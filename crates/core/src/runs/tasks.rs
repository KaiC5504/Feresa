//! The commands between this device and the others, as the windows show them. Nothing of it is
//! saved, and nothing is asked of another device for it: what a run says on its stream is all.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use feresa_protocol::{
    BusyDevice, Device, DeviceId, DeviceTask, DeviceTaskId, DeviceTaskState, DeviceTasks, Load,
    OnDeviceTasks, Program, ProgramEnd, ProgramId, ProgramKind, ProgramLeft, ProgramStopped,
    Programs, ProgressUnit, RpcError, SessionId, TaskProgress,
};
use futures_util::future::join_all;
use tokio::runtime::Handle;
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::time::{Instant, sleep, sleep_until, timeout};

use super::printed::Printed;
use super::{Said, What};
use crate::Core;
use crate::events::{Conn, ConnId};
use crate::router::{conflict, unavailable};
use crate::store::now_ms;

/// The other device waits up to ten seconds for a program to end.
const STOPPING: Duration = Duration::from_secs(15);
const LISTING: Duration = Duration::from_secs(5);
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
    project: String,
    task: DeviceTask,
    printed: Printed,
    ended: Option<Instant>,
    /// The windows were told that it ended.
    end_told: bool,
    code: Option<i32>,
    hold: Arc<Hold>,
}

/// Who ends a command before its own end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum By {
    Owner,
    Claude,
    /// Nobody waits for it any more.
    Left,
}

/// What reaches a command from outside while it is under way.
#[derive(Default)]
struct Hold {
    by: Mutex<Option<By>>,
    /// Hang up, without a word from the other device.
    hang_up: Notify,
    /// There once the command runs and answers.
    asks: Mutex<Option<mpsc::Sender<Asked>>>,
}

impl Hold {
    /// Only the first who ends it counts.
    fn first(&self, by: By) {
        let mut first = self.by.lock().unwrap_or_else(PoisonError::into_inner);
        first.get_or_insert(by);
    }

    fn asks(&self) -> Option<mpsc::Sender<Asked>> {
        let asks = self.asks.lock().unwrap_or_else(PoisonError::into_inner);
        asks.clone()
    }
}

/// Something for the other device to answer.
pub(super) struct Asked {
    pub what: What,
    pub answer: oneshot::Sender<Said>,
}

async fn ask(asks: Option<mpsc::Sender<Asked>>, what: What, patience: Duration) -> Option<Said> {
    let (answer, said) = oneshot::channel();
    asks?.send(Asked { what, answer }).await.ok()?;
    timeout(patience, said).await.ok()?.ok()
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

    /// Whether the device has a command of the project under way.
    pub(super) fn has(&self, device: &DeviceId, project: &str) -> bool {
        let state = self.state();
        let mut under_way = state.tasks.iter().filter(|it| it.ended.is_none());
        under_way.any(|it| it.device.id == *device && it.project == project)
    }

    pub(super) fn begin(
        self: &Arc<Self>,
        device: &Device,
        project: &str,
        session_id: Option<SessionId>,
        command: &str,
    ) -> Shown {
        let id = DeviceTaskId(uuid::Uuid::now_v7().to_string());
        let hold = Arc::new(Hold::default());
        self.state().tasks.push(Entry {
            device: device.clone(),
            project: project.to_owned(),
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
            code: None,
            hold: hold.clone(),
        });
        self.changed.notify_one();
        Shown {
            tasks: self.clone(),
            id,
            hold,
        }
    }

    /// Ends the command there with all it started, and says what the other device saw end. Without
    /// a word from it the link is cut, which ends the command too as soon as the device notices.
    pub async fn stop(&self, id: &DeviceTaskId, by: By) -> Result<ProgramStopped, RpcError> {
        let (hold, name, device, ran) = {
            let mut state = self.state();
            let entry = state.entry(id).filter(|it| it.ended.is_none());
            let entry = entry.ok_or_else(|| conflict("That command has ended already."))?;
            let ran = entry.task.state == DeviceTaskState::Running;
            let (name, device) = (entry.task.command.clone(), entry.device.name.clone());
            (entry.hold.clone(), name, device, ran)
        };
        hold.first(by);
        if let Some(Said::Stopped {
            went: Some(went), ..
        }) = ask(hold.asks(), What::StopAll, STOPPING).await
        {
            return Ok(went);
        }
        hold.hang_up.notify_one();
        let left = ran.then(|| ProgramLeft {
            name: name.clone(),
            pid: None,
            why: format!("{device} was told to end it, but did not say that it did."),
        });
        Ok(ProgramStopped {
            name,
            ended: 0,
            left: left.into_iter().collect(),
        })
    }

    /// The commands the session's Claude runs on other devices, as those devices tell it.
    pub async fn programs(&self, session: &SessionId) -> Programs {
        let entries: Vec<_> = {
            let state = self.state();
            let its = |it: &&Entry| it.task.session_id.as_ref() == Some(session);
            let its = state.tasks.iter().filter(its);
            its.map(|it| {
                let asks = it.ended.is_none().then(|| it.hold.asks()).flatten();
                (it.task.clone(), it.device.name.clone(), it.code, asks)
            })
            .collect()
        };
        // Not an async closure: rustc 1.100's incremental builds crash on one mapped over here.
        let read = entries
            .into_iter()
            .map(|(task, device, code, asks)| async move {
                let id = program_id(&device, &task.id);
                let mut unsure = Vec::new();
                let mut program = Program {
                    id: ProgramId(id.clone()),
                    pid: None,
                    device: Some(device.clone()),
                    kind: ProgramKind::Command,
                    name: task.command.clone(),
                    command: None,
                    title: None,
                    from: None,
                    item_id: None,
                    started_ms: task.started_ms,
                    ended: task.ended_ms.map(|at_ms| ProgramEnd { at_ms, code }),
                    cpu: None,
                    ram: 0,
                    inside: Vec::new(),
                };
                match (&task.state, asks) {
                    (DeviceTaskState::Failed { why }, _) if code.is_none() => {
                        unsure.push(format!("{} on {device}: {why}", task.command));
                        return (None, unsure);
                    }
                    (_, Some(asks)) => match ask(Some(asks), What::List, LISTING).await {
                        Some(Said::Listed { now, .. }) => {
                            let there = now.programs.into_iter();
                            for it in there.filter(|it| it.ended.is_none()) {
                                program.cpu = match (program.cpu, it.cpu) {
                                    (Some(a), Some(b)) => Some(a + b),
                                    (a, b) => a.or(b),
                                };
                                program.ram += it.ram;
                                program.inside.extend(it.inside.into_iter().map(|mut it| {
                                    it.id = ProgramId(format!("{id}/{}", it.id.0));
                                    it
                                }));
                            }
                            let about = |why: String| format!("On {device}: {why}");
                            unsure.extend(now.unsure.into_iter().map(about));
                        }
                        _ => unsure.push(format!(
                            "{device} did not say which programs {} has running.",
                            task.command
                        )),
                    },
                    _ => {}
                }
                (Some(program), unsure)
            });
        let mut all = Programs::default();
        for (program, unsure) in join_all(read).await {
            all.programs.extend(program);
            all.unsure.extend(unsure);
        }
        all
    }

    /// Ends a command `programs` named, or one program in it. `None` when the session has no such
    /// one.
    pub async fn stop_program(
        &self,
        session: &SessionId,
        program: &str,
        by: By,
    ) -> Option<Result<ProgramStopped, RpcError>> {
        let (whole, inside) = match program.split_once('/') {
            Some((whole, inside)) => (whole, Some(inside)),
            None => (program, None),
        };
        let (id, name, asks) = {
            let state = self.state();
            let entry = state.tasks.iter().find(|it| {
                it.task.session_id.as_ref() == Some(session)
                    && program_id(&it.device.name, &it.task.id) == whole
            })?;
            let asks = entry.hold.asks();
            (entry.task.id.clone(), entry.device.name.clone(), asks)
        };
        let Some(inside) = inside else {
            return Some(self.stop(&id, by).await);
        };
        let what = What::Stop(inside.to_owned());
        match ask(asks, what, STOPPING).await {
            Some(Said::Stopped { went, .. }) => went.map(Ok),
            _ => Some(Err(unavailable(format!(
                "{name} did not answer, so Feresa cannot tell whether it still runs."
            )))),
        }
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

/// The end of a uuid of version 7 is its random part.
fn program_id(device: &str, id: &DeviceTaskId) -> String {
    let from = id.0.len().saturating_sub(8);
    format!("{device}-{}", id.0.get(from..).unwrap_or(&id.0))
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
pub(super) struct Shown {
    tasks: Arc<Tasks>,
    id: DeviceTaskId,
    hold: Arc<Hold>,
}

/// Ends the command when nobody waits for it any more.
pub(super) struct Waited {
    tasks: Arc<Tasks>,
    id: DeviceTaskId,
}

impl Drop for Waited {
    fn drop(&mut self) {
        let (tasks, id) = (self.tasks.clone(), self.id.clone());
        if let Ok(runtime) = Handle::try_current() {
            runtime.spawn(async move { tasks.stop(&id, By::Left).await });
        }
    }
}

impl Shown {
    pub fn waited(&self) -> Waited {
        Waited {
            tasks: self.tasks.clone(),
            id: self.id.clone(),
        }
    }

    /// Completes once the link is to be cut.
    pub async fn hung_up(&self) {
        self.hold.hang_up.notified().await;
    }

    pub fn stopped_by(&self) -> Option<By> {
        let by = self.hold.by.lock().unwrap_or_else(PoisonError::into_inner);
        *by
    }

    /// From here on the other device is asked what others want to know of the command.
    pub fn answers(&self) -> mpsc::Receiver<Asked> {
        let (asks, asked) = mpsc::channel(4);
        let mut to = self
            .hold
            .asks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *to = Some(asks);
        asked
    }

    pub fn runs(&self) -> bool {
        let mut state = self.tasks.state();
        let entry = state.entry(&self.id);
        entry.is_some_and(|it| it.task.state == DeviceTaskState::Running)
    }

    pub fn code(&self, code: i32) {
        self.change(|entry| entry.code = Some(code));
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
