//! A device's screen, shown and used on another of the owner's devices.
//!
//! On the device whose screen it is, a service with full rights does the work, as Windows keeps its lock screen and
//! its admin prompts from every other program. It takes orders only over a `seal`ed stream, from devices whose key an
//! administrator put on its list, so no program there can use it to press Yes on an admin prompt. The core only
//! passes the sealed bytes on.

pub mod seal;

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::{agent, connect, install, is_set_up, remove, service, set_up};

/// What the service and the other device say to each other. One that differs means: set it up again.
pub const PART_VERSION: u32 = 1;
