//! Every type the core and the desktop interface share, and their TypeScript bindings.

mod changes;
mod device;
mod drafts;
mod event;
mod export;
mod github;
mod ids;
mod item;
mod model;
mod rpc;
mod terminal;

pub use changes::*;
pub use device::*;
pub use drafts::*;
pub use event::*;
pub use export::write_bindings;
pub use github::*;
pub use ids::*;
pub use item::*;
pub use model::*;
pub use rpc::*;
pub use terminal::*;

pub const PROTOCOL_VERSION: u32 = 5;
