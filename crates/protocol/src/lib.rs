//! Every type the core and the desktop interface share, and their TypeScript bindings.

mod agent_calls;
mod browser;
mod changes;
mod device;
mod drafts;
mod event;
mod export;
mod files;
mod github;
mod ids;
mod item;
mod model;
mod phone;
mod programs;
mod rpc;
mod screen;
mod screen_use;
mod simulator;
mod skills;
mod ssh;
mod terminal;
mod work_through;

pub use agent_calls::*;
pub use browser::*;
pub use changes::*;
pub use device::*;
pub use drafts::*;
pub use event::*;
pub use export::write_bindings;
pub use files::*;
pub use github::*;
pub use ids::*;
pub use item::*;
pub use model::*;
pub use phone::*;
pub use programs::*;
pub use rpc::*;
pub use screen::*;
pub use screen_use::*;
pub use simulator::*;
pub use skills::*;
pub use ssh::*;
pub use terminal::*;
pub use work_through::*;

pub const PROTOCOL_VERSION: u32 = 6;
