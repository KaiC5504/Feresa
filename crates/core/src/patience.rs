use std::time::Duration;

/// How long to wait for other programs to answer. Tests run on debug builds, on machines so busy
/// that Git alone can take longer than `secs` to start. The fake Claude waits six times as long too.
pub(crate) const fn at_most(secs: u64) -> Duration {
    Duration::from_secs(if cfg!(debug_assertions) {
        secs * 6
    } else {
        secs
    })
}
