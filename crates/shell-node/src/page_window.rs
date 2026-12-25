//! The window of the program before an update, whose pages go on over the new one's.

use feresa_shell::page_window::{self, Hole};
use napi::Result;
use napi_derive::napi;
use serde_json::Value;

use crate::{read, refused};

#[napi]
pub fn cut_window(window: i64, area: Value, holes: Value) -> Result<bool> {
    let holes = read::<Vec<Hole>>(holes)?;
    Ok(page_window::cut(window as isize, read(area)?, &holes))
}

#[napi]
pub fn cloak_window(window: i64, is_cloaked: bool) -> bool {
    page_window::cloak(window as isize, is_cloaked)
}

#[napi]
pub fn own_window(window: i64, owner: i64) -> Result<()> {
    page_window::own(window as isize, owner as isize)
        .map_err(|err| refused(format!("The older window did not join this one: {err}")))
}

#[napi]
pub fn follow_window(window: i64, under: i64) {
    page_window::follow(window as isize, under as isize);
}

#[napi]
pub fn let_front(pid: u32) {
    page_window::let_front(pid);
}
