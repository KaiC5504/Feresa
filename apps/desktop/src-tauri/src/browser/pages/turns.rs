//! One thing after the other. Whatever is done to the pages runs from the main loop and never inside
//! an event or an answer of WebView2: a page made there never comes, and one closed there takes
//! Feresa down with it.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock, PoisonError};

use tauri::AppHandle;
use tauri::async_runtime;

use super::Pages;

type Job = Box<dyn FnOnce(&mut Pages)>;
type SentJob = Box<dyn FnOnce(&mut Pages) + Send>;

static APP: OnceLock<AppHandle> = OnceLock::new();
/// From other threads and from commands, in the order they came.
static SENT: Mutex<VecDeque<SentJob>> = Mutex::new(VecDeque::new());

thread_local! {
    static PAGES: RefCell<Option<Pages>> = const { RefCell::new(None) };
    static WAITING: RefCell<VecDeque<Job>> = const { RefCell::new(VecDeque::new()) };
    static WOKEN: Cell<bool> = const { Cell::new(false) };
    static HELD: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f` with the pages on the main thread, after everything that was sent before it.
pub fn with(app: &AppHandle, f: impl FnOnce(&mut Pages) + Send + 'static) {
    let _ = APP.set(app.clone());
    let mut sent = SENT.lock().unwrap_or_else(PoisonError::into_inner);
    sent.push_back(Box::new(f));
    wake(app);
}

/// `with` for the main thread itself, once there are pages.
pub fn here(f: impl FnOnce(&mut Pages) + 'static) {
    let Some(app) = APP.get() else { return };
    WAITING.with_borrow_mut(|waiting| waiting.push_back(Box::new(f)));
    if !WOKEN.replace(true) {
        wake(app);
    }
}

/// Keeps every turn waiting while `make` runs outside of one. A pop-up is made in the middle of its
/// opener's own message, and runs the window's messages while it waits.
pub fn without_turns<T>(make: impl FnOnce() -> T) -> T {
    let before = HELD.replace(true);
    let made = make();
    HELD.set(before);
    if let Some(app) = APP.get() {
        wake(app);
    }
    made
}

#[cfg(test)]
pub fn is_held() -> bool {
    HELD.get()
}

fn wake(app: &AppHandle) {
    let app = app.clone();
    // Asked on the main thread itself, Tauri would run it on the spot.
    async_runtime::spawn(async move {
        let main = app.clone();
        let _ = app.run_on_main_thread(move || take_turns(&main));
    });
}

fn take_turns(app: &AppHandle) {
    let sent = std::mem::take(&mut *SENT.lock().unwrap_or_else(PoisonError::into_inner));
    PAGES.with(|pages| {
        // Making a page runs the window's messages while it waits, so this can come in the middle
        // of another turn, which then goes on with what waits.
        let mut free = pages.try_borrow_mut().ok().filter(|_| !HELD.get());
        if let Some(pages) = free.as_mut()
            && !sent.is_empty()
        {
            pages.get_or_insert_with(|| Pages::new(app.clone()));
        }
        WAITING.with_borrow_mut(|waiting| {
            waiting.extend(sent.into_iter().map(|job| -> Job { job }));
        });
        let Some(mut pages) = free else { return };
        while let Some(job) = WAITING.with_borrow_mut(VecDeque::pop_front) {
            if let Some(pages) = pages.as_mut() {
                job(pages);
            }
        }
        WOKEN.set(false);
    });
}

/// Asked before Feresa exits: true while sign-ins are being saved and downloads come to rest, and
/// then it exits by itself.
pub fn waits_before_exit(code: i32) -> bool {
    PAGES.with(|pages| {
        let Ok(mut pages) = pages.try_borrow_mut() else {
            return false;
        };
        pages.as_mut().is_some_and(|pages| pages.finish(code))
    })
}

/// Closes every page while the main thread still runs.
pub fn shut() {
    let pages = PAGES.with(|pages| {
        pages
            .try_borrow_mut()
            .ok()
            .and_then(|mut pages| pages.take())
    });
    drop(pages);
}
