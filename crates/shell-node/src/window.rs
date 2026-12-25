//! Notifications, and the icons that follow the taskbar's mode.

use std::sync::Mutex;

use feresa_shell::{icons, places, toast};
use napi::Result;
use napi::bindgen_prelude::Buffer;
use napi_derive::napi;
use serde_json::Value;

use crate::{aside, emit, read, refused};

/// Before the first window: Windows shows a notification only for an app id it knows.
#[napi]
pub fn register_app_id() {
    toast::register_app_id(places::app_id(places::DEV), places::app_name());
}

/// What the owner does with it comes as the event `toast`.
#[napi]
pub async fn show_toast(notification: Value) -> Result<()> {
    let notification = read(notification)?;
    let id = places::app_id(places::DEV);
    aside(move || toast::show(id, notification, |activated| emit("toast", activated)))
        .await?
        .map_err(refused)
}

static WATCHING: Mutex<Option<icons::Watching>> = Mutex::new(None);

/// Tells `taskbar` at once, and whenever its light or dark mode may have changed, until `rest`.
#[napi]
pub fn watch_taskbar() {
    rest();
    *WATCHING.lock().unwrap() = icons::watch(|| emit("taskbar", ()));
}

pub fn rest() {
    if let Some(watching) = WATCHING.lock().unwrap().take() {
        watching.end();
    }
}

/// A PNG.
#[napi]
pub fn tray_icon(main_scale: f64) -> Buffer {
    icons::tray(main_scale, icons::taskbar_ink()).into()
}

/// `window` holds its handle, as Electron gives it.
#[napi]
pub fn put_window_icons(window: Buffer, main_scale: f64) -> Result<bool> {
    let handle = <[u8; size_of::<isize>()]>::try_from(&*window)
        .map(isize::from_ne_bytes)
        .map_err(|_| refused("That is not a window."))?;
    let sizes = icons::window_sizes(main_scale, icons::scale_of(handle));
    Ok(icons::put_on_window(handle, sizes, icons::taskbar_ink()))
}
