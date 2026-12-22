//! Away from the main thread and back. It alone may touch a page, and may wait for nothing.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use tauri::AppHandle;
use tauri::async_runtime::{self, Sender};

type Parked = Box<dyn FnOnce(Box<dyn Any>)>;

thread_local! {
    static PARKED: RefCell<HashMap<u64, Parked>> = RefCell::default();
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

const MOMENT: Duration = Duration::from_millis(20);

/// Runs `work` on another thread and `then` back on this one. `then` waits here, so it can hold a
/// page.
pub fn aside<T: Send + 'static>(
    app: &AppHandle,
    work: impl FnOnce() -> T + Send + 'static,
    then: impl FnOnce(T) + 'static,
) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
    let then: Parked = Box::new(move |done| {
        if let Ok(done) = done.downcast::<T>() {
            then(*done);
        }
    });
    PARKED.with_borrow_mut(|parked| parked.insert(ticket, then));
    let app = app.clone();
    async_runtime::spawn_blocking(move || {
        let done = work();
        let _ = app.run_on_main_thread(move || {
            let then = PARKED.with_borrow_mut(|parked| parked.remove(&ticket));
            if let Some(then) = then {
                then(Box::new(done));
            }
        });
    });
}

pub fn after(app: &AppHandle, wait: Duration, then: impl FnOnce() + 'static) {
    aside(app, move || thread::sleep(wait), |()| then());
}

/// Once the handler that is running now has returned: a page must not be closed inside its own event.
pub fn soon(app: &AppHandle, then: impl FnOnce() + 'static) {
    let again = app.clone();
    aside(
        app,
        || (),
        move |()| {
            if BUSY.get() {
                after(&again.clone(), MOMENT, move || soon(&again, then));
            } else {
                then();
            }
        },
    );
}

/// For work in a handler that runs the window's messages while it waits, as making a page does:
/// what `soon` was given must not run in there.
pub fn before_soon<T>(work: impl FnOnce() -> T) -> T {
    struct Over(bool);
    impl Drop for Over {
        fn drop(&mut self) {
            BUSY.set(self.0);
        }
    }
    let _over = Over(BUSY.replace(true));
    work()
}

/// Runs `then` once every copy of it is gone, whether the calls that held one were answered or
/// dropped with their page.
pub struct Last(Option<Box<dyn FnOnce()>>);

impl Last {
    pub fn new(then: impl FnOnce() + 'static) -> Rc<Self> {
        Rc::new(Self(Some(Box::new(then))))
    }
}

impl Drop for Last {
    fn drop(&mut self) {
        if let Some(then) = self.0.take() {
            then();
        }
    }
}

/// Answers a command that waits. Only the first answer counts, so a time limit can hold a copy.
#[derive(Clone)]
pub struct Reply<T> {
    to: Sender<T>,
    answered: Arc<AtomicBool>,
}

impl<T> Reply<T> {
    pub fn new(to: Sender<T>) -> Self {
        Self {
            to,
            answered: Arc::default(),
        }
    }

    pub fn send(&self, answer: T) {
        if !self.answered.swap(true, Ordering::Relaxed) {
            let _ = self.to.try_send(answer);
        }
    }

    pub fn is_answered(&self) -> bool {
        self.answered.load(Ordering::Relaxed)
    }
}
