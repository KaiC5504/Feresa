//! A window's side of an update: watching for a staged build, swapping it in, relaunching.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime};

use serde::Deserialize;

use crate::places::DEV;
use crate::takeover::{Handoff, Outcome};
use crate::update::{self, Installed, Ready, Swap, Verdict};
use crate::window_files;

const CHECK_EVERY: Duration = Duration::from_secs(60);
const DEV_CHECK_EVERY: Duration = Duration::from_secs(3);
/// How long the first look waits for the page to reach its core, whose files say what an update
/// would stop. An update is offered without it too, as it may be what mends the core.
const CORE_WAIT: Duration = Duration::from_secs(15);
const CORE_STOP_WAIT: Duration = Duration::from_secs(10);
/// A new window shows within a few seconds even when its page fails to paint.
const TAKE_OVER_WAIT: Duration = Duration::from_secs(30);

pub struct Updates {
    data_dir: PathBuf,
    install_dir: PathBuf,
    /// The folder this window runs from, when it is one of `window_files`.
    window: Option<PathBuf>,
    ready: Mutex<Option<Ready>>,
    swapped: Mutex<Option<Swap>>,
    leftovers: Mutex<Leftovers>,
    /// None while it rests, and then it offers nothing.
    core_reached: Mutex<Option<Sender<()>>>,
    /// Hears what is offered from now on, if anything.
    offers: Box<dyn Fn(Option<Ready>) + Send + Sync>,
}

/// The old programs go once this window has reached its core and the window it replaced, which
/// still runs from one of them, has exited.
#[derive(Default)]
struct Leftovers {
    settled: bool,
    predecessor_running: bool,
}

impl Updates {
    /// Looks for a staged build from here on.
    pub fn watching(
        data_dir: PathBuf,
        install_dir: PathBuf,
        window: Option<PathBuf>,
        taking_over: bool,
        offers: impl Fn(Option<Ready>) + Send + Sync + 'static,
    ) -> Arc<Self> {
        let updates = Arc::new(Updates {
            core_reached: Mutex::new(None),
            data_dir,
            install_dir,
            window,
            ready: Mutex::new(None),
            swapped: Mutex::new(None),
            leftovers: Mutex::new(Leftovers {
                settled: false,
                predecessor_running: taking_over,
            }),
            offers: Box::new(offers),
        });
        updates.go_on();
        updates
    }

    /// Looks for a staged build again after `rest`.
    pub fn go_on(self: &Arc<Self>) {
        let mut core_reached = self.core_reached.lock().unwrap();
        if core_reached.is_some() {
            return;
        }
        let (reached, reaches) = mpsc::channel();
        *core_reached = Some(reached);
        let watched = self.clone();
        thread::spawn(move || watched.watch(&reaches));
    }

    /// Another one looks from here on. What this one has swapped in is still its own to `stay`,
    /// `undo` or `relaunch`.
    pub fn rest(&self) {
        self.core_reached.lock().unwrap().take();
    }

    pub fn offered(&self) -> Option<Ready> {
        self.ready.lock().unwrap().clone()
    }

    pub fn predecessor_gone(&self) {
        let mut leftovers = self.leftovers.lock().unwrap();
        leftovers.predecessor_running = false;
        if leftovers.settled {
            self.remove_leftovers();
        }
    }

    /// The page has reached its core, so this build works and the old programs can go.
    pub fn settled(&self) {
        let mut leftovers = self.leftovers.lock().unwrap();
        leftovers.settled = true;
        if !leftovers.predecessor_running {
            self.remove_leftovers();
        }
        if let Some(core_reached) = &*self.core_reached.lock().unwrap() {
            // Fails only once the watch has ended, with the app.
            let _ = core_reached.send(());
        }
    }

    fn remove_leftovers(&self) {
        update::remove_leftovers(&self.install_dir);
        if let Some(window) = &self.window {
            window_files::remove_older(window);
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
            window_program: self.window.as_deref().and_then(window_files::program),
            built_ms: update::installed_built_ms(&self.install_dir),
        }
    }

    /// An error is a passing one, such as a staged file held open for a moment: whatever was
    /// offered stays offered, and the next look tries again.
    fn check(&self) -> Result<Verdict, String> {
        update::check(&self.update_dir(), &self.install_dir, &self.installed())
    }

    fn publish(&self, verdict: &Verdict) {
        let ready = match verdict {
            Verdict::Ready(ready) => Some(ready.clone()),
            Verdict::Refused(reason) => {
                eprintln!("not offering the staged build: {reason}");
                None
            }
            Verdict::Nothing => None,
        };
        *self.ready.lock().unwrap() = ready.clone();
        if self.core_reached.lock().unwrap().is_some() {
            (self.offers)(ready);
        }
    }

    /// Looks at the manifest's time stamp every minute and compares programs only when it changed,
    /// or when the page has reached its core: judged while no core runs, every update looks like a
    /// restart.
    fn watch(&self, reaches: &Receiver<()>) {
        let mut seen: Option<Option<SystemTime>> = None;
        let mut wait = CORE_WAIT;
        loop {
            match reaches.recv_timeout(wait) {
                Ok(()) => seen = None,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            wait = if DEV { DEV_CHECK_EVERY } else { CHECK_EVERY };
            let stamp = std::fs::metadata(update::manifest_path(&self.update_dir()))
                .and_then(|m| m.modified())
                .ok();
            if seen != Some(stamp) {
                match self.check() {
                    Ok(verdict) => {
                        seen = Some(stamp);
                        self.publish(&verdict);
                    }
                    Err(err) => eprintln!("{err}"),
                }
            }
        }
    }

    /// Checks the staged build again and puts it in place, only if it does no more than the page
    /// offered: `with_core`, `seamless` and `in_place` are what the owner saw, and confirmed.
    /// Before a core update the data is backed up, and the update stops if it cannot be. Returns
    /// whether the build put in is seamless, which it may be where a restart was offered.
    pub fn swap(&self, with_core: bool, seamless: bool, in_place: bool) -> Result<bool, String> {
        let mut swapped = self.swapped.lock().unwrap();
        if swapped.is_some() {
            return Ok(seamless);
        }
        let verdict = self.check()?;
        match &verdict {
            Verdict::Ready(ready) if ready.fits_offer(with_core, seamless, in_place) => {
                if ready.with_core {
                    update::back_up(&self.update_dir().join(update::CORE_EXE), &self.data_dir)?;
                }
                *swapped = Some(update::swap(&self.update_dir(), &self.install_dir, ready)?);
                Ok(ready.seamless)
            }
            Verdict::Ready(_) => {
                self.publish(&verdict);
                Err(
                    "The update changed since it was offered. Look at it again, then update."
                        .into(),
                )
            }
            _ => {
                self.publish(&verdict);
                Err("There is no update ready any more.".into())
            }
        }
    }

    pub fn undo(&self) -> Result<(), String> {
        match self.swapped.lock().unwrap().take() {
            Some(swap) => update::rollback(swap),
            None => Ok(()),
        }
    }

    /// The folder of the build that was swapped in, whose interface this window is to take in. The
    /// core it replaces is gone by then.
    pub fn stay(&self) -> Result<PathBuf, String> {
        let swapped = self.swapped.lock().unwrap();
        let built = swapped
            .as_ref()
            .and_then(|swap| Some((swap.with_core, swap.manifest.as_ref()?.window.as_ref()?)));
        let Some((with_core, name)) = built else {
            return Err("The new programs are not in place.".into());
        };
        if with_core {
            update::wait_for_core_to_stop(&self.data_dir, CORE_STOP_WAIT);
        }
        Ok(window_files::folder(&self.data_dir, name))
    }

    /// How `stay` ended: the new interface shows, or the one from before is to come back. Either
    /// way the build is not offered again.
    pub fn stayed(&self, shows: bool) -> Result<(), String> {
        let Some(mut swap) = self.swapped.lock().unwrap().take() else {
            return Ok(());
        };
        let put_back = if shows {
            if let Some(manifest) = swap.manifest.take() {
                update::record_installed(&self.install_dir, &manifest);
            }
            Ok(())
        } else {
            update::put_back_desktop(&self.install_dir)
        };
        update::clear(&self.update_dir());
        self.publish(&Verdict::Nothing);
        put_back
    }

    /// Starts the new window, after which this one is to exit. With the handle of `replaced` the
    /// new window paints while that one stays on screen and takes its place, and `hide` then takes
    /// it away; without, it waits for this one to exit first, the plain way kept for when a
    /// take-over failed.
    pub fn relaunch(&self, replaced: Option<isize>, hide: impl FnOnce()) -> Result<(), String> {
        let mut swapped = self.swapped.lock().unwrap();
        let Some(mut swap) = swapped.take() else {
            return Err("The new programs are not in place.".into());
        };
        if swap.with_core {
            update::wait_for_core_to_stop(&self.data_dir, CORE_STOP_WAIT);
        }
        let manifest = swap.manifest.take();
        let undo = |swap: Swap, err: String| match update::rollback(swap) {
            Ok(()) => format!("{err}. Nothing was changed."),
            Err(undo) => format!("{err}. {undo}"),
        };
        match replaced {
            Some(window) => {
                let handoff = match Handoff::start(&self.install_dir, window) {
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
                hide();
            }
            None => {
                if let Err(err) = update::relaunch(&self.install_dir, std::process::id()) {
                    return Err(undo(swap, format!("The new Feresa did not start: {err}")));
                }
            }
        }
        if let Some(manifest) = manifest {
            update::record_installed(&self.install_dir, &manifest);
        }
        update::clear(&self.update_dir());
        Ok(())
    }
}
