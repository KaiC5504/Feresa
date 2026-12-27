//! Another app's window in a tab.
//!
//! Windows makes whoever moves another program's window wait until that program answers. So each window has a thread
//! that does this in the order asked for, and an app that is busy or hangs holds up neither Feresa nor another app.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use feresa_shell::app_window::{self, Deed};
use feresa_shell::page_window::Hole;
use napi::Result;
use napi::bindgen_prelude::Buffer;
use napi_derive::napi;
use serde_json::Value;

use crate::{aside, read, refused, value};

type Job = Box<dyn FnOnce() + Send>;

#[derive(Clone)]
struct Turns {
    /// Its thread takes them for as long as the window is listed.
    jobs: Sender<Job>,
    /// Counts the places asked for, in the tab or out of sight: only the last one matters.
    laid: Arc<AtomicU64>,
}

static TURNS: LazyLock<Mutex<HashMap<i64, Turns>>> = LazyLock::new(Mutex::default);
/// How long Feresa's end waits, once for the windows it lets go of and once for the apps it closes.
const ENDS_WITHIN: Duration = Duration::from_secs(1);
const PARKS_WITHIN: Duration = Duration::from_millis(50);

fn turns() -> MutexGuard<'static, HashMap<i64, Turns>> {
    TURNS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn turns_of(window: i64) -> Turns {
    let start = || {
        let (jobs, asked) = channel::<Job>();
        std::thread::spawn(move || asked.into_iter().for_each(|job| job()));
        let laid = Arc::default();
        Turns { jobs, laid }
    };
    turns().entry(window).or_insert_with(start).clone()
}

fn in_turn(window: i64, job: impl FnOnce(isize) + Send + 'static) {
    let job = move || job(window as isize);
    let _ = turns_of(window).jobs.send(Box::new(job));
}

#[napi]
pub async fn app_windows(pids: Vec<u32>, owner: i64) -> Result<Value> {
    turns().retain(|window, _| app_window::exists(*window as isize));
    value(aside(move || app_window::windows_of(&pids, owner as isize)).await?)
}

/// Hides each window that these programs open, until it is taken.
#[napi]
pub fn app_hide_new(pids: Vec<u32>, classes: Vec<String>) {
    app_window::hide_new(&pids, &classes);
}

#[napi]
pub fn app_keep_front(is_kept: bool) {
    app_window::keep_front(is_kept);
}

/// Makes it Feresa's, out of sight.
#[napi]
pub async fn app_take(window: i64, owner: i64) -> Result<()> {
    let (done, taken) = channel();
    in_turn(window, move |window| {
        let took = app_window::take(window, owner as isize);
        app_window::park(window);
        let _ = done.send(took);
    });
    let took = aside(move || taken.recv()).await?;
    let took = took.map_err(|err| refused(err.to_string()))?;
    took.map_err(|err| refused(format!("The app's window did not join Feresa's: {err}")))
}

/// Lets go of them before it returns, unless their apps do not answer.
#[napi]
pub fn app_release(windows: Vec<i64>) {
    let (done, released) = channel();
    let many = windows.len();
    for window in windows {
        let done = done.clone();
        in_turn(window, move |window| {
            app_window::release(window);
            let _ = done.send(());
        });
    }
    let until = Instant::now() + ENDS_WITHIN;
    for _ in 0..many {
        let _ = released.recv_timeout(until.saturating_duration_since(Instant::now()));
    }
}

#[napi]
pub fn app_front(window: i64) {
    in_turn(window, app_window::front);
}

#[napi]
pub fn app_lay(window: i64, owner: i64, area: Value, holes: Value) -> Result<()> {
    let (area, holes) = (read::<Hole>(area)?, read::<Vec<Hole>>(holes)?);
    let laid = turns_of(window).laid;
    let turn = laid.fetch_add(1, Ordering::Relaxed) + 1;
    in_turn(window, move |window| {
        if laid.load(Ordering::Relaxed) == turn {
            app_window::lay(window, owner as isize, area, &holes);
        }
    });
    Ok(())
}

#[napi]
pub fn app_park(window: i64) {
    let laid = turns_of(window).laid;
    let turn = laid.fetch_add(1, Ordering::Relaxed) + 1;
    let (done, parked) = channel();
    in_turn(window, move |window| {
        app_window::park(window);
        let _ = done.send(());
    });
    // Its turn never comes while the app hangs.
    std::thread::spawn(move || {
        let is_late = parked.recv_timeout(PARKS_WITHIN) == Err(RecvTimeoutError::Timeout);
        if is_late && laid.load(Ordering::Relaxed) == turn {
            app_window::hide(window as isize);
        }
    });
}

#[napi]
pub fn app_close(window: i64) {
    app_window::close(window as isize);
}

#[napi]
pub async fn app_answers(window: i64) -> Result<bool> {
    aside(move || app_window::answers(window as isize)).await
}

/// Whether it is there and does not answer.
#[napi]
pub async fn app_hangs(window: i64) -> Result<bool> {
    let window = window as isize;
    aside(move || !app_window::answers(window) && app_window::exists(window)).await
}

/// Asks the windows to close, and ends those of the programs that still run after `ms`.
#[napi]
pub async fn app_end(windows: Vec<i64>, pids: Vec<u32>, ms: u32) -> Result<()> {
    let within = Duration::from_millis(ms.into());
    aside(move || app_window::end(&all(windows), &pids, within)).await
}

/// The same before it returns, as Feresa ends.
#[napi]
pub fn app_end_now(windows: Vec<i64>, pids: Vec<u32>) {
    app_window::end(&all(windows), &pids, ENDS_WITHIN);
}

fn all(windows: Vec<i64>) -> Vec<isize> {
    windows.into_iter().map(|window| window as isize).collect()
}

#[napi(object)]
pub struct AppPicture {
    pub width: i32,
    pub height: i32,
    /// As Electron's `createFromBitmap` takes it.
    pub pixels: Buffer,
}

#[napi]
pub async fn app_picture(window: i64) -> Result<AppPicture> {
    let picture = aside(move || app_window::picture(window as isize)).await?;
    let picture = picture.map_err(|err| refused(err.to_string()))?;
    Ok(AppPicture {
        width: picture.width,
        height: picture.height,
        pixels: picture.pixels.into(),
    })
}

#[napi]
pub async fn app_act(window: i64, deed: Value) -> Result<()> {
    let deed = read::<Deed>(deed)?;
    aside(move || app_window::act(window as isize, &deed))
        .await?
        .map_err(|err| refused(err.to_string()))
}
