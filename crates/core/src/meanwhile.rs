//! Lets a test act in the middle of work on files, as the owner or another program would, or cut
//! the work off, at a moment it names. A second thread would have to be quick enough to hit that
//! moment.

use std::cell::RefCell;
use std::future::Future;
use std::sync::Arc;

use tokio::sync::Notify;

/// Where work lets others in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    /// Git is about to run.
    Git,
    /// A file or folder was in use, or git could not read a worktree: it is about to be tried again.
    Retry,
    /// All files of a phone are here: before it is settled that they go into place, and after.
    Placing,
}

/// Answers whether the work stops there.
type Act = RefCell<Box<dyn FnMut(Moment) -> bool>>;

tokio::task_local! {
    static ACT: Act;
}

fn acting(mut act: impl FnMut(Moment) + 'static) -> Act {
    RefCell::new(Box::new(move |moment| {
        act(moment);
        false
    }))
}

/// Does `work` with `act` called at each of its moments. What it hands to other tasks and threads
/// has none.
pub async fn meanwhile<T>(act: impl FnMut(Moment) + 'static, work: impl Future<Output = T>) -> T {
    ACT.scope(acting(act), work).await
}

/// `meanwhile` for work that blocks.
#[cfg(test)]
pub(crate) fn meanwhile_blocking<T>(
    act: impl FnMut(Moment) + 'static,
    work: impl FnOnce() -> T,
) -> T {
    ACT.sync_scope(acting(act), work)
}

/// Drops `work` at the first moment `here` says yes to. `None` when that came.
pub async fn cut_off<T>(
    mut here: impl FnMut(Moment) -> bool + 'static,
    work: impl Future<Output = T>,
) -> Option<T> {
    let cut = Arc::new(Notify::new());
    let told = cut.clone();
    let act = move |moment| {
        let stop = here(moment);
        if stop {
            told.notify_one();
        }
        stop
    };
    tokio::select! {
        done = ACT.scope(RefCell::new(Box::new(act)), work) => Some(done),
        () = cut.notified() => None,
    }
}

pub(crate) async fn reached(moment: Moment) {
    if ACT.try_with(|act| (act.borrow_mut())(moment)) == Ok(true) {
        std::future::pending::<()>().await;
    }
}

/// `reached` for a thread that may block, where work cannot be cut off.
pub(crate) fn reached_blocking(moment: Moment) {
    let _ = ACT.try_with(|act| (act.borrow_mut())(moment));
}
