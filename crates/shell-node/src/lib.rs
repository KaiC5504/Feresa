//! `feresa-shell` for the Electron window, which loads this as a native module. What a function
//! takes and gives is written down for the window in `apps/desktop/electron/native.ts`.

// The macro leaves its registrations out of a test build, and then nothing calls these.
#![cfg_attr(test, allow(dead_code))]

mod app_window;
mod claude;
mod downloads;
mod files;
mod from_chrome;
mod lasting;
mod page_window;
mod pages;
mod program;
mod signins;
mod updates;
mod window;

use std::sync::{Arc, Mutex, PoisonError};

use napi::bindgen_prelude::{spawn_blocking, start_async_runtime};
use napi::threadsafe_function::{
    ThreadsafeFunction, ThreadsafeFunctionCallMode, UnknownReturnValue,
};
use napi::{Error, Result, Status};
use napi_derive::napi;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

/// Weak, so it does not keep the window's program alive.
type Listener = ThreadsafeFunction<Value, UnknownReturnValue, Value, Status, false, true>;

static LISTENER: Mutex<Option<Arc<Listener>>> = Mutex::new(None);

/// Hears every event, as `{ event, payload }`, in place of who heard them before.
#[napi]
pub fn listen(listener: Listener) {
    // An update that failed closed this copy, and is tried again.
    start_async_runtime();
    let mut heard = LISTENER.lock().unwrap_or_else(PoisonError::into_inner);
    *heard = Some(Arc::new(listener));
}

/// Whoever heard them would otherwise stay in memory with all that they hold.
fn unheard() {
    LISTENER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
}

/// From any thread.
fn emit(event: &str, payload: impl Serialize) {
    let listener = LISTENER.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(listener) = listener.clone() else {
        return;
    };
    let told = json!({ "event": event, "payload": payload });
    listener.call(told, ThreadsafeFunctionCallMode::NonBlocking);
}

fn refused(reason: impl Into<String>) -> Error {
    Error::from_reason(reason)
}

/// Off the main thread, which draws nothing while something runs on it.
async fn aside<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    spawn_blocking(work)
        .await
        .map_err(|err| refused(format!("Feresa could not finish that: {err}")))
}

fn value(of: impl Serialize) -> Result<Value> {
    Ok(serde_json::to_value(of)?)
}

fn read<T: DeserializeOwned>(from: Value) -> Result<T> {
    Ok(serde_json::from_value(from)?)
}
