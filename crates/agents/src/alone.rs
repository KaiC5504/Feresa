//! Starting any program from a process that may run the helper's engine itself (`LocalHost`).
//! A program started the usual way takes every inheritable handle in the process, the pipe ends
//! of an agent the engine is starting at that moment among them, and would hold that agent's
//! output open, and its exit back, for as long as it runs. These wait that moment out.

use std::io;

use feresa_helper::engine::start_alone;

#[expect(
    clippy::disallowed_methods,
    reason = "the one way the core starts a program"
)]
pub fn spawn_alone(command: &mut tokio::process::Command) -> io::Result<tokio::process::Child> {
    start_alone(|| command.spawn())
}

#[expect(
    clippy::disallowed_methods,
    reason = "the one way the core starts a program"
)]
pub fn spawn_alone_std(command: &mut std::process::Command) -> io::Result<std::process::Child> {
    start_alone(|| command.spawn())
}
