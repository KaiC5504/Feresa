//! The wire between the core and `feresa-helper`, and the tape files the core keeps of each
//! agent's records. The frame header, Hello and Welcome must stay byte-stable forever; the full
//! description is `docs/notes/helper-protocol.md`.

mod frame;
mod handover;
mod message;
mod names;
mod record;
mod tape;

pub use frame::{
    Frame, FrameError, Header, read_frame, read_frame_async, write_frame, write_frame_async,
};
pub use handover::{HANDOVER, Pass, PassedAll, PassedChild, PassedHandles, PassedRest, Ready};
pub use message::{
    ChildInfo, ChunkJoiner, FromHelper, Hello, MessageError, Mode, Spawn, ToHelper, Welcome, codes,
    kind, write_chunks,
};
pub use names::{
    HELPER_FILE, HELPER_LOCK, HelperFile, Slot, hex, is_program, pipe_name, short_hash,
};
pub use record::{Record, RecordBody};
pub use tape::{TAPE_FORMAT, Tape, TapeError, TapeWriter, read_tape};

pub const MAGIC: &str = "feresa-helper";
/// The protocol versions this build speaks, `[min, max]`.
pub const PROTOCOL: [u32; 2] = [1, 2];

/// The most a frame's length field may say: the kind, the child and the body.
pub const MAX_FRAME: usize = 1 << 20;
/// The most output one Out record carries.
pub const MAX_OUT: usize = 64 << 10;
/// The most stdin bytes in one Write; a longer write goes as several, all but the last with
/// `last: false`. Leaves room under `MAX_FRAME` for the header and a full `MAX_WRITE_TAG`.
pub const MAX_WRITE_CHUNK: usize = 960 << 10;
pub const MAX_SPAWN: usize = 256 << 10;
pub const MAX_SPAWN_TAG: usize = 64 << 10;
pub const MAX_WRITE_TAG: usize = 4 << 10;
/// Record bytes sent to a core for one child and not yet Consumed.
pub const WINDOW: usize = 8 << 20;
/// Unsaved record bytes past which the helper stops reading one child.
pub const CHILD_UNSAVED: usize = 64 << 20;
/// Unsaved record bytes over all children past which the helper stops reading any.
pub const ALL_UNSAVED: usize = 256 << 20;
/// Stdin bytes queued for one child past which a Write is refused.
pub const STDIN_QUEUE: usize = 16 << 20;
pub const STDERR_TAIL: usize = 64 << 10;
/// How long a helper that handed over stands by to go on, should the new one die.
pub const SPARE_SECS: u64 = 10;

/// The highest version in both `[min, max]` ranges.
pub fn negotiate(core: [u32; 2], helper: [u32; 2]) -> Option<u32> {
    let low = core[0].max(helper[0]);
    let high = core[1].min(helper[1]);
    (low <= high).then_some(high)
}
