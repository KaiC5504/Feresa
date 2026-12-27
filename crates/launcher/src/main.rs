//! `feresa.exe`: starts the window that belongs to this build. The window is a folder of files, and
//! each build has its own beside the data, so an update swaps this one program and the window that
//! runs keeps the files it was started from. Chrome starts it too, to bring its cookies over.

// In debug builds too: started by a window, which has no console, it would open one on the screen.
#![windows_subsystem = "windows"]

mod curtain;

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use std::{env, io, process, ptr};

use feresa_shell::browser::from_chrome::hand_over;
use feresa_shell::quiet::{self, Started};
use feresa_shell::takeover::{Outcome, Predecessor, ReadyEvent};
use feresa_shell::{places, takeover, update, window_files};
use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, MB_ICONERROR, MessageBoxW,
};

use curtain::Curtain;

/// The name of this build's folder, which `tools/electron/pack.mjs` gives it.
const WINDOW: &str = match option_env!("FERESA_WINDOW") {
    Some(name) => name,
    None => "",
};
/// The old window saves its pages and sign-ins first.
const GOES_WITHIN: Duration = Duration::from_secs(60);
/// The window shows by itself within a few seconds, even when its page fails to paint.
const SHOWS_WITHIN: Duration = Duration::from_secs(30);
/// The old window gives up on this program soon after.
const SHOWS_BESIDE_WITHIN: Duration = Duration::from_secs(27);

fn main() {
    if let Some(extension) = hand_over::asked_by(env::args()) {
        if let Err(why) = hand_over::run(&extension) {
            eprintln!("{why}");
            process::exit(1);
        }
        return;
    }
    if let Err(err) = start() {
        say(&err);
        process::exit(1);
    }
}

fn start() -> Result<(), String> {
    let install = env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(PathBuf::from))
        .ok_or("Feresa cannot tell where it is installed.")?;
    if !window_files::is_whole(&places::data_dir(), WINDOW) {
        return Err(
            "The files of Feresa's window are gone. Run tools\\update.ps1 to put them back.".into(),
        );
    }
    if let Some(old) = takeover::predecessor(env::args()) {
        if takeover::pages_stay(env::args()).is_some() {
            return stand_beside(&install, old);
        }
        return take_over(&install, old);
    }
    if let Some(pid) = update::replaces(env::args()) {
        update::wait_for_exit(pid, GOES_WITHIN);
    }
    open(&install, env::args().skip(1)).map(drop)
}

fn open(install: &Path, args: impl IntoIterator<Item = String>) -> Result<Started, String> {
    let exe = window_files::exe(&places::data_dir(), WINDOW);
    let mut from = OsString::from(window_files::INSTALL_DIR);
    from.push(install);
    // Not in the environment, which every program an agent runs would have as well.
    let args: Vec<OsString> = [from]
        .into_iter()
        .chain(args.into_iter().map(OsString::from))
        .collect();
    quiet::start(&exe, &args, 0)
        .map_err(|err| format!("Feresa's window did not start ({}): {err}", exe.display()))
}

/// The old window stays for its web pages, and puts the programs back when this fails.
fn stand_beside(install: &Path, old: Predecessor) -> Result<(), String> {
    let ready = ReadyEvent::of(old.pid)
        .map_err(|err| format!("The older window does not wait for this one: {err}"))?;
    let child = open(install, env::args().skip(1))?;
    // SAFETY: a plain call with a pid.
    unsafe { AllowSetForegroundWindow(child.id()) };
    match takeover::wait_for(&ready, &child, SHOWS_BESIDE_WITHIN) {
        Outcome::Ready => Ok(()),
        Outcome::Exited => process::exit(1),
        Outcome::TimedOut => {
            child.end();
            process::exit(1)
        }
    }
}

/// Stands in for the old window while that one goes and the new one comes.
fn take_over(install: &Path, old: Predecessor) -> Result<(), String> {
    let failed = |err: io::Error| format!("The update could not take over: {err}");
    // SAFETY: the id is NUL-terminated and outlives the call.
    unsafe { SetCurrentProcessExplicitAppUserModelID(wide(places::app_id(places::DEV)).as_ptr()) };
    let ready = ReadyEvent::mine().map_err(failed)?;
    let curtain = Curtain::over(old.hwnd).map_err(failed)?;
    // From here on the old window goes, and what fails is put right here.
    takeover::signal_ready(old.pid);
    if let Some(old) = update::running(old.pid) {
        curtain.wait_for(&[old.as_raw_handle()], GOES_WITHIN);
    }
    let args = [
        takeover::TAKE_OVER.to_string(),
        process::id().to_string(),
        curtain.handle().to_string(),
    ];
    let failed = match open(install, args) {
        Ok(child) => {
            // SAFETY: a plain call with a pid.
            unsafe { AllowSetForegroundWindow(child.id()) };
            match curtain.wait_for(
                &[ready.as_raw_handle(), child.as_raw_handle()],
                SHOWS_WITHIN,
            ) {
                Some(0) => return Ok(()),
                Some(_) => "it closed before it showed".to_string(),
                None => {
                    child.end();
                    "it did not show within 30 seconds".to_string()
                }
            }
        }
        Err(err) => err,
    };
    drop(curtain);
    update::put_back_desktop(install).map_err(|undo| format!("{failed} {undo}"))?;
    Command::new(install.join(update::DESKTOP_EXE))
        .spawn()
        .map_err(|err| format!("{failed} {err}"))?;
    Err(format!(
        "The new Feresa did not start: {failed}. The one from before is back."
    ))
}

fn wide(text: &str) -> Vec<u16> {
    OsStr::new(text).encode_wide().chain(Some(0)).collect()
}

fn say(text: &str) {
    eprintln!("{text}");
    if places::env_var("FERESA_NO_FOCUS").is_some() {
        return;
    }
    let (text, title) = (wide(text), wide(places::app_name()));
    // SAFETY: both texts are NUL-terminated and outlive the call.
    unsafe { MessageBoxW(ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_ICONERROR) };
}
