//! Updates, and a window's place on screen when it takes over from another program's.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use feresa_shell::takeover;
use feresa_shell::updates::Updates;
use feresa_shell::{places, update};
use napi::Result;
use napi_derive::napi;
use serde_json::{Value, json};

use crate::{aside, emit, refused, value};

static UPDATES: OnceLock<Arc<Updates>> = OnceLock::new();

/// Tells `update-offered` whenever what is offered changes, until `rest`. `window` is the folder it runs from.
#[napi]
pub fn updates_watch(install_dir: String, window: Option<String>, taking_over: bool) {
    let updates = UPDATES.get_or_init(|| {
        Updates::watching(
            places::data_dir(),
            PathBuf::from(install_dir),
            window.map(PathBuf::from),
            taking_over,
            |ready| emit("update-offered", ready),
        )
    });
    updates.go_on();
}

pub fn rest() {
    if let Some(updates) = UPDATES.get() {
        updates.rest();
    }
}

async fn with<T: Send + 'static>(
    work: impl FnOnce(&Updates) -> std::result::Result<T, String> + Send + 'static,
) -> Result<T> {
    let updates = UPDATES
        .get()
        .ok_or_else(|| refused("This window takes no updates."))?;
    aside(move || work(updates)).await?.map_err(refused)
}

#[napi]
pub fn updates_offered() -> Result<Value> {
    value(UPDATES.get().and_then(|updates| updates.offered()))
}

#[napi]
pub async fn updates_swap(with_core: bool, seamless: bool, in_place: bool) -> Result<bool> {
    with(move |updates| updates.swap(with_core, seamless, in_place)).await
}

/// The folder whose interface this window takes in, as only that differs.
#[napi]
pub async fn updates_stay() -> Result<String> {
    with(|updates| Ok(updates.stay()?.to_string_lossy().into_owned())).await
}

/// `shows`: the new interface is there; otherwise the one from before comes back.
#[napi]
pub async fn updates_stayed(shows: bool) -> Result<()> {
    with(move |updates| updates.stayed(shows)).await
}

/// Where the core that was swapped in waits for its turn.
#[napi]
pub async fn updates_next_core() -> Result<Value> {
    value(with(Updates::next_core).await?)
}

#[napi]
pub async fn updates_undo() -> Result<()> {
    with(Updates::undo).await
}

/// `replaced` is this window's handle when the new one takes its place on screen, and `pages` the pipe by which it
/// reaches the web pages that stay here.
#[napi]
pub async fn updates_relaunch(replaced: Option<i64>, pages: Option<String>) -> Result<()> {
    with(move |updates| {
        updates.relaunch(
            replaced.map(|window| window as isize),
            pages.as_deref(),
            || {},
        )
    })
    .await
}

#[napi]
pub async fn updates_settled() -> Result<()> {
    with(|updates| {
        updates.settled();
        Ok(())
    })
    .await
}

#[napi]
pub async fn updates_predecessor_gone() -> Result<()> {
    with(|updates| {
        updates.predecessor_gone();
        Ok(())
    })
    .await
}

/// `takesOver` is the window to take the place of, with its program; `after` is an update's
/// program that is gone already. `pages` is the pipe to the window whose web pages stay there.
#[napi]
pub fn started_as(args: Vec<String>) -> Value {
    json!({
        "takesOver": takeover::predecessor(args.clone())
            .map(|old| json!({ "pid": old.pid, "window": old.hwnd })),
        "pages": takeover::pages_stay(args.clone()),
        "after": update::replaces(args),
    })
}

/// False when it still ran at the end.
#[napi]
pub async fn wait_for_exit(pid: u32, at_most_ms: u32) -> Result<bool> {
    let at_most = Duration::from_millis(at_most_ms.into());
    aside(move || update::wait_for_exit(pid, at_most)).await
}

/// Gives this program's hidden window the place and size of `old`.
#[napi]
pub fn copy_place(window: i64, old: i64) {
    takeover::copy_place(window as isize, old as isize);
}

/// Shows this program's window as `old` is shown, straight behind it.
#[napi]
pub fn show_in_place(window: i64, old: i64) {
    takeover::show_in_place(window as isize, old as isize);
}

/// Once this program's window is drawn. True when it is to come in front, where `old` is.
#[napi]
pub fn is_drawn(window: i64, old: i64) -> bool {
    takeover::is_drawn(window as isize, old as isize)
}

/// For a program that is ending: it is gone by then, whatever holds it up.
#[napi]
pub fn end_within(at_most_ms: u32) {
    takeover::end_within(Duration::from_millis(at_most_ms.into()));
}

/// Tells the program this window takes over from that it shows.
#[napi]
pub fn signal_ready(pid: u32) {
    takeover::signal_ready(pid);
}
