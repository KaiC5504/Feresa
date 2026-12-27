//! A window's side of an update: watching for a staged build, swapping it in, relaunching.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use serde::Deserialize;

use crate::next_core::{NextCore, Waiting};
use crate::places::DEV;
use crate::takeover::{Handoff, Outcome, SHOWS_BESIDE_WITHIN};
use crate::update::{self, Installed, Ready, Swap, Verdict};
use crate::window_files;

const CHECK_EVERY: Duration = Duration::from_secs(60);
const DEV_CHECK_EVERY: Duration = Duration::from_secs(3);
/// How long the first look waits for the page to reach its core, whose files say what an update
/// would stop. An update is offered without it too, as it may be what mends the core.
const CORE_WAIT: Duration = Duration::from_secs(15);
/// A build that finds no moment to go in is tried again and again, and only so many backups are
/// kept: more of the same would push out the older ones.
const BACK_UP_AGAIN: Duration = Duration::from_secs(60 * 60);
const CORE_STOP_WAIT: Duration = Duration::from_secs(10);
/// A new window shows within a few seconds even when its page fails to paint.
const TAKE_OVER_WAIT: Duration = Duration::from_secs(30);
/// `feresa.exe` ends a window that is too late by itself, and says so.
const BESIDE_WAIT: Duration = SHOWS_BESIDE_WITHIN.saturating_add(Duration::from_secs(5));

pub struct Updates {
    data_dir: PathBuf,
    install_dir: PathBuf,
    /// The folder this window runs from, when it is one of `window_files`.
    window: Option<PathBuf>,
    ready: Mutex<Option<Ready>>,
    swapped: Mutex<Option<Swap>>,
    /// The build the data was last backed up for, and when.
    backed_up: Mutex<Option<(u64, Instant)>>,
    /// The core of the build swapped in, while it warms up and waits for its turn.
    next: Mutex<Option<NextCore>>,
    /// The build whose interface the window shows.
    shown: Mutex<Option<String>>,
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
    /// Some still ran, as the core before an update does for a while.
    left: bool,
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
        let shown = window
            .as_ref()
            .and_then(|folder| Some(folder.file_name()?.to_str()?.to_owned()));
        let updates = Arc::new(Updates {
            core_reached: Mutex::new(None),
            data_dir,
            install_dir,
            window,
            ready: Mutex::new(None),
            swapped: Mutex::new(None),
            backed_up: Mutex::new(None),
            next: Mutex::new(None),
            shown: Mutex::new(shown),
            leftovers: Mutex::new(Leftovers {
                settled: false,
                predecessor_running: taking_over,
                left: false,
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
            self.remove_leftovers(&mut leftovers);
        }
    }

    /// The page has reached its core, so this build works and the old programs can go.
    pub fn settled(&self) {
        let mut leftovers = self.leftovers.lock().unwrap();
        leftovers.settled = true;
        if !leftovers.predecessor_running {
            self.remove_leftovers(&mut leftovers);
        }
        if let Some(core_reached) = &*self.core_reached.lock().unwrap() {
            // Fails only once the watch has ended, with the app.
            let _ = core_reached.send(());
        }
    }

    fn remove_leftovers(&self, leftovers: &mut Leftovers) {
        // While an update is under way they are what `undo` puts back.
        leftovers.left = match self.swapped.try_lock() {
            Ok(swapped) if swapped.is_none() => !update::remove_leftovers(&self.install_dir),
            _ => true,
        };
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
            /// Cores that cannot give their turn to a waiting one leave it out.
            went_back: Option<bool>,
        }
        let running = std::fs::read(self.data_dir.join("core.json"))
            .ok()
            .and_then(|text| serde_json::from_slice::<Instance>(&text).ok());
        let version = update::core_version(&self.install_dir.join(update::CORE_EXE));
        Installed {
            running_protocol: running.as_ref().map(|i| i.protocol_version),
            running_core_helper: running.as_ref().is_some_and(|i| i.helper),
            running_core_gives_turns: running.is_some_and(|i| i.went_back.is_some()),
            running_helper_protocol: update::running_helper(&self.data_dir, &self.install_dir),
            protocol: version.map(|v| v.protocol),
            schema: version.and_then(|v| v.schema),
            window_program: self.window.as_deref().and_then(window_files::program),
            window: self.shown.lock().unwrap().clone(),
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
            let mut leftovers = self.leftovers.lock().unwrap();
            if leftovers.left {
                self.remove_leftovers(&mut leftovers);
            }
            drop(leftovers);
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
                    self.back_up(ready.built_ms)?;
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

    fn back_up(&self, built_ms: u64) -> Result<(), String> {
        let mut backed_up = self.backed_up.lock().unwrap();
        if backed_up.is_some_and(|(of, at)| of == built_ms && at.elapsed() < BACK_UP_AGAIN) {
            return Ok(());
        }
        update::back_up(&self.update_dir().join(update::CORE_EXE), &self.data_dir)?;
        *backed_up = Some((built_ms, Instant::now()));
        Ok(())
    }

    /// Starts the core that was swapped in beside the running one, and returns once it only waits
    /// for its turn. An error says why it cannot take over that way; it is gone then.
    pub fn next_core(&self) -> Result<Waiting, String> {
        let mut next = self.next.lock().unwrap();
        let core_exe = self.install_dir.join(update::CORE_EXE);
        let started = NextCore::start(&self.data_dir, &core_exe, DEV)?;
        Ok(next.insert(started).waiting().clone())
    }

    pub fn undo(&self) -> Result<(), String> {
        self.next.lock().unwrap().take();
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
            self.wait_for_core();
        }
        Ok(window_files::folder(&self.data_dir, name))
    }

    /// How `stay` ended: the new interface shows, or the one from before is to come back. Either
    /// way the build is not offered again.
    pub fn stayed(&self, shows: bool) -> Result<(), String> {
        let Some(mut swap) = self.swapped.lock().unwrap().take() else {
            return Ok(());
        };
        self.took_over();
        let went_in = swap.manifest.as_ref().map_or(0, |it| it.built_ms);
        let put_back = if shows {
            if let Some(manifest) = swap.manifest.take() {
                *self.shown.lock().unwrap() = manifest.window.clone();
                update::record_installed(&self.install_dir, &manifest);
            }
            Ok(())
        } else {
            update::put_back_desktop(&self.install_dir)
        };
        let is_clear = update::clear(&self.update_dir(), went_in);
        self.publish(&Verdict::Nothing);
        self.leftovers.lock().unwrap().left = true;
        if !is_clear && let Some(look_again) = &*self.core_reached.lock().unwrap() {
            let _ = look_again.send(());
        }
        put_back
    }

    /// The core that was swapped in is the one that runs, or the one before has stopped for it.
    fn wait_for_core(&self) {
        let mut next = self.next.lock().unwrap();
        update::wait_for_core_to_stop(&self.data_dir, next.as_mut(), CORE_STOP_WAIT);
        drop(next);
        self.took_over();
    }

    fn took_over(&self) {
        if let Some(next) = self.next.lock().unwrap().take() {
            next.runs_on();
        }
    }

    /// Starts the new window, after which this one is to exit. With the handle of `replaced` the
    /// new window paints while that one stays on screen and takes its place, and `hide` then takes
    /// it away; without, it waits for this one to exit first, the plain way kept for when a
    /// take-over failed. With the pipe of `pages` this one goes on for its web pages.
    pub fn relaunch(
        &self,
        replaced: Option<isize>,
        pages: Option<&str>,
        hide: impl FnOnce(),
    ) -> Result<(), String> {
        let mut swapped = self.swapped.lock().unwrap();
        let Some(mut swap) = swapped.take() else {
            return Err("The new programs are not in place.".into());
        };
        if swap.with_core {
            self.wait_for_core();
        }
        let manifest = swap.manifest.take();
        let undo = |swap: Swap, err: String| match update::rollback(swap) {
            Ok(()) => format!("{err}. Nothing was changed."),
            Err(undo) => format!("{err}. {undo}"),
        };
        match replaced {
            Some(window) => {
                let handoff = match Handoff::start(&self.install_dir, window, pages) {
                    Ok(handoff) => handoff,
                    Err(err) => {
                        return Err(undo(swap, format!("The new Feresa did not start: {err}")));
                    }
                };
                let at_most = if pages.is_some() {
                    BESIDE_WAIT
                } else {
                    TAKE_OVER_WAIT
                };
                match handoff.wait(at_most) {
                    Outcome::Ready => {}
                    Outcome::Exited => {
                        return Err(undo(swap, "The new Feresa closed before it showed".into()));
                    }
                    Outcome::TimedOut => {
                        handoff.abandon();
                        return Err(undo(swap, "The new Feresa took too long to show".into()));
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
            update::clear(&self.update_dir(), manifest.built_ms);
        }
        Ok(())
    }
}
