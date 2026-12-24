//! Running an agent's command-line program as a child process: finding it, giving it a clean
//! environment, starting it without a window, exchanging lines and ending its whole tree; and
//! the drivers that turn what an agent says into a thread's events.

mod alone;
pub mod claude;
pub mod driver;
pub mod env;
pub mod host;
mod job;
pub mod lines;
pub mod locate;
pub mod process;
pub mod update;

pub use alone::{at_full_speed, spawn_alone, spawn_alone_std};
pub use driver::{
    AgentDriver, ChildLink, ClaudeDriver, HookAnswer, HookAsk, HookPoint, Input, McpLaunch,
    Reattach, Reattached, Running, ThreadStart,
};
pub use env::scrubbed_env;
pub use job::Job;
pub use lines::LineSplitter;
pub use locate::{Install, LocateError, claude_extra_dirs, find_claude, parse_version, search};
pub use process::{AgentProcess, Exit, Output, Spawn};
