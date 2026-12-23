//! Lets a test act in the middle of work on files, as the owner or another program would, at a
//! moment it names. A second thread would have to be quick enough to hit that moment.

use std::cell::RefCell;
use std::future::Future;

/// Where work lets others in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    /// Git is about to run.
    Git,
    /// A file or folder was in use, and is about to be tried again.
    Retry,
}

type Act = RefCell<Box<dyn FnMut(Moment)>>;

tokio::task_local! {
    static ACT: Act;
}

fn boxed(act: impl FnMut(Moment) + 'static) -> Act {
    RefCell::new(Box::new(act))
}

/// Does `work` with `act` called at each of its moments. What it hands to other tasks and threads
/// has none.
pub async fn meanwhile<T>(act: impl FnMut(Moment) + 'static, work: impl Future<Output = T>) -> T {
    ACT.scope(boxed(act), work).await
}

/// `meanwhile` for work that blocks.
#[cfg(test)]
pub(crate) fn meanwhile_blocking<T>(
    act: impl FnMut(Moment) + 'static,
    work: impl FnOnce() -> T,
) -> T {
    ACT.sync_scope(boxed(act), work)
}

pub(crate) fn reached(moment: Moment) {
    let _ = ACT.try_with(|act| (act.borrow_mut())(moment));
}
