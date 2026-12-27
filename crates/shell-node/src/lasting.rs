//! The end of this copy of the module. An update loads the next one beside it, and Windows never lets
//! go of a loaded one, so what it left running would add up.

use napi::bindgen_prelude::shutdown_async_runtime;
use napi_derive::napi;

use crate::{app_window, downloads, from_chrome, unheard, updates, window};

/// Ends what goes on by itself, which the next copy begins again. So does this one when it is asked
/// to: the next may fail.
#[napi]
pub fn rest() {
    updates::rest();
    window::rest();
    from_chrome::rest();
    app_window::rest();
}

/// For good, after `rest`, and only with no promise of this copy open.
#[napi]
pub fn close() {
    downloads::downloads_end();
    unheard();
    shutdown_async_runtime();
}
