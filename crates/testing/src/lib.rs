//! How a test waits, and temp folders for it. A time that is long enough on one machine is too
//! short on a busier one, so tests wait for the state they need; `tools/ci/waits.mjs` refuses a
//! plain `sleep` in them.

mod folders;

use std::fs::{File, TryLockError};
use std::time::{Duration, Instant};

pub use folders::{TempDir, delete_at_exit, tempdir};

/// Only a test that fails waits this long.
const LIMIT: Duration = Duration::from_secs(120);
const BETWEEN_LOOKS: Duration = Duration::from_millis(10);

/// Waits for `ready`, and fails the test with `what` when that never comes.
#[track_caller]
pub fn until(what: &str, mut ready: impl FnMut() -> bool) -> impl Future<Output = ()> {
    let caller = std::panic::Location::caller();
    async move {
        let started = Instant::now();
        while !ready() {
            assert!(started.elapsed() < LIMIT, "{caller}: never came: {what}");
            look_again().await;
        }
    }
}

/// [`until`] for a test without a runtime.
#[track_caller]
pub fn until_blocking(what: &str, mut ready: impl FnMut() -> bool) {
    let started = Instant::now();
    while !ready() {
        assert!(started.elapsed() < LIMIT, "never came: {what}");
        look_again_blocking();
    }
}

/// The step between two looks in a loop that [`until`] does not fit. End such a loop by the clock,
/// never by a count of looks.
pub async fn look_again() {
    tokio::time::sleep(BETWEEN_LOOKS).await;
}

/// [`look_again`] for a test without a runtime.
pub fn look_again_blocking() {
    std::thread::sleep(BETWEEN_LOOKS);
}

/// Lets time itself pass, for what has no state to wait for: that nothing happens, or that a limit
/// runs out. `_why` says which, and why a slow machine can't fail the test.
pub async fn pause(how_long: Duration, _why: &str) {
    tokio::time::sleep(how_long).await;
}

/// [`pause`] for a test without a runtime.
pub fn pause_blocking(how_long: Duration, _why: &str) {
    std::thread::sleep(how_long);
}

/// Held by each test that fills the recycle bin: Windows makes a drive's bin on its first use, and
/// two first uses at once can fail. It counts for every test program on the PC.
pub async fn recycle_bin() -> File {
    let bin = File::create(std::env::temp_dir().join("feresa-test-recycle-bin")).unwrap();
    until("the recycle bin to be free", || match bin.try_lock() {
        Ok(()) => true,
        Err(TryLockError::WouldBlock) => false,
        Err(TryLockError::Error(err)) => panic!("{err}"),
    })
    .await;
    bin
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn until_ends_once_the_state_is_there() {
        let mut looks = 0;
        until("three looks", || {
            looks += 1;
            looks == 3
        })
        .await;
        assert_eq!(looks, 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_pause_takes_a_test_with_its_own_clock_no_time() {
        let started = Instant::now();
        pause(Duration::from_secs(3600), "the test's own clock moves on").await;
        assert!(started.elapsed() < Duration::from_secs(60));
    }
}
