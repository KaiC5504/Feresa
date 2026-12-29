//! What the program around the interface does that needs no window library, so any window can use it.

pub mod app_window;
pub mod browser;
pub mod core_link;
pub mod dropped;
pub mod icons;
pub mod links;
pub mod next_core;
pub mod page_window;
pub mod picker;
pub mod places;
pub mod quiet;
pub mod takeover;
mod taskbar;
pub mod toast;
pub mod update;
pub mod updates;
pub mod window_files;

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// A thread that panicked with it leaves it as usable as any other.
pub fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Text as Windows takes it, with the zero that ends it.
fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}
