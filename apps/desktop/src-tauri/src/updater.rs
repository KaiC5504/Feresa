//! The shell's side of an update: watching for a staged build, swapping it in, relaunching.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, SystemTime};

use feresa_shell::takeover::{Handoff, Outcome};
use feresa_shell::update::{self, Installed, Ready, Swap, Verdict};
use serde::Deserialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::tray;

pub const READY_EVENT: &str = "feresa://update";
const CHECK_EVERY: Duration = Duration::from_secs(60);
/// How long the first look waits for the page to reach its core, whose files say what an update
/// would stop. An update is offered without it too, as it may be what mends the core.
const CORE_WAIT: Duration = Duration::from_secs(15);
const CORE_STOP_WAIT: Duration = Duration::from_secs(10);
/// A new window shows within a few seconds even when its page fails to paint.
const TAKE_OVER_WAIT: Duration = Duration::from_secs(30);

pub struct Updates {
    data_dir: PathBuf,
    install_dir: PathBuf,
    ready: Mutex<Option<Ready>>,
    swapped: Mutex<Option<Swap>>,
    leftovers: Mutex<Leftovers>,
    core_reached: Sender<()>,
    /// The other end, until `watch` takes it.
    core_reaches: Mutex<Option<Receiver<()>>>,
}

/// The old programs go once this window has reached its core and the window it replaced, which
/// still runs from one of them, has exited.
#[derive(Default)]
struct Leftovers {
    settled: bool,
    predecessor_running: bool,
}

impl Updates {
    pub fn new(data_dir: PathBuf, install_dir: PathBuf, taking_over: bool) -> Self {
        let (core_reached, core_reaches) = mpsc::channel();
        Updates {
            core_reached,
            core_reaches: Mutex::new(Some(core_reaches)),
            data_dir,
            install_dir,
            ready: Mutex::new(None),
            swapped: Mutex::new(None),
            leftovers: Mutex::new(Leftovers {
                settled: false,
                predecessor_running: taking_over,
            }),
        }
    }

    pub fn offered(&self) -> bool {
        self.ready.lock().unwrap().is_some()
    }

    pub fn predecessor_gone(&self) {
        let mut leftovers = self.leftovers.lock().unwrap();
        leftovers.predecessor_running = false;
        if leftovers.settled {
            update::remove_leftovers(&self.install_dir);
        }
    }

    fn settled(&self) {
        let mut leftovers = self.leftovers.lock().unwrap();
        leftovers.settled = true;
        if !leftovers.predecessor_running {
            update::remove_leftovers(&self.install_dir);
        }
    }

    fn update_dir(&self) -> PathBuf {
        self.data_dir.join("update")
    }

    fn installed(&self) -> Installed {
        #[derive(Deserialize)]
        struct Instance {
            protocol_version: u32,
            /// Cores from before the helper leave it out.
            #[serde(default)]
            helper: bool,
        }
        let running = std::fs::read(self.data_dir.join("core.json"))
            .ok()
            .and_then(|text| serde_json::from_slice::<Instance>(&text).ok());
        let version = update::core_version(&self.install_dir.join(update::CORE_EXE));
        Installed {
            running_protocol: running.as_ref().map(|i| i.protocol_version),
            running_core_helper: running.is_some_and(|i| i.helper),
            running_helper_protocol: update::running_helper(&self.data_dir, &self.install_dir),
            protocol: version.map(|v| v.protocol),
            schema: version.and_then(|v| v.schema),
            built_ms: update::installed_built_ms(&self.install_dir),
        }
    }

    /// An error is a passing one, such as a staged file held open for a moment: whatever was
    /// offered stays offered, and the next look tries again.
    fn check(&self) -> Result<Verdict, String> {
        update::check(&self.update_dir(), &self.install_dir, &self.installed())
    }

    /// Keeps what the page and the tray offer in step with the latest check.
    fn publish(&self, app: &AppHandle, verdict: &Verdict) {
        let ready = match verdict {
            Verdict::Ready(ready) => Some(ready.clone()),
            Verdict::Refused(reason) => {
                eprintln!("not offering the staged build: {reason}");
                None
            }
            Verdict::Nothing => None,
        };
        *self.ready.lock().unwrap() = ready.clone();
        tray::set_update_ready(app, ready.is_some());
        let _ = app.emit(READY_EVENT, ready);
    }
}

/// Looks at the manifest's time stamp every minute and compares programs only when it changed, or
/// when the page has reached its core: judged while no core runs, every update looks like a restart.
pub fn watch(app: AppHandle) {
    let reaches = app.state::<Updates>().core_reaches.lock().unwrap().take();
    let Some(reaches) = reaches else { return };
    thread::spawn(move || {
        let mut seen: Option<Option<SystemTime>> = None;
        let mut wait = CORE_WAIT;
        loop {
            match reaches.recv_timeout(wait) {
                Ok(()) => seen = None,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            wait = CHECK_EVERY;
            let updates = app.state::<Updates>();
            let stamp = std::fs::metadata(update::manifest_path(&updates.update_dir()))
                .and_then(|m| m.modified())
                .ok();
            if seen != Some(stamp) {
                match updates.check() {
                    Ok(verdict) => {
                        seen = Some(stamp);
                        updates.publish(&app, &verdict);
                    }
                    Err(err) => eprintln!("{err}"),
                }
            }
        }
    });
}

#[tauri::command]
pub fn update_status(updates: State<'_, Updates>) -> Option<Ready> {
    updates.ready.lock().unwrap().clone()
}

/// Runs `work` off the main thread, so the window never stops answering while files are hashed,
/// renamed or waited for.
async fn off_main<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&AppHandle, &Updates) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let updates = app.state::<Updates>();
        work(&app, &updates)
    })
    .await
    .map_err(|err| format!("The update step failed: {err}"))?
}

/// Checks the staged build again and puts it in place, only if it does no more than the page
/// offered: `with_core` and `seamless` are what the owner saw, and confirmed. Before a core
/// update the data is backed up, and the update stops if it cannot be. Returns whether the build
/// put in is seamless, which it may be where a restart was offered.
#[tauri::command]
pub async fn update_swap(app: AppHandle, with_core: bool, seamless: bool) -> Result<bool, String> {
    off_main(app, move |app, updates| {
        let mut swapped = updates.swapped.lock().unwrap();
        if swapped.is_some() {
            return Ok(seamless);
        }
        let verdict = updates.check()?;
        match &verdict {
            Verdict::Ready(ready) if ready.fits_offer(with_core, seamless) => {
                if ready.with_core {
                    update::back_up(
                        &updates.update_dir().join(update::CORE_EXE),
                        &updates.data_dir,
                    )?;
                }
                *swapped = Some(update::swap(
                    &updates.update_dir(),
                    &updates.install_dir,
                    ready,
                )?);
                Ok(ready.seamless)
            }
            Verdict::Ready(_) => {
                updates.publish(app, &verdict);
                Err(
                    "The update changed since it was offered. Look at it again, then update."
                        .into(),
                )
            }
            _ => {
                updates.publish(app, &verdict);
                Err("There is no update ready any more.".into())
            }
        }
    })
    .await
}

#[tauri::command]
pub async fn update_undo(app: AppHandle) -> Result<(), String> {
    off_main(app, |_, updates| {
        match updates.swapped.lock().unwrap().take() {
            Some(swap) => update::rollback(swap),
            None => Ok(()),
        }
    })
    .await
}

/// Starts the new window and exits. With `take_over` the new window paints while this one stays
/// on screen and takes its place before this one goes; without, it waits for this one to exit
/// first, the plain way kept for when a take-over failed.
#[tauri::command]
pub async fn update_relaunch(app: AppHandle, take_over: bool) -> Result<(), String> {
    off_main(app, move |app, updates| {
        let mut swapped = updates.swapped.lock().unwrap();
        let Some(mut swap) = swapped.take() else {
            return Err("The new programs are not in place.".into());
        };
        if swap.with_core {
            update::wait_for_core_to_stop(&updates.data_dir, CORE_STOP_WAIT);
        }
        let manifest = swap.manifest.take();
        let undo = |swap: Swap, err: String| match update::rollback(swap) {
            Ok(()) => format!("{err}. Nothing was changed."),
            Err(undo) => format!("{err}. {undo}"),
        };
        let window = app.get_webview_window("main");
        let hwnd = window.as_ref().and_then(|w| w.hwnd().ok());
        match hwnd {
            Some(hwnd) if take_over => {
                let handoff = match Handoff::start(&updates.install_dir, hwnd.0 as isize) {
                    Ok(handoff) => handoff,
                    Err(err) => {
                        return Err(undo(swap, format!("The new Feresa did not start: {err}")));
                    }
                };
                match handoff.wait(TAKE_OVER_WAIT) {
                    Outcome::Ready => {}
                    Outcome::Exited => {
                        return Err(undo(swap, "The new Feresa closed before it showed".into()));
                    }
                    Outcome::TimedOut => {
                        handoff.abandon();
                        return Err(undo(
                            swap,
                            "The new Feresa did not show within 30 seconds".into(),
                        ));
                    }
                }
                if let Some(window) = &window {
                    let _ = window.hide();
                }
            }
            _ => {
                if let Err(err) = update::relaunch(&updates.install_dir, std::process::id()) {
                    return Err(undo(swap, format!("The new Feresa did not start: {err}")));
                }
            }
        }
        if let Some(manifest) = manifest {
            update::record_installed(&updates.install_dir, &manifest);
        }
        update::clear(&updates.update_dir());
        app.exit(0);
        Ok(())
    })
    .await
}

/// The page has reached its core, so this build works and the old programs can go.
#[tauri::command]
pub async fn update_settled(app: AppHandle) -> Result<(), String> {
    off_main(app, |_, updates| {
        updates.settled();
        // Fails only once the watch has ended, with the app.
        let _ = updates.core_reached.send(());
        Ok(())
    })
    .await
}
