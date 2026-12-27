//! Another app's window in a tab.
//!
//! Windows makes whoever moves another program's window wait until that program answers. So this goes on in a thread of
//! its own, in the order asked for, and an app that is busy or hangs does not hold up Feresa.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Duration;

use feresa_shell::app_window::{self, Deed};
use feresa_shell::page_window::Hole;
use napi::Result;
use napi::bindgen_prelude::Buffer;
use napi_derive::napi;
use serde_json::Value;

use crate::{aside, read, refused, value};

type Job = Box<dyn FnOnce() + Send>;

static JOBS: LazyLock<Mutex<Sender<Job>>> = LazyLock::new(|| {
    let (jobs, asked) = channel::<Job>();
    std::thread::spawn(move || asked.into_iter().for_each(|job| job()));
    Mutex::new(jobs)
});
/// Counts what was asked to be laid: only the last place matters.
static LAID: AtomicU64 = AtomicU64::new(0);
/// How long Feresa's end waits for the windows it lets go of.
const LETS_GO_WITHIN: Duration = Duration::from_secs(1);

fn in_turn(job: impl FnOnce() + Send + 'static) {
    let jobs = JOBS.lock().unwrap_or_else(PoisonError::into_inner);
    // The thread takes jobs for as long as the program runs.
    let _ = jobs.send(Box::new(job));
}

#[napi]
pub async fn app_windows(pids: Vec<u32>, owner: i64) -> Result<Value> {
    value(aside(move || app_window::windows_of(&pids, owner as isize)).await?)
}

#[napi]
pub fn app_keep_front(is_kept: bool) {
    app_window::keep_front(is_kept);
}

/// Makes it Feresa's, out of sight.
#[napi]
pub async fn app_take(window: i64, owner: i64) -> Result<()> {
    let (done, taken) = channel();
    in_turn(move || {
        let took = app_window::take(window as isize, owner as isize);
        app_window::park(window as isize);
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
    in_turn(move || {
        for window in windows {
            app_window::release(window as isize);
        }
        let _ = done.send(());
    });
    let _ = released.recv_timeout(LETS_GO_WITHIN);
}

#[napi]
pub fn app_front(window: i64) {
    in_turn(move || app_window::front(window as isize));
}

#[napi]
pub fn app_lay(window: i64, owner: i64, area: Value, holes: Value) -> Result<()> {
    let (area, holes) = (read::<Hole>(area)?, read::<Vec<Hole>>(holes)?);
    let turn = LAID.fetch_add(1, Ordering::Relaxed) + 1;
    in_turn(move || {
        if LAID.load(Ordering::Relaxed) == turn {
            app_window::lay(window as isize, owner as isize, area, &holes);
        }
    });
    Ok(())
}

#[napi]
pub fn app_park(window: i64) {
    in_turn(move || app_window::park(window as isize));
}

#[napi]
pub fn app_close(window: i64) {
    app_window::close(window as isize);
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
