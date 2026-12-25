//! What a running helper and the one that takes over from it say to each other, over the new
//! one's stdin and stdout. Two builds talk here, so within a version fields are only added.

use serde::{Deserialize, Serialize};

use crate::frame::Frame;
use crate::message::{
    MessageError, binary_frame, empty_frame, json_frame, kind, parse_json, split_binary,
};
use crate::record::{self, Record};

/// The versions of this talk a build speaks, `[min, max]`.
pub const HANDOVER: [u32; 2] = [1, 1];

/// Handle values as they are in the process they were duplicated into; 0 is none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassedHandles {
    pub stdin: u64,
    pub stdout: u64,
    pub stderr: u64,
    pub process: u64,
    pub job: u64,
    /// The three a pseudoconsole is made of: signal, reference, host.
    pub console: Option<[u64; 3]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassedChild {
    pub key: String,
    pub pid: u32,
    pub tag: String,
    /// None once the child has exited.
    pub handles: Option<PassedHandles>,
}

/// Where a child stood when its old holder stopped reading.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassedRest {
    pub size: Option<[u16; 2]>,
    pub last_seq: u64,
    pub out_offset: u64,
    pub close_stdin: bool,
    pub stdin_done: bool,
    pub tree_ended: bool,
    /// The old holder still writes to stdin: nothing may be written before its `Free`.
    pub writing: bool,
    pub stderr_cut: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ready {
    pub versions: [u32; 2],
    pub build: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassedAll {
    pub token: String,
    pub last_child: u64,
    /// The old helper's process, for handing it the children started from now on.
    pub before: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pass {
    /// New to old, first.
    Ready(Ready),
    Refused(String),
    Child(u64, PassedChild),
    Record(u64, Record),
    Rest(u64, PassedRest),
    /// Bytes still to be written to the child's stdin.
    Stdin(u64, Vec<u8>),
    Stderr(u64, Vec<u8>),
    /// Old to new: everything has been said, and nobody reads the children.
    All(PassedAll),
    /// New to old: it has everything and reads on.
    Holding,
    /// Old to new: the pipe's name and the lock are free.
    Go,
    Serving,
    /// Old to new: the old holder's last write to this child has ended.
    Free(u64),
    /// The last Out has been taken off the child's pipe.
    Took(u64),
    Wrote(u64, u64),
    CloseStdin(u64),
    TreeEnded(u64),
    Size(u64, [u16; 2]),
    Saved(u64, u64),
    /// New to old: the old one is not needed any more, whatever happens.
    Leave,
}

const READY: u16 = 32;
const REFUSED: u16 = 33;
const CHILD: u16 = 34;
const REST: u16 = 35;
const ALL: u16 = 36;
const HOLDING: u16 = 37;
const GO: u16 = 38;
const SERVING: u16 = 39;
const FREE: u16 = 40;
const TOOK: u16 = 41;
const WROTE: u16 = 42;
const TREE_ENDED: u16 = 43;
const SIZE: u16 = 44;
const LEAVE: u16 = 45;
const STDIN: u16 = 288;
const STDERR: u16 = 289;

#[derive(Serialize, Deserialize)]
struct Why {
    why: String,
}

#[derive(Serialize, Deserialize)]
struct Count {
    n: u64,
}

#[derive(Serialize, Deserialize)]
struct Size {
    size: [u16; 2],
}

#[derive(Serialize, Deserialize)]
struct Bytes {}

impl Pass {
    pub fn to_frame(&self) -> Frame {
        match self {
            Pass::Ready(ready) => json_frame(READY, 0, ready),
            Pass::Refused(why) => json_frame(REFUSED, 0, &Why { why: why.clone() }),
            Pass::Child(id, child) => json_frame(CHILD, *id, child),
            Pass::Record(id, record) => record::encode(*id, record),
            Pass::Rest(id, rest) => json_frame(REST, *id, rest),
            Pass::Stdin(id, bytes) => binary_frame(STDIN, *id, &Bytes {}, bytes),
            Pass::Stderr(id, bytes) => binary_frame(STDERR, *id, &Bytes {}, bytes),
            Pass::All(all) => json_frame(ALL, 0, all),
            Pass::Holding => empty_frame(HOLDING, 0),
            Pass::Go => empty_frame(GO, 0),
            Pass::Serving => empty_frame(SERVING, 0),
            Pass::Free(id) => empty_frame(FREE, *id),
            Pass::Took(id) => empty_frame(TOOK, *id),
            Pass::Wrote(id, n) => json_frame(WROTE, *id, &Count { n: *n }),
            Pass::CloseStdin(id) => empty_frame(kind::CLOSE_STDIN, *id),
            Pass::TreeEnded(id) => empty_frame(TREE_ENDED, *id),
            Pass::Size(id, size) => json_frame(SIZE, *id, &Size { size: *size }),
            Pass::Saved(id, seq) => json_frame(kind::SAVED, *id, &Count { n: *seq }),
            Pass::Leave => empty_frame(LEAVE, 0),
        }
    }

    pub fn from_frame(frame: Frame) -> Result<Pass, MessageError> {
        if record::is_record(frame.kind) {
            return Ok(Pass::Record(frame.child, record::decode(frame)?));
        }
        let Frame { kind, child, body } = frame;
        Ok(match kind {
            READY => Pass::Ready(parse_json(kind, &body)?),
            REFUSED => Pass::Refused(parse_json::<Why>(kind, &body)?.why),
            CHILD => Pass::Child(child, parse_json(kind, &body)?),
            REST => Pass::Rest(child, parse_json(kind, &body)?),
            ALL => Pass::All(parse_json(kind, &body)?),
            HOLDING => Pass::Holding,
            GO => Pass::Go,
            SERVING => Pass::Serving,
            FREE => Pass::Free(child),
            TOOK => Pass::Took(child),
            WROTE => Pass::Wrote(child, parse_json::<Count>(kind, &body)?.n),
            kind::CLOSE_STDIN => Pass::CloseStdin(child),
            TREE_ENDED => Pass::TreeEnded(child),
            SIZE => Pass::Size(child, parse_json::<Size>(kind, &body)?.size),
            kind::SAVED => Pass::Saved(child, parse_json::<Count>(kind, &body)?.n),
            LEAVE => Pass::Leave,
            STDIN => Pass::Stdin(child, split_binary::<Bytes>(kind, body)?.1),
            STDERR => Pass::Stderr(child, split_binary::<Bytes>(kind, body)?.1),
            other => return Err(MessageError::UnknownKind(other)),
        })
    }
}
